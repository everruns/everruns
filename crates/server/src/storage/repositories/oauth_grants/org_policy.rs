// Organization policy over connected AI clients: which clients members'
// grants may use in an organization.
//
// Spec: knowledge/integrations/mcp-connected-clients.md, "Organization
// control".
//
// Decision: precedence, most specific first. A rule removing one member's use
// of a client wins; then an org-wide block; then an org-wide allow; then the
// organization's mode (any, verified, approved). So "Allowed" overrides
// "Verified clients only", and removing one person overrides "Allowed".
// Decision: rules are soft-removed (`removed_at`), never deleted
// (never-purge rule); one active rule per (org, client, member).

use super::super::Database;
use super::rows::*;
use anyhow::Result;
use uuid::Uuid;

/// Organization policy modes.
pub const ORG_MCP_CLIENT_MODES: [&str; 3] = ["any", "verified", "approved"];

/// Most rows the organization's AI clients page lists.
const MAX_ORG_CLIENT_ROWS: i64 = 1000;

impl Database {
    /// The organization's mode: `any` (default), `verified` or `approved`.
    pub async fn get_org_mcp_client_mode(&self, org_id: i64) -> Result<String> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT mode FROM org_mcp_client_policies WHERE org_id = $1")
                .bind(org_id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(mode,)| mode).unwrap_or_else(|| "any".to_string()))
    }

    pub async fn set_org_mcp_client_mode(
        &self,
        org_id: i64,
        mode: &str,
        updated_by: Uuid,
    ) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO org_mcp_client_policies (org_id, mode, updated_by, updated_at)
            VALUES ($1, $2, $3, NOW())
            ON CONFLICT (org_id) DO UPDATE
                SET mode = EXCLUDED.mode, updated_by = EXCLUDED.updated_by, updated_at = NOW()
            "#,
        )
        .bind(org_id)
        .bind(mode)
        .bind(updated_by)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Active rules, newest first, with the client's display fields.
    pub async fn list_org_mcp_client_rules(&self, org_id: i64) -> Result<Vec<OrgMcpClientRuleRow>> {
        let rows = sqlx::query_as::<_, OrgMcpClientRuleRow>(
            r#"
            SELECT r.id, r.client_id, r.user_id, r.decision, r.created_by, r.created_at,
                   c.client_name, c.source AS client_source, c.logo_data_url
            FROM org_mcp_client_rules r
            LEFT JOIN oauth_clients c ON c.client_id = r.client_id
            WHERE r.org_id = $1 AND r.removed_at IS NULL
            ORDER BY r.created_at DESC, r.id DESC
            LIMIT $2
            "#,
        )
        .bind(org_id)
        .bind(MAX_ORG_CLIENT_ROWS)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Set (or, with `decision = None`, remove) the active rule for a client
    /// in an organization, for every member (`user_id = None`) or one member.
    /// The previous active rule is soft-removed in the same transaction.
    pub async fn set_org_mcp_client_rule(
        &self,
        org_id: i64,
        client_id: &str,
        user_id: Option<Uuid>,
        decision: Option<&str>,
        actor: Uuid,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            r#"
            UPDATE org_mcp_client_rules
            SET removed_at = NOW(), removed_by = $4
            WHERE org_id = $1 AND client_id = $2 AND user_id IS NOT DISTINCT FROM $3
              AND removed_at IS NULL
            "#,
        )
        .bind(org_id)
        .bind(client_id)
        .bind(user_id)
        .bind(actor)
        .execute(&mut *tx)
        .await?;
        if let Some(decision) = decision {
            sqlx::query(
                r#"
                INSERT INTO org_mcp_client_rules (org_id, client_id, user_id, decision, created_by)
                VALUES ($1, $2, $3, $4, $5)
                "#,
            )
            .bind(org_id)
            .bind(client_id)
            .bind(user_id)
            .bind(decision)
            .bind(actor)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Grants of the organization's members that may act in it (all
    /// organizations, or this one selected), with client and member.
    pub async fn list_org_connected_clients(
        &self,
        org_id: i64,
    ) -> Result<Vec<OrgConnectedClientRow>> {
        let rows = sqlx::query_as::<_, OrgConnectedClientRow>(
            r#"
            SELECT g.id, g.client_id, c.client_name, c.redirect_uris,
                   c.source AS client_source, c.client_uri, c.logo_data_url, g.access,
                   g.created_at, g.last_used_at,
                   u.id AS user_id, u.name AS user_name, u.email AS user_email,
                   idp.name AS identity_provider_name
            FROM oauth_grants g
            JOIN oauth_clients c ON c.client_id = g.client_id
            LEFT JOIN org_identity_providers idp ON idp.id = g.identity_provider_id
            JOIN organization_members om ON om.user_id = g.user_id AND om.org_id = $1
            JOIN users u ON u.id = g.user_id
            WHERE g.revoked_at IS NULL
              AND (g.allowed_org_ids IS NULL OR $1 = ANY(g.allowed_org_ids))
            ORDER BY COALESCE(g.last_used_at, g.created_at) DESC, g.id DESC
            LIMIT $2
            "#,
        )
        .bind(org_id)
        .bind(MAX_ORG_CLIENT_ROWS)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// The organizations among `org_ids` that refuse `client_id` for
    /// `user_id`, with the reason. `client_source` is the client's
    /// `oauth_clients.source` (`metadata_document` counts as verified).
    pub async fn mcp_client_org_refusals(
        &self,
        user_id: Uuid,
        client_id: &str,
        client_source: &str,
        org_ids: &[i64],
    ) -> Result<Vec<McpClientOrgRefusalRow>> {
        if org_ids.is_empty() {
            return Ok(Vec::new());
        }
        let rows = sqlx::query_as::<_, McpClientOrgRefusalRow>(
            r#"
            SELECT org_id, reason FROM (
                SELECT o.org_id,
                    CASE
                        WHEN EXISTS (
                            SELECT 1 FROM org_mcp_client_rules r
                            WHERE r.org_id = o.org_id AND r.client_id = $2
                              AND r.user_id = $1 AND r.removed_at IS NULL
                        ) THEN 'removed'
                        WHEN EXISTS (
                            SELECT 1 FROM org_mcp_client_rules r
                            WHERE r.org_id = o.org_id AND r.client_id = $2
                              AND r.user_id IS NULL AND r.decision = 'block' AND r.removed_at IS NULL
                        ) THEN 'blocked'
                        WHEN EXISTS (
                            SELECT 1 FROM org_mcp_client_rules r
                            WHERE r.org_id = o.org_id AND r.client_id = $2
                              AND r.user_id IS NULL AND r.decision = 'allow' AND r.removed_at IS NULL
                        ) THEN NULL
                        WHEN COALESCE(p.mode, 'any') = 'verified' AND $3 <> 'metadata_document'
                            THEN 'not_verified'
                        WHEN COALESCE(p.mode, 'any') = 'approved' THEN 'not_approved'
                    END AS reason
                FROM unnest($4::bigint[]) AS o(org_id)
                LEFT JOIN org_mcp_client_policies p ON p.org_id = o.org_id
            ) refusals
            WHERE reason IS NOT NULL
            "#,
        )
        .bind(user_id)
        .bind(client_id)
        .bind(client_source)
        .bind(org_ids)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }
}
