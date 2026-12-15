// PostgreSQL repository: running v1 sessions moved onto their org's data
// plane (data plane v2, Phase C). See `domains::data_plane::moves` and the
// `dp_session_moves` migration.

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

/// Whether session `s` is still v1's, as one SQL condition: shared by
/// [`Database::dp_v1_sessions`] and [`Database::dp_orgs_on_v1`].
macro_rules! v1_session {
    () => {
        "(
            -- A customer-hosted worker's sessions stay on the control
            -- plane (`data_plane::sessions::runs_on_custom_worker`).
            NOT EXISTS (
                SELECT 1 FROM custom_workers w
                 WHERE w.agent_id = s.agent_id AND w.enabled
            )
            -- Not on a data plane yet, or switched by a move that
            -- stopped before its import: that one is resumed, since it
            -- refuses messages until the move finishes.
            AND (NOT EXISTS (
                SELECT 1 FROM dp_session_summaries d
                 WHERE d.session_id = 'session_' || replace(s.id::text, '-', '')
            ) OR EXISTS (
                SELECT 1 FROM dp_session_moves m
                 WHERE m.session_id = 'session_' || replace(s.id::text, '-', '')
                   AND m.state = 'switched'
            ))
        )"
    };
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

    /// Switch `session_id` to the data plane: record its move and mark it
    /// as the data plane's ([`MOVING`]) in one transaction. False when it
    /// already was (moved, moving, or created there).
    pub async fn dp_begin_session_move(
        &self,
        org_id: i64,
        session_id: &str,
        data_plane_id: &str,
        agent_key: &str,
    ) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let marked = sqlx::query(
            "INSERT INTO dp_session_summaries
                (session_id, org_id, data_plane_id, agent_id, session_version, title, status,
                 turns, cost_micros, created_at, last_activity_at)
             VALUES ($1, $2, $3, $4, 0, '', $5, 0, 0, now(), now())
             ON CONFLICT (session_id) DO NOTHING",
        )
        .bind(session_id)
        .bind(org_id)
        .bind(data_plane_id)
        .bind(agent_key)
        .bind(MOVING)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if marked == 0 {
            return Ok(false);
        }
        sqlx::query(
            "INSERT INTO dp_session_moves (session_id, org_id, state) VALUES ($1, $2, 'switched')",
        )
        .bind(session_id)
        .bind(org_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// The import of `session_id` is done: its messages are served from
    /// now on, and its move keeps `report`.
    pub async fn dp_finish_session_move(
        &self,
        session_id: &str,
        from_sequence: Option<i32>,
        report: &Value,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE dp_session_summaries SET status = 'started', updated_at = now()
              WHERE session_id = $1 AND status = $2",
        )
        .bind(session_id)
        .bind(MOVING)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE dp_session_moves
                SET state = 'done', from_sequence = $2, report = $3, finished_at = now()
              WHERE session_id = $1",
        )
        .bind(session_id)
        .bind(from_sequence)
        .bind(report)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `org_id`'s moved sessions whose v1 sandbox is still meant to run:
    /// moves done before the move paused it leave one behind, and the data
    /// plane never sees it.
    pub async fn dp_moved_with_v1_sandbox(&self, org_id: i64) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT m.session_id FROM dp_session_moves m
               JOIN sandboxes b
                 ON 'session_' || replace(b.session_id::text, '-', '') = m.session_id
              WHERE m.org_id = $1 AND m.state = 'done'
                AND b.profile_snapshot IS NOT NULL AND b.desired_state = 'ready'
              ORDER BY m.session_id",
        )
        .bind(org_id)
        .fetch_all(&self.pool)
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

    /// `org_id`'s sessions still on v1 (not deleted; archived ones only with
    /// `archived`), by id after `after`.
    pub async fn dp_v1_sessions(
        &self,
        org_id: i64,
        archived: bool,
        after: uuid::Uuid,
        limit: i64,
    ) -> Result<Vec<uuid::Uuid>> {
        Ok(sqlx::query_scalar(concat!(
            "SELECT s.id FROM sessions s
              WHERE s.org_id = $1 AND s.deleted_at IS NULL
                AND ($2 OR s.archived_at IS NULL)
                AND s.id > $3 AND ",
            v1_session!(),
            " ORDER BY s.id LIMIT $4"
        ))
        .bind(org_id)
        .bind(archived)
        .bind(after)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Orgs v1 still holds, starting after the last attempted id and wrapping once: on no data plane (never placed, or sent
    /// back by the retired `to-v1`), or with a session that is neither
    /// deleted nor archived and still on v1. Archived ones stay readable
    /// where they are; one unarchived later counts again. The v1 retirement
    /// job moves these (`domains::data_plane::retire_v1`).
    pub async fn dp_orgs_on_v1(&self, after: i64, limit: i64) -> Result<Vec<i64>> {
        Ok(sqlx::query_scalar(concat!(
            "SELECT o.org_id FROM organizations o
              WHERE NOT EXISTS (
                        SELECT 1 FROM dp_orgs p
                         WHERE p.org_id = o.org_id AND p.returned_at IS NULL
                    )
                 OR EXISTS (
                        SELECT 1 FROM sessions s
                         WHERE s.org_id = o.org_id AND s.deleted_at IS NULL
                           AND s.archived_at IS NULL AND ",
            v1_session!(),
            "   )
              ORDER BY (o.org_id <= $2), o.org_id
              LIMIT $1"
        ))
        .bind(limit)
        .bind(after)
        .fetch_all(&self.pool)
        .await?)
    }
}
