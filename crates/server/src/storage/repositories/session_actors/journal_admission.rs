//! Revoke a server-scoped actor journal authorization.

use super::Database;

impl Database {
    /// Revoke one journal authorization under the trusted control plane's org.
    /// No worker RPC or public route exposes this operation. Missing, foreign
    /// and already revoked references all return false. Revocation is monotonic.
    pub async fn revoke_worker_journal_read_grant(
        &self,
        org_id: i64,
        grant_id: uuid::Uuid,
    ) -> anyhow::Result<bool> {
        Ok(sqlx::query(
            "UPDATE worker_journal_read_grants SET revoked_at = clock_timestamp() \
             WHERE id = $1 AND org_id = $2 AND revoked_at IS NULL",
        )
        .bind(grant_id)
        .bind(org_id)
        .execute(&self.pool)
        .await?
        .rows_affected()
            == 1)
    }
}
