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
//! - A cluster-once sweep ([`sweep_job`]) re-checks every held session
//!   every few minutes. Prod 2026-12-21: since shards ask the agentd
//!   install's own control plane for money (#6116), the hosted control
//!   plane's allowance path no longer runs, so a daily budget's new day
//!   never released its hold. The Developer agent stayed held from Dec 18
//!   on a $4 ask point that should have reset every day. Reading a held
//!   session's budgets also rolls their period over.

use everruns_contracts::error_causes::WithCauses as _;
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
    let holds = matches!(response.status.as_str(), "exhausted" | "paused");
    Ok((holds || response.steer.is_some())
        .then(|| serde_json::to_value(response))
        .transpose()?)
}

/// A reading that only carries a rate rule's note: the shard hands it to
/// the session's next call once and runs the call as usual.
fn is_steer(reading: &Value) -> bool {
    !matches!(reading["status"].as_str(), Some("exhausted" | "paused"))
        && reading.get("steer").is_some_and(|note| !note.is_null())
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
    // Decision: a note is not a hold. Only real holds are recorded, so the
    // sweep never re-checks a session for a note, and no release is ever
    // sent for one: the shard drops a note once it gave it to a call.
    let record = wanted.as_ref().filter(|reading| !is_steer(reading));
    db.dp_set_spend_hold(org_id, session_id, record).await?;
    tracing::info!(
        org_id,
        session_id,
        held = wanted.is_some(),
        "data plane session spend hold changed"
    );
    Ok(record.is_some())
}

/// [`refresh`] every session of `org_id` held now: after a budget changed,
/// and as a backstop when its shard asks for money. Errors are logged.
pub async fn refresh_org(cp: &ControlPlane, org_id: i64) {
    let held = match tokio::time::timeout(REFRESH_STEP_DEADLINE, cp.db.dp_held_sessions(org_id))
        .await
    {
        Ok(Ok(held)) => held,
        Ok(Err(error)) => {
            tracing::warn!(org_id, error = %error.with_causes(), "held data plane sessions not read");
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
                tracing::warn!(org_id, session_id, error = %error.with_causes(), "data plane spend hold not refreshed");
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

/// Durable schedule name of the held-session sweep.
pub const SPEND_HOLD_SWEEP_SCHEDULE: &str = "dp-spend-hold-sweep";
/// Activity type the held-session sweep schedule enqueues.
pub const SPEND_HOLD_SWEEP_ACTIVITY: &str = "dp_spend_hold_sweep";
/// How often held sessions are re-checked: a held session waits at most
/// this long past its budget's new period or a raise.
const SWEEP_PERIOD: Duration = Duration::from_secs(300);

/// [`refresh_org`] for every org with a held session, cluster-once.
pub fn sweep_job(db: Arc<StorageBackend>) -> crate::background::cluster_jobs::ClusterJob {
    crate::background::cluster_jobs::ClusterJob::every(
        SPEND_HOLD_SWEEP_SCHEDULE,
        SPEND_HOLD_SWEEP_ACTIVITY,
        "Releases data plane sessions held for their budgets once those budgets let them run again (a new period, a raise).",
        SWEEP_PERIOD,
        move || {
            let db = db.clone();
            Box::pin(async move { sweep(&ControlPlane::from_env(db)).await })
        },
    )
}

/// One pass of [`sweep_job`].
pub async fn sweep(cp: &ControlPlane) {
    let orgs = match cp.db.dp_orgs_with_spend_holds().await {
        Ok(orgs) => orgs,
        Err(error) => {
            tracing::warn!(error = %error.with_causes(), "orgs with held data plane sessions not read");
            return;
        }
    };
    for org_id in orgs {
        refresh_org(cp, org_id).await;
    }
}

/// [`refresh_org`] after a person changed a budget of `org_id`.
pub async fn after_budget_change(db: &Arc<StorageBackend>, org_id: i64) {
    refresh_org(&ControlPlane::from_env(db.clone()), org_id).await;
}
