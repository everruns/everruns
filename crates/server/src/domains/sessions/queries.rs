use crate::domains::common::{CommandError, Ctx};
use crate::domains::sessions::record::Session;
use crate::storage::StorageBackend;
use anyhow::Context;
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
