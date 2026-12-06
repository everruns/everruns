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
                ae.virtual_user_id,
                ae.owner_principal_id,
                ae.resolved_owner_user_id,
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
