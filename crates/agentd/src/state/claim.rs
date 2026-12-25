//! Replicated holder claims, including the executor runtime-feature fence.
use super::*;
pub(super) struct Claim {
    pub holder: String,
    pub node: NodeId,
    pub ttl_ms: i64,
    pub now_ms: i64,
    pub claim_id: Option<EventId>,
    pub injected_runtime: bool,
}
impl ShardState {
    pub(super) fn apply_claim(
        &mut self,
        session: SessionId,
        claim: Claim,
        changes: &mut Vec<Change>,
    ) -> Response {
        let Claim {
            holder,
            node,
            ttl_ms,
            now_ms,
            claim_id,
            injected_runtime,
        } = claim;
        let Some(state) = self.session_mut(session) else {
            return self.missing(session);
        };
        if state.placement != Placement::Live {
            return Response::Frozen;
        }
        if !injected_runtime && crate::runtime::services::required_at_claim(state) {
            return Response::Rejected {
                reason: "this session requires an executor with injected runtime services".into(),
            };
        }
        let duplicate = claim_id.as_ref().is_some_and(|id| {
            state
                .authority
                .claim_replies
                .iter()
                .any(|(old, _)| old == id)
        });
        let value = state.claim_with_id(&holder, node, ttl_ms, now_ms, claim_id.as_ref());
        changes.push(Change::Session(session));
        if value.is_some() && !duplicate {
            let tenant = state.tenant.clone();
            self.allowances.close_dangling(tenant.as_deref(), session);
        }
        Response::Value {
            value: value.unwrap_or_default(),
        }
    }
}
