//! Logical core receipts and organization-placement fencing for durable custody.
use super::Database;

impl Database {
    /// Must precede the lane lock in the core transaction. Use an exclusive
    /// fence because monetary processing also updates feed_cost_micros: a
    /// stale claimant must not hold SHARE while waiting for the winning lane.
    /// Return-to-v1 cannot straddle projection creation and inbox removal.
    pub async fn dp_lock_feed_org(&self, org: i64, data_plane: &str) -> anyhow::Result<bool> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "feed org fence requires transaction"
        );
        Ok(sqlx::query_scalar::<_, i64>("SELECT p.org_id FROM dp_orgs p LEFT JOIN dp_link_credential_aliases a ON a.alias_data_plane_id = p.data_plane_id WHERE p.org_id = $1 AND p.returned_at IS NULL AND COALESCE(a.data_plane_id, p.data_plane_id) = COALESCE((SELECT data_plane_id FROM dp_link_credential_aliases WHERE alias_data_plane_id = $2), $2) FOR UPDATE OF p")
            .bind(org).bind(data_plane).fetch_optional(&self.pool).await?.is_some())
    }

    /// Hold through a mutable mirror write. Soft deletion updates this same
    /// session row, so a delayed record observes the committed tombstone or
    /// finishes before deletion can commit. Unscoped lookup distinguishes
    /// a foreign/deleted row (skip) from a missing dependency (retry).
    pub async fn dp_lock_session_mirror(
        &self,
        session: everruns_contracts::typed_id::SessionId,
    ) -> anyhow::Result<Option<(i64, bool)>> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "mutable feed mirror requires transaction"
        );
        Ok(sqlx::query_as(
            "SELECT org_id, deleted_at IS NOT NULL FROM sessions WHERE id = $1 FOR SHARE",
        )
        .bind(session)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// The latest summary projection and one logical outcome are separate
    /// facts: v2 may first arrive after v3, including from a restored source.
    /// Do not insert a receipt that could reserve another org's session id.
    pub async fn dp_note_feed_summary(
        &self,
        org: i64,
        session: &str,
        version: i64,
    ) -> anyhow::Result<bool> {
        anyhow::ensure!(
            crate::storage::transaction::in_transaction(),
            "feed summary receipt requires transaction"
        );
        let result = sqlx::query("WITH owner AS (SELECT session_id FROM dp_session_summaries WHERE org_id = $1 AND session_id = $2 FOR SHARE) INSERT INTO dp_feed_session_counter_receipts (org_id, session_id, session_version) SELECT $1, session_id, $3 FROM owner ON CONFLICT DO NOTHING")
            .bind(org).bind(session).bind(version).execute(&self.pool).await?;
        Ok(result.rows_affected() != 0)
    }
}
