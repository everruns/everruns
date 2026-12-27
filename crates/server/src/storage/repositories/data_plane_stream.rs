//! The control plane's reads of agentd's stream (`data_plane::stream_pull`):
//! one reader per data plane shard, and where it is.

use anyhow::Result;

use super::Database;
use crate::storage::DataPlaneRow;

impl Database {
    /// Take or renew the lease on `(plane, shard)`'s stream for `holder`,
    /// for `ttl_secs`: true when `holder` has it.
    pub async fn dp_stream_lease(
        &self,
        plane: &str,
        shard: &str,
        holder: &str,
        ttl_secs: i64,
    ) -> Result<bool> {
        let held: Option<String> = sqlx::query_scalar(
            "INSERT INTO dp_stream_leases (data_plane_id, shard, holder, expires_at)
             VALUES ($1, $2, $3, now() + make_interval(secs => $4))
             ON CONFLICT (data_plane_id, shard) DO UPDATE
                SET holder = EXCLUDED.holder, expires_at = EXCLUDED.expires_at
                WHERE dp_stream_leases.holder = EXCLUDED.holder
                   OR dp_stream_leases.expires_at < now()
             RETURNING holder",
        )
        .bind(plane)
        .bind(shard)
        .bind(holder)
        .bind(ttl_secs as f64)
        .fetch_optional(&self.pool)
        .await?;
        Ok(held.as_deref() == Some(holder))
    }

    /// Give the lease up, so another instance takes the shard at once.
    pub async fn dp_stream_release(&self, plane: &str, shard: &str, holder: &str) -> Result<()> {
        sqlx::query(
            "DELETE FROM dp_stream_leases WHERE data_plane_id = $1 AND shard = $2 AND holder = $3",
        )
        .bind(plane)
        .bind(shard)
        .bind(holder)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// How far the feed source `cursor` (`dp_feed_cursor`) is stored: its
    /// newest incarnation and the position stored there.
    pub async fn dp_feed_latest_position(&self, cursor: &str) -> Result<Option<(i64, i64, i64)>> {
        Ok(sqlx::query_as(
            "SELECT incarnation, stored_index, stored_ordinal FROM dp_feed_sources
             WHERE source = $1 ORDER BY incarnation DESC LIMIT 1",
        )
        .bind(cursor)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// The data planes that have orgs on them.
    pub async fn dp_planes_in_use(&self) -> Result<Vec<DataPlaneRow>> {
        Ok(sqlx::query_as(
            "SELECT d.data_plane_id, d.url, d.admin_url FROM data_planes d
             WHERE EXISTS (SELECT 1 FROM dp_orgs p
                           WHERE p.data_plane_id = d.data_plane_id AND p.returned_at IS NULL)
             ORDER BY d.data_plane_id",
        )
        .fetch_all(&self.pool)
        .await?)
    }
}

impl Database {
    /// Every org on a data plane: (org, plane, operator state, spend-closed).
    pub async fn dp_spend_gate_orgs(&self) -> Result<Vec<(i64, String, String, bool)>> {
        Ok(sqlx::query_as(
            "SELECT org_id, data_plane_id, state, spend_closed FROM dp_orgs
             WHERE returned_at IS NULL AND enabled ORDER BY org_id",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Record whether `org_id`'s namespace is closed for spend.
    pub async fn dp_set_spend_closed(&self, org_id: i64, closed: bool) -> Result<()> {
        sqlx::query("UPDATE dp_orgs SET spend_closed = $2, updated_at = now() WHERE org_id = $1")
            .bind(org_id)
            .bind(closed)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Whether `org_id`'s namespace is closed for spend.
    pub async fn dp_spend_closed(&self, org_id: i64) -> Result<bool> {
        Ok(
            sqlx::query_scalar("SELECT spend_closed FROM dp_orgs WHERE org_id = $1")
                .bind(org_id)
                .fetch_optional(&self.pool)
                .await?
                .unwrap_or(false),
        )
    }
}
