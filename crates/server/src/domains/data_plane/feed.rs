//! Durable, bounded custody of the data-plane feed. Ingest acknowledges only
//! after the inbox and cursor commit; per-org core/effect workers own retry.
//! External effects never run on the acknowledgment or monetary transaction.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::{TimeZone, Utc};
use everruns_contracts::dataplane::{FeedAck, FeedBatch, FeedRecord, Record};
use everruns_core::EventListener;

use super::{ControlPlane, org_internal};
use crate::domains::budgets::{BudgetService, DataPlaneUsage};
use crate::storage::{DpSessionSummary, ShardBatchCounters, ShardMinuteReport};

#[derive(Default)]
pub(super) struct WarehouseEvents {
    pub(super) fetched: HashMap<(u64, u32), Vec<serde_json::Value>>,
}

#[derive(Default)]
pub(super) struct BatchState {
    pub(super) counters: ShardBatchCounters,
    pub(super) known_orgs: HashSet<i64>,
}

#[derive(Default)]
struct ByteCount(usize);

impl std::io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Keep request CPU, memory and transaction work bounded even for an
/// authenticated (and possibly malfunctioning) plane.
const MAX_INGEST_RECORDS: usize = everruns_contracts::dataplane::FEED_INGEST_MAX_RECORDS;
const MAX_INGEST_BYTES: usize = everruns_contracts::dataplane::FEED_INGEST_MAX_BYTES;

pub async fn ingest(
    cp: &ControlPlane,
    _budgets: &BudgetService,
    _listeners: &[Arc<dyn EventListener>],
    batch: FeedBatch,
) -> anyhow::Result<FeedAck> {
    let cursor = batch.source.clone();
    enqueue(cp, batch, cursor).await
}

pub async fn ingest_authenticated(
    cp: &ControlPlane,
    _budgets: &BudgetService,
    _listeners: &[Arc<dyn EventListener>],
    batch: FeedBatch,
    cursor: String,
) -> anyhow::Result<FeedAck> {
    enqueue(cp, batch, cursor).await
}

/// A batch read from the data plane's stream (`stream_pull.rs`), into the
/// same inbox as a pushed one.
pub async fn enqueue_pulled(
    cp: &ControlPlane,
    batch: FeedBatch,
    cursor: String,
) -> anyhow::Result<FeedAck> {
    enqueue(cp, batch, cursor).await
}

// THREAT[TM-TENANT-028][TM-DOS-060]: custody is bounded and placement-authorized.
async fn enqueue(cp: &ControlPlane, batch: FeedBatch, cursor: String) -> anyhow::Result<FeedAck> {
    anyhow::ensure!(
        batch.records.len() <= MAX_INGEST_RECORDS,
        "feed record limit exceeded"
    );
    let mut bytes = ByteCount::default();
    serde_json::to_writer(&mut bytes, &batch)?;
    anyhow::ensure!(bytes.0 <= MAX_INGEST_BYTES, "feed byte limit exceeded");
    i64::try_from(batch.incarnation)?;
    let mut prior = None;
    for record in &batch.records {
        i64::try_from(record.index)?;
        if let Record::Events {
            from,
            custody: Some(_),
            ..
        } = &record.record
        {
            super::feed_custody::pointer(&batch, record, *from)?;
        }
        let position = (record.index, record.ordinal);
        anyhow::ensure!(
            prior.is_none_or(|prior| position > prior),
            "feed records must be ordered"
        );
        prior = Some(position);
    }
    // Membership and placement are checked once, in bulk, under the same
    // transaction/row locks as custody. Wrong-owner records still advance
    // their original ordinals without entering the durable inbox.
    let records = batch
        .records
        .iter()
        .map(|record| (org_internal(&record.org_id), record.clone()))
        .collect::<Vec<_>>();
    let through = cp.db.dp_enqueue_feed(&batch, &cursor, &records).await?;
    super::feed_worker::wake_workers();
    Ok(FeedAck {
        source: batch.source,
        incarnation: batch.incarnation,
        stored_through: through,
        archive_now: false,
    })
}

fn at(ms: i64) -> chrono::DateTime<Utc> {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Utc::now)
}

pub(super) async fn store_core(
    cp: &ControlPlane,
    budgets: &BudgetService,
    batch: &FeedBatch,
    record: &FeedRecord,
    state: &mut BatchState,
    monitoring_source: &str,
) -> anyhow::Result<()> {
    if let Record::Health { .. } = &record.record {
        let report_id = format!(
            "{}:{}:{}:{}:{monitoring_source}",
            monitoring_source.len(),
            batch.incarnation,
            record.index,
            record.ordinal
        );
        return store_health(cp, batch, record, monitoring_source, Some(&report_id), true).await;
    }
    // A record of an org this control plane does not know is dropped: the
    // data plane learns of the org from this control plane only.
    let Some(org_id) = org_internal(&record.org_id) else {
        return Ok(());
    };
    if !state.known_orgs.contains(&org_id) {
        return Ok(());
    }
    match &record.record {
        Record::Usage {
            session_id,
            attempt_id,
            agent_id,
            provider,
            model,
            input_tokens,
            output_tokens,
            cached_tokens,
            cost_micros,
            kind,
            ..
        } => {
            let new = budgets
                .meter_data_plane_usage(DataPlaneUsage {
                    org_id,
                    attempt_id,
                    session_id,
                    agent_id,
                    provider,
                    model,
                    kind,
                    input_tokens: *input_tokens,
                    output_tokens: *output_tokens,
                    cached_tokens: *cached_tokens,
                    cost_micros: *cost_micros,
                })
                .await?;
            if new {
                cp.db.dp_add_feed_cost(org_id, *cost_micros).await?;
                let c = state.counters.entry(org_id, at(record.at_unix_ms));
                c.model_calls += 1;
                c.input_tokens += *input_tokens as i64;
                c.output_tokens += *output_tokens as i64;
                c.cost_usd += *cost_micros as f64 / 1_000_000.0;
            }
        }
        Record::Session {
            session_id,
            session_version,
            history_branch,
            projection_only,
            agent_id,
            title,
            status,
            created_unix_ms,
            last_activity_unix_ms,
            turns,
            cost_micros,
            last_turn,
        } => {
            let new = cp
                .db
                .dp_upsert_session_summary_at_branch(
                    DpSessionSummary {
                        session_id,
                        org_id,
                        data_plane_id: &batch.data_plane,
                        agent_id,
                        session_version: i64::try_from(*session_version)?,
                        title,
                        status,
                        turns: *turns as i64,
                        cost_micros: *cost_micros,
                        created_at: at(*created_unix_ms),
                        last_activity_at: at(*last_activity_unix_ms),
                    },
                    *history_branch,
                )
                .await?;
            if !projection_only
                && cp
                    .db
                    .dp_note_feed_summary(
                        org_id,
                        session_id,
                        *history_branch,
                        i64::try_from(*session_version)?,
                    )
                    .await?
            {
                let c = state.counters.entry(org_id, at(*last_activity_unix_ms));
                match last_turn.as_str() {
                    "completed" => c.turns_completed += 1,
                    "failed" => c.turns_failed += 1,
                    "cancelled" => c.turns_cancelled += 1,
                    _ => {}
                }
            }
            if !new {
                return Ok(());
            }
            // The session's own record (created by the control plane's
            // `POST /v1/platform/sessions`) shows the same state in every list.
            if let Ok(id) = session_id.parse::<everruns_contracts::typed_id::SessionId>() {
                let outcome = match (last_turn.as_str(), status.as_str()) {
                    ("completed" | "failed" | "cancelled", _) => last_turn.as_str(),
                    (_, "failed") => "failed",
                    _ => "completed",
                };
                if history_branch.is_some() {
                    // An empty restored history has no terminal outcome.
                    let outcome = if last_turn.is_empty() && status != "failed" {
                        ""
                    } else {
                        outcome
                    };
                    cp.db
                        .dp_apply_branch_session_summary(
                            org_id,
                            id,
                            outcome,
                            at(*last_activity_unix_ms),
                        )
                        .await?;
                } else {
                    cp.db
                        .dp_apply_session_summary(
                            org_id,
                            id.uuid(),
                            outcome,
                            at(*last_activity_unix_ms),
                        )
                        .await?;
                }
            }
        }
        Record::SecretRefreshed {
            secret_id,
            revision,
            ciphertext,
            nonce,
            data_key_id,
        } => {
            // A token the data plane refreshed: kept unless a newer
            // revision is held (the revision guard in `dp_put_item`).
            let sealed = everruns_contracts::dataplane::SealedSecret {
                secret_id: secret_id.clone(),
                revision: *revision,
                ciphertext: ciphertext.clone(),
                nonce: nonce.clone(),
                data_key_id: data_key_id.clone(),
                source: everruns_contracts::dataplane::SecretSource::Stored,
            };
            super::mcp::refreshed(cp, org_id, &sealed).await?;
            let change = everruns_contracts::dataplane::ConfigChange::Secret(sealed).to_value();
            cp.db
                .dp_put_item(org_id, "secret", secret_id, *revision as i64, Some(&change))
                .await?;
        }
        Record::ConfigApplied { version } => {
            tracing::debug!(org_id, version, "data plane applied config");
        }
        Record::OrgEvent { kind, detail } => {
            cp.db
                .dp_insert_org_event(org_id, kind, detail, &batch.source, at(record.at_unix_ms))
                .await?;
        }
        // External effects are durably retried in a separate lane, after the
        // projection transaction commits and never on the feed response path.
        Record::Event { .. } | Record::Events { .. } | Record::TaskTransition { .. } => {}
        Record::SessionResource {
            session_id,
            resource_id,
            resource,
            stamp,
        } => {
            super::session_records::resource_stamped(
                cp,
                org_id,
                session_id,
                resource_id,
                resource,
                *stamp,
            )
            .await?;
        }
        Record::Lease {
            session_id,
            lease,
            stamp,
        } => {
            super::session_records::lease_stamped(cp, org_id, session_id, lease, *stamp).await?;
        }
        Record::MutableReset { session_id, stamp } => {
            super::session_records::reset(cp, org_id, session_id, *stamp).await?;
        }
        Record::Subagent { session_id, origin } => {
            super::subagents::record(cp, org_id, session_id, origin, record.at_unix_ms).await?;
        }
        Record::ScheduleFire {
            session_id,
            schedule_id,
            message_id,
            text,
            metadata,
        } => {
            super::schedules::record_fire(
                cp,
                org_id,
                session_id,
                schedule_id,
                message_id,
                text,
                metadata,
            )
            .await?;
        }
        Record::Health { .. } | Record::Unknown => {}
    }
    Ok(())
}

/// A shard's minute report: platform-wide, with per-organization population
/// for organizations this control plane knows.
pub(super) async fn store_health(
    cp: &ControlPlane,
    batch: &FeedBatch,
    record: &FeedRecord,
    monitoring_source: &str,
    report_id: Option<&str>,
    accepted: bool,
) -> anyhow::Result<()> {
    let Record::Health {
        sessions,
        running_turns,
        minute_unix_ms,
        queued,
        resumed_turns,
        forwarded,
        term,
        leader,
        nodes,
        nodes_answering,
        rss_peak_bytes,
        memory_limit_bytes,
        cpu_peak_cores,
        cpu_limit_cores,
        admit_p99_ms,
        ship_lag_p99_ms,
        orgs,
        ..
    } = &record.record
    else {
        return Ok(());
    };
    // A report from before this field existed has no minute: skip it.
    if *minute_unix_ms <= 0 {
        return Ok(());
    }
    let ids: Vec<i64> = orgs
        .iter()
        .filter_map(|org| org_internal(&org.org_id))
        .collect();
    let known_orgs = if accepted {
        // Placement was checked in the acceptance transaction; only deleted
        // organizations are removed by the monitoring FK/existence join.
        ids.iter().copied().collect()
    } else {
        cp.db
            .dp_live_org_ids_for_plane(&ids, &batch.data_plane)
            .await?
    };
    let mut known = Vec::with_capacity(orgs.len());
    for o in orgs {
        if let Some(id) = org_internal(&o.org_id)
            && known_orgs.contains(&id)
        {
            known.push((
                id,
                i64::from(o.sessions),
                i64::from(o.running_turns),
                i64::from(o.queued),
                i64::from(o.agents_working),
            ));
        }
    }
    let saturate = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
    let report = ShardMinuteReport {
        shard: monitoring_source.to_owned(),
        data_plane: batch.data_plane.clone(),
        minute: at(*minute_unix_ms),
        leader: leader.clone(),
        nodes: *nodes as i32,
        nodes_answering: *nodes_answering as i32,
        sessions: i64::from(*sessions),
        running: i64::from(*running_turns),
        queued: i64::from(*queued),
        resumed: i64::from(*resumed_turns),
        rss_peak_bytes: saturate(*rss_peak_bytes),
        memory_limit_bytes: saturate(*memory_limit_bytes),
        cpu_peak_cores: *cpu_peak_cores,
        cpu_limit_cores: *cpu_limit_cores,
        admit_p99_ms: *admit_p99_ms as i32,
        ship_lag_p99_ms: *ship_lag_p99_ms as i32,
        raft_term: saturate(*term),
        forwarded: saturate(*forwarded),
        orgs: known,
    };
    let stored = if let Some(report_id) = report_id {
        cp.db
            .monitoring_record_shard_report_fragment(&report, report_id)
            .await?
    } else {
        cp.db.monitoring_record_shard_report(&report).await?
    };
    if !stored {
        tracing::debug!(source = %batch.source, "shard minute already reported");
    }
    Ok(())
}
