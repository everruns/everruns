// PostgreSQL repository: enabled Discord channels and fenced Gateway ownership.

use super::super::super::IngressChannelRow;
use super::Database;
use anyhow::Result;

impl Database {
    /// Enabled Discord channels with their agent, as ingress rows.
    pub async fn list_enabled_discord_ingress_channels(&self) -> Result<Vec<IngressChannelRow>> {
        sqlx::query_as::<_, IngressChannelRow>(
            r#"
            SELECT
                ae.id AS channel_id,
                ae.public_id AS channel_public_id,
                agent.org_id,
                ae.agent_id,
                agent.public_id AS agent_public_id,
                COALESCE(NULLIF(agent.display_name, ''), agent.name) AS agent_name,
                agent.description AS agent_description,
                agent.harness_id,
                agent.status AS agent_status,
                agent.exposures_suspended,
                agent.virtual_user_id,
                -- No identity snapshot: the channel acts as its agent's
                -- identity now (fixed for the agent's life), falling back to
                -- the stored owner only before that identity's principal exists.
                COALESCE(identity_principal.id, ae.owner_principal_id) AS owner_principal_id,
                CASE WHEN identity_principal.id IS NULL THEN ae.resolved_owner_user_id
                     ELSE identity_principal.resolved_user_id END AS resolved_owner_user_id,
                ae.channel_type,
                ae.channel_config,
                ae.channel_config_encrypted,
                ae.auth,
                ae.auth_encrypted,
                ae.enabled,
                ae.status AS channel_status,
                ae.created_at,
                ae.updated_at
            FROM agent_channels AS ae
            JOIN agents AS agent ON agent.id = ae.agent_id
            LEFT JOIN principals AS identity_principal
                ON identity_principal.org_id = agent.org_id
               AND identity_principal.kind = 'virtual_user'
               AND identity_principal.subject_id = agent.virtual_user_id
            WHERE ae.channel_type = 'discord'
              AND ae.enabled = true
            ORDER BY ae.created_at, ae.id
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Into::into)
    }
}

impl Database {
    /// Claim or renew one channel's Gateway connection. Server time is authoritative.
    pub async fn claim_discord_gateway(
        &self,
        channel: uuid::Uuid,
        owner: uuid::Uuid,
    ) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, uuid::Uuid>(
            "INSERT INTO discord_gateway_leases(channel_id,owner,expires_at) VALUES ($1,$2,now()+interval '90 seconds') ON CONFLICT (channel_id) DO UPDATE SET owner=EXCLUDED.owner, expires_at=EXCLUDED.expires_at WHERE discord_gateway_leases.owner=$2 OR discord_gateway_leases.expires_at < now() RETURNING owner"
        ).bind(channel).bind(owner).fetch_optional(&self.pool).await?.is_some())
    }
}
