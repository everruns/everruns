// PostgreSQL repository: identity providers an organization trusts for
// Identity Assertion JWT Authorization Grants (ID-JAG), the members they were
// matched to, and the grants they give.
//
// Spec: knowledge/integrations/mcp-connected-clients.md, "Enterprise sign-in
// (ID-JAG)".
//
// Decisions:
// - One active provider per issuer and tenant on the server, so an assertion
//   names exactly one organization.
// - Removing a provider revokes its grants in the same statement; rows stay
//   (soft removal), like every other record.
// - A provider never adds people: a subject matches a linked member, else a
//   current member with the same email, else nobody.

use super::rows::*;
use super::{Database, OAUTH_GRANT_ACCESS_READ_AND_RUN, OAUTH_GRANT_ACCESS_READ_ONLY};
use anyhow::Result;
use everruns_server_macros::sql;
use uuid::Uuid;

/// Values `org_identity_providers.max_access` accepts.
pub const IDENTITY_PROVIDER_ACCESS: [&str; 2] = [
    OAUTH_GRANT_ACCESS_READ_ONLY,
    OAUTH_GRANT_ACCESS_READ_AND_RUN,
];

/// A provider to add.
pub struct CreateOrgIdentityProvider<'a> {
    pub org_id: i64,
    pub name: &'a str,
    pub issuer: &'a str,
    pub tenant: Option<&'a str>,
    pub jwks_uri: Option<&'a str>,
    pub max_access: &'a str,
    pub created_by: Uuid,
}

impl Database {
    /// The organization's active providers, oldest first.
    pub async fn list_org_identity_providers(
        &self,
        org_id: i64,
    ) -> Result<Vec<OrgIdentityProviderListRow>> {
        let rows = sqlx::query_as::<_, OrgIdentityProviderListRow>(
            r#"
            SELECT p.id, p.name, p.issuer, p.tenant, p.jwks_uri, p.max_access, p.created_at,
                   u.name AS created_by_name,
                   (SELECT COUNT(*) FROM org_identity_provider_subjects s
                    WHERE s.identity_provider_id = p.id) AS linked_people
            FROM org_identity_providers p
            LEFT JOIN users u ON u.id = p.created_by
            WHERE p.org_id = $1 AND p.removed_at IS NULL
            ORDER BY p.created_at, p.id
            "#,
        )
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Add a provider. `None` when an active provider (in any organization)
    /// already has this issuer and tenant.
    pub async fn create_org_identity_provider(
        &self,
        new: CreateOrgIdentityProvider<'_>,
    ) -> Result<Option<OrgIdentityProviderRow>> {
        let row = sqlx::query_as::<_, OrgIdentityProviderRow>(sql!(
            r#"
            INSERT INTO org_identity_providers
                (org_id, name, issuer, tenant, jwks_uri, max_access, created_by)
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            ON CONFLICT (issuer, COALESCE(tenant, '')) WHERE removed_at IS NULL DO NOTHING
            RETURNING {OrgIdentityProviderRow}
            "#
        ))
        .bind(new.org_id)
        .bind(new.name)
        .bind(new.issuer)
        .bind(new.tenant)
        .bind(new.jwks_uri)
        .bind(new.max_access)
        .bind(new.created_by)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Remove a provider and revoke every grant it gave. Returns the revoked
    /// grant ids, or `None` when the provider is not the organization's or is
    /// already removed.
    pub async fn remove_org_identity_provider(
        &self,
        org_id: i64,
        id: Uuid,
        removed_by: Uuid,
    ) -> Result<Option<Vec<Uuid>>> {
        let mut tx = self.pool.begin().await?;
        let removed = sqlx::query(
            r#"
            UPDATE org_identity_providers
            SET removed_at = NOW(), removed_by = $3
            WHERE id = $1 AND org_id = $2 AND removed_at IS NULL
            "#,
        )
        .bind(id)
        .bind(org_id)
        .bind(removed_by)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if removed == 0 {
            return Ok(None);
        }
        let revoked: Vec<Uuid> = sqlx::query_scalar(
            r#"
            UPDATE oauth_grants SET revoked_at = NOW()
            WHERE identity_provider_id = $1 AND revoked_at IS NULL
            RETURNING id
            "#,
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(revoked))
    }

    /// The active provider for an assertion's `iss` and `tenant`.
    pub async fn find_identity_provider_for_assertion(
        &self,
        issuer: &str,
        tenant: Option<&str>,
    ) -> Result<Option<OrgIdentityProviderRow>> {
        let row = sqlx::query_as::<_, OrgIdentityProviderRow>(sql!(
            r#"
            SELECT {OrgIdentityProviderRow}
            FROM org_identity_providers
            WHERE issuer = $1 AND COALESCE(tenant, '') = COALESCE($2, '')
              AND removed_at IS NULL
            "#
        ))
        .bind(issuer)
        .bind(tenant)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// The member a provider subject stands for: the linked member while
    /// still in the organization, else a member with this email (which is
    /// then linked). `None`: nobody in the organization.
    pub async fn match_identity_provider_subject(
        &self,
        provider: &OrgIdentityProviderRow,
        subject: &str,
        email: Option<&str>,
    ) -> Result<Option<Uuid>> {
        let linked: Option<Uuid> = sqlx::query_scalar(
            r#"
            SELECT s.user_id FROM org_identity_provider_subjects s
            JOIN organization_members om ON om.user_id = s.user_id AND om.org_id = $3
            WHERE s.identity_provider_id = $1 AND s.subject = $2
            "#,
        )
        .bind(provider.id)
        .bind(subject)
        .bind(provider.org_id)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(user_id) = linked {
            sqlx::query(
                "UPDATE org_identity_provider_subjects SET last_used_at = NOW() \
                 WHERE identity_provider_id = $1 AND subject = $2",
            )
            .bind(provider.id)
            .bind(subject)
            .execute(&self.pool)
            .await?;
            return Ok(Some(user_id));
        }
        let Some(email) = email.filter(|e| !e.trim().is_empty()) else {
            return Ok(None);
        };
        // A subject already linked to someone who left keeps that link: the
        // email does not move it to another member.
        let matched: Option<Uuid> = sqlx::query_scalar(
            r#"
            INSERT INTO org_identity_provider_subjects
                (identity_provider_id, subject, user_id, last_used_at)
            SELECT $1, $2, u.id, NOW()
            FROM users u
            JOIN organization_members om ON om.user_id = u.id AND om.org_id = $4
            WHERE LOWER(u.email) = LOWER($3)
            ORDER BY u.created_at
            LIMIT 1
            ON CONFLICT (identity_provider_id, subject) DO NOTHING
            RETURNING user_id
            "#,
        )
        .bind(provider.id)
        .bind(subject)
        .bind(email.trim())
        .bind(provider.org_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(matched)
    }

    /// Create or refresh the grant a provider gives `user_id` for
    /// `client_id`: limited to the provider's organization, with `access`.
    /// A revoked one is replaced by a fresh grant (new id).
    pub async fn upsert_identity_provider_grant(
        &self,
        client_id: &str,
        user_id: Uuid,
        provider: &OrgIdentityProviderRow,
        access: &str,
    ) -> Result<OAuthGrantRow> {
        sqlx::query(
            "DELETE FROM oauth_grants WHERE client_id = $1 AND user_id = $2 \
             AND identity_provider_id = $3 AND revoked_at IS NOT NULL",
        )
        .bind(client_id)
        .bind(user_id)
        .bind(provider.id)
        .execute(&self.pool)
        .await?;
        let row = sqlx::query_as::<_, OAuthGrantRow>(sql!(
            r#"
            INSERT INTO oauth_grants
                (client_id, user_id, access, allowed_org_ids, identity_provider_id)
            VALUES ($1, $2, $3, ARRAY[$4]::bigint[], $5)
            ON CONFLICT (client_id, user_id, identity_provider_id)
                WHERE identity_provider_id IS NOT NULL
            DO UPDATE SET access = EXCLUDED.access, allowed_org_ids = EXCLUDED.allowed_org_ids
            RETURNING {OAuthGrantRow}
            "#
        ))
        .bind(client_id)
        .bind(user_id)
        .bind(access)
        .bind(provider.org_id)
        .bind(provider.id)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }
}
