//! Durable, bounded controller-definition refresh after fleet negotiation.
use super::Database;
use anyhow::Result;
#[derive(sqlx::FromRow, Debug)]
pub struct RuntimeRefresh {
    pub session_id: String,
    pub data_plane_id: String,
    pub org_id: i64,
    pub claim_token: uuid::Uuid,
}
impl Database {
    /// A negotiated protocol is monotonic even while a leader/executor pool
    /// temporarily lacks a fresh capacity receipt. Never republish legacy data.
    /// Writes only when the floor rises: every agent publish records it, and
    /// an unconditional UPDATE was ~1.3 row writes/s in prod (2026-12-16).
    /// Returns whether the placement exists.
    pub async fn dp_record_runtime_protocol(&self, plane: &str, version: i16) -> Result<bool> {
        let floor: Option<i16> = sqlx::query_scalar(
            "SELECT runtime_protocol_floor FROM data_planes WHERE data_plane_id=$1",
        )
        .bind(plane)
        .fetch_optional(&self.pool)
        .await?;
        match floor {
            None => Ok(false),
            Some(floor) if floor >= version => Ok(true),
            Some(_) => Ok(sqlx::query("UPDATE data_planes SET runtime_protocol_floor=GREATEST(runtime_protocol_floor,$2) WHERE data_plane_id=$1").bind(plane).bind(version).execute(&self.pool).await?.rows_affected()==1),
        }
    }
    pub async fn dp_runtime_protocol_floor(&self, plane: &str) -> Result<i16> {
        Ok(sqlx::query_scalar(
            "SELECT runtime_protocol_floor FROM data_planes WHERE data_plane_id=$1",
        )
        .bind(plane)
        .fetch_optional(&self.pool)
        .await?
        .unwrap_or(0))
    }
    pub async fn dp_claim_runtime_refresh(&self, limit: i64) -> Result<Vec<RuntimeRefresh>> {
        let token = uuid::Uuid::new_v4();
        // The receipt is in a different table from the row locked below.
        // Concurrent INSERTs can see the same summaries in an old statement
        // snapshot, then lose ON CONFLICT and leave eligible work unclaimed.
        // Acquire the claim lock first so the next statement sees committed
        // receipts; commit the leases and return them as one outcome.
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('dp_runtime_refresh:claim',0))")
            .execute(&mut *tx)
            .await?;
        let jobs = sqlx::query_as(r#"
            WITH eligible AS (
                SELECT s.session_id,s.data_plane_id,s.org_id
                FROM dp_session_summaries s
                JOIN dp_orgs o ON o.org_id=s.org_id AND o.data_plane_id=s.data_plane_id
                    AND o.returned_at IS NULL AND o.enabled
                JOIN sessions live ON live.id=(CASE WHEN s.session_id ~ '^session_[0-9a-f]{32}$' THEN substring(s.session_id from 9)::uuid ELSE NULL END) AND live.org_id=s.org_id
                    AND live.deleted_at IS NULL
                LEFT JOIN dp_runtime_refresh r ON r.session_id=s.session_id AND r.data_plane_id=s.data_plane_id
                WHERE NOT COALESCE(r.done,FALSE)
                  AND COALESCE(r.lease_until,'-infinity') <= now()
                  AND COALESCE(r.retry_after,'-infinity') <= now()
                ORDER BY s.last_activity_at DESC,s.session_id
                LIMIT LEAST(GREATEST($1,1),16) FOR UPDATE OF s SKIP LOCKED
            )
            INSERT INTO dp_runtime_refresh(session_id,data_plane_id,org_id,claim_token,lease_until)
            SELECT session_id,data_plane_id,org_id,$2,now()+interval '90 seconds' FROM eligible
            ON CONFLICT(session_id,data_plane_id) DO UPDATE
                SET claim_token=$2,lease_until=now()+interval '90 seconds',updated_at=now()
                WHERE NOT dp_runtime_refresh.done
                  AND COALESCE(dp_runtime_refresh.lease_until,'-infinity')<=now()
                  AND dp_runtime_refresh.retry_after<=now()
            RETURNING session_id,data_plane_id,org_id,claim_token
        "#).bind(limit.clamp(1,16)).bind(token).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        Ok(jobs)
    }
    /// Release a claimed refresh. A failed one backs off exponentially on
    /// its failure count (1 minute doubling to 6 hours): a flat minute kept
    /// every session that could not be redefined in a loop, each attempt
    /// rebuilding its declaration.
    pub async fn dp_finish_runtime_refresh(
        &self,
        job: &RuntimeRefresh,
        error: Option<&str>,
    ) -> Result<bool> {
        Ok(sqlx::query(r#"
            UPDATE dp_runtime_refresh r SET done=($5::text IS NULL),claim_token=NULL,lease_until=NULL,
                failures=CASE WHEN $5::text IS NULL THEN 0 ELSE r.failures+1 END,
                retry_after=now()+LEAST(interval '60 seconds'*power(2,LEAST(r.failures,9)),interval '6 hours'),
                last_error=left($5,4000),updated_at=now()
            WHERE r.session_id=$1 AND r.data_plane_id=$2 AND r.org_id=$3 AND r.claim_token=$4
              AND r.lease_until>now()
              AND EXISTS(SELECT 1 FROM dp_session_summaries s JOIN dp_orgs o ON o.org_id=s.org_id
                  WHERE s.session_id=r.session_id AND s.data_plane_id=r.data_plane_id AND s.org_id=r.org_id
                    AND o.data_plane_id=r.data_plane_id AND o.returned_at IS NULL)
        "#).bind(&job.session_id).bind(&job.data_plane_id).bind(job.org_id).bind(job.claim_token).bind(error)
            .execute(&self.pool).await?.rows_affected()==1)
    }
}

#[cfg(test)]
mod tests;
