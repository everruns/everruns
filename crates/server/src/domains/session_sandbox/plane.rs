//! Pausing, resuming and deleting a v2 session's managed sandbox (data
//! plane v2, step 11.6).
//!
//! Decisions:
//! - The control plane does it, with the v1 lifecycle code: it pinned the
//!   sandbox at create (`data_plane/sandboxes.rs`) and holds the provider
//!   account. What it starts from is the session's shard: the agent's sandbox
//!   keeps its state there as a reserved session secret, sealed with the
//!   org's data key, and the control plane reads it, opens it, and writes
//!   the new state back sealed. The executor's next sandbox call reads that
//!   state, so a paused sandbox is resumed and a deleted one is replaced and
//!   restored from the session's workspace.
//! - The config is the pinned sandbox's, the one the data plane runs, not
//!   the agent's current capabilities.
//! - No hosted state store is installed here: it would adopt the shard's
//!   state into the control plane's tables and take it away from the
//!   executor.
//! - Idle pause: the control plane's sweep (`background::sandbox_idle_sweep`)
//!   pauses the sandbox of a v2 session whose last turn ended longer ago
//!   than the sandbox's idle limit, from the turn summaries the data plane
//!   feeds back. A lifecycle event records the result for that activity.
//!   A failed pause is retried after a cooldown, leaving room for other
//!   sandboxes in the batch.
//! - A summary only moves when a turn ends, so it cannot say that a turn is
//!   running (2026-12-27: turns past the limit lost their sandbox while
//!   using it). The summary picks candidates; before pausing one the sweep
//!   asks the session's shard for its work and its newest event, and leaves
//!   a session at work alone, up to `STALE_TURN` without an event. A shard
//!   that does not answer is a failed attempt, never a pause.
//!   An idle action of `delete` pauses here: retention deletes come later.

use std::sync::Arc;

use async_trait::async_trait;
use everruns_capabilities::session_sandbox::{
    SessionSandboxConfig, session_sandbox_config_from_capabilities,
};
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::session_commands;
use everruns_contracts::session_sandbox::SESSION_SANDBOX_SECRET_NAME;
use everruns_contracts::typed_id::SessionId;
use everruns_core::session_services::{KeyInfo, SecretInfo, SessionStorageStore};

use crate::domains::common::CommandError;
use crate::domains::data_plane::session_plane::SessionPlane;
use crate::domains::sandbox_templates::record::SandboxTargetKind;
use crate::domains::sandbox_templates::resolution::capability_for_sandbox;
use crate::domains::sandboxes::events;
use crate::domains::session_storage::plane::PlaneStorage;
use crate::storage::StorageBackend;

/// v2 sessions whose managed sandbox may still run past its idle limit
/// (plus `grace`): their org and the activity they went idle after.
pub async fn idle_on_data_planes(
    pool: &sqlx::PgPool,
    grace: std::time::Duration,
    limit: i64,
) -> sqlx::Result<Vec<(uuid::Uuid, i64, chrono::DateTime<chrono::Utc>)>> {
    sqlx::query_as(
        r#"
        SELECT s.session_id, s.org_id, d.last_activity_at
        FROM sandboxes s
        JOIN dp_session_summaries d
          ON d.session_id = 'session_' || replace(s.session_id::text, '-', '')
        WHERE s.deleted_at IS NULL
          AND s.role = 'primary'
          AND COALESCE(s.profile_snapshot->'target'->>'kind', '') = 'managed'
          AND COALESCE(s.profile_snapshot->'lifecycle'->>'idle_action', '') <> 'keep_running'
          AND d.last_activity_at < now() - make_interval(secs => COALESCE(
                (s.profile_snapshot->'lifecycle'->>'idle_after_seconds')::double precision,
                180) + $1)
          AND NOT EXISTS (
              SELECT 1 FROM sandbox_events e
              WHERE e.sandbox_id = s.id AND e.generation = s.generation
                AND e.actor = 'idle_sweep' AND e.action = 'pause'
                AND e.at >= d.last_activity_at
                AND e.detail->>'idle_activity_micros'
                    = (EXTRACT(EPOCH FROM d.last_activity_at) * 1000000)::bigint::text
                AND (e.outcome = 'done'
                     OR (e.outcome = 'skipped' AND e.reason <> 'session_active')
                     OR (e.outcome = 'failed' AND e.at > now() - interval '5 minutes'))
          )
        -- Sessions last seen at work go last, in no fixed order, so a batch
        -- of long turns never keeps an idle sandbox waiting.
        ORDER BY CASE WHEN EXISTS (
              SELECT 1 FROM sandbox_events e
              WHERE e.sandbox_id = s.id AND e.generation = s.generation
                AND e.actor = 'idle_sweep' AND e.reason = 'session_active'
                AND e.detail->>'idle_activity_micros'
                    = (EXTRACT(EPOCH FROM d.last_activity_at) * 1000000)::bigint::text
          ) THEN random() ELSE -1 END, d.last_activity_at
        LIMIT $2
        "#,
    )
    .bind(grace.as_secs_f64())
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Mirror the session's last observed activity in the fleet record.
pub async fn idle_handled(
    pool: &sqlx::PgPool,
    session: uuid::Uuid,
    activity: chrono::DateTime<chrono::Utc>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE sandboxes SET last_activity_at = GREATEST(last_activity_at, $2)
         WHERE session_id = $1 AND role = 'primary' AND deleted_at IS NULL",
    )
    .bind(session)
    .bind(activity)
    .execute(pool)
    .await
    .map(|_| ())
}

/// What one idle pause did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdlePause {
    Paused,
    /// Paused under a turn that recorded nothing for `STALE_TURN`.
    PausedStaleTurn,
    NothingToPause,
    /// The session is at work, or was within its idle limit.
    InUse,
}

/// Whether a session uses its sandbox, by its shard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    Idle,
    StaleTurn,
    /// At work, or within its idle limit.
    Working,
}

/// Read a shard's `sandbox` report (`work`) and the time of the session's
/// newest event. `None` when the report does not say whether a turn runs.
fn sandbox_use(
    work: &serde_json::Value,
    newest: chrono::DateTime<chrono::Utc>,
    idle_after: std::time::Duration,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<Use> {
    let unused = (now - newest).to_std().unwrap_or_default();
    let is = |name: &str| work[name].as_bool().unwrap_or(false);
    let at_work = work["turn_running"].as_bool()?
        || is("detached")
        || is("owed")
        || work["inbox"].as_u64().unwrap_or(0) > 0;
    Some(if at_work {
        if unused >= crate::background::sandbox_idle_sweep::STALE_TURN {
            Use::StaleTurn
        } else {
            Use::Working
        }
    } else if unused < idle_after {
        Use::Working
    } else {
        Use::Idle
    })
}

/// Ask `plane`'s shard whether the session uses its sandbox now.
async fn current_use(
    plane: &SessionPlane,
    activity: chrono::DateTime<chrono::Utc>,
    idle_after: std::time::Duration,
) -> anyhow::Result<Use> {
    let report = plane.read(&session_commands::SANDBOX).await?;
    let newest = plane.events(1, i32::MAX, &[], Some(1)).await?;
    let newest = newest.last().map_or(activity, |e| e.ts.max(activity));
    sandbox_use(&report["work"], newest, idle_after, chrono::Utc::now())
        .ok_or_else(|| anyhow::anyhow!("the shard did not report the session's work"))
}

/// Pause `session`'s sandbox on its data plane when its idle pause is on;
/// whether a running one was paused.
pub async fn pause_idle(
    service: &super::SessionSandboxService,
    org_id: i64,
    session: SessionId,
    activity: chrono::DateTime<chrono::Utc>,
) -> anyhow::Result<bool> {
    // Bounded like every sweep step (`background::sandbox_idle_sweep`): a
    // shard or provider call that never returns is a failed attempt, which
    // cools down instead of holding the sweep.
    let result = match crate::background::sandbox_idle_sweep::bounded(
        crate::background::sandbox_idle_sweep::ITEM_TIMEOUT,
        pause_idle_on_plane(service, org_id, session, activity),
    )
    .await
    {
        Ok(result) => result,
        Err(why) => Err(anyhow::anyhow!("idle pause {why}")),
    };
    // Key the outcome to the activity we saw before pausing, so work that
    // finishes during the attempt starts a fresh idle spell. Legacy watermarks
    // did not record an outcome, so those sandboxes are checked once again.
    let (outcome, reason, message) = match &result {
        Ok(IdlePause::Paused) => (
            events::outcome::DONE,
            events::reason::IDLE_LIMIT,
            "Sandbox is paused after its idle limit.",
        ),
        Ok(IdlePause::PausedStaleTurn) => (
            events::outcome::DONE,
            events::reason::STALE_TURN,
            "Sandbox is paused: its session claims to be at work but recorded nothing for the stale-turn limit.",
        ),
        Ok(IdlePause::InUse) => (
            events::outcome::SKIPPED,
            events::reason::SESSION_ACTIVE,
            "The session is using its Sandbox. The sweep checks again.",
        ),
        Ok(IdlePause::NothingToPause) => (
            events::outcome::SKIPPED,
            events::reason::IDLE_LIMIT,
            "No running Sandbox to pause.",
        ),
        Err(_) => (
            events::outcome::FAILED,
            events::reason::PROVIDER_ERROR,
            "Idle pause failed. The sweep will retry after the cooldown.",
        ),
    };
    events::record(
        &service.db,
        session,
        events::event(events::actor::IDLE_SWEEP, outcome, reason, message)
            .with_detail(serde_json::json!({"idle_activity_micros": activity.timestamp_micros()})),
    )
    .await;
    result.map(|done| matches!(done, IdlePause::Paused | IdlePause::PausedStaleTurn))
}

async fn pause_idle_on_plane(
    service: &super::SessionSandboxService,
    org_id: i64,
    session: SessionId,
    activity: chrono::DateTime<chrono::Utc>,
) -> anyhow::Result<IdlePause> {
    let Some(storage) = PlaneStorage::on(&service.db, org_id, session).await? else {
        return Ok(IdlePause::NothingToPause);
    };
    let Some(config) = config(&service.db, session).await? else {
        return Ok(IdlePause::NothingToPause);
    };
    if !config.idle_pause_enabled {
        return Ok(IdlePause::NothingToPause);
    }
    let idle_after = std::time::Duration::from_secs(config.idle_pause_after_seconds);
    let used = current_use(storage.plane(), activity, idle_after).await?;
    if used == Use::Working {
        return Ok(IdlePause::InUse);
    }
    let context = service
        .plane_tool_context(session, PlaneSandboxStorage::new(storage))
        .await;
    let state = everruns_capabilities::session_sandbox::pause_session_sandbox(&context, &config)
        .await
        .map_err(|err| anyhow::anyhow!("{err:?}"))?;
    Ok(match (state, used) {
        (None, _) => IdlePause::NothingToPause,
        (Some(_), Use::StaleTurn) => IdlePause::PausedStaleTurn,
        (Some(_), _) => IdlePause::Paused,
    })
}

/// The managed sandbox pinned for `session`, or `None` when it has none.
pub async fn config(
    db: &StorageBackend,
    session: SessionId,
) -> anyhow::Result<Option<SessionSandboxConfig>> {
    let Some(pinned) = db.get_primary_sandbox(session).await? else {
        return Ok(None);
    };
    if pinned.spec.target.kind != SandboxTargetKind::Managed {
        return Ok(None);
    }
    session_sandbox_config_from_capabilities(&[capability_for_sandbox(&pinned.spec)])
        .map_err(|err| anyhow::anyhow!(err))
}

/// A v2 session's storage as the sandbox lifecycle sees it: only the
/// sandbox's own state is read back.
pub struct PlaneSandboxStorage {
    storage: PlaneStorage,
}

impl PlaneSandboxStorage {
    pub fn new(storage: PlaneStorage) -> Arc<Self> {
        Arc::new(Self { storage })
    }

    fn scope(&self, session: SessionId) -> Result<()> {
        if session == self.storage.plane().session {
            Ok(())
        } else {
            Err(AgentLoopError::store("another session's storage"))
        }
    }
}

fn store_err(error: CommandError) -> AgentLoopError {
    AgentLoopError::store(error.to_string())
}

fn info_epoch() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::<chrono::Utc>::UNIX_EPOCH
}

#[async_trait]
impl SessionStorageStore for PlaneSandboxStorage {
    async fn set_value(&self, session: SessionId, key: &str, value: &str) -> Result<()> {
        self.scope(session)?;
        self.storage.set_value(key, value).await.map_err(store_err)
    }

    async fn get_value(&self, session: SessionId, key: &str) -> Result<Option<String>> {
        self.scope(session)?;
        self.storage.value(key).await.map_err(store_err)
    }

    async fn delete_value(&self, session: SessionId, key: &str) -> Result<bool> {
        self.scope(session)?;
        self.storage.delete_value(key).await.map_err(store_err)
    }

    async fn list_keys(&self, session: SessionId) -> Result<Vec<KeyInfo>> {
        self.scope(session)?;
        let listed = self.storage.listed().await.map_err(store_err)?;
        Ok(listed
            .values
            .into_keys()
            .map(|key| KeyInfo {
                key,
                created_at: info_epoch(),
                updated_at: info_epoch(),
            })
            .collect())
    }

    async fn set_secret(&self, session: SessionId, name: &str, value: &str) -> Result<()> {
        self.scope(session)?;
        self.storage
            .set_secret(name, value)
            .await
            .map_err(store_err)
    }

    /// THREAT[TM-TENANT]: the sandbox's state is the one secret a shard
    /// hands back, and only to the control plane, which sealed the org's
    /// key; a person's or agent's secrets are never read here.
    async fn get_secret(&self, session: SessionId, name: &str) -> Result<Option<String>> {
        self.scope(session)?;
        if name != SESSION_SANDBOX_SECRET_NAME {
            return Err(AgentLoopError::store(
                "only the sandbox's state is read from a data plane",
            ));
        }
        let mut secrets = self.storage.secrets().await.map_err(store_err)?;
        Ok(secrets.remove(name))
    }

    async fn delete_secret(&self, session: SessionId, name: &str) -> Result<bool> {
        self.scope(session)?;
        self.storage.delete_secret(name).await.map_err(store_err)
    }

    async fn list_secrets(&self, session: SessionId) -> Result<Vec<SecretInfo>> {
        self.scope(session)?;
        let listed = self.storage.listed().await.map_err(store_err)?;
        Ok(listed
            .secrets
            .into_iter()
            .map(|name| SecretInfo {
                name,
                created_at: info_epoch(),
                updated_at: info_epoch(),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::background::sandbox_idle_sweep::STALE_TURN;
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn a_session_at_work_keeps_its_sandbox_until_the_stale_limit() {
        let now = chrono::Utc::now();
        let limit = Duration::from_secs(900);
        let used = |work: serde_json::Value, unused: Duration| {
            sandbox_use(&work, now - unused, limit, now)
        };
        let hour = Duration::from_secs(3600);
        for work in [
            json!({"turn_running": true}),
            json!({"turn_running": false, "detached": true}),
            json!({"turn_running": false, "owed": true}),
            json!({"turn_running": false, "inbox": 1}),
        ] {
            assert_eq!(used(work.clone(), hour), Some(Use::Working), "{work}");
            assert_eq!(
                used(work.clone(), STALE_TURN),
                Some(Use::StaleTurn),
                "{work}"
            );
        }
        let idle = json!({"turn_running": false, "detached": false, "owed": false, "inbox": 0});
        assert_eq!(used(idle.clone(), hour), Some(Use::Idle));
        // A turn that parked, or ended before its summary arrived, a minute ago.
        assert_eq!(used(idle, Duration::from_secs(60)), Some(Use::Working));
        // A report that does not say is never a reason to pause.
        assert_eq!(used(json!(null), hour), None);
    }
}
