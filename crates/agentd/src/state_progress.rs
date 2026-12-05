//! State-machine application of an epoch's progress or forgiveness.

use super::*;

impl ShardState {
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
