//! Watched runs and the Slack notices about stuck ones
//! (`channels::slack::stuck_agents`).
use super::Database;
use anyhow::Result;
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// What a turn event says its session is doing.
#[derive(Debug, Clone)]
pub struct TurnWatchChange<'a> {
    pub session_id: Uuid,
    pub turn_id: Option<String>,
    pub input_message_id: Option<String>,
    /// `running`, `waiting`, `stopped` or `ended`.
    pub state: &'a str,
    pub sequence: i32,
    pub at: DateTime<Utc>,
    pub error: Option<serde_json::Value>,
    pub check_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TurnWatchRow {
    pub session_id: Uuid,
    pub org_id: i64,
    pub turn_id: Option<String>,
    pub input_message_id: Option<String>,
    pub state: String,
    pub sequence: i32,
    pub started_at: DateTime<Utc>,
    pub changed_at: DateTime<Utc>,
    pub error: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct NewStuckNotice<'a> {
    pub org_id: i64,
    pub session_id: Uuid,
    pub kind: &'a str,
    pub problem_key: &'a str,
    pub channel_id: Uuid,
    pub slack_channel: &'a str,
    pub thread_ts: &'a str,
    pub title: &'a str,
    pub agent_name: &'a str,
    pub requester: Option<&'a str>,
    pub sequence: i32,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StuckNoticeRow {
    pub id: Uuid,
    pub org_id: i64,
    pub session_id: Uuid,
    pub kind: String,
    pub problem_key: String,
    pub channel_id: Uuid,
    pub slack_channel: String,
    pub thread_ts: String,
    pub message_ts: Option<String>,
    pub title: String,
    pub agent_name: String,
    pub requester: Option<String>,
    pub sequence: i32,
    pub state: String,
    pub created_at: DateTime<Utc>,
}

const WATCH: &str = "session_id, org_id, turn_id, input_message_id, state, sequence, \
     started_at, changed_at, error";
const NOTICE: &str = "id, org_id, session_id, kind, problem_key, channel_id, slack_channel, \
     thread_ts, message_ts, title, agent_name, requester, sequence, state, created_at";

/// How long one pass holds the rows it took: a pass that dies gives them back.
const LEASE_SECONDS: i32 = 120;

impl Database {
    /// Record what `change.session_id` is doing, when it is one a notice or
    /// the console asks about: a run's helper, a triggered run, or a session
    /// bound to a Slack channel. An event older than the last one is ignored.
    pub async fn watch_turn(&self, change: &TurnWatchChange<'_>) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO session_turn_watch
                (session_id, org_id, turn_id, input_message_id, state, sequence,
                 started_at, changed_at, error, check_at)
            SELECT s.id, s.org_id, $2, $3, $4, $5, $6, $6, $7, $8
            FROM sessions s
            WHERE s.id = $1 AND s.deleted_at IS NULL AND s.source <> 'eval'
              AND (COALESCE(s.root_session_id, s.id) <> s.id
                   OR s.trigger_id IS NOT NULL
                   OR EXISTS (SELECT 1 FROM channel_bindings b
                                JOIN agent_channels c ON c.id = b.channel_id
                               WHERE b.session_id = s.id AND c.channel_type = 'slack'))
            ON CONFLICT (session_id) DO UPDATE SET
                turn_id = COALESCE(EXCLUDED.turn_id, session_turn_watch.turn_id),
                input_message_id = COALESCE(EXCLUDED.input_message_id,
                                            session_turn_watch.input_message_id),
                state = EXCLUDED.state,
                sequence = EXCLUDED.sequence,
                started_at = CASE
                    WHEN EXCLUDED.turn_id IS NOT DISTINCT FROM session_turn_watch.turn_id
                    THEN session_turn_watch.started_at ELSE EXCLUDED.started_at END,
                changed_at = EXCLUDED.changed_at,
                error = EXCLUDED.error,
                check_at = EXCLUDED.check_at
            WHERE session_turn_watch.sequence < EXCLUDED.sequence
            "#,
        )
        .bind(change.session_id)
        .bind(&change.turn_id)
        .bind(&change.input_message_id)
        .bind(change.state)
        .bind(change.sequence)
        .bind(change.at)
        .bind(&change.error)
        .bind(change.check_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Take up to `limit` watched sessions that are due a look.
    pub async fn take_due_turn_watches(&self, limit: i64) -> Result<Vec<TurnWatchRow>> {
        let sql = format!(
            "UPDATE session_turn_watch SET check_at = now() + make_interval(secs => $2) \
             WHERE session_id IN (SELECT session_id FROM session_turn_watch \
                                   WHERE check_at <= now() ORDER BY check_at LIMIT $1 \
                                     FOR UPDATE SKIP LOCKED) \
             RETURNING {WATCH}"
        );
        // Only the static column list is interpolated.
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(limit)
            .bind(f64::from(LEASE_SECONDS))
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn turn_watch(&self, session: Uuid) -> Result<Option<TurnWatchRow>> {
        let sql = format!("SELECT {WATCH} FROM session_turn_watch WHERE session_id = $1");
        // Only the static column list is interpolated.
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(session)
            .fetch_optional(&self.pool)
            .await?)
    }

    /// Set what a look at `session` found, unless an event moved it on since.
    pub async fn settle_turn_watch(
        &self,
        session: Uuid,
        sequence: i32,
        state: &str,
        check_at: Option<DateTime<Utc>>,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE session_turn_watch SET state = $3, check_at = $4 \
             WHERE session_id = $1 AND sequence = $2",
        )
        .bind(session)
        .bind(sequence)
        .bind(state)
        .bind(check_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Whether a session started by `session` is at work or waits: then
    /// `session` is waiting for it, not silent.
    pub async fn has_helper_at_work(&self, session: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sessions s JOIN session_turn_watch w ON w.session_id = s.id \
              WHERE s.parent_session_id = $1 AND s.deleted_at IS NULL \
                AND w.state IN ('running', 'waiting'))",
        )
        .bind(session)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Whether an open message already says that this run stopped: for the
    /// run's first session one about any helper, for a helper only the first
    /// session's. Helpers do different work, so each gets its own.
    pub async fn stop_is_posted(&self, root: Uuid, session: Uuid) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM stuck_agent_notices n JOIN sessions s ON s.id = n.session_id \
              WHERE COALESCE(s.root_session_id, s.id) = $1 AND n.session_id <> $2 \
                AND (n.session_id = $1 OR $2 = $1) \
                AND n.kind = 'stopped' AND n.state IN ('posting', 'open'))",
        )
        .bind(root)
        .bind(session)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Reserve the one message about a problem. `None` when it has one
    /// already, whatever became of it.
    pub async fn reserve_stuck_notice(&self, notice: &NewStuckNotice<'_>) -> Result<Option<Uuid>> {
        Ok(sqlx::query_scalar(
            r#"
            INSERT INTO stuck_agent_notices
                (org_id, session_id, kind, problem_key, channel_id, slack_channel, thread_ts,
                 title, agent_name, requester, sequence)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
            ON CONFLICT (session_id, kind, problem_key) DO UPDATE SET state = 'posting'
            WHERE stuck_agent_notices.state = 'retry'
            RETURNING id
            "#,
        )
        .bind(notice.org_id)
        .bind(notice.session_id)
        .bind(notice.kind)
        .bind(notice.problem_key)
        .bind(notice.channel_id)
        .bind(notice.slack_channel)
        .bind(notice.thread_ts)
        .bind(notice.title)
        .bind(notice.agent_name)
        .bind(notice.requester)
        .bind(notice.sequence)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// The message was posted (`Some(ts)`), or was not: Slack said to come
    /// back later (`retry`), or it failed for good or in a way that may have
    /// posted it.
    pub async fn finish_stuck_notice_post(
        &self,
        id: Uuid,
        message_ts: Option<&str>,
        retry: bool,
    ) -> Result<()> {
        let state = match (message_ts, retry) {
            (Some(_), _) => "open",
            (None, true) => "retry",
            (None, false) => "failed",
        };
        sqlx::query("UPDATE stuck_agent_notices SET state = $2, message_ts = $3 WHERE id = $1")
            .bind(id)
            .bind(state)
            .bind(message_ts)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Take up to `limit` open notices that are due a look. A notice is
    /// looked at less often the longer it stands.
    pub async fn take_open_stuck_notices(&self, limit: i64) -> Result<Vec<StuckNoticeRow>> {
        let sql = format!(
            "UPDATE stuck_agent_notices SET check_at = now() + \
                    LEAST(GREATEST((now() - created_at) / 10, interval '15 seconds'), \
                          interval '1 hour') \
             WHERE id IN (SELECT id FROM stuck_agent_notices \
                           WHERE state = 'open' AND check_at <= now() ORDER BY check_at LIMIT $1 \
                             FOR UPDATE SKIP LOCKED) \
             RETURNING {NOTICE}"
        );
        // Only the static column list is interpolated.
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(limit)
            .fetch_all(&self.pool)
            .await?)
    }

    pub async fn stuck_notice(&self, org_id: i64, id: Uuid) -> Result<Option<StuckNoticeRow>> {
        let sql = format!("SELECT {NOTICE} FROM stuck_agent_notices WHERE org_id = $1 AND id = $2");
        // Only the static column list is interpolated.
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql.as_str()))
            .bind(org_id)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?)
    }

    /// Close an open notice with how it ended. False when it was not open:
    /// somebody else closed it first.
    pub async fn resolve_stuck_notice(&self, id: Uuid, outcome: &str) -> Result<bool> {
        Ok(sqlx::query(
            "UPDATE stuck_agent_notices SET state = 'resolved', outcome = $2, resolved_at = now() \
             WHERE id = $1 AND state = 'open'",
        )
        .bind(id)
        .bind(outcome)
        .execute(&self.pool)
        .await?
        .rows_affected()
            == 1)
    }

    /// Undo [`Self::resolve_stuck_notice`]: what the button started failed.
    pub async fn reopen_stuck_notice(&self, id: Uuid) -> Result<()> {
        sqlx::query(
            "UPDATE stuck_agent_notices SET state = 'open', outcome = NULL, resolved_at = NULL, \
                    check_at = now() + interval '15 seconds' \
             WHERE id = $1 AND state = 'resolved'",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The Slack conversations bound to an agent's channels, for a run that
    /// started in none: `(channel, binding key)`, at most two.
    pub async fn agent_slack_conversations(
        &self,
        org_id: i64,
        agent: Uuid,
    ) -> Result<Vec<(Uuid, String)>> {
        Ok(sqlx::query_as(
            "SELECT DISTINCT b.channel_id, b.binding_key FROM channel_bindings b \
               JOIN agent_channels c ON c.id = b.channel_id AND c.channel_type = 'slack' AND c.enabled \
               JOIN agents a ON a.id = c.agent_id AND a.org_id = $1 \
              WHERE c.agent_id = $2 AND (b.binding_key LIKE 'slack:channel:C%' \
                                          OR b.binding_key LIKE 'slack:channel:G%') LIMIT 2",
        )
        .bind(org_id)
        .bind(agent)
        .fetch_all(&self.pool)
        .await?)
    }

    /// The Slack user linked to an Everruns user, when there is exactly one.
    pub async fn slack_user_of(&self, org_id: i64, user: Uuid) -> Result<Option<String>> {
        let subjects: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT b.subject FROM actor_bindings b \
               JOIN actors v ON v.id = b.actor_id AND v.status = 'active' \
              WHERE b.org_id = $1 AND b.provider = 'slack' AND b.status = 'active' \
                AND b.actor_id IN (SELECT actor_id FROM actor_bindings \
                                    WHERE org_id = $1 AND management_user_id = $2 \
                                      AND status = 'active') LIMIT 2",
        )
        .bind(org_id)
        .bind(user)
        .fetch_all(&self.pool)
        .await?;
        Ok(match <[String; 1]>::try_from(subjects) {
            Ok([one]) => Some(one),
            Err(_) => None,
        })
    }

    /// Orgs on a data plane whose policy does not ask for `event_type` yet.
    pub async fn dp_orgs_without_event(&self, event_type: &str, limit: i64) -> Result<Vec<i64>> {
        Ok(sqlx::query_scalar(
            "SELECT i.org_id FROM dp_config_items i \
               JOIN dp_orgs o ON o.org_id = i.org_id AND o.enabled AND o.returned_at IS NULL \
              WHERE i.kind = 'policy' AND i.item_id = 'policy' AND i.body IS NOT NULL \
                AND NOT (COALESCE(i.body->'events', '[]'::jsonb) ?| ARRAY[$1, '*']) \
              ORDER BY i.org_id LIMIT $2",
        )
        .bind(event_type)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }
}
