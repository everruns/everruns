//! Read-only metadata answers shared by log replay and read-index queries.

use super::{Response, SessionId, ShardState, slot_of};

impl ShardState {
    pub(crate) fn tenant_response(&self, session: SessionId) -> Response {
        match self.sessions.get(&session) {
            Some(state) => Response::Value {
                value: serde_json::json!(state.tenant),
            },
            None => self.missing(session),
        }
    }

    pub(crate) fn locate_response(&self, session: SessionId) -> Response {
        if let Some(to) = self.sealed.get(&slot_of(session)) {
            return Response::Moved { shard: *to };
        }
        Response::Placement {
            current: self.directory.get(&session).copied(),
        }
    }
}
