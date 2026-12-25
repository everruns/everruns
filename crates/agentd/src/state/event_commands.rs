//! Epoch event and Framework writes, including feed/accounting observation.
use super::*;

impl ShardState {
    pub(super) fn apply_event_command(
        &mut self,
        command: Command,
        changes: &mut Vec<Change>,
    ) -> Response {
        match command {
            Command::Append {
                session,
                fence,
                event_id,
                request,
                expected,
                now_ms,
                blobs,
            } => {
                let Some(state) = self.session_mut(session) else {
                    return self.missing(session);
                };
                state.blobs |= blobs;
                let applied = state.append(fence, event_id, request, expected, now_ms);
                self.applied(session, applied, changes)
            }
            Command::AppendBatch {
                session,
                fence,
                ordinal,
                batch_id,
                entries,
                now_ms,
                blobs,
            } => {
                let Some(state) = self.session_mut(session) else {
                    return self.missing(session);
                };
                let applied =
                    state.append_batch(session, fence, ordinal, batch_id, entries, now_ms);
                if matches!(&applied, crate::authority::Applied::Done(..)) {
                    state.blobs |= blobs;
                    changes.push(Change::Session(session));
                }
                self.applied(session, applied, changes)
            }
            Command::Write {
                session,
                fence,
                change,
                now_ms,
            } => {
                let index = self.last_applied.map_or(0, |l| l.index);
                let active4 = self.active_protocol_version() >= 4;
                let Some(state) = self.sessions.get_mut(&session) else {
                    return self.missing(session);
                };
                if let Some(value) = state.replay_take(&change) {
                    return Response::Value { value };
                }
                let before = state.turns_completed();
                let applied = state.write(fence, change, now_ms);
                if state.turns_completed() > before {
                    self.feed
                        .turn_finished(index, &session.to_string(), state, active4);
                    self.turns_finished.extend(state.last_turn_ms());
                }
                changes.push(Change::Session(session));
                self.applied(session, applied, changes)
            }
            _ => unreachable!("only event and Framework writes dispatch here"),
        }
    }
}
