// PostgreSQL repository: MCP OAuth grants (connected AI clients).
//
// Spec: knowledge/integrations/mcp-connected-clients.md.
//
// Decision: a revoked grant is never un-revoked. Approving a client whose grant
// was revoked replaces the row with a fresh one (new id), so access tokens that
// named the old grant stay rejected even after the user reconnects the same
// client. An active grant is kept as is. Either way there is one consent row
// per client and user; grants from an identity provider (ID-JAG) sit beside it,
// one per provider (identity_providers.rs).

mod identity_providers;
pub use identity_providers::{CreateOrgIdentityProvider, IDENTITY_PROVIDER_ACCESS};
mod org_policy;
pub use org_policy::ORG_MCP_CLIENT_MODES;
pub(super) mod rows;
use rows::*;

use super::Database;
use anyhow::Result;
use everruns_server_macros::sql;
use uuid::Uuid;

/// Full access: everything the person can do, including running agents.
pub const OAUTH_GRANT_ACCESS_READ_AND_RUN: &str = "read_and_run";
/// Read-only tools and commands (the same set as a read-only personal access
/// token).
pub const OAUTH_GRANT_ACCESS_READ_ONLY: &str = "read_only";

/// Upper bound on one user's listed grants. Each install of a client registers
/// its own client id, so the list grows with installs, not requests.
const MAX_LISTED_GRANTS: i64 = 500;

impl Database {
    /// Record that `user_id` approved `client_id`: create the grant, keep an
    /// active one, or replace a revoked one with a fresh grant.
    pub async fn approve_oauth_grant(
        &self,
        client_id: &str,
        user_id: Uuid,
    ) -> Result<OAuthGrantRow> {
        sqlx::query(
            "DELETE FROM oauth_grants WHERE client_id = $1 AND user_id = $2 AND identity_provider_id IS NULL AND revoked_at IS NOT NULL",
        )
        .bind(client_id)
        .bind(user_id)
        .execute(&self.pool)
        .await?;

        // The no-op update makes RETURNING hand back an existing active grant.
        let row = sqlx::query_as::<_, OAuthGrantRow>(sql!(
            r#"
            INSERT INTO oauth_grants (client_id, user_id, access)
            VALUES ($1, $2, $3)
            ON CONFLICT (client_id, user_id) WHERE identity_provider_id IS NULL DO UPDATE SET client_id = EXCLUDED.client_id
            RETURNING {OAuthGrantRow}
            "#
        ))
        .bind(client_id)
        .bind(user_id)
        .bind(OAUTH_GRANT_ACCESS_READ_AND_RUN)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    /// Record an approval with the access and organizations the person chose
    /// on the consent page. Like [`Self::approve_oauth_grant`], but an active
    /// grant takes the new choice: the latest consent is what the person
    /// agreed to. `allowed_org_ids = None` means every organization.
    pub async fn approve_oauth_grant_with(
        &self,
        client_id: &str,
        user_id: Uuid,
        access: &str,
        allowed_org_ids: Option<&[i64]>,
    ) -> Result<OAuthGrantRow> {
        sqlx::query(
            "DELETE FROM oauth_grants WHERE client_id = $1 AND user_id = $2 AND identity_provider_id IS NULL AND revoked_at IS NOT NULL",
        )
        .bind(client_id)
        .bind(user_id)
        .execute(&self.pool)
        .await?;

        let row = sqlx::query_as::<_, OAuthGrantRow>(sql!(
            r#"
            INSERT INTO oauth_grants (client_id, user_id, access, allowed_org_ids)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (client_id, user_id) WHERE identity_provider_id IS NULL DO UPDATE
                SET access = EXCLUDED.access, allowed_org_ids = EXCLUDED.allowed_org_ids
            RETURNING {OAuthGrantRow}
            "#
        ))
        .bind(client_id)
        .bind(user_id)
        .bind(access)
        .bind(allowed_org_ids)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    /// Change the access and organizations of one of the user's active
    /// grants (Manage). Returns `None` when the grant is not the user's or is
    /// revoked.
    pub async fn update_oauth_grant_permissions(
        &self,
        id: Uuid,
        user_id: Uuid,
        access: &str,
        allowed_org_ids: Option<&[i64]>,
    ) -> Result<Option<OAuthGrantRow>> {
        let row = sqlx::query_as::<_, OAuthGrantRow>(sql!(
            r#"
            UPDATE oauth_grants
            SET access = $3, allowed_org_ids = $4
            WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL
              AND identity_provider_id IS NULL
            RETURNING {OAuthGrantRow}
            "#
        ))
        .bind(id)
        .bind(user_id)
        .bind(access)
        .bind(allowed_org_ids)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// The client and user's grant, creating an active one only when none
    /// exists. Never revives a revoked grant: that takes a fresh approval.
    ///
    /// The token endpoint uses this for authorization codes and refresh tokens
    /// minted without a grant: before grants existed, or by a replica still on
    /// the previous release during a rolling deploy.
    pub async fn ensure_oauth_grant(
        &self,
        client_id: &str,
        user_id: Uuid,
    ) -> Result<OAuthGrantRow> {
        sqlx::query(
            r#"
            INSERT INTO oauth_grants (client_id, user_id, access)
            VALUES ($1, $2, $3)
            ON CONFLICT (client_id, user_id) WHERE identity_provider_id IS NULL DO NOTHING
            "#,
        )
        .bind(client_id)
        .bind(user_id)
        .bind(OAUTH_GRANT_ACCESS_READ_AND_RUN)
        .execute(&self.pool)
        .await?;

        let row = sqlx::query_as::<_, OAuthGrantRow>(sql!(
            r#"
            SELECT {OAuthGrantRow}
            FROM oauth_grants
            WHERE client_id = $1 AND user_id = $2 AND identity_provider_id IS NULL
            "#
        ))
        .bind(client_id)
        .bind(user_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn get_oauth_grant(&self, id: Uuid) -> Result<Option<OAuthGrantRow>> {
        let row = sqlx::query_as::<_, OAuthGrantRow>(sql!(
            r#"
            SELECT {OAuthGrantRow}
            FROM oauth_grants
            WHERE id = $1
            "#
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// The user's active grants with their clients, most recently used first.
    pub async fn list_active_oauth_grants_for_user(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<OAuthGrantWithClientRow>> {
        let rows = sqlx::query_as::<_, OAuthGrantWithClientRow>(
            r#"
            SELECT g.id, g.client_id, c.client_name, c.redirect_uris,
                   c.source AS client_source, c.client_uri, c.logo_data_url, g.access,
                   g.allowed_org_ids, g.created_at, g.last_used_at,
                   idp.name AS identity_provider_name
            FROM oauth_grants g
            JOIN oauth_clients c ON c.client_id = g.client_id
            LEFT JOIN org_identity_providers idp ON idp.id = g.identity_provider_id
            WHERE g.user_id = $1 AND g.revoked_at IS NULL
            ORDER BY COALESCE(g.last_used_at, g.created_at) DESC, g.id DESC
            LIMIT $2
            "#,
        )
        .bind(user_id)
        .bind(MAX_LISTED_GRANTS)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Revoke one of the user's grants and delete every refresh token the
    /// client holds for that user, in one statement. Returns `None` when the
    /// grant does not exist, belongs to someone else, or is already revoked.
    ///
    /// Tokens are deleted by client and user, not only by `grant_id`, so a
    /// refresh token minted without a grant during a rolling deploy goes too.
    pub async fn revoke_oauth_grant(
        &self,
        id: Uuid,
        user_id: Uuid,
    ) -> Result<Option<OAuthGrantRow>> {
        let row = sqlx::query_as::<_, OAuthGrantRow>(sql!(
            r#"
            WITH revoked AS (
                UPDATE oauth_grants
                SET revoked_at = NOW()
                WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL
                RETURNING {OAuthGrantRow}
            ),
            deleted AS (
                DELETE FROM oauth_refresh_tokens rt
                USING revoked r
                WHERE rt.client_id = r.client_id AND rt.user_id = r.user_id
                  AND r.identity_provider_id IS NULL
                RETURNING rt.id
            )
            SELECT {OAuthGrantRow} FROM revoked
            "#
        ))
        .bind(id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Stamp a grant as used now. Callers throttle this per grant.
    pub async fn touch_oauth_grant_last_used(&self, id: Uuid) -> Result<()> {
        sqlx::query("UPDATE oauth_grants SET last_used_at = NOW() WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
