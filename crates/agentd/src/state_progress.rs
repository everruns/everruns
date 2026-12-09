//! State-machine application of an epoch's progress or forgiveness.

use super::*;

impl ShardState {
    #[expect(
        clippy::too_many_arguments,
        reason = "the arguments are the stored Release command"
    )]
    pub(super) fn apply_release(
        &mut self,
        session: SessionId,
        holder: &str,
        fence: u64,
        consumed: i64,
        hand_off: bool,
        receipts: Vec<(String, serde_json::Value)>,
        now_ms: i64,
        release_id: Option<EventId>,
        changes: &mut Vec<Change>,
    ) -> Response {
        let index = self.last_applied.map_or(0, |l| l.index);
        let active4 = self.active_protocol_version() >= 4;
        let Some(state) = self.sessions.get_mut(&session) else {
            return self.missing(session);
        };
        let before = state.turns_completed();
        let (released, fresh) = state.release_with_id(
            holder,
            fence,
            consumed,
            hand_off,
            receipts,
            now_ms,
            release_id.as_ref(),
        );
        if fresh && state.turns_completed() > before {
            self.feed
                .turn_finished(index, &session.to_string(), state, active4);
            self.turns_finished.extend(state.last_turn_ms());
        }
        if fresh {
            changes.push(Change::Session(session));
        }
        match released {
            Some(runnable) => Response::Value {
                value: serde_json::json!(runnable),
            },
            None => Response::Fenced,
        }
    }

    pub(super) fn apply_progress(
        &mut self,
        session: SessionId,
        holder: &str,
        fence: u64,
        now_ms: i64,
        forgive: bool,
        changes: &mut Vec<Change>,
    ) -> Response {
        let Some(state) = self.session_mut(session) else {
            return self.missing(session);
        };
        let done = if forgive {
            state.forgive(holder, fence)
        } else {
            state.progress(holder, fence, now_ms)
        };
        if forgive && done {
            // Forgiveness can make a lost holder's session runnable again.
            changes.push(Change::Session(session));
        }
        if done { Response::Ok } else { Response::Fenced }
    }
}
