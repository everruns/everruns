// PostgreSQL repository: v1 sessions that were moved onto their org's data
// plane (data plane v2, Phase C; the move was removed 2026-12-25). The rows
// stay: a moved session's v1 history ends where its move says.

use anyhow::Result;
use serde_json::Value;

use super::Database;

/// A session's move as it stands.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DpSessionMoveRow {
    pub session_id: String,
    pub org_id: i64,
    pub state: String,
    pub from_sequence: Option<i32>,
    pub report: Option<Value>,
}

/// Where a session's messages go while it moves: the summary that marks it
/// as the data plane's, with this status until the import is done.
pub const MOVING: &str = "moving";

impl Database {
    pub async fn dp_session_move(&self, session_id: &str) -> Result<Option<DpSessionMoveRow>> {
        Ok(sqlx::query_as(
            "SELECT session_id, org_id, state, from_sequence, report
               FROM dp_session_moves WHERE session_id = $1",
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Whether `session_id`'s messages are refused for now: it is moving.
    pub async fn dp_session_moving(&self, session_id: &str) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, i32>(
            "SELECT 1 FROM dp_session_summaries WHERE session_id = $1 AND status = $2",
        )
        .bind(session_id)
        .bind(MOVING)
        .fetch_optional(&self.pool)
        .await?
        .is_some())
    }
}
