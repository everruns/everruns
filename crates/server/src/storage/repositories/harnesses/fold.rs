// Moving references off custom harnesses (see setup/org_init/fold_custom.rs).

use super::super::Database;
use anyhow::Result;
use everruns_contracts::typed_id::{AgentId, HarnessId};
use uuid::Uuid;

impl Database {
    /// Agents (any status but deleted) bound to a harness.
    pub async fn list_agent_ids_on_harness(
        &self,
        org_id: i64,
        harness: HarnessId,
    ) -> Result<Vec<AgentId>> {
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM agents WHERE org_id = $1 AND harness_id = $2 AND status != 'deleted'",
        )
        .bind(org_id)
        .bind(harness.uuid())
        .fetch_all(&self.pool)
        .await?;
        Ok(ids.into_iter().map(AgentId::from_uuid).collect())
    }

    /// Pin agents that followed the organization default to `default`.
    pub async fn pin_organization_default_agents(
        &self,
        org_id: i64,
        default: HarnessId,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE agents SET harness_id = $2, harness_source = 'explicit', updated_at = NOW() \
             WHERE org_id = $1 AND harness_source = 'organization_default'",
        )
        .bind(org_id)
        .bind(default.uuid())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Point every remaining reference to a custom harness at `target` and
    /// archive the custom row. Agents were folded first; whatever still names
    /// the row here (agents added meanwhile, sessions, triggers, apps, child
    /// harnesses, organization settings) moves without folding.
    pub async fn move_off_custom_harness(
        &self,
        org_id: i64,
        custom: HarnessId,
        target: HarnessId,
    ) -> Result<()> {
        let (o, c, t) = (org_id, custom.uuid(), target.uuid());
        let mut tx = self.pool.begin().await?;
        for sql in [
            "UPDATE agents SET harness_id = $3, harness_source = 'explicit', updated_at = NOW() WHERE org_id = $1 AND harness_id = $2",
            "UPDATE sessions SET harness_id = $3 WHERE org_id = $1 AND harness_id = $2",
            "UPDATE agent_triggers SET execution_harness_id = $3, updated_at = NOW() WHERE org_id = $1 AND execution_harness_id = $2",
            "UPDATE organization_settings SET \
             default_harness_id = CASE WHEN default_harness_id = $2 THEN $3 ELSE default_harness_id END, \
             base_harness_id = CASE WHEN base_harness_id = $2 THEN $3 ELSE base_harness_id END, \
             updated_at = NOW() WHERE org_id = $1 AND (default_harness_id = $2 OR base_harness_id = $2)",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(o)
                .bind(c)
                .bind(t)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query(
            "UPDATE harnesses SET status = 'archived', archived_at = COALESCE(archived_at, NOW()), \
             updated_at = NOW() WHERE org_id = $1 AND id = $2",
        )
        .bind(o)
        .bind(c)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }
}
