//! Sessions on a data plane held for their own budgets: a session's, its
//! agent's, its person's (data plane v2 parity, spend).
//!
//! Decisions:
//! - The shard reserves each provider call against the org's money only
//!   (`allowances`): a session's own budgets are shared with other
//!   sessions, so only the control plane can say when they stop one. It
//!   checks them after each usage the feed brings, with the same check a v1
//!   worker runs between steps ([`DirectBudgetChecker`]), and holds the
//!   session on its shard when they stop or pause it (the `spend-hold`
//!   session command). The shard's gate then gets that reading instead of a
//!   reservation, so the turn ends the way a v1 turn does.
//! - The call that crossed the line is not undone, as on v1.
//! - A hold is pushed only when it changes (`dp_spend_holds` keeps the
//!   last one sent), and released when a budget changes (top up, raise,
//!   delete, resume) or after the org's shard asks for money again, which
//!   it does at least every grant period. The allowance path queues a
//!   bounded background refresh so a slow shard cannot delay the grant.
//! - A shard that cannot be reached leaves the record unchanged, so the
//!   next refresh tries again.

use std::sync::Arc;
use std::time::Duration;

use everruns_contracts::runtime::tool_execution::BudgetChecker;
use everruns_contracts::session_commands::SPEND_HOLD;
use everruns_contracts::typed_id::SessionId;
use serde_json::{Value, json};

use super::ControlPlane;
use crate::domains::budgets::BudgetService;
use crate::storage::StorageBackend;
use crate::worker_link::direct_worker_adapters::DirectBudgetChecker;

/// A stalled DB or shard call may not hold up the rest of an org's sessions.
const REFRESH_STEP_DEADLINE: Duration = Duration::from_secs(30);

struct RefreshingOrg {
    cp: ControlPlane,
    org_id: i64,
}

impl Drop for RefreshingOrg {
    fn drop(&mut self) {
        self.cp.refreshing_holds.lock().remove(&self.org_id);
    }
}

/// Backstop after an allowance answer, with at most one in-flight refresh
/// per org. The grant path does not wait for shard HTTP calls.
pub fn queue_refresh_org(cp: &ControlPlane, org_id: i64) {
    if !cp.refreshing_holds.lock().insert(org_id) {
        return;
    }
    let guard = RefreshingOrg {
        cp: cp.clone(),
        org_id,
    };
    tokio::spawn(async move {
        refresh_org(&guard.cp, org_id).await;
        // Dropping the guard permits the next grant to retry after this pass.
    });
}

/// The reading that holds a session (status `exhausted` or `paused`), or
/// `None` when its budgets let it run.
pub async fn reading(
    db: &Arc<StorageBackend>,
    org_id: i64,
    session_id: &str,
) -> anyhow::Result<Option<Value>> {
    // The org's own budgets are the shard's allowance; without any other
    // there is nothing to check (the common case, one query per usage).
    if !db.dp_has_own_budgets(org_id).await? {
        return Ok(None);
    }
    // No agent override: the session's record names its agent (the data
    // plane's agent id is an opaque Engine agent key).
    let checker = DirectBudgetChecker {
        budget_service: Arc::new(BudgetService::new(db.clone())),
        org_id,
        agent_id: None,
    };
    let response = checker.check_budgets(session_id).await?;
    Ok(matches!(response.status.as_str(), "exhausted" | "paused")
        .then(|| serde_json::to_value(response))
        .transpose()?)
}

/// Check `session_id`'s budgets and hold or release it on its shard when
/// the answer changed. Returns whether it is held now.
pub async fn refresh(cp: &ControlPlane, org_id: i64, session_id: &str) -> anyhow::Result<bool> {
    let db = &cp.db;
    let wanted = reading(db, org_id, session_id).await?;
    let current = db.dp_spend_hold(session_id).await?;
    if wanted == current {
        return Ok(wanted.is_some());
    }
    let id: SessionId = session_id
        .parse()
        .map_err(|e| anyhow::anyhow!("session {session_id}: {e}"))?;
    let Some(plane) = super::session_plane::SessionPlane::with(cp, org_id, id).await? else {
        // Back on v1: its worker checks the budgets itself.
        if current.is_some() {
            db.dp_set_spend_hold(org_id, session_id, None).await?;
        }
        return Ok(false);
    };
    plane
        .command(&SPEND_HOLD, &json!({ "hold": wanted }))
        .await?;
    db.dp_set_spend_hold(org_id, session_id, wanted.as_ref())
        .await?;
    tracing::info!(
        org_id,
        session_id,
        held = wanted.is_some(),
        "data plane session spend hold changed"
    );
    Ok(wanted.is_some())
}

/// [`refresh`] every session of `org_id` held now: after a budget changed,
/// and as a backstop when its shard asks for money. Errors are logged.
pub async fn refresh_org(cp: &ControlPlane, org_id: i64) {
    let held =
        match tokio::time::timeout(REFRESH_STEP_DEADLINE, cp.db.dp_held_sessions(org_id)).await {
            Ok(Ok(held)) => held,
            Ok(Err(error)) => {
                tracing::warn!(org_id, %error, "held data plane sessions not read");
                return;
            }
            Err(_) => {
                tracing::warn!(org_id, "held data plane sessions read timed out");
                return;
            }
        };
    for session_id in held {
        match tokio::time::timeout(REFRESH_STEP_DEADLINE, refresh(cp, org_id, &session_id)).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                tracing::warn!(org_id, session_id, %error, "data plane spend hold not refreshed");
            }
            Err(_) => {
                tracing::warn!(
                    org_id,
                    session_id,
                    "data plane spend hold refresh timed out"
                );
            }
        }
    }
}

/// [`refresh_org`] after a person changed a budget of `org_id`.
pub async fn after_budget_change(db: &Arc<StorageBackend>, org_id: i64) {
    refresh_org(&ControlPlane::from_env(db.clone()), org_id).await;
}
