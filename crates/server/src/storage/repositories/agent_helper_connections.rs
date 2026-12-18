// PostgreSQL repository: how an agent uses each kind of connection when
// another agent starts it as a helper (migration agent_helper_connections).

use super::Database;
use anyhow::Result;
use uuid::Uuid;

impl Database {
    /// The agent's stored helper mode for `kind` (`inherit` or `own`), or
    /// `None` when it keeps the kind's default.
    pub async fn agent_helper_connection_mode(
        &self,
        org_id: i64,
        agent_id: Uuid,
        kind: &str,
    ) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT mode FROM agent_helper_connections
             WHERE org_id = $1 AND agent_id = $2 AND kind = $3",
        )
        .bind(org_id)
        .bind(agent_id)
        .bind(kind)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Every stored helper mode of the agent, as `(kind, mode)`.
    pub async fn agent_helper_connection_modes(
        &self,
        org_id: i64,
        agent_id: Uuid,
    ) -> Result<Vec<(String, String)>> {
        Ok(sqlx::query_as(
            "SELECT kind, mode FROM agent_helper_connections
             WHERE org_id = $1 AND agent_id = $2 ORDER BY kind",
        )
        .bind(org_id)
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Store the agent's helper mode for `kind`. A no-op for an agent outside
    /// the org.
    pub async fn set_agent_helper_connection_mode(
        &self,
        org_id: i64,
        agent_id: Uuid,
        kind: &str,
        mode: &str,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO agent_helper_connections (agent_id, org_id, kind, mode)
             SELECT id, org_id, $3, $4 FROM agents WHERE id = $2 AND org_id = $1
             ON CONFLICT (agent_id, kind) DO UPDATE
                 SET mode = EXCLUDED.mode, updated_at = now()",
        )
        .bind(org_id)
        .bind(agent_id)
        .bind(kind)
        .bind(mode)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
