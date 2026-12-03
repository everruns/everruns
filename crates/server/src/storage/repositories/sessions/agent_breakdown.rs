//! Agent Stats split by agent: the runs an agent started (who worked in them)
//! and the agent's own sessions (who started their run).
//!
//! A run is a top-level session and every session whose `root_session_id`
//! points at it (`run.rs`). Every session belongs to exactly one group, so the
//! groups add up to the whole and nothing is counted twice. Design:
//! `knowledge/ui/agent-stats.md`.
//!
//! With no `since` the totals read the session counters, so all-time numbers
//! match `session_aggregate_stats` exactly. With a period they read the
//! activity inside it: generations for tokens and cost, `turn.started` for
//! executions, and a session counts when it was created or active then.
use super::*;
use sqlx::FromRow;

/// Kinds of tasks that start another session: one per hand-off.
const HANDOFF_TASK_KINDS: &str = "'subagent', 'session', 'agent_handoff', 'assignment'";

/// Which split of an agent's sessions to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentBreakdownScope {
    /// Every session in runs this agent started, grouped by the agent that
    /// ran it: `self` (the run's first session), `copies` (this agent again,
    /// started inside its own run) and `agent` (another agent).
    Runs,
    /// This agent's own sessions, grouped by who started their run: `direct`
    /// (its own runs) and `agent` (a run another agent started).
    StartedBy,
}

impl AgentBreakdownScope {
    /// The `scoped` CTE: the sessions in scope with their `grp_kind` and
    /// `grp_agent`. Static SQL only; caller values are bound as $1/$2.
    fn scoped_cte(self) -> &'static str {
        match self {
            Self::Runs => {
                r#"scoped AS (
                    SELECT s.id, s.status, s.created_at, s.updated_at, s.started_at, s.finished_at,
                           s.total_input_tokens, s.total_output_tokens, s.total_cache_read_tokens,
                           s.total_cache_creation_tokens, s.total_actual_cost_usd,
                           s.total_estimated_cost_usd, s.total_cost_usd,
                           CASE WHEN s.agent_id IS NOT DISTINCT FROM $2::uuid AND s.id = s.root_session_id THEN 'self'
                                WHEN s.agent_id IS NOT DISTINCT FROM $2::uuid THEN 'copies'
                                ELSE 'agent' END AS grp_kind,
                           CASE WHEN s.agent_id IS NOT DISTINCT FROM $2::uuid THEN NULL ELSE s.agent_id END AS grp_agent
                    FROM sessions s
                    WHERE s.org_id = $1
                      AND s.root_session_id IN (
                          SELECT r.id FROM sessions r
                          WHERE r.org_id = $1 AND r.agent_id = $2::uuid AND r.id = r.root_session_id
                      )
                )"#
            }
            Self::StartedBy => {
                r#"scoped AS (
                    SELECT s.id, s.status, s.created_at, s.updated_at, s.started_at, s.finished_at,
                           s.total_input_tokens, s.total_output_tokens, s.total_cache_read_tokens,
                           s.total_cache_creation_tokens, s.total_actual_cost_usd,
                           s.total_estimated_cost_usd, s.total_cost_usd,
                           CASE WHEN r.id IS NULL OR s.id = r.id OR r.agent_id IS NOT DISTINCT FROM $2::uuid
                                THEN 'direct' ELSE 'agent' END AS grp_kind,
                           CASE WHEN r.id IS NULL OR s.id = r.id OR r.agent_id IS NOT DISTINCT FROM $2::uuid
                                THEN NULL ELSE r.agent_id END AS grp_agent
                    FROM sessions s
                    LEFT JOIN sessions r ON r.id = s.root_session_id AND r.org_id = s.org_id
                    WHERE s.org_id = $1 AND s.agent_id = $2::uuid
                )"#
            }
        }
    }
}

/// One group's totals, shaped like `SessionAggregateStatsRow`.
#[derive(Debug, Clone, FromRow)]
pub struct AgentBreakdownGroupRow {
    #[sqlx(json)]
    pub cost_sources: Vec<crate::storage::costs::RecordedCostSourceRow>,
    pub sandbox_cost_usd: f64,
    pub unpriced_sandbox_records: i64,
    pub grp_kind: String,
    pub grp_agent: Option<Uuid>,
    #[sqlx(flatten)]
    pub stats: SessionAggregateStatsRow,
}

/// One group's activity on one day, in the caller's time zone.
#[derive(Debug, Clone, FromRow)]
pub struct AgentBreakdownDayRow {
    pub grp_kind: String,
    pub grp_agent: Option<Uuid>,
    pub day: chrono::NaiveDate,
    pub executions: i64,
    pub tokens: i64,
    pub cost_usd: f64,
    pub sessions: i64,
}

/// Hand-offs started from sessions in scope, by outcome.
#[derive(Debug, Clone, Default, FromRow)]
pub struct AgentHandoffCountsRow {
    pub finished: i64,
    pub not_finished: i64,
    pub open: i64,
}

/// Name and ownership of an agent that appears in a breakdown.
#[derive(Debug, Clone, FromRow)]
pub struct AgentBreakdownNameRow {
    pub id: Uuid,
    pub name: String,
    pub owner_agent_id: Option<Uuid>,
    pub archived: bool,
}

impl Database {
    /// Totals per group for `scope`. `since` limits to activity at or after it.
    pub async fn agent_breakdown_groups(
        &self,
        org_id: i64,
        agent_id: AgentId,
        scope: AgentBreakdownScope,
        since: Option<DateTime<Utc>>,
    ) -> Result<Vec<AgentBreakdownGroupRow>> {
        let sql = format!(
            r#"
            WITH {scoped},
            gen AS (
                SELECT g.session_id,
                       SUM(g.input_tokens) AS it, SUM(g.output_tokens) AS ot,
                       SUM(g.cache_read_tokens) AS cr, SUM(g.cache_creation_tokens) AS cc,
                       SUM(g.actual_cost_usd) AS ac, SUM(g.estimated_cost_usd) AS ec,
                       SUM(COALESCE(g.actual_cost_usd, g.estimated_cost_usd)) AS c
                FROM llm_generations g
                INNER JOIN scoped s ON s.id = g.session_id
                WHERE $3::timestamptz IS NOT NULL AND g.created_at >= $3
                GROUP BY g.session_id
            ),
            turns AS (
                SELECT e.session_id, COUNT(*) AS n, MAX(e.ts) AS last_ts
                FROM events e
                INNER JOIN scoped s ON s.id = e.session_id
                WHERE e.event_type = 'turn.started'
                  AND ($3::timestamptz IS NULL OR e.ts >= $3)
                GROUP BY e.session_id
            ),
            cost_rows AS (
                SELECT s.id AS session_id, s.grp_kind, s.grp_agent, j.kind,
                       jsonb_build_array(j.kind, CASE WHEN j.metadata->>'source_key' = 'data_plane'
                           THEN 'provider:' || COALESCE(j.metadata->>'provider', 'unknown')
                           ELSE COALESCE(j.metadata->>'source_key', j.metadata->>'source_label', j.kind) END)::text AS key,
                       COALESCE(NULLIF(j.metadata->>'source_label', 'Data plane'),
                           j.metadata->>'provider', replace(j.kind, '_', ' ')) AS label,
                       f.amount, f.basis, f.unpriced
                FROM usage_cost_facts($1, COALESCE($3, '-infinity'), 'infinity', NULL, ARRAY(SELECT id FROM scoped)) f
                JOIN usage_journal j ON j.id = f.journal_id AND j.org_id = $1
                JOIN usage_ledger original ON original.journal_id = j.id AND original.org_id = $1
                    AND original.budget_id IS NULL AND original.currency = 'usd' AND original.meter_source = 'cost'
                JOIN scoped s ON s.id = COALESCE(j.session_id, original.session_id)
            ),
            sandbox AS (
                SELECT session_id, SUM(amount) AS cost, COUNT(*) FILTER (WHERE unpriced) AS unpriced
                FROM cost_rows WHERE kind = 'sandbox_time' GROUP BY session_id
            ),
            cost_sessions AS (SELECT DISTINCT session_id FROM cost_rows),
            source_totals AS (
                SELECT grp_kind, grp_agent, key, MAX(label) AS label, kind,
                       COALESCE(SUM(amount), 0)::float8 AS cost_usd,
                       COUNT(*) FILTER (WHERE unpriced) AS unpriced_records, COUNT(*) AS records,
                       CASE WHEN COUNT(DISTINCT basis) = 1 THEN MAX(basis) ELSE 'mixed' END AS basis
                FROM cost_rows GROUP BY grp_kind, grp_agent, key, kind
            ),
            ranked_sources AS (
                SELECT source_totals.*, row_number() OVER (
                    PARTITION BY grp_kind, grp_agent ORDER BY cost_usd DESC, key
                ) AS position FROM source_totals
            ),
            bounded_sources AS (
                SELECT grp_kind, grp_agent, key, label, kind, cost_usd, unpriced_records, records, basis
                FROM ranked_sources WHERE position <= 100
                UNION ALL
                SELECT grp_kind, grp_agent, 'aggregate:other', 'Other recorded sources', 'other',
                       SUM(cost_usd)::float8, SUM(unpriced_records)::bigint, SUM(records)::bigint, 'mixed'
                FROM ranked_sources WHERE position > 100 GROUP BY grp_kind, grp_agent
            ),
            sources AS (
                SELECT grp_kind, grp_agent,
                       jsonb_agg(jsonb_build_object('key', key, 'label', label, 'kind', kind,
                           'cost_usd', cost_usd, 'unpriced_records', unpriced_records,
                           'records', records, 'basis', basis) ORDER BY cost_usd DESC, key) AS cost_sources
                FROM bounded_sources GROUP BY grp_kind, grp_agent
            ),
            per_session AS (
                SELECT s.grp_kind, s.grp_agent, s.status, s.created_at, t.last_ts,
                       COALESCE(sb.cost, 0) AS sandbox_cost, COALESCE(sb.unpriced, 0) AS sandbox_unpriced,
                       COALESCE(t.n, 0) AS n,
                       GREATEST((EXTRACT(EPOCH FROM (COALESCE(s.finished_at, s.updated_at) - COALESCE(s.started_at, s.created_at))) * 1000)::bigint, 0) AS dur,
                       CASE WHEN $3::timestamptz IS NULL THEN s.total_input_tokens ELSE COALESCE(g.it, 0) END AS it,
                       CASE WHEN $3::timestamptz IS NULL THEN s.total_output_tokens ELSE COALESCE(g.ot, 0) END AS ot,
                       CASE WHEN $3::timestamptz IS NULL THEN s.total_cache_read_tokens ELSE COALESCE(g.cr, 0) END AS cr,
                       CASE WHEN $3::timestamptz IS NULL THEN s.total_cache_creation_tokens ELSE COALESCE(g.cc, 0) END AS cc,
                       CASE WHEN $3::timestamptz IS NULL THEN s.total_actual_cost_usd ELSE COALESCE(g.ac, 0) END AS ac,
                       CASE WHEN $3::timestamptz IS NULL THEN s.total_estimated_cost_usd ELSE COALESCE(g.ec, 0) END AS ec,
                       CASE WHEN $3::timestamptz IS NULL THEN s.total_cost_usd ELSE COALESCE(g.c, 0) END AS c
                FROM scoped s
                LEFT JOIN turns t ON t.session_id = s.id
                LEFT JOIN gen g ON g.session_id = s.id
                LEFT JOIN sandbox sb ON sb.session_id = s.id
                LEFT JOIN cost_sessions cs ON cs.session_id = s.id
                WHERE $3::timestamptz IS NULL
                   OR s.created_at >= $3
                   OR t.session_id IS NOT NULL
                   OR g.session_id IS NOT NULL
                   OR cs.session_id IS NOT NULL
            ), totals AS (
            SELECT grp_kind, grp_agent,
                   COALESCE(SUM(sandbox_cost), 0)::float8 AS sandbox_cost_usd,
                   COALESCE(SUM(sandbox_unpriced), 0)::bigint AS unpriced_sandbox_records,
                   COUNT(*)::bigint AS session_count,
                   COUNT(*) FILTER (WHERE status = 'active')::bigint AS active_session_count,
                   COUNT(*) FILTER (WHERE status = 'idle')::bigint AS idle_session_count,
                   COUNT(*) FILTER (WHERE status = 'started')::bigint AS started_session_count,
                   COUNT(*) FILTER (
                       WHERE status IN ('waiting_for_tool_results', 'resolving_tool_results')
                   )::bigint AS waiting_for_tool_results_session_count,
                   COALESCE(SUM(n), 0)::bigint AS execution_count,
                   COALESCE(SUM(dur), 0)::bigint AS total_session_duration_ms,
                   COALESCE(SUM(it), 0)::bigint AS total_input_tokens,
                   COALESCE(SUM(ot), 0)::bigint AS total_output_tokens,
                   COALESCE(SUM(cr), 0)::bigint AS total_cache_read_tokens,
                   COALESCE(SUM(cc), 0)::bigint AS total_cache_creation_tokens,
                   COALESCE(SUM(ac), 0)::double precision AS total_actual_cost_usd,
                   COALESCE(SUM(ec), 0)::double precision AS total_estimated_cost_usd,
                   COALESCE(SUM(c), 0)::double precision AS total_cost_usd,
                   MIN(created_at) AS first_session_at,
                   MAX(created_at) AS last_session_at,
                   MAX(last_ts) AS last_execution_at
            FROM per_session
            GROUP BY grp_kind, grp_agent
            )
            SELECT totals.*, COALESCE(sources.cost_sources, '[]'::jsonb) AS cost_sources
            FROM totals LEFT JOIN sources ON sources.grp_kind = totals.grp_kind
                AND sources.grp_agent IS NOT DISTINCT FROM totals.grp_agent
            ORDER BY total_cost_usd DESC
            "#,
            scoped = scope.scoped_cte(),
        );
        // Only static SQL is interpolated; org, agent and since are bound.
        let rows = sqlx::query_as::<_, AgentBreakdownGroupRow>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(org_id)
            .bind(agent_id.uuid())
            .bind(since)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows)
    }

    /// Activity per group per day from `since`, days cut in `time_zone` (an
    /// IANA name the caller has validated).
    pub async fn agent_breakdown_daily(
        &self,
        org_id: i64,
        agent_id: AgentId,
        scope: AgentBreakdownScope,
        since: DateTime<Utc>,
        time_zone: &str,
    ) -> Result<Vec<AgentBreakdownDayRow>> {
        let sql = format!(
            r#"
            WITH {scoped},
            activity AS (
                SELECT s.grp_kind, s.grp_agent, (e.ts AT TIME ZONE $4)::date AS day,
                       1::bigint AS executions, 0::bigint AS tokens,
                       0::double precision AS cost_usd, 0::bigint AS sessions
                FROM events e
                INNER JOIN scoped s ON s.id = e.session_id
                WHERE e.event_type = 'turn.started' AND e.ts >= $3
                UNION ALL
                SELECT s.grp_kind, s.grp_agent, (g.created_at AT TIME ZONE $4)::date,
                       0, g.input_tokens + g.output_tokens + g.cache_read_tokens + g.cache_creation_tokens,
                       0::double precision, 0
                FROM llm_generations g
                INNER JOIN scoped s ON s.id = g.session_id
                WHERE g.created_at >= $3
                UNION ALL
                SELECT s.grp_kind, s.grp_agent, (f.at AT TIME ZONE $4)::date,
                       0, 0, COALESCE(f.amount, 0), 0
                FROM usage_cost_facts($1, $3, 'infinity', NULL, ARRAY(SELECT id FROM scoped)) f
                JOIN usage_journal j ON j.id = f.journal_id AND j.org_id = $1
                JOIN usage_ledger original ON original.journal_id = j.id AND original.org_id = $1
                    AND original.budget_id IS NULL AND original.currency = 'usd' AND original.meter_source = 'cost'
                JOIN scoped s ON s.id = COALESCE(j.session_id, original.session_id)
                UNION ALL
                SELECT s.grp_kind, s.grp_agent, (s.created_at AT TIME ZONE $4)::date, 0, 0, 0, 1
                FROM scoped s
                WHERE s.created_at >= $3
            )
            SELECT grp_kind, grp_agent, day,
                   SUM(executions)::bigint AS executions,
                   SUM(tokens)::bigint AS tokens,
                   SUM(cost_usd)::double precision AS cost_usd,
                   SUM(sessions)::bigint AS sessions
            FROM activity
            GROUP BY grp_kind, grp_agent, day
            ORDER BY day
            "#,
            scoped = scope.scoped_cte(),
        );
        // Only static SQL is interpolated; every value is bound.
        let rows = sqlx::query_as::<_, AgentBreakdownDayRow>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(org_id)
            .bind(agent_id.uuid())
            .bind(since)
            .bind(time_zone)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows)
    }

    /// Hand-offs started inside runs this agent started, by outcome.
    pub async fn agent_breakdown_handoffs(
        &self,
        org_id: i64,
        agent_id: AgentId,
        since: Option<DateTime<Utc>>,
    ) -> Result<AgentHandoffCountsRow> {
        let sql = format!(
            r#"
            WITH {scoped}
            SELECT
                COUNT(*) FILTER (WHERE t.state = 'succeeded')::bigint AS finished,
                COUNT(*) FILTER (WHERE t.state IN ('failed', 'canceled'))::bigint AS not_finished,
                COUNT(*) FILTER (WHERE t.state IN ('queued', 'running', 'awaiting_input'))::bigint AS open
            FROM session_tasks t
            INNER JOIN scoped s ON s.id = t.session_id
            WHERE t.kind IN ({HANDOFF_TASK_KINDS})
              AND ($3::timestamptz IS NULL OR t.created_at >= $3)
            "#,
            scoped = AgentBreakdownScope::Runs.scoped_cte(),
        );
        // Only static SQL is interpolated; every value is bound.
        let row = sqlx::query_as::<_, AgentHandoffCountsRow>(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(org_id)
            .bind(agent_id.uuid())
            .bind(since)
            .fetch_one(&self.pool)
            .await?;
        Ok(row)
    }

    /// Names of the agents a breakdown mentions, archived ones included so
    /// past work keeps its name.
    pub async fn agent_breakdown_names(
        &self,
        org_id: i64,
        ids: &[Uuid],
    ) -> Result<Vec<AgentBreakdownNameRow>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query_as::<_, AgentBreakdownNameRow>(
            r#"
            SELECT id, COALESCE(NULLIF(display_name, ''), name) AS name, owner_agent_id,
                   (archived_at IS NOT NULL OR deleted_at IS NOT NULL) AS archived
            FROM agents
            WHERE org_id = $1 AND id = ANY($2)
            "#,
        )
        .bind(org_id)
        .bind(ids)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }
}
