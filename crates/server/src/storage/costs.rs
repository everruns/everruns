//! Org costs: the price list (`cost_rates`), cost postings on `usage_ledger`
//! (rows with no budget), usage policy approvals and notices, the org's
//! timezone, and the sandbox-time meter's source query.
//! See knowledge/security/budgeting.md.
//!
//! Decision: these read and write PostgreSQL directly, like
//! `background_limits`, because costs are a server concern with no embedded
//! or in-memory counterpart (the embedded host keeps no usage ledger).
//! Queries use the transaction-aware pool: financial commands must reuse
//! their current connection for journal, cost, policy and timezone operations.
use super::StorageBackend;
use anyhow::Result;
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// One row of an org's price list.
#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct CostRateRow {
    pub id: Uuid,
    pub org_id: i64,
    pub meter: String,
    #[sqlx(rename = "match")]
    pub match_: serde_json::Value,
    pub unit_price_usd: Option<f64>,
    pub list_price_multiplier: Option<f64>,
    pub unit: String,
    pub effective_from: DateTime<Utc>,
    pub retired: bool,
    pub reason: Option<String>,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

/// Input for a new price list row.
#[derive(Debug, Clone)]
pub struct CreateCostRateRow {
    pub org_id: i64,
    pub meter: String,
    pub match_: serde_json::Value,
    pub unit_price_usd: Option<f64>,
    pub list_price_multiplier: Option<f64>,
    pub unit: String,
    pub effective_from: DateTime<Utc>,
    pub retired: bool,
    pub reason: Option<String>,
    pub created_by: Option<Uuid>,
}

const RATE_COLUMNS: &str = "id, org_id, meter, match, unit_price_usd, list_price_multiplier, \
    unit, effective_from, retired, reason, created_by, created_at";

/// Spend of one agent within runs led by another agent.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RunsWithAgentsCostRow {
    /// Public id of the agent of the runs' first session.
    pub lead_id: String,
    pub lead_name: Option<String>,
    /// Public id of the agent that spent it; `None` for usage with no agent.
    pub agent_id: Option<String>,
    pub agent_name: Option<String>,
    /// The spending agent was created as part of the lead.
    pub created_here: Option<bool>,
    /// Runs the lead started that used other agents, with usage in the window.
    pub lead_runs: i64,
    pub cost_usd: f64,
}

/// One aggregated line of the costs summary.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CostSummaryRow {
    pub key: Option<String>,
    pub label: Option<String>,
    pub basis: Option<String>,
    pub amount_usd: f64,
    pub unpriced: i64,
    pub records: i64,
    pub quantity: f64,
}

/// One recorded cost source in a session group. New meters need no new Stats column.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RecordedCostSourceRow {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub cost_usd: f64,
    pub unpriced_records: i64,
    pub records: i64,
    pub basis: String,
}

/// A closed span of a sandbox running, not yet in the usage record.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SandboxSpanRow {
    /// What the usage record names it by: `sandbox_span` and its transition,
    /// or `sandbox_lease` and the lease of a box a data plane ran.
    pub source_type: String,
    pub source_id: String,
    pub org_id: i64,
    pub sandbox_id: Uuid,
    pub session_id: Option<Uuid>,
    pub agent_id: Option<Uuid>,
    pub provider: String,
    pub profile_name: Option<String>,
    /// The pinned profile's `target.options`, for the list price.
    pub options: Option<serde_json::Value>,
    pub start_at: DateTime<Utc>,
    pub end_at: DateTime<Utc>,
    /// The closure observes a stop without proving when the provider stopped.
    pub runtime_unverified: bool,
}

/// Filters apply to usage facts before grouping, never to budget debits.
#[derive(Debug, Default, Clone)]
pub struct CostFilter {
    pub agent_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub source: Option<String>,
    pub started_by: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct CostBreakdownRow {
    pub dimensions: serde_json::Value,
    pub cost_usd: f64,
    pub unpriced_records: i64,
    pub records: i64,
}

impl StorageBackend {
    // ------------------------------------------------------------------
    // Price list
    // ------------------------------------------------------------------

    /// Every row of the org's price list, newest first (history included).
    pub async fn list_cost_rates(&self, org_id: i64) -> Result<Vec<CostRateRow>> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {RATE_COLUMNS} FROM cost_rates WHERE org_id = $1 \
             ORDER BY effective_from DESC, created_at DESC"
        )))
        .bind(org_id)
        .fetch_all(self.database().tx_pool())
        .await?)
    }

    /// Rates in force for `meter` at `at`: per distinct match, the latest row
    /// that started by then, unless that row retires the match.
    pub async fn effective_cost_rates(
        &self,
        org_id: i64,
        meter: &str,
        at: DateTime<Utc>,
    ) -> Result<Vec<CostRateRow>> {
        let rows: Vec<CostRateRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT DISTINCT ON (match) {RATE_COLUMNS} FROM cost_rates \
             WHERE org_id = $1 AND meter = $2 AND effective_from <= $3 \
             ORDER BY match, effective_from DESC, created_at DESC"
        )))
        .bind(org_id)
        .bind(meter)
        .bind(at)
        .fetch_all(self.database().tx_pool())
        .await?;
        Ok(rows.into_iter().filter(|row| !row.retired).collect())
    }

    pub async fn create_cost_rate(&self, input: CreateCostRateRow) -> Result<CostRateRow> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "INSERT INTO cost_rates (org_id, meter, match, unit_price_usd, list_price_multiplier, \
             unit, effective_from, retired, reason, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING {RATE_COLUMNS}"
        )))
        .bind(input.org_id)
        .bind(&input.meter)
        .bind(&input.match_)
        .bind(input.unit_price_usd)
        .bind(input.list_price_multiplier)
        .bind(&input.unit)
        .bind(input.effective_from)
        .bind(input.retired)
        .bind(input.reason.as_deref())
        .bind(input.created_by)
        .fetch_one(self.database().tx_pool())
        .await?)
    }

    pub async fn get_cost_rate(&self, org_id: i64, id: Uuid) -> Result<Option<CostRateRow>> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {RATE_COLUMNS} FROM cost_rates WHERE org_id = $1 AND id = $2"
        )))
        .bind(org_id)
        .bind(id)
        .fetch_optional(self.database().tx_pool())
        .await?)
    }

    // ------------------------------------------------------------------
    // Cost postings
    // ------------------------------------------------------------------

    /// The journal row a host's charge refers to, by the source the journal
    /// was written under (`llm_generation` + event id, `sandbox_span` + id).
    pub async fn usage_journal_by_source(
        &self,
        org_id: i64,
        source_type: &str,
        source_id: &str,
    ) -> Result<Option<super::UsageJournalRow>> {
        Ok(sqlx::query_as(
            "SELECT id, org_id, kind, source_type, source_id, event_id, session_id, turn_id, \
                    user_id, principal_id, agent_id, harness_id, measures, metadata, created_at \
             FROM usage_journal WHERE org_id = $1 AND source_type = $2 AND source_id = $3",
        )
        .bind(org_id)
        .bind(source_type)
        .bind(source_id)
        .fetch_optional(self.database().tx_pool())
        .await?)
    }

    /// Sum of the cost postings on one journal row, and whether a host
    /// already reported its charge.
    pub async fn journal_cost(&self, journal_id: Uuid) -> Result<(Option<f64>, bool)> {
        let row: (Option<f64>, Option<i64>, Option<i64>) = sqlx::query_as(
            "SELECT SUM(amount) FILTER (WHERE basis IS DISTINCT FROM 'unpriced'), \
                    COUNT(*) FILTER (WHERE meter_source = 'cost_host'), \
                    COUNT(*) FILTER (WHERE meter_source = 'cost_invalidated') \
             FROM usage_ledger WHERE journal_id = $1 AND budget_id IS NULL",
        )
        .bind(journal_id)
        .fetch_one(self.database().tx_pool())
        .await?;
        let priced = row.0.is_some() && (row.1.unwrap_or(0) > 0 || row.2.unwrap_or(0) == 0);
        Ok((
            if priced {
                Some(row.0.unwrap_or(0.0))
            } else {
                None
            },
            row.1.unwrap_or(0) > 0,
        ))
    }

    /// Org cost grouped by one dimension over `[from, to)`. `dimension` is
    /// one of `basis`, `agent`, `user`, `source`, `day`, `started_by`.
    pub async fn cost_summary(
        &self,
        org_id: i64,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        dimension: &str,
        timezone: &str,
    ) -> Result<Vec<CostSummaryRow>> {
        self.cost_summary_filtered(
            org_id,
            from,
            to,
            dimension,
            timezone,
            &CostFilter::default(),
        )
        .await
    }

    pub async fn cost_summary_filtered(
        &self,
        org_id: i64,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        dimension: &str,
        timezone: &str,
        filter: &CostFilter,
    ) -> Result<Vec<CostSummaryRow>> {
        // Decision: one query shape with the grouping key chosen from a fixed
        // list, so no caller text reaches the SQL.
        let (key, label) = match dimension {
            "basis" => ("per.basis", "per.basis"),
            "agent" => ("a.public_id", "a.name"),
            "session" => (
                "'session_' || replace(per.session_id::text, '-', '')",
                "'session_' || replace(per.session_id::text, '-', '')",
            ),
            "user" => ("per.user_id::text", "u.name"),
            "source" => (
                "COALESCE(j.metadata->>'source_key', j.kind)",
                "COALESCE(j.metadata->>'source_label', j.kind)",
            ),
            "day" => (
                "to_char(per.at AT TIME ZONE $4::text, 'YYYY-MM-DD')",
                "to_char(per.at AT TIME ZONE $4::text, 'YYYY-MM-DD')",
            ),
            "started_by" => (
                "COALESCE(j.metadata->>'started_by', 'unknown')",
                "COALESCE(j.metadata->>'started_by', 'unknown')",
            ),
            other => anyhow::bail!("unknown cost dimension {other}"),
        };
        // Per journal row first: a host's correction (`cost_host`) makes the
        // whole usage "billed by host", not just the difference it posted.
        let sql = format!(
            r#"
            WITH per AS (
                SELECT * FROM usage_cost_facts($1, $2, $3, NULL, CASE WHEN $6::uuid IS NULL THEN NULL ELSE ARRAY[$6::uuid] END, $5) WHERE $4::text IS NOT NULL
            )
            SELECT {key} AS key,
                   MAX({label}) AS label,
                   CASE WHEN COUNT(DISTINCT per.basis) = 1 THEN MAX(per.basis) ELSE 'mixed' END AS basis,
                   COALESCE(SUM(per.amount), 0)::float8 AS amount_usd,
                   COUNT(*) FILTER (WHERE per.unpriced) AS unpriced,
                   COUNT(*) AS records,
                   COALESCE(SUM((j.measures->>'quantity')::float8), 0)::float8 AS quantity
            FROM per
            JOIN usage_journal j ON j.id = per.journal_id
            LEFT JOIN agents a ON a.id = per.agent_id AND a.org_id = $1
            LEFT JOIN users u ON u.id = per.user_id
            WHERE ($5::uuid IS NULL OR per.agent_id=$5)
              AND ($6::uuid IS NULL OR per.session_id=$6)
              AND ($7::text IS NULL OR COALESCE(j.metadata->>'source_key',j.kind)=$7)
              AND ($8::text IS NULL OR COALESCE(j.metadata->>'started_by','unknown')=$8)
            GROUP BY 1
            ORDER BY amount_usd DESC NULLS LAST
            LIMIT 200
            "#
        );
        // Only fixed fragments are formatted in: the dimension picks from a closed list.
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(org_id)
            .bind(from)
            .bind(to)
            .bind(timezone)
            .bind(filter.agent_id)
            .bind(filter.session_id)
            .bind(&filter.source)
            .bind(&filter.started_by)
            .fetch_all(self.database().tx_pool())
            .await?)
    }

    /// Cost over `[from, to)` of runs where an agent handed work to other
    /// agents, by the agent of the run's first session (the lead) and the
    /// agent that spent it. Each usage record counts once, under the run its
    /// session belongs to, so the rows add up to that spend and no more. A
    /// run counts when a session other than the first belongs to it.
    pub async fn runs_with_agents_cost(
        &self,
        org_id: i64,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<RunsWithAgentsCostRow>> {
        self.runs_with_agents_cost_filtered(org_id, from, to, &CostFilter::default())
            .await
    }

    pub async fn runs_with_agents_cost_filtered(
        &self,
        org_id: i64,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        filter: &CostFilter,
    ) -> Result<Vec<RunsWithAgentsCostRow>> {
        Ok(sqlx::query_as(
            r#"
            WITH per AS (
                SELECT * FROM usage_cost_facts($1, $2, $3, NULL, CASE WHEN $5::uuid IS NULL THEN NULL ELSE ARRAY[$5::uuid] END, $4)
            ),
            spent AS (
                SELECT COALESCE(s.root_session_id, s.id) AS root, per.agent_id, per.amount
                FROM per
                JOIN usage_journal j ON j.id = per.journal_id
                JOIN sessions s ON s.id = per.session_id AND s.org_id = $1
                WHERE ($4::uuid IS NULL OR per.agent_id=$4)
                  AND ($5::uuid IS NULL OR per.session_id=$5)
                  AND ($6::text IS NULL OR COALESCE(j.metadata->>'source_key',j.kind)=$6)
                  AND ($7::text IS NULL OR COALESCE(j.metadata->>'started_by','unknown')=$7)
            ),
            runs AS (
                SELECT DISTINCT spent.root
                FROM spent
                WHERE EXISTS (
                    SELECT 1 FROM sessions c
                    WHERE c.org_id = $1 AND c.root_session_id = spent.root AND c.id <> spent.root
                )
            ),
            lead_runs AS (
                SELECT r.agent_id, COUNT(*) AS runs
                FROM runs JOIN sessions r ON r.id = runs.root
                GROUP BY r.agent_id
            )
            SELECT lead.public_id AS lead_id,
                   MAX(COALESCE(lead.display_name, lead.name)) AS lead_name,
                   a.public_id AS agent_id,
                   MAX(COALESCE(a.display_name, a.name)) AS agent_name,
                   bool_or(a.owner_agent_id IS NOT NULL AND a.owner_agent_id = lead.id) AS created_here,
                   MAX(lead_runs.runs) AS lead_runs,
                   COALESCE(SUM(spent.amount), 0)::float8 AS cost_usd
            FROM spent
            JOIN runs ON runs.root = spent.root
            JOIN sessions r ON r.id = spent.root
            JOIN agents lead ON lead.id = r.agent_id
            JOIN lead_runs ON lead_runs.agent_id = r.agent_id
            LEFT JOIN agents a ON a.id = spent.agent_id
            GROUP BY lead.public_id, a.public_id
            ORDER BY cost_usd DESC
            LIMIT 500
            "#,
        )
        .bind(org_id)
        .bind(from)
        .bind(to)
        .bind(filter.agent_id).bind(filter.session_id).bind(&filter.source).bind(&filter.started_by)
        .fetch_all(self.database().tx_pool())
        .await?)
    }

    /// Corrected recorded cost since `from`. Feed journals can omit the resolved
    /// agent; filter the original posting's scope before aggregating corrections.
    pub async fn agent_cost_since(
        &self,
        org_id: i64,
        agent_id: Uuid,
        from: DateTime<Utc>,
    ) -> Result<(f64, i64)> {
        let row: (Option<f64>, Option<i64>) = sqlx::query_as(
            "SELECT SUM(per.amount), COUNT(*) FILTER (WHERE per.unpriced) \
             FROM usage_cost_facts($1, $3, 'infinity', NULL, NULL, $2) per",
        )
        .bind(org_id)
        .bind(agent_id)
        .bind(from)
        .fetch_one(self.database().tx_pool())
        .await?;
        Ok((row.0.unwrap_or(0.0), row.1.unwrap_or(0)))
    }

    // ------------------------------------------------------------------
    // Usage policy approvals and notices
    // ------------------------------------------------------------------

    pub async fn create_usage_policy_approval(
        &self,
        org_id: i64,
        budget_id: Uuid,
        session_id: Uuid,
        approved_by: Option<Uuid>,
        window_started_at: Option<DateTime<Utc>>,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO usage_policy_approvals (org_id, budget_id, session_id, approved_by, window_started_at) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(org_id)
        .bind(budget_id)
        .bind(session_id)
        .bind(approved_by)
        .bind(window_started_at)
        .execute(self.database().tx_pool())
        .await?;
        Ok(())
    }

    /// Whether a person let this session past the policy's ask step in the
    /// policy's current window.
    pub async fn usage_policy_approved(
        &self,
        budget_id: Uuid,
        session_id: Uuid,
        window_started_at: Option<DateTime<Utc>>,
    ) -> Result<bool> {
        let found: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM usage_policy_approvals WHERE budget_id = $1 AND session_id = $2 \
             AND window_started_at IS NOT DISTINCT FROM $3 LIMIT 1",
        )
        .bind(budget_id)
        .bind(session_id)
        .bind(window_started_at)
        .fetch_optional(self.database().tx_pool())
        .await?;
        Ok(found.is_some())
    }

    /// Record that a notify step fired for this window. `true` the first time.
    pub async fn claim_usage_policy_notice(
        &self,
        budget_id: Uuid,
        step_at: f64,
        window_started_at: DateTime<Utc>,
    ) -> Result<bool> {
        let result = sqlx::query(
            "INSERT INTO usage_policy_notices (budget_id, step_at, window_started_at) \
             VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(budget_id)
        .bind(step_at)
        .bind(window_started_at)
        .execute(self.database().tx_pool())
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Spend debited to `budget_id` since `since` (a rate rule's window).
    pub async fn usage_ledger_sum_since(
        &self,
        budget_id: Uuid,
        since: DateTime<Utc>,
    ) -> Result<f64> {
        let total: Option<f64> = sqlx::query_scalar(
            "SELECT SUM(amount) FROM usage_ledger WHERE budget_id = $1 AND created_at >= $2",
        )
        .bind(budget_id)
        .bind(since)
        .fetch_one(self.database().tx_pool())
        .await?;
        Ok(total.unwrap_or(0.0))
    }

    /// Record a rate-rule mark (`steer` given, or ask `approved`) for one
    /// session and window bucket. `true` the first time.
    pub async fn claim_usage_rate_mark(
        &self,
        budget_id: Uuid,
        rule_index: i16,
        session_id: Uuid,
        bucket_start: DateTime<Utc>,
        kind: &str,
    ) -> Result<bool> {
        let result = sqlx::query(
            "INSERT INTO usage_rate_marks (budget_id, rule_index, session_id, bucket_start, kind) \
             VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
        )
        .bind(budget_id)
        .bind(rule_index)
        .bind(session_id)
        .bind(bucket_start)
        .bind(kind)
        .execute(self.database().tx_pool())
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Whether one of `sessions` holds a rate-rule mark of `kind` for the
    /// bucket.
    pub async fn usage_rate_marked(
        &self,
        budget_id: Uuid,
        rule_index: i16,
        sessions: &[Uuid],
        bucket_start: DateTime<Utc>,
        kind: &str,
    ) -> Result<bool> {
        let found: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM usage_rate_marks WHERE budget_id = $1 AND rule_index = $2 \
             AND session_id = ANY($3) AND bucket_start = $4 AND kind = $5 LIMIT 1",
        )
        .bind(budget_id)
        .bind(rule_index)
        .bind(sessions)
        .bind(bucket_start)
        .bind(kind)
        .fetch_optional(self.database().tx_pool())
        .await?;
        Ok(found.is_some())
    }

    /// Owners and admins of an org: who hears about org usage policies.
    pub async fn org_owner_and_admin_ids(&self, org_id: i64) -> Result<Vec<Uuid>> {
        Ok(sqlx::query_scalar(
            "SELECT user_id FROM organization_members WHERE org_id = $1 AND role IN ('owner', 'admin')",
        )
        .bind(org_id)
        .fetch_all(self.database().tx_pool())
        .await?)
    }

    // ------------------------------------------------------------------
    // Org timezone
    // ------------------------------------------------------------------

    /// The org's timezone (IANA name), `None` for UTC.
    pub async fn org_timezone(&self, org_id: i64) -> Result<Option<String>> {
        let stored: Option<Option<String>> =
            sqlx::query_scalar("SELECT timezone FROM organization_settings WHERE org_id = $1")
                .bind(org_id)
                .fetch_optional(self.database().tx_pool())
                .await?;
        Ok(stored.flatten())
    }

    pub async fn set_org_timezone(&self, org_id: i64, timezone: Option<&str>) -> Result<()> {
        sqlx::query(
            "INSERT INTO organization_settings (org_id, timezone) VALUES ($1, $2) \
             ON CONFLICT (org_id) DO UPDATE SET timezone = EXCLUDED.timezone, updated_at = NOW()",
        )
        .bind(org_id)
        .bind(timezone)
        .execute(self.database().tx_pool())
        .await?;
        Ok(())
    }

    // ------------------------------------------------------------------
    // Sandbox time meter
    // ------------------------------------------------------------------

    /// Late lifecycle evidence can invalidate an earlier estimate. The same
    /// append-only repair runs at migration time and in bounded meter batches.
    pub async fn reconcile_sandbox_runtime_estimates(&self, limit: i32) -> Result<i32> {
        Ok(sqlx::query_scalar(
            "SELECT reconcile_sandbox_runtime_estimates(now() - interval '35 days', $1)",
        )
        .bind(limit)
        .fetch_one(self.database().tx_pool())
        .await?)
    }

    /// Closed spans of sandboxes running (`ready`), and released boxes of data
    /// planes, that the usage record does not have yet, oldest first.
    pub async fn unmetered_sandbox_spans(&self, limit: i64) -> Result<Vec<SandboxSpanRow>> {
        Ok(sqlx::query_as(
            r#"
            WITH t AS (
                SELECT tr.id, tr.sandbox_id, tr.org_id, tr.generation, tr.state, tr.at,
                       lead(tr.at) OVER (PARTITION BY tr.sandbox_id ORDER BY tr.at, tr.id) AS next_at
                FROM sandbox_state_transitions tr
                WHERE tr.at > now() - interval '35 days'
            )
            SELECT 'sandbox_span' AS source_type, t.id::text AS source_id, t.org_id, t.sandbox_id, s.session_id, s.agent_id,
                   s.provider, s.profile_name, s.profile_snapshot->'target'->'options' AS options,
                   t.at AS start_at, t.next_at AS end_at,
                   sandbox_runtime_unverified(t.org_id, t.sandbox_id, t.generation, t.next_at) AS runtime_unverified
            FROM t
            JOIN sandboxes s ON s.id = t.sandbox_id AND s.org_id = t.org_id
            WHERE t.state = 'ready' AND t.next_at < now() - interval '5 minutes'
              AND NOT EXISTS (
                  SELECT 1 FROM usage_journal j
                  WHERE j.org_id = t.org_id AND j.source_type = 'sandbox_span' AND j.source_id = t.id::text
              )
            UNION ALL
            SELECT 'sandbox_lease', r.lease_id::text, r.org_id, r.sandbox_id, s.session_id, s.agent_id,
                   s.provider, s.profile_name, s.profile_snapshot->'target'->'options',
                   r.started_at, r.ended_at, false
            FROM sandbox_lease_runs r
            JOIN sandboxes s ON s.id = r.sandbox_id AND s.org_id = r.org_id
            WHERE r.status = 'released' AND r.ended_at > r.started_at
              AND r.started_at > now() - interval '35 days'
              AND r.ended_at < now() - interval '5 minutes'
              AND NOT EXISTS (
                  SELECT 1 FROM usage_journal j
                  WHERE j.org_id = r.org_id AND j.source_type = 'sandbox_lease' AND j.source_id = r.lease_id::text
              )
            ORDER BY start_at
            LIMIT $1
            "#,
        )
        .bind(limit)
        .fetch_all(self.database().tx_pool())
        .await?)
    }
}

impl StorageBackend {
    /// Joint breakdown, capped at 201 so the caller can report truncation.
    pub async fn cost_breakdown(
        &self,
        org: i64,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        tz: &str,
        filter: &CostFilter,
        dimensions: &[&str],
    ) -> Result<Vec<CostBreakdownRow>> {
        let mut keys = Vec::new();
        for dimension in dimensions {
            // THREAT[TM-SQL]: only fixed fragments enter SQL, never caller text.
            let expression = match *dimension {
                "agent" => "a.public_id",
                "session" => "'session_' || replace(per.session_id::text, '-', '')",
                "source" => "COALESCE(j.metadata->>'source_key',j.kind)",
                "started_by" => "COALESCE(j.metadata->>'started_by','unknown')",
                "user" => "per.user_id::text",
                "basis" => "per.basis",
                "day" => "to_char(per.at AT TIME ZONE $4::text,'YYYY-MM-DD')",
                _ => anyhow::bail!("Unknown cost dimension"),
            };
            keys.push(format!("'{dimension}', {expression}"));
        }
        let keys = keys.join(",");
        let sql = format!(
            r#"
            WITH per AS (
                SELECT * FROM usage_cost_facts($1, $2, $3, NULL, CASE WHEN $6::uuid IS NULL THEN NULL ELSE ARRAY[$6::uuid] END, $5) WHERE $4::text IS NOT NULL
            )
            SELECT jsonb_build_object({keys}) AS dimensions,
                COALESCE(SUM(per.amount),0)::float8 AS cost_usd,
                COUNT(*) FILTER (WHERE per.unpriced) AS unpriced_records,
                COUNT(*) AS records
            FROM per JOIN usage_journal j ON j.id=per.journal_id
            LEFT JOIN agents a ON a.id=per.agent_id AND a.org_id=$1
            WHERE ($5::uuid IS NULL OR per.agent_id=$5) AND ($6::uuid IS NULL OR per.session_id=$6)
              AND ($7::text IS NULL OR COALESCE(j.metadata->>'source_key',j.kind)=$7)
              AND ($8::text IS NULL OR COALESCE(j.metadata->>'started_by','unknown')=$8)
            GROUP BY 1 ORDER BY cost_usd DESC, dimensions LIMIT 201
        "#
        );
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(org)
            .bind(from)
            .bind(to)
            .bind(tz)
            .bind(filter.agent_id)
            .bind(filter.session_id)
            .bind(&filter.source)
            .bind(&filter.started_by)
            .fetch_all(self.database().tx_pool())
            .await?)
    }
}
