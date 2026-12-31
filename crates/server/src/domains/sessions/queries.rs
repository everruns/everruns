use crate::domains::common::{CommandError, Ctx};
use crate::domains::data_plane::session_plane::{self, SessionPlane};
use crate::domains::sessions::record::{Session, SessionActivity, SessionStatus};
use crate::storage::StorageBackend;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::HarnessId;
use everruns_core::host::TurnBackend;
use std::sync::Arc;

pub fn session_service(
    ctx: &Ctx,
) -> Result<Arc<crate::domains::sessions::SessionService>, CommandError> {
    ctx.session_service
        .clone()
        .ok_or_else(|| CommandError::internal(anyhow::anyhow!("Session service not configured")))
}

pub fn runner(ctx: &Ctx) -> Result<Arc<dyn TurnBackend>, CommandError> {
    ctx.runner
        .clone()
        .ok_or_else(|| CommandError::internal(anyhow::anyhow!("Agent runner not configured")))
}

pub fn parse_session_id(
    session_id: &str,
) -> Result<everruns_contracts::typed_id::SessionId, CommandError> {
    session_id
        .parse()
        .map_err(|e| CommandError::bad_request(format!("Invalid session ID: {e}")))
}

/// Resolve the harness for a new session using the agent-first precedence (D4):
/// explicit request harness → the agent's harness → org default → built-in
/// fallback. `agent_harness_id` is `None` for no-agent sessions, in which case
/// behavior is unchanged from harness-first creation.
pub async fn resolve_session_harness_id(
    db: &StorageBackend,
    org_id: i64,
    requested_harness_id: Option<HarnessId>,
    agent_harness_id: Option<HarnessId>,
    _fallback_harness_name: Option<&str>,
) -> anyhow::Result<HarnessId> {
    // Decision (2026-12-18): session, then agent, then Base. There is no
    // organization default harness.
    if let Some(harness_id) = requested_harness_id.or(agent_harness_id) {
        return Ok(harness_id);
    }
    crate::setup::org_init::base_harness_id(db, org_id).await
}

pub async fn get_session(
    ctx: &Ctx,
    session_id: everruns_contracts::typed_id::SessionId,
    user_id: Option<uuid::Uuid>,
) -> Result<Session, CommandError> {
    session_service(ctx)?
        .get(&ctx.caller, session_id.uuid(), user_id)
        .await?
        .ok_or_else(|| CommandError::not_found("Session"))
}

/// How long a session read waits for the shard to say whether a turn runs.
const LIVE_STATUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Show a data plane session as running while its shard says it is at work.
///
/// Decision: the stored status of such a session moves only when a turn ends
/// (the feed carries finished turns), so it read "idle, completed" through
/// every running turn, and a hung turn could not be told from a finished one.
/// Reading one session asks its shard; lists keep the stored status. A shard
/// that does not answer leaves the stored status in place.
pub async fn show_running_turn(
    ctx: &Ctx,
    session_id: everruns_contracts::typed_id::SessionId,
    session: &mut Session,
) {
    if !matches!(session.status, SessionStatus::Started | SessionStatus::Idle) {
        return;
    }
    let work = async {
        let Some(plane) = SessionPlane::of(&ctx.db, ctx.org_id(), session_id).await? else {
            return anyhow::Ok(false);
        };
        let report = plane
            .read(&everruns_contracts::session_commands::SANDBOX)
            .await?;
        Ok(session_plane::at_work(&report["work"]).unwrap_or(false))
    };
    match tokio::time::timeout(LIVE_STATUS_TIMEOUT, work).await {
        Ok(Ok(true)) => {
            session.status = SessionStatus::Active;
            session.activity = SessionActivity::Running;
        }
        Ok(Ok(false)) => {}
        Ok(Err(error)) => {
            tracing::debug!(%session_id, error = %error.with_causes(), "the shard did not say whether a turn runs");
        }
        Err(_) => {
            tracing::debug!(%session_id, "the shard did not say in time whether a turn runs");
        }
    }
}
