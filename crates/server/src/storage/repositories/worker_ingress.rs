//! Protocol floor, read from the table. Empty means the existing unprotected
//! worker plane. `StorageBackend` serves it from memory while change
//! notifications are live; these reads never are.
use super::Database;

impl Database {
    /// No public or worker API writes this record. Missing schema/database is
    /// an error, never evidence that the legacy plane is allowed.
    pub(crate) async fn worker_ingress_minimum_version(&self) -> anyhow::Result<Option<i32>> {
        Self::worker_ingress_minimum_version_on(&self.pool).await
    }

    pub(crate) async fn worker_ingress_minimum_version_on<'e>(
        connection: impl sqlx::Executor<'e, Database = sqlx::Postgres>,
    ) -> anyhow::Result<Option<i32>> {
        Ok(sqlx::query_scalar(
            "SELECT minimum_version FROM worker_ingress_protection_floor WHERE singleton",
        )
        .fetch_optional(connection)
        .await?)
    }
}
