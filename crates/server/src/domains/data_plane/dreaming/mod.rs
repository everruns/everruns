//! External Dreaming owner. The committed DP stream wakes a durable cursor;
//! encrypted maintenance rows, Memory authorization, quotas and model calls live
//! in CP. A generic read exports frozen old-host state; no executor callback.
use super::{ControlPlane, session_plane::SessionPlane};
use crate::storage::StorageBackend;
use crate::worker_link::direct_worker_adapters::DirectWorkerAdapters;
use crate::worker_runtime::WorkerAdapters;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::SessionId;
use everruns_core::engine::dreaming::runner;
use everruns_core::host::dreaming::RuntimeDreamingHost;
use everruns_core::{Event, EventData};
use serde_json::Value;
use sqlx::Row;
use std::sync::Arc;
use std::time::Duration;
mod import;

/// Called from durable feed post-processing, before its receipt completes.
/// Ownership was checked by the authenticated feed and event-tap boundary.
pub async fn observe(db: &Arc<StorageBackend>, org: i64, event: &Event) -> anyhow::Result<()> {
    if !matches!(&event.data, EventData::TurnCompleted(_)) {
        return Ok(());
    }
    sqlx::query("INSERT INTO dp_dreaming_work(session_id,org_id) VALUES($1,$2) ON CONFLICT(session_id) DO UPDATE SET requested_version=dp_dreaming_work.requested_version+1,retry_at=LEAST(dp_dreaming_work.retry_at,now()) WHERE dp_dreaming_work.org_id=EXCLUDED.org_id")
        .bind(event.session_id.uuid()).bind(org).execute(db.pool()).await?;
    Ok(())
}

/// One bounded durable maintenance pass. Claims are independent across server
/// processes and released with a token CAS; a crash recovers after its lease.
pub async fn pass(cp: &ControlPlane, adapters: &DirectWorkerAdapters) -> anyhow::Result<usize> {
    // Existing sessions need a one-way state import even without another turn.
    // The anti-join advances in bounded pages and observes the current placement.
    sqlx::query("INSERT INTO dp_dreaming_work(session_id,org_id) SELECT s.id,s.org_id FROM sessions s JOIN dp_session_summaries d ON d.session_id='session_'||replace(s.id::text,'-','') AND d.org_id=s.org_id JOIN dp_orgs o ON o.org_id=s.org_id AND o.returned_at IS NULL AND o.data_plane_id=d.data_plane_id LEFT JOIN dp_dreaming_work w ON w.session_id=s.id WHERE w.session_id IS NULL ORDER BY s.id LIMIT 16 ON CONFLICT DO NOTHING")
        .execute(cp.db.background_pool()).await?;
    let token = uuid::Uuid::new_v4();
    let rows=sqlx::query("WITH picked AS (SELECT w.session_id FROM dp_dreaming_work w WHERE w.retry_at<=now() AND (w.leased_until IS NULL OR w.leased_until<now()) AND (w.completed_version<w.requested_version OR EXISTS (SELECT 1 FROM dreaming_state d WHERE d.org_id=w.org_id AND d.session_id=w.session_id AND d.due_at<=extract(epoch from now())::bigint)) ORDER BY w.retry_at,w.session_id FOR UPDATE OF w SKIP LOCKED LIMIT 4) UPDATE dp_dreaming_work w SET lease_token=$1,leased_until=now()+interval '6 minutes' FROM picked p WHERE w.session_id=p.session_id RETURNING w.session_id,w.org_id,w.requested_version,w.after_sequence,w.imported")
        .bind(token).fetch_all(cp.db.background_pool()).await?;
    let count = rows.len();
    use futures::{StreamExt, stream};
    stream::iter(rows)
        .for_each_concurrent(4, |row| {
            let cp = cp.clone();
            let adapters = adapters.clone();
            async move {
                let session = SessionId::from_uuid(row.get("session_id"));
                let org: i64 = row.get("org_id");
                let version: i64 = row.get("requested_version");
                let cursor: i32 = row.get("after_sequence");
                let imported: bool = row.get("imported");
                let result = tokio::time::timeout(
                    Duration::from_secs(300),
                    process(&cp, adapters, org, session, cursor, imported, token),
                )
                .await;
                let (next, done) = match result {
                    Ok(Ok(result)) => result,
                    Ok(Err(error)) => {
                        tracing::warn!(%session,error = %error.with_causes(),"external dreaming deferred");
                        (cursor, false)
                    }
                    Err(_) => {
                        tracing::warn!(%session,"external dreaming timed out");
                        (cursor, false)
                    }
                };
                let _ = release(
                    cp.db.background_pool(),
                    session,
                    org,
                    token,
                    version,
                    next,
                    done,
                )
                .await;
            }
        })
        .await;
    Ok(count)
}

/// Release a claimed session. A finished pass resets the failure count; a
/// failed one backs off exponentially (1 minute doubling to 6 hours). A flat
/// retry kept every persistently failing session (no writable destination,
/// retained state missing from the log, a session gone from its plane) in a
/// one-minute loop, and each pass re-reads the session, its agent, memory
/// stores and the org's models: prod database egress rose 17x on 2026-12-13.
/// A new completed turn still wakes the session at once (`observe`).
///
/// The version CAS retains a wake that arrived during this worker's run.
async fn release(
    pool: &sqlx::PgPool,
    session: SessionId,
    org: i64,
    token: uuid::Uuid,
    version: i64,
    next: i32,
    done: bool,
) -> sqlx::Result<bool> {
    Ok(sqlx::query("UPDATE dp_dreaming_work SET after_sequence=GREATEST(after_sequence,$1),completed_version=CASE WHEN $2 THEN GREATEST(completed_version,$3) ELSE completed_version END,imported=CASE WHEN $2 THEN TRUE ELSE imported END,failures=CASE WHEN $2 THEN 0 ELSE failures+1 END,lease_token=NULL,leased_until=NULL,retry_at=now()+CASE WHEN $2 THEN interval '15 seconds' ELSE LEAST(interval '60 seconds'*power(2,LEAST(failures,9)),interval '6 hours') END WHERE session_id=$4 AND org_id=$5 AND lease_token=$6 AND leased_until>now()")
        .bind(next).bind(done).bind(version).bind(session.uuid()).bind(org).bind(token).execute(pool).await?.rows_affected()==1)
}

async fn process(
    cp: &ControlPlane,
    adapters: DirectWorkerAdapters,
    org: i64,
    session: SessionId,
    mut cursor: i32,
    imported: bool,
    token: uuid::Uuid,
) -> anyhow::Result<(i32, bool)> {
    let Some(plane) = SessionPlane::with(cp, org, session).await? else {
        return Ok((cursor, true));
    };
    // Install the committed-turn stream tap before the initial history scan.
    // Delivery acknowledgement closes the subscribe-before-replay gap: turns
    // before this barrier are read below; later turns durably wake the cursor.
    super::event_tap::sync(&cp.db, org).await?;
    if let Some(placement) = cp.db.dp_org(org).await? {
        super::outbox::deliver(cp, &placement, cp.db.dp_epoch().await?).await?;
    }
    // The retained-state endpoint itself verifies active5 after a quorum read.
    // Its import is receipt-guarded, so a crash can safely repeat every page.
    if !imported {
        import::retained(cp, &plane, org, session).await?;
        let store = adapters
            .dreaming_store()
            .ok_or_else(|| anyhow::anyhow!("external dreaming requires persistence"))?;
        let marker = store
            .get(org, &format!("turns:{session}"))
            .await?
            .map(|row| {
                serde_json::from_str::<runner::DreamSessionState>(&row.value)
                    .map_err(|_| anyhow::anyhow!("invalid protected maintenance state"))
            })
            .transpose()?
            .and_then(|state| state.observed_turn);
        let changed=sqlx::query("UPDATE dp_dreaming_work SET imported=TRUE,imported_turn=$1 WHERE session_id=$2 AND org_id=$3 AND lease_token=$4 AND leased_until>now()")
            .bind(marker).bind(session.uuid()).bind(org).bind(token).execute(cp.db.background_pool()).await?.rows_affected();
        anyhow::ensure!(changed == 1, "maintenance lease expired");
    }
    use crate::injected::knowledge_base::{
        SessionCapabilityConfig, StorageSessionCapabilityConfig,
    };
    let public = super::org_public(org).parse()?;
    let Some(config) = StorageSessionCapabilityConfig::new(cp.db.clone())
        .config(public, session, &["dreaming"])
        .await?
    else {
        cancel_unconfigured(&adapters, org, session).await?;
        return Ok((cursor, true));
    };
    if let Some(reason) = refusal(&adapters, org, session, config).await? {
        tracing::debug!(%session, reason, "external dreaming has nowhere to write");
        stop_unwritable(&adapters, org, session).await?;
        return Ok((cursor, true));
    }
    let adapters = adapters.with_data_plane_maintenance(None);
    // At most 16 bounded event pages in a pass; persist the cursor at every
    // page. Jobs retain bounded selected evidence before any model call.
    for _ in 0..16 {
        let page = plane
            .events_page(
                cursor.saturating_add(1),
                i32::MAX,
                &[everruns_core::TURN_COMPLETED],
                None,
            )
            .await?;
        let mut enqueue_before = None;
        for row in &page.events {
            let turn = row
                .data
                .get("turn_id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("invalid completed turn"))?;
            cursor = cursor.max(row.sequence);
            if import::observed(cp, org, session, token, row.sequence, turn).await? {
                enqueue_before = Some(i64::from(row.sequence));
            }
        }
        if let Some(before) = enqueue_before {
            let host = RuntimeDreamingHost::new(
                crate::worker_runtime::WorkerRuntimeHost::new(
                    adapters.clone().with_data_plane_maintenance(Some(before)),
                ),
                org,
                session,
            )
            .await?;
            host.enqueue(false).await?;
        }
        if !page.more {
            anyhow::ensure!(
                import::settle_marker(cp, org, session, token).await?,
                "retained completed-turn marker is missing from the canonical log"
            );
            let host = RuntimeDreamingHost::new(
                crate::worker_runtime::WorkerRuntimeHost::new(
                    adapters.with_data_plane_maintenance(Some(i64::from(cursor))),
                ),
                org,
                session,
            )
            .await?;
            if host.config()?.is_some() {
                // Recovery must also enqueue when the process died after the
                // transactional counter/cursor update but before enqueue. Never
                // select evidence from a newer in-flight foreground turn.
                host.enqueue(false).await?;
                runner::run_session(&host, org, session).await?;
            }
            return Ok((cursor, true));
        }
        if page.events.is_empty() {
            anyhow::bail!("maintenance event cursor did not advance");
        }
    }
    Ok((cursor, false))
}

pub async fn run(cp: ControlPlane, adapters: DirectWorkerAdapters) {
    let mut tick = tokio::time::interval(Duration::from_secs(15));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if let Err(error) = pass(&cp, &adapters).await {
            tracing::warn!(error = %error.with_causes(),"external dreaming pass failed");
        }
    }
}

/// Manual commands cannot create CP state before the one-way import completed.
/// Trigger a durable wake so the external scheduler also discovers manual jobs.
pub async fn prepare_command(
    db: &Arc<StorageBackend>,
    org: i64,
    session: SessionId,
) -> anyhow::Result<()> {
    let cp = ControlPlane::from_env(db.clone());
    if SessionPlane::with(&cp, org, session).await?.is_none() {
        return Ok(());
    }
    let imported = sqlx::query_scalar::<_, bool>(
        "SELECT imported FROM dp_dreaming_work WHERE session_id=$1 AND org_id=$2",
    )
    .bind(session.uuid())
    .bind(org)
    .fetch_optional(db.pool())
    .await?
    .unwrap_or(false);
    anyhow::ensure!(
        imported,
        "Dreaming ownership is migrating; retry after the external maintenance pass"
    );
    sqlx::query("UPDATE dp_dreaming_work SET requested_version=requested_version+1,retry_at=LEAST(retry_at,now()) WHERE session_id=$1 AND org_id=$2")
        .bind(session.uuid()).bind(org).execute(db.pool()).await?;
    Ok(())
}

/// Why the session's notes may not be written, if they may not.
///
/// Worker's default destination is a person's private Memory, which a session
/// started by a trigger, a channel or another agent does not have. That is an
/// answer, not a failure: retrying it reloaded the whole history of every such
/// session, up to four at a time, for as long as the session existed
/// (prod, 2026-12-30: 55 refusals in 28 minutes). The pass ends without moving
/// the cursor, so if the Memory appears later the next completed turn finds
/// all of the experience still unread.
async fn refusal(
    adapters: &DirectWorkerAdapters,
    org: i64,
    session: SessionId,
    config: Value,
) -> anyhow::Result<Option<&'static str>> {
    let config: everruns_core::dreaming::DreamingConfig =
        serde_json::from_value(config).map_err(|_| anyhow::anyhow!("invalid dreaming config"))?;
    let host = crate::worker_runtime::WorkerRuntimeHost::new(adapters.clone());
    let files = everruns_core::host::RuntimeHostAdapter::file_store(&host, org);
    for destination in &config.destinations {
        if let Err(reason) =
            everruns_core::host::dreaming::destination_scope(files.as_ref(), session, destination)
                .await?
        {
            return Ok(Some(reason));
        }
    }
    Ok(None)
}

/// End a queued job whose Memory is gone; its due time would otherwise wake
/// the session again at once. Unlike [`cancel_unconfigured`] this keeps
/// finished work, such as proposals waiting for a review.
async fn stop_unwritable(
    adapters: &DirectWorkerAdapters,
    org: i64,
    session: SessionId,
) -> anyhow::Result<()> {
    update_job(adapters, org, session, |job| {
        let open = !job.completed;
        job.completed = true;
        open
    })
    .await
}

async fn cancel_unconfigured(
    adapters: &DirectWorkerAdapters,
    org: i64,
    session: SessionId,
) -> anyhow::Result<()> {
    update_job(adapters, org, session, |job| {
        job.completed = true;
        job.output = None;
        job.proposals.clear();
        true
    })
    .await
}

/// Change the session's retained job and clear its due time. `change` says
/// whether there was anything to change.
async fn update_job(
    adapters: &DirectWorkerAdapters,
    org: i64,
    session: SessionId,
    change: impl Fn(&mut runner::DreamJob) -> bool,
) -> anyhow::Result<()> {
    let Some(store) = adapters.dreaming_store() else {
        return Ok(());
    };
    let key = runner::job_key(session);
    for _ in 0..8 {
        let Some(row) = store.get(org, &key).await? else {
            return Ok(());
        };
        let mut state: runner::DreamSessionState = serde_json::from_str(&row.value)
            .map_err(|_| anyhow::anyhow!("invalid protected maintenance state"))?;
        if !state.job.as_mut().is_some_and(&change) && row.due_at.is_none() {
            return Ok(());
        }
        if store
            .compare_exchange(
                org,
                &key,
                Some(row.revision),
                &serde_json::to_string(&state)?,
                Some(session),
                None,
            )
            .await?
        {
            return Ok(());
        }
    }
    anyhow::bail!("maintenance cancellation contention")
}

#[cfg(test)]
mod tests;
