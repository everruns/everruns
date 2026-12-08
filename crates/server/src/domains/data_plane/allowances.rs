//! `POST /dp/v1/tenants/{org}/allowances`: the grant ledger
//! (cp-dp-protocol.md, "Allowances").
//!
//! Decisions:
//! - What may be granted is what the org's usage policies still allow
//!   before their first stopping step (`stop`, or `ask`: a data plane turn
//!   has no one to ask), the tightest policy winning. An org with no such
//!   policy is not capped here.
//! - Money is reserved when granted and released only by a closed
//!   settlement, never by time; the arithmetic is in `dp_allowance`.
//! - A suspended org is granted nothing (`suspended`).
//! - Grants are short (a minute to spend), so a data plane cut off from the
//!   control plane runs out within a minute of its last grant.

use std::time::Duration;

use everruns_contracts::dataplane::{AllowanceGrant, AllowanceRequest};
use everruns_core::budget::PolicyStepAction;

use super::ControlPlane;
use crate::storage::{DpAllowanceAsk, DpSettlement};

/// How long a grant may be spent.
pub const SPEND_FOR: Duration = Duration::from_secs(60);

/// What `org_id`'s usage policies still allow, in micros (`None`: no cap).
pub async fn cap_micros(cp: &ControlPlane, org_id: i64) -> anyhow::Result<Option<i64>> {
    let public = everruns_core::org_public_id_from_internal(org_id);
    let lookup = crate::storage::repositories::BudgetSubjectLookup {
        org_public_id: Some(&public),
        ..Default::default()
    };
    let budgets = cp
        .db
        .list_budgets_for_subjects(org_id, lookup.clone())
        .await?;
    let service = crate::domains::budgets::BudgetService::new(cp.db.clone());
    let timezone = cp
        .db
        .org_timezone(org_id)
        .await?
        .and_then(|name| name.parse().ok())
        .unwrap_or(chrono_tz::Tz::UTC);
    for budget in budgets.into_iter().filter(|b| b.currency == "usd") {
        if service.maybe_reset_period_in(budget, timezone).await.status == "paused" {
            // A failed reset/reload is represented as a paused check. Preserve
            // that refusal even if a subsequent read happens to succeed.
            return Ok(Some(0));
        }
    }
    // Rollover can lose a CAS to concurrent policy edits. Compute from one
    // complete SQL snapshot, never a mix of initial and individually reloaded
    // policies which may have allowed spend at no point in time.
    let budgets = cp.db.list_budgets_for_subjects(org_id, lookup).await?;
    let mut cap: Option<i64> = None;
    for budget in budgets.into_iter().filter(|b| b.currency == "usd") {
        // Exhaustion/paused enforcement is still a cap, not absence of one.
        // The existing period-reset policy can reactivate a new window first.
        if matches!(budget.status.as_str(), "paused" | "exhausted") {
            cap = Some(0);
            continue;
        }
        let policy = budget.usage_policy();
        let Some(stop) = policy
            .effective_steps(budget.limit, budget.soft_limit)
            .into_iter()
            .find(|step| matches!(step.action, PolicyStepAction::Stop | PolicyStepAction::Ask))
        else {
            continue;
        };
        let spent = budget.limit - budget.balance;
        let left = budget.limit * stop.at_percent / 100.0 - spent;
        let micros = (left.max(0.0) * 1_000_000.0).floor() as i64;
        cap = Some(cap.map_or(micros, |c| c.min(micros)));
    }
    Ok(cap)
}

/// Answer `request` for `org_id`, once.
pub async fn answer(
    cp: &ControlPlane,
    org_id: i64,
    request: &AllowanceRequest,
) -> anyhow::Result<AllowanceGrant> {
    answer_for(cp, org_id, request, None)
        .await?
        .ok_or_else(|| anyhow::anyhow!("org {org_id} is not on a data plane"))
}

/// The authenticated plane is rechecked against the locked placement at the
/// financial decision point; an earlier HTTP routing read is not authority.
pub async fn answer_authenticated(
    cp: &ControlPlane,
    org_id: i64,
    request: &AllowanceRequest,
    plane: &str,
) -> anyhow::Result<Option<AllowanceGrant>> {
    answer_for(cp, org_id, request, Some(plane)).await
}

async fn answer_for(
    cp: &ControlPlane,
    org_id: i64,
    request: &AllowanceRequest,
    expected_plane: Option<&str>,
) -> anyhow::Result<Option<AllowanceGrant>> {
    let result = crate::storage::transaction::scope(
        &cp.db,
        async {
            // Lock before reading policies: a committed feed debit must not
            // make the later exposure calculation use an older, larger cap.
            let Some((placement, state)) = cp.db.dp_lock_allowance_org(org_id).await? else {
                return Ok(None);
            };
            if let Some(expected) = expected_plane
                && !super::credentials::same_plane(cp, expected, &placement).await?
            {
                return Ok(None);
            }
            let cap = cap_micros(cp, org_id).await?;
            let answer = cp
                .db
                .dp_allowance(DpAllowanceAsk {
                    org_id,
                    request_id: &request.request_id,
                    shard: &request.shard,
                    want_micros: request.want_micros.max(0),
                    settlements: request
                        .settlements
                        .iter()
                        .map(|s| DpSettlement {
                            grant_id: &s.grant_id,
                            used_micros: s.used_micros,
                            reserved_micros: s.reserved_micros,
                            closed: s.closed,
                        })
                        .collect(),
                    cap_micros: cap,
                    refuse: (state == "suspended").then_some("suspended"),
                    spend_until: chrono::Utc::now() + SPEND_FOR,
                    per_call_micros: None,
                })
                .await?;
            Ok(Some(serde_json::from_value(answer)?))
        },
        |error| error,
    )
    .await?;
    // No external spend refresh is retained by the monetary transaction.
    if result.is_some() {
        super::spend_holds::queue_refresh_org(cp, org_id);
    }
    Ok(result)
}
