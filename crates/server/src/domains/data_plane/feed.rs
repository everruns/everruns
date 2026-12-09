//! `POST /dp/v1/feed`: what the data plane reports back (cp-dp-protocol.md,
//! "Feed").
//!
//! Decisions:
//! - Each source's feed arrives in order, so a record at or before the
//!   stored position is a repeat and is skipped without a lookup. A
//!   restored control plane has lost positions; then the second guards
//!   hold: usage is journaled once per `attempt_id` (the journal's unique
//!   source index), and a session summary never replaces a newer version.
//! - The acknowledgement names the last record stored. A record that fails
//!   to store ends the batch there, so the data plane sends it again; one
//!   that keeps failing for minutes is parked and the feed moves past it
//!   ([`park`]).
//! - A batch from an older incarnation of a shard than one already heard
//!   (a node of a shard that was rebuilt, still running somewhere) is
//!   stored, and flagged: its usage was really spent and is journaled once
//!   per attempt, and its session summaries carry versions below the
//!   rebuilt sessions' (`control::turn_finished`), so they change nothing.
//!   Refusing it would lose that spend.
//! - Monitoring (knowledge/operations/monitoring.md): a shard's minute
//!   `Health` report carries no organization and is stored before the
//!   organization check; finished turns and model calls are tallied per
//!   batch and added to the minute history once the batch's records are
//!   stored. A failure there is logged and never refuses the batch.
//! - A session event the org's policy asked for goes to the control
//!   plane's listeners (`event_tap.rs`, step 11.5), and to the org's
//!   warehouse files first when it exports them (`warehouse.rs`).
//! - A v2 task's transition goes to its webhooks (`task_webhooks.rs`).
//! - Feed lag (record time to stored) is logged per batch at debug level.
//!   The gate measures it in the shard suite (`FakeCp::feed_lag`); a metric
//!   comes with step 10's per-shard dashboards.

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
    pub(super) enabled: HashMap<i64, bool>,
    bytes: usize,
}

#[derive(Default)]
struct BatchState {
    counters: ShardBatchCounters,
    warehouse: WarehouseEvents,
    known_orgs: HashSet<i64>,
}

/// Keep the extra copy of event ranges small across concurrent feed batches.
const MAX_FETCHED_EVENTS_BYTES: usize = 4 << 20;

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

impl WarehouseEvents {
    fn retain(&mut self, position: (u64, u32), events: Vec<serde_json::Value>) {
        let remaining = MAX_FETCHED_EVENTS_BYTES.saturating_sub(self.bytes);
        if remaining == 0 {
            return;
        }
        let mut bytes = ByteCount::default();
        for event in &events {
            if serde_json::to_writer(&mut bytes, event).is_err() || bytes.0 > remaining {
                return;
            }
        }
        self.bytes += bytes.0;
        self.fetched.insert(position, events);
    }
}

/// How long one batch is stored for at most (see [`ingest`]).
const INGEST_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);

/// Store `batch`; the position through which it is stored.
pub async fn ingest(
    cp: &ControlPlane,
    budgets: &BudgetService,
    listeners: &[Arc<dyn EventListener>],
    batch: FeedBatch,
) -> anyhow::Result<FeedAck> {
    let cursor = batch.source.clone();
    ingest_inner(cp, budgets, listeners, batch, cursor).await
}

/// Authenticated transport scopes source cursors independently of fleet-local
/// shard labels. Acks keep the original label the fleet uses in its archive.
pub async fn ingest_authenticated(
    cp: &ControlPlane,
    budgets: &BudgetService,
    listeners: &[Arc<dyn EventListener>],
    batch: FeedBatch,
    cursor: String,
) -> anyhow::Result<FeedAck> {
    ingest_inner(cp, budgets, listeners, batch, cursor).await
}

async fn ingest_inner(
    cp: &ControlPlane,
    budgets: &BudgetService,
    listeners: &[Arc<dyn EventListener>],
    mut batch: FeedBatch,
    cursor: String,
) -> anyhow::Result<FeedAck> {
    let incarnation = batch.incarnation as i64;
    if let Some(newest) = cp.db.dp_feed_newest_incarnation(&cursor).await?
        && newest > incarnation
    {
        tracing::warn!(
            source = %batch.source,
            incarnation,
            newest,
            "feed from a shard incarnation that was rebuilt; storing its usage only once"
        );
    }
    let mut through = cp
        .db
        .dp_feed_position(&cursor, incarnation)
        .await?
        .map_or((0, 0), |(i, o)| (i as u64, o as u32));
    let start = through;
    let deadline = std::time::Instant::now() + INGEST_BUDGET;
    // The same org often has many records in one batch. Resolve membership
    // once for records whose persistence depends on the org being present.
    // Health reports remain best-effort even if their lookup fails.
    let mut org_ids: HashSet<i64> = HashSet::new();
    for record in &batch.records {
        if (record.index, record.ordinal) <= start {
            continue;
        }
        if !matches!(&record.record, Record::Health { .. })
            && let Some(id) = org_internal(&record.org_id)
        {
            org_ids.insert(id);
        }
    }
    let known_orgs = cp
        .db
        .dp_live_org_ids_for_plane(&org_ids.into_iter().collect::<Vec<_>>(), &batch.data_plane)
        .await?;
    // Keep cursor ordinals intact, but suppress foreign records before storage,
    // listener delivery and warehouse export. A valid sibling still progresses.
    for record in &mut batch.records {
        if !matches!(&record.record, Record::Health { .. })
            && org_internal(&record.org_id).is_none_or(|id| !known_orgs.contains(&id))
        {
            record.org_id.clear();
        }
    }
    // Reuse pointer reads for the warehouse after listener delivery. The
    // cache lives only for this feed batch, holds export-enabled orgs, and
    // stops retaining ranges after its byte limit.
    let mut state = BatchState {
        known_orgs,
        ..BatchState::default()
    };
    // Decision: a batch is stored for at most `INGEST_BUDGET`, then the
    // position through what was stored is answered and the shard sends the
    // rest next. Tapped events are read back from the shard's history
    // (`Record::Events`), which takes a round trip each; the shard gives a
    // batch 5 s, and a request it drops mid-batch would hand the events it
    // had delivered to the listeners again.
    for record in &batch.records {
        if (record.index, record.ordinal) <= start {
            continue;
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        if let Err(error) = store(cp, budgets, listeners, &batch, record, &mut state).await
            && !park(cp, &batch, &cursor, record, &error).await
        {
            break;
        }
        through = (record.index, record.ordinal);
    }
    if let Err(error) = cp
        .db
        .monitoring_add_shard_counters(&batch.source, &batch.data_plane, &state.counters)
        .await
    {
        tracing::warn!(source = %batch.source, %error, "feed counters not added to monitoring");
    }
    super::warehouse::export(cp, &batch, start, through, &mut state.warehouse).await?;
    if through > start {
        cp.db
            .dp_set_feed_position(&cursor, incarnation, (through.0 as i64, through.1 as i64))
            .await?;
    }
    if let Some(last) = batch.records.last() {
        let lag = Utc::now().timestamp_millis() - last.at_unix_ms;
        tracing::debug!(source = %batch.source, lag_ms = lag, "feed stored");
    }
    Ok(FeedAck {
        source: batch.source,
        incarnation: batch.incarnation,
        stored_through: through,
    })
}

/// Failures, and the minimum time between the first and the last, before a
/// record is parked (see [`park`]). The time outlasts the longest a record
/// is held back on purpose (a subagent waits up to
/// [`super::subagents::PARENT_WAIT_MS`] for its parent), plus five minutes
/// for a deploy or a database failover; a record that still fails is
/// failing on its own content.
const PARK_AFTER_ATTEMPTS: i32 = 10;
const PARK_AFTER: std::time::Duration =
    std::time::Duration::from_millis(super::subagents::PARENT_WAIT_MS as u64 + 5 * 60 * 1000);

/// Count a failure to store `record`; whether it is parked, so the feed
/// moves past it.
///
/// Decision: a record that cannot be stored would hold up every record
/// behind it on its shard's feed, which is how one subagent naming a
/// session-local harness stopped a whole shard's usage and summaries. After
/// [`PARK_AFTER_ATTEMPTS`] failures over at least [`PARK_AFTER`], it is
/// parked in `dp_feed_failures` (kept, with its error) and the feed goes on.
/// A failure that cannot itself be recorded (the database is down) parks
/// nothing, so an outage never skips records.
async fn park(
    cp: &ControlPlane,
    batch: &FeedBatch,
    cursor: &str,
    record: &FeedRecord,
    error: &anyhow::Error,
) -> bool {
    let message = format!("{error:#}");
    let failure = crate::storage::DpFeedFailure {
        source: cursor,
        incarnation: batch.incarnation as i64,
        index: record.index as i64,
        ordinal: record.ordinal as i64,
        org_id: org_internal(&record.org_id),
        kind: record.record.kind(),
        session_id: record.record.session_id(),
        error: &message,
    };
    match cp
        .db
        .dp_feed_record_failed(failure, PARK_AFTER_ATTEMPTS, PARK_AFTER.as_secs_f64())
        .await
    {
        Ok(true) => {
            tracing::error!(
                source = %batch.source,
                index = record.index,
                ordinal = record.ordinal,
                kind = record.record.kind(),
                error = %message,
                "feed record parked after repeated failures; the feed moves past it"
            );
            true
        }
        Ok(false) => {
            tracing::warn!(source = %batch.source, index = record.index, error = %message, "feed record not stored");
            false
        }
        Err(recording) => {
            tracing::warn!(
                source = %batch.source,
                index = record.index,
                error = %message,
                %recording,
                "feed record not stored, and its failure not recorded"
            );
            false
        }
    }
}

fn at(ms: i64) -> chrono::DateTime<Utc> {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Utc::now)
}

async fn store(
    cp: &ControlPlane,
    budgets: &BudgetService,
    listeners: &[Arc<dyn EventListener>],
    batch: &FeedBatch,
    record: &FeedRecord,
    state: &mut BatchState,
) -> anyhow::Result<()> {
    if let Record::Health { .. } = &record.record {
        if let Err(error) = store_health(cp, batch, record).await {
            tracing::warn!(source = %batch.source, %error, "shard minute report not stored");
        }
        return Ok(());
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
                // The session's own budgets may stop it now
                // (`spend_holds.rs`); never refuses the batch.
                if let Err(error) = super::spend_holds::refresh(cp, org_id, session_id).await {
                    tracing::warn!(org_id, session_id, %error, "spend hold not refreshed");
                }
            }
        }
        Record::Session {
            session_id,
            session_version,
            agent_id,
            title,
            status,
            created_unix_ms,
            last_activity_unix_ms,
            turns,
            cost_micros,
            last_turn,
        } => {
            cp.db
                .dp_upsert_session_summary(DpSessionSummary {
                    session_id,
                    org_id,
                    data_plane_id: &batch.data_plane,
                    agent_id,
                    session_version: *session_version as i64,
                    title,
                    status,
                    turns: *turns as i64,
                    cost_micros: *cost_micros,
                    created_at: at(*created_unix_ms),
                    last_activity_at: at(*last_activity_unix_ms),
                })
                .await?;
            let c = state.counters.entry(org_id, at(*last_activity_unix_ms));
            match last_turn.as_str() {
                "completed" => c.turns_completed += 1,
                "failed" => c.turns_failed += 1,
                "cancelled" => c.turns_cancelled += 1,
                _ => {}
            }
            // The session's own record (created by the control plane's
            // `POST /v1/platform/sessions`) shows the same state in every list.
            if let Ok(id) = session_id.parse::<everruns_contracts::typed_id::SessionId>() {
                let outcome = match (last_turn.as_str(), status.as_str()) {
                    ("completed" | "failed" | "cancelled", _) => last_turn.as_str(),
                    (_, "failed") => "failed",
                    _ => "completed",
                };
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
        Record::Event { session_id, event } => {
            super::event_tap::deliver(cp, listeners, org_id, session_id, event).await?;
        }
        Record::Events {
            session_id,
            from,
            to,
            types,
        } => {
            let events = super::event_tap::deliver_range(
                cp, listeners, org_id, session_id, *from, *to, types,
            )
            .await?;
            let enabled = match state.warehouse.enabled.get(&org_id) {
                Some(enabled) => *enabled,
                None => {
                    let enabled =
                        super::warehouse::enabled(&super::event_tap::policy(&cp.db, org_id).await?);
                    state.warehouse.enabled.insert(org_id, enabled);
                    enabled
                }
            };
            if enabled {
                state
                    .warehouse
                    .retain((record.index, record.ordinal), events);
            }
        }
        Record::TaskTransition {
            session_id,
            transition,
            task,
            targets,
        } => {
            super::task_webhooks::deliver(cp, org_id, session_id, transition, task, targets)
                .await?;
        }
        Record::SessionResource {
            session_id,
            resource_id,
            resource,
        } => {
            super::session_records::resource(cp, org_id, session_id, resource_id, resource).await?;
        }
        Record::Lease { session_id, lease } => {
            super::session_records::lease(cp, org_id, session_id, lease).await?;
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
async fn store_health(
    cp: &ControlPlane,
    batch: &FeedBatch,
    record: &FeedRecord,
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
    let known_orgs = cp
        .db
        .dp_live_org_ids_for_plane(&ids, &batch.data_plane)
        .await?;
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
    let stored = cp
        .db
        .monitoring_record_shard_report(&ShardMinuteReport {
            shard: batch.source.clone(),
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
        })
        .await?;
    if !stored {
        tracing::debug!(source = %batch.source, "shard minute already reported");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warehouse_event_cache_has_a_batch_byte_limit() {
        let mut cache = WarehouseEvents::default();
        let half = "x".repeat(MAX_FETCHED_EVENTS_BYTES / 2);
        cache.retain((1, 0), vec![serde_json::json!({ "data": half.clone() })]);
        assert!(cache.fetched.contains_key(&(1, 0)));
        cache.retain((2, 0), vec![serde_json::json!({ "data": half })]);
        assert!(!cache.fetched.contains_key(&(2, 0)));
        cache.retain((3, 0), vec![serde_json::json!({ "data": "small" })]);
        assert!(cache.fetched.contains_key(&(3, 0)));
    }
}
