//! Reads behind a session's Cost tab: model calls, turns and who started them,
//! tool calls, and sandbox lifecycle.
//!
//! Decision: every read is one aggregate or one narrow row per model call, turn
//! or tool name. Nothing here reads event payloads of model calls, which carry
//! whole requests (megabytes each on a long session); turn origins come from the
//! small `turn.started` and `input.message` events through their partial indexes.

use super::*;
use crate::storage::backend::sandbox_fleet::SandboxTransitionRow;
pub use everruns_contracts::runtime::session_cost::{
    CostGenerationRow, CostToolRow, CostTurnOriginRow, CostTurnRow,
};

/// One turn of a session in a run, for the whole-run timeline.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RunTurnRow {
    pub session_id: Uuid,
    pub turn_no: i32,
    pub turn_id: Uuid,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub status: String,
}

/// Spend of one turn of a session in a run.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RunTurnCostRow {
    pub session_id: Uuid,
    pub turn_id: Option<Uuid>,
    pub cost_usd: f64,
}

/// A session schedule, deleted ones included, to name turn origins.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CostScheduleRow {
    pub public_id: String,
    pub description: String,
    pub cron_expression: Option<String>,
    pub enabled: bool,
    pub deleted: bool,
}

/// A sandbox the session used.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CostSandboxRow {
    pub runtime_unverified: bool,
    pub id: Uuid,
    pub provider: String,
    pub profile_name: Option<String>,
    pub created_at: DateTime<Utc>,
    /// The pinned profile's `target.options` (size, resources), for the
    /// list price.
    pub options: Option<serde_json::Value>,
}

impl StorageBackend {
    pub async fn session_cost_generations(
        &self,
        org_id: i64,
        session_id: Uuid,
    ) -> Result<Vec<CostGenerationRow>> {
        self.session_cost_generations_between(org_id, session_id, None, None)
            .await
    }

    pub async fn session_cost_generations_between(
        &self,
        org_id: i64,
        session_id: Uuid,
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
    ) -> Result<Vec<CostGenerationRow>> {
        Ok(sqlx::query_as(
            "SELECT turn_id, created_at, model, provider, input_tokens, output_tokens, \
                    cache_read_tokens, cache_creation_tokens, actual_cost_usd, estimated_cost_usd \
             FROM llm_generations WHERE org_id = $1 AND session_id = $2 AND ($3::timestamptz IS NULL OR created_at >= $3) AND ($4::timestamptz IS NULL OR created_at < $4) ORDER BY created_at",
        )
        .bind(org_id)
        .bind(session_id).bind(from).bind(to)
        .fetch_all(self.database().pool())
        .await?)
    }

    pub async fn session_cost_turns(&self, session_id: Uuid) -> Result<Vec<CostTurnRow>> {
        Ok(sqlx::query_as(
            "SELECT turn_no, turn_id, started_at, status FROM session_trace_turns \
             WHERE session_id = $1 ORDER BY turn_no",
        )
        .bind(session_id)
        .fetch_all(self.database().pool())
        .await?)
    }

    /// Turns of `sessions` from the trace index, oldest first, at most
    /// `limit` (the newest when there are more).
    pub async fn run_turns(&self, sessions: &[Uuid], limit: i64) -> Result<Vec<RunTurnRow>> {
        Ok(sqlx::query_as(
            "SELECT * FROM ( \
                SELECT session_id, turn_no, turn_id, started_at, ended_at, status \
                FROM session_trace_turns WHERE session_id = ANY($1) \
                ORDER BY started_at DESC LIMIT $2 \
             ) t ORDER BY started_at",
        )
        .bind(sessions)
        .bind(limit)
        .fetch_all(self.database().pool())
        .await?)
    }

    /// Model spend of `sessions` per turn: the provider-reported cost where
    /// there is one, else the estimate, as the Cost tab counts it.
    pub async fn run_turn_costs(
        &self,
        org_id: i64,
        sessions: &[Uuid],
    ) -> Result<Vec<RunTurnCostRow>> {
        Ok(sqlx::query_as(
            "SELECT session_id, turn_id, \
                    COALESCE(SUM(COALESCE(actual_cost_usd, estimated_cost_usd)), 0)::float8 AS cost_usd \
             FROM llm_generations WHERE org_id = $1 AND session_id = ANY($2) \
             GROUP BY session_id, turn_id",
        )
        .bind(org_id)
        .bind(sessions)
        .fetch_all(self.database().pool())
        .await?)
    }

    /// The origin of each turn's input message: the event `initiator` written by
    /// `execution_metadata` (schedule, agent trigger, channel), falling back to
    /// the message's own `metadata.source`. A person's message has neither.
    pub async fn session_cost_turn_origins(
        &self,
        session_id: Uuid,
    ) -> Result<Vec<CostTurnOriginRow>> {
        Ok(sqlx::query_as(
            "SELECT t.data->>'turn_id' AS turn_id, \
                    COALESCE(m.data->'message'->'metadata'->'everruns_origin'->>'kind', NULLIF(m.metadata->'initiator'->>'type', 'user'), \
                             m.data->'message'->'metadata'->>'source') AS kind, \
                    COALESCE(m.data->'message'->'metadata'->'everruns_origin'->>'source_id', m.metadata->'initiator'->>'schedule_id', \
                             m.metadata->'initiator'->>'trigger_id', \
                             m.metadata->'initiator'->>'channel_id') AS source_id \
             FROM events t \
             JOIN events m ON m.session_id = t.session_id \
                          AND m.event_type = 'input.message' \
                          AND m.data->'message'->>'id' = t.data->>'input_message_id' \
             WHERE t.session_id = $1 AND t.event_type = 'turn.started'",
        )
        .bind(session_id)
        .fetch_all(self.database().pool())
        .await?)
    }

    pub async fn session_cost_tools(&self, session_id: Uuid) -> Result<Vec<CostToolRow>> {
        Ok(sqlx::query_as(
            "SELECT COALESCE(name, 'unknown') AS name, COUNT(*)::BIGINT AS calls, \
                    COUNT(*) FILTER (WHERE status = 'error')::BIGINT AS failed, \
                    COALESCE(SUM(duration_ms), 0)::BIGINT AS duration_ms \
             FROM session_trace_steps WHERE session_id = $1 AND kind = 'tool' \
             GROUP BY 1 ORDER BY calls DESC, name",
        )
        .bind(session_id)
        .fetch_all(self.database().pool())
        .await?)
    }

    pub async fn session_cost_schedules(
        &self,
        org_id: i64,
        session_id: Uuid,
    ) -> Result<Vec<CostScheduleRow>> {
        Ok(sqlx::query_as(
            "SELECT public_id, description, cron_expression, enabled, \
                    deleted_at IS NOT NULL AS deleted \
             FROM session_schedules WHERE org_id = $1 AND session_id = $2",
        )
        .bind(org_id)
        .bind(session_id)
        .fetch_all(self.database().pool())
        .await?)
    }

    pub async fn session_cost_sandboxes(
        &self,
        org_id: i64,
        session_id: Uuid,
    ) -> Result<Vec<CostSandboxRow>> {
        Ok(sqlx::query_as(
            r#"WITH transitions AS (
                SELECT tr.sandbox_id, tr.org_id, tr.generation, tr.state,
                       lead(tr.at) OVER (PARTITION BY tr.sandbox_id ORDER BY tr.at, tr.id) AS next_at
                FROM sandbox_state_transitions tr
                JOIN sandboxes s ON s.id = tr.sandbox_id AND s.org_id = tr.org_id
                WHERE s.org_id = $1 AND s.session_id = $2
            ), unverified AS (
                SELECT DISTINCT sandbox_id FROM transitions
                WHERE state = 'ready' AND next_at IS NOT NULL
                  AND sandbox_runtime_unverified(org_id, sandbox_id, generation, next_at)
            )
            SELECT s.id, s.provider, s.profile_name, s.created_at,
                   s.profile_snapshot->'target'->'options' AS options,
                   u.sandbox_id IS NOT NULL AS runtime_unverified
            FROM sandboxes s LEFT JOIN unverified u ON u.sandbox_id = s.id
            WHERE s.org_id = $1 AND s.session_id = $2 ORDER BY s.created_at"#,
        )
        .bind(org_id)
        .bind(session_id)
        .fetch_all(self.database().pool())
        .await?)
    }

    /// Lifecycle spans of the session's sandboxes, same shape as the fleet timeline.
    pub async fn session_cost_sandbox_transitions(
        &self,
        org_id: i64,
        session_id: Uuid,
    ) -> Result<Vec<SandboxTransitionRow>> {
        Ok(sqlx::query_as(
            r#"
            WITH t AS (
                SELECT tr.sandbox_id, tr.generation, tr.state, tr.at,
                       lead(tr.at) OVER (PARTITION BY tr.sandbox_id ORDER BY tr.at, tr.id) AS next_at
                FROM sandbox_state_transitions tr
                JOIN sandboxes s ON s.id = tr.sandbox_id
                WHERE tr.org_id = $1 AND s.org_id = $1 AND s.session_id = $2
            )
            SELECT sandbox_id, generation, state,
                   at AS start_at,
                   COALESCE(next_at, now()) AS end_at,
                   next_at IS NULL AS current
            FROM t
            ORDER BY sandbox_id, at
            "#,
        )
        .bind(org_id)
        .bind(session_id)
        .fetch_all(self.database().pool())
        .await?)
    }

    /// `tool.completed` payloads of the session's image tools
    /// (`generate_image`, `edit_image`), for their spend. The caller has
    /// checked the session is the org's.
    pub async fn session_image_tool_events(
        &self,
        session_id: Uuid,
    ) -> Result<Vec<serde_json::Value>> {
        let rows: Vec<(serde_json::Value,)> = sqlx::query_as(
            "SELECT data FROM events \
             WHERE session_id = $1 AND event_type = 'tool.completed' \
               AND data->>'tool_name' = ANY($2) \
             ORDER BY sequence",
        )
        .bind(session_id)
        .bind(
            everruns_contracts::runtime::session_spend::IMAGE_TOOLS
                .iter()
                .map(|t| t.to_string())
                .collect::<Vec<_>>(),
        )
        .fetch_all(self.database().pool())
        .await?;
        Ok(rows.into_iter().map(|(data,)| data).collect())
    }

    /// Model calls of the session whose `llm.generation` event is committed
    /// but not yet in `llm_generations` (the usage listener records it a
    /// moment later): `(context turn id, metadata)`, so a spend read in the
    /// middle of a turn sees the turn's own calls. Only events after the last
    /// recorded one are scanned.
    pub async fn session_unrecorded_generations(
        &self,
        session_id: Uuid,
    ) -> Result<Vec<(Option<String>, serde_json::Value)>> {
        let rows: Vec<(Option<String>, serde_json::Value)> = sqlx::query_as(
            "SELECT e.context->>'turn_id', e.data->'metadata' FROM events e \
             WHERE e.session_id = $1 AND e.event_type = 'llm.generation' \
               AND e.sequence > COALESCE((SELECT max(r.sequence) FROM llm_generations g \
                   JOIN events r ON r.id = g.event_id \
                   WHERE g.session_id = $1 AND r.session_id = $1), 0) \
               AND NOT EXISTS (SELECT 1 FROM llm_generations g WHERE g.event_id = e.id) \
             ORDER BY e.sequence",
        )
        .bind(session_id)
        .fetch_all(self.database().pool())
        .await?;
        Ok(rows)
    }

    /// Subagent sessions `session_id` started.
    pub async fn session_child_ids(&self, org_id: i64, session_id: Uuid) -> Result<Vec<Uuid>> {
        let rows: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM sessions WHERE org_id = $1 AND parent_session_id = $2 \
             ORDER BY created_at",
        )
        .bind(org_id)
        .bind(session_id)
        .fetch_all(self.database().pool())
        .await?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }
}
