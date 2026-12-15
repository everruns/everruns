//! A restored branch is an opaque projection epoch, authorized by a current
//! directory lookup and quorum CAS; feed records cannot elect their own epoch.
use crate::dp::{MutableAuthority, MutableRecoveryStep};
use crate::state::{Change, Placement, Response, SessionState, ShardState};
use everruns_contracts::typed_id::{EventId, SessionId};
use serde::{Deserialize, Serialize};
pub(crate) const KEY: &str = ".agentd.mutable_recovery";
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct Pending {
    pub branch: u64,
    pub pending: bool,
    #[serde(default)]
    pub frozen: bool,
    #[serde(default)]
    pub request: Option<EventId>,
}
pub(crate) fn marker(state: &SessionState) -> Option<Pending> {
    state
        .authority
        .records
        .get(KEY)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}
pub(crate) fn set(state: &mut SessionState, pending: Pending) {
    state
        .authority
        .records
        .insert(KEY.into(), serde_json::json!(pending));
}
pub(crate) fn suspend(state: &mut SessionState, legacy: bool) {
    if state.tenant.is_none() {
        return;
    }
    let frozen = legacy && state.placement == Placement::Live;
    if frozen {
        state.placement = Placement::Frozen;
    }
    set(
        state,
        Pending {
            branch: state.branch,
            pending: true,
            frozen,
            request: None,
        },
    );
}
pub(crate) fn cleanup(op: &crate::session_records::RecordOp) -> bool {
    use crate::session_records::RecordOp;
    matches!(
        op,
        RecordOp::DeregisterResource { .. }
            | RecordOp::ReleaseLease { .. }
            | RecordOp::LeaseCleaned { error: None, .. }
    )
}
/// Lightweight one-time protocol/ownership marker. Catalog validation stays
/// in the bounded per-session recovery path, outside the protocol ratchet.
/// Oversized legacy catalogs can still shrink locally while proof is pending.
pub(crate) fn bootstrap(state: &mut SessionState) -> bool {
    if state.tenant.is_none() || marker(state).is_some() {
        return false;
    }
    suspend(state, false);
    true
}
pub(crate) fn blocked(state: &SessionState) -> bool {
    state.authority.records.contains_key(KEY)
        && marker(state).is_none_or(|pending| pending.pending || pending.branch != state.branch)
}
pub(crate) fn authority(
    state: &SessionState,
    session: SessionId,
    incarnation: u64,
) -> Option<MutableAuthority> {
    Some(MutableAuthority {
        session,
        org: state.tenant.clone()?,
        incarnation: incarnation.max(1),
        generation: state.generation,
        history_branch: state.branch,
        revision: state.mutation_revision,
        pending: blocked(state),
    })
}
impl ShardState {
    pub(crate) fn apply_mutable_recovery(
        &mut self,
        step: MutableRecoveryStep,
        now_ms: i64,
        changes: &mut Vec<Change>,
    ) -> Response {
        let reject = |reason: &str| Response::Rejected {
            reason: reason.into(),
        };
        if self.active_protocol_version() < 4 {
            return reject("finalize protocol4 before mutable recovery");
        }
        let incarnation = self.incarnation.max(1);
        let index = self.last_applied.map_or(0, |id| id.index);
        let Some(state) = self.sessions.get_mut(&step.authority.session) else {
            return self.missing(step.authority.session);
        };
        let mut pending = marker(state).unwrap_or(Pending {
            branch: state.branch,
            pending: false,
            frozen: false,
            request: None,
        });
        if incarnation != step.authority.incarnation
            || state.generation != step.authority.generation
            || state.branch != step.authority.history_branch
            || state.tenant.as_deref() != Some(&step.authority.org)
            || state.importing
            || state.revert_pending.is_some()
            || state.placement != Placement::Live
                && !(pending.frozen
                    && state.placement == Placement::Frozen
                    && state.moving_to.is_none())
        {
            return reject("mutable recovery authority changed; retry current placement");
        }
        if pending.request == Some(step.request) && (!step.activate || !pending.pending) {
            return Response::Duplicate;
        }
        if state.mutation_revision != step.authority.revision {
            return reject("mutable recovery revision changed; retry");
        }
        if !step.activate {
            // A CP-initiated first handshake must preserve the same legacy
            // shrink path as EnableMutableProjection when its catalog is too
            // large. Do not make that first opt-in sticky before validation.
            if !blocked(state)
                && !state.mutable_projection
                && let Err(reason) =
                    crate::mutable_catalog::full_size(state, step.authority.session)
            {
                return reject(reason);
            }
            pending.branch = state.branch;
            pending.pending = true;
            pending.request = Some(step.request);
            set(state, pending);
            changes.push(Change::Session(step.authority.session));
            return Response::Ok;
        }
        if pending.request != Some(step.request) || pending.branch != state.branch {
            return reject("mutable recovery lacks its committed proof ticket");
        }
        let Some(next) = state.next_mutation_revision() else {
            return reject("session mutation revision exhausted");
        };
        let notices = match crate::mutable_projection::snapshot(state, step.authority.session, next)
        {
            Ok(value) => value,
            Err(reason) => return reject(reason),
        };
        let size = match crate::mutable_catalog::full_size(state, step.authority.session) {
            Ok(value) => value,
            Err(reason) => return reject(reason),
        };
        state.mutable_projection = true;
        state.mutable_catalog_size = Some(size);
        state.mutation_revision = next;
        state.mutable_baseline_revision = next;
        pending.pending = false;
        if pending.frozen {
            state.placement = Placement::Live;
            pending.frozen = false;
        }
        set(state, pending);
        let labels = state.labels.clone();
        let org = step.authority.org.clone();
        for record in notices {
            self.feed.push(index, &org, now_ms, record);
            if let Some(last) = self.feed.records.back_mut() {
                last.labels = labels.clone();
            }
        }
        self.feed
            .project_session(index, &step.authority.session.to_string(), state, true);
        changes.push(Change::Session(step.authority.session));
        Response::Ok
    }
}

#[cfg(test)]
#[path = "mutable_recovery_tests.rs"]
mod tests;
