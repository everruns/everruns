//! Money stays on the control plane (agentd design, "Namespaces"): agentd
//! meters nothing for us, so an org whose usage policies allow no more
//! spend has its namespace closed, and opened again once they do.
//!
//! Decisions:
//! - A pass every [`PASS`] over every org on a data plane, reading the same
//!   cap the grant ledger answered from (`allowances::cap_micros`): an org
//!   at zero closes, an org with room again opens.
//! - Closing stops new turns, schedules and tasks; running turns finish.
//!   Spend can overshoot by what turns already running use, where a grant
//!   once bounded it to a minute.
//! - The operator's suspension (`state`) is separate: a namespace is open
//!   only when the org is active and not closed for spend, so neither
//!   reopens what the other closed.

use everruns_contracts::error_causes::WithCauses as _;
use std::time::Duration;

use super::{ControlPlane, for_org, org_public};

/// How often every org is checked.
const PASS: Duration = Duration::from_secs(15);

pub async fn run(cp: ControlPlane) {
    loop {
        if let Err(error) = pass(&cp).await {
            tracing::warn!(
                error = %error.with_causes(),
                "spend gate pass failed"
            );
        }
        tokio::time::sleep(PASS).await;
    }
}

/// One pass over every org; the number of namespaces changed.
pub async fn pass(cp: &ControlPlane) -> anyhow::Result<usize> {
    let mut changed = 0;
    for (org_id, _plane, state, closed) in cp.db.dp_spend_gate_orgs().await? {
        let exhausted = match super::allowances::cap_micros(cp, org_id).await {
            Ok(cap) => cap.is_some_and(|cap| cap <= 0),
            Err(error) => {
                tracing::debug!(org_id, error = %error.with_causes(), "spend cap not read");
                continue;
            }
        };
        if exhausted == closed {
            continue;
        }
        let open = state == "active" && !exhausted;
        let plane = for_org(cp, org_id).await?;
        plane
            .namespace(
                &org_public(org_id),
                reqwest::Method::PUT,
                "",
                Some(&serde_json::json!({ "open": open })),
            )
            .await?;
        cp.db.dp_set_spend_closed(org_id, exhausted).await?;
        tracing::info!(
            org_id,
            exhausted,
            "org namespace closed or opened for spend"
        );
        changed += 1;
    }
    Ok(changed)
}
