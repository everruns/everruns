// PostgreSQL repository: input-message lookups on the events table, used to
// trace a turn back to the input (and signed ingress) that started it.

use super::rows::EventRow;
use crate::storage::repositories::Database;
use anyhow::Result;
use chrono::{DateTime, Utc};
use everruns_contracts::typed_id::{EventId, MessageId, SessionId};
use everruns_server_macros::sql;

impl Database {
    /// Initial input for one completed MCP widget. Scope both sides to the
    /// session and turn; retries resolve to the nearest preceding start. The
    /// session/type/sequence index bounds lookup without a history cutoff.
    pub async fn mcp_app_tool_input(
        &self,
        session_id: SessionId,
        event_id: EventId,
    ) -> sqlx::Result<Option<serde_json::Value>> {
        sqlx::query_scalar::<_, serde_json::Value>(
            "SELECT COALESCE(s.data->'tool_call'->'arguments', s.data->'data'->'tool_call'->'arguments') \
             FROM events s JOIN events c ON s.session_id = c.session_id \
             WHERE c.session_id = $1 AND c.id = $2 AND c.event_type = 'tool.completed' \
             AND s.event_type = 'tool.started' AND s.sequence < c.sequence \
             AND COALESCE(s.data->'tool_call'->>'id', s.data->'data'->'tool_call'->>'id') = COALESCE(c.data->>'tool_call_id', c.data->'data'->>'tool_call_id') \
             AND s.context->>'turn_id' IS NOT DISTINCT FROM c.context->>'turn_id' \
             AND jsonb_typeof(COALESCE(s.data->'tool_call'->'arguments', s.data->'data'->'tool_call'->'arguments')) = 'object' \
             ORDER BY s.sequence DESC LIMIT 1"
        ).bind(session_id.uuid()).bind(event_id.uuid()).fetch_optional(&self.pool).await
    }

    /// Last main model request, excluding separately billed continuity work.
    /// The session/type/sequence index bounds the backwards lookup; no history
    /// window or summary payload is used as a model-context measurement.
    pub async fn latest_context_generation(
        &self,
        session_id: SessionId,
    ) -> sqlx::Result<Option<EventRow>> {
        sqlx::query_as::<_, EventRow>(sql!(
            "SELECT {EventRow} FROM events WHERE session_id = $1 AND event_type = 'llm.generation' \
             AND COALESCE(data->'metadata'->'request_options'->'metadata'->>'purpose', \
                          data->'data'->'metadata'->'request_options'->'metadata'->>'purpose', '') NOT IN ('continuity_summary', 'context_compaction') \
             ORDER BY sequence DESC LIMIT 1"
        )).bind(session_id.uuid()).fetch_optional(&self.pool).await
    }
    /// In-process workers address projected tool results by their event UUID.
    /// The primary-key index handles this lookup; no JSON message id is stored.
    pub async fn tool_message_event_by_id(
        &self,
        session_id: SessionId,
        message_id: MessageId,
    ) -> sqlx::Result<Option<EventRow>> {
        sqlx::query_as::<_, EventRow>(sql!(
            "SELECT {EventRow} FROM events \
             WHERE session_id = $1 AND id = $2 AND event_type = 'tool.completed'"
        ))
        .bind(session_id.uuid())
        .bind(message_id.uuid())
        .fetch_optional(&self.pool)
        .await
    }

    /// Exact message-id candidates in log order, including legacy Event envelopes.
    /// A malformed duplicate can be skipped without materializing unrelated
    /// history. Tool results have no stored message id.
    pub fn message_events_by_id(
        &self,
        session_id: SessionId,
        message_id: MessageId,
    ) -> futures::stream::BoxStream<'_, sqlx::Result<EventRow>> {
        sqlx::query_as::<_, EventRow>(sql!(
            r#"
            SELECT {EventRow}
            FROM events
            WHERE session_id = $1
              AND event_type IN ('input.message', 'output.message.completed')
              AND COALESCE(data->'message'->>'id', data->'data'->'message'->>'id') = $2
            ORDER BY sequence
            "#
        ))
        .bind(session_id.uuid())
        .bind(message_id.to_string())
        .fetch(&self.pool)
    }

    /// Find the input event a client sent with `client_message_id`, so a retried
    /// send returns the stored message instead of starting a second turn.
    ///
    /// Decision: no dedicated table. The key rides in reserved message metadata
    /// (the Slack `slack_ts` dedup uses the same `data @>` shape), and the scan
    /// walks the session's input-message index newest first, bounded to the
    /// recent messages a retry can plausibly target.
    pub async fn find_input_message_by_client_id(
        &self,
        session_id: SessionId,
        client_message_id: &str,
    ) -> Result<Option<EventRow>> {
        let key = everruns_core::message::CLIENT_MESSAGE_ID_METADATA_KEY;
        let pattern = serde_json::json!({
            "message": { "metadata": { (key): client_message_id } }
        });
        Ok(sqlx::query_as::<_, EventRow>(sql!(
            r#"
            SELECT * FROM (
                SELECT {EventRow}
                FROM events
                WHERE session_id = $1
                  AND event_type = 'input.message'
                ORDER BY sequence DESC
                LIMIT 200
            ) recent
            WHERE data @> $2
            LIMIT 1
            "#
        ))
        .bind(session_id.uuid())
        .bind(&pattern)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Find the input event that contains an exact, session-scoped message ID.
    pub async fn find_input_message_event(
        &self,
        session_id: SessionId,
        message_id: MessageId,
    ) -> Result<Option<EventRow>> {
        Ok(sqlx::query_as::<_, EventRow>(sql!(
            r#"
            SELECT {EventRow}
            FROM events
            WHERE session_id = $1
              AND event_type = 'input.message'
              AND COALESCE(data->'message'->>'id', data->'data'->'message'->>'id') = $2
            ORDER BY sequence
            LIMIT 1
            "#
        ))
        .bind(session_id.uuid())
        .bind(message_id.to_string())
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Newest input message at or after `sequence`: the last message that
    /// steered the turn which started at `sequence`, or that input itself.
    pub async fn latest_input_message_event_since(
        &self,
        session_id: SessionId,
        sequence: i32,
    ) -> Result<Option<EventRow>> {
        Ok(sqlx::query_as::<_, EventRow>(sql!(
            r#"
            SELECT {EventRow}
            FROM events
            WHERE session_id = $1
              AND event_type = 'input.message'
              AND sequence >= $2
            ORDER BY sequence DESC
            LIMIT 1
            "#
        ))
        .bind(session_id.uuid())
        .bind(sequence)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Newest recent input messages whose message metadata names channel
    /// `endpoint_public_id`, newest first. Candidates only: message metadata is
    /// caller-controlled, so the caller still checks the server-authored
    /// provenance of each row before trusting it.
    pub async fn recent_input_message_events_for_channel(
        &self,
        session_id: SessionId,
        endpoint_public_id: &str,
        limit: i64,
    ) -> Result<Vec<EventRow>> {
        let pattern = serde_json::json!({
            "message": { "metadata": { "_channel_id": endpoint_public_id } }
        });
        Ok(sqlx::query_as::<_, EventRow>(sql!(
            r#"
            SELECT * FROM (
                SELECT {EventRow}
                FROM events
                WHERE session_id = $1
                  AND event_type = 'input.message'
                ORDER BY sequence DESC
                LIMIT 200
            ) recent
            WHERE data @> $2
            ORDER BY sequence DESC
            LIMIT $3
            "#
        ))
        .bind(session_id.uuid())
        .bind(&pattern)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    /// The newest inputs (up to 10) of this session that came through
    /// `endpoint_public_id` and were Slack message `slack_ts`, or sat in thread
    /// `slack_ts`: what an explicit agent's `reply_to` names. Callers still
    /// apply the signed-ingress check to each row; metadata alone never
    /// authorizes a post, and an unsigned row must not hide a signed one.
    pub async fn channel_inputs_for_slack_ts(
        &self,
        session_id: SessionId,
        endpoint_public_id: &str,
        slack_ts: &str,
    ) -> Result<Vec<EventRow>> {
        let by_ts = serde_json::json!({
            "message": { "metadata": { "_channel_id": endpoint_public_id, "slack_ts": slack_ts } }
        });
        let by_thread = serde_json::json!({
            "message": { "metadata": { "_channel_id": endpoint_public_id, "slack_thread_ts": slack_ts } }
        });
        Ok(sqlx::query_as::<_, EventRow>(sql!(
            r#"
            SELECT {EventRow}
            FROM events
            WHERE session_id = $1
              AND event_type = 'input.message'
              AND (data @> $2 OR data @> $3)
            ORDER BY sequence DESC
            LIMIT 10
            "#
        ))
        .bind(session_id.uuid())
        .bind(&by_ts)
        .bind(&by_thread)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Where the turn answering the input at `message_sequence` stands: the
    /// first terminal turn event after it, and the newest event time up to that
    /// end (or up to now while the turn is open).
    ///
    /// A session runs one turn at a time and a message sent mid-turn steers the
    /// running turn (`latest_input_message_event_since`), so the first terminal
    /// event after the input is the end of the turn that answered it. This is
    /// the same rule the waited message API and fork cuts use.
    pub async fn input_turn_progress(
        &self,
        session_id: SessionId,
        message_sequence: i32,
    ) -> Result<(Option<EventRow>, Option<DateTime<Utc>>)> {
        let terminal = sqlx::query_as::<_, EventRow>(sql!(
            r#"
            SELECT {EventRow}
            FROM events
            WHERE session_id = $1
              AND sequence > $2
              AND event_type IN ('turn.completed', 'turn.failed', 'turn.cancelled', 'turn.sealed')
            ORDER BY sequence
            LIMIT 1
            "#
        ))
        .bind(session_id.uuid())
        .bind(message_sequence)
        .fetch_optional(&self.pool)
        .await?;
        let last_updated: Option<DateTime<Utc>> = sqlx::query_scalar(
            r#"
            SELECT MAX(ts) FROM events
            WHERE session_id = $1
              AND sequence >= $2
              AND ($3::int IS NULL OR sequence <= $3)
            "#,
        )
        .bind(session_id.uuid())
        .bind(message_sequence)
        .bind(terminal.as_ref().map(|event| event.sequence))
        .fetch_one(&self.pool)
        .await?;
        Ok((terminal, last_updated))
    }
}
