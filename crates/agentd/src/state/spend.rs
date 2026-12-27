//! Spend: the org's allowance grants, each provider call's reservation and
//! the control plane's holds on sessions over their own budgets (split from
//! `state.rs`; the rules are in `allowance.rs`).

use super::*;

impl ShardState {
    pub(super) fn apply_spend(&mut self, command: Command) -> Response {
        match command {
            Command::Grant {
                tenant,
                grant_id,
                grant,
            } => {
                if self.allowances.grant(&tenant, &grant_id, grant) {
                    Response::Ok
                } else {
                    Response::Duplicate
                }
            }
            Command::Allowance {
                tenant,
                request,
                grant,
                refused,
                closed,
            } => {
                let allowance = self.allowances.tenants.entry(tenant).or_default();
                if allowance.answered(request, grant, refused, &closed) {
                    Response::Ok
                } else {
                    Response::Duplicate
                }
            }
            Command::Reserve { session, now_ms } => {
                let Some(state) = self.sessions.get(&session) else {
                    return self.missing(session);
                };
                // A prepared copy runs nothing. A frozen one may: its epoch
                // runs on to the next step boundary, and that step's call
                // is reserved here, where it settles.
                if state.placement == Placement::Prepared {
                    return Response::Frozen;
                }
                let tenant = state.tenant.clone();
                Response::Value {
                    value: self.allowances.reserve(tenant.as_deref(), session, now_ms),
                }
            }
            Command::SpendHold { session, hold } => {
                if !self.sessions.contains_key(&session) {
                    return self.missing(session);
                }
                if self.allowances.hold(session, hold) {
                    Response::Ok
                } else {
                    Response::Duplicate
                }
            }
            other => Response::Rejected {
                reason: format!("not a spend command: {other:?}"),
            },
        }
    }
}
