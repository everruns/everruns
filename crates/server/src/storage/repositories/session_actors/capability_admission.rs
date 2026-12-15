//! Revoke executor identities and journal capabilities (trusted control plane only).
use super::Database;

impl Database {
    /// Trusted control-plane operation only; no worker/public endpoint.
    pub async fn revoke_worker_executor_identity(
        &self,
        executor_id: uuid::Uuid,
        certificate_sha256: &[u8; 32],
    ) -> anyhow::Result<bool> {
        Ok(sqlx::query(
            "UPDATE worker_executor_identities SET revoked_at = clock_timestamp() \
             WHERE executor_id = $1 AND certificate_sha256 = $2 AND revoked_at IS NULL",
        )
        .bind(executor_id)
        .bind(certificate_sha256.as_slice())
        .execute(&self.pool)
        .await?
        .rows_affected()
            == 1)
    }

    /// Trusted org-scoped revocation; foreign/missing/already revoked is false.
    pub async fn revoke_worker_journal_capability(
        &self,
        org_id: i64,
        capability_sha256: &[u8; 32],
    ) -> anyhow::Result<bool> {
        Ok(sqlx::query(
            "UPDATE worker_journal_capabilities c SET revoked_at = clock_timestamp() \
             FROM worker_journal_read_grants g \
             WHERE c.grant_id = g.id AND g.org_id = $1 \
               AND c.capability_sha256 = $2 AND c.revoked_at IS NULL",
        )
        .bind(org_id)
        .bind(capability_sha256.as_slice())
        .execute(&self.pool)
        .await?
        .rows_affected()
            == 1)
    }
}
