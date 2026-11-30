// PostgreSQL repository: Organization Settings, Organizations, Organization Members

pub(super) mod rows;
use rows::*;

use super::Database;
use crate::storage::{ProviderRow, ProviderWithApiKey, UserRow};
use anyhow::Result;
use everruns_server_macros::sql;
use uuid::Uuid;

fn organization_member_cap_lock_key(org_id: i64) -> i64 {
    // Namespace member-capacity locks away from unrelated per-org advisory locks.
    org_id ^ 0x4556_4552_4D45_4D42_i64
}

async fn add_organization_member_with_capacity_in_transaction(
    tx: &mut sqlx::PgConnection,
    org_id: i64,
    user_id: Uuid,
    role: &str,
    max_members: i64,
) -> Result<AddOrganizationMemberOutcome> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(organization_member_cap_lock_key(org_id))
        .execute(&mut *tx)
        .await?;

    let existing = sqlx::query_as::<_, OrganizationMemberRow>(
        sql!("SELECT {OrganizationMemberRow} FROM organization_members WHERE org_id = $1 AND user_id = $2 FOR UPDATE"),
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(existing) = existing {
        return Ok(AddOrganizationMemberOutcome::AlreadyMember(existing));
    }

    let member_count =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM organization_members WHERE org_id = $1")
            .bind(org_id)
            .fetch_one(&mut *tx)
            .await?;
    if member_count >= max_members {
        return Ok(AddOrganizationMemberOutcome::MemberLimitReached);
    }

    let member = sqlx::query_as::<_, OrganizationMemberRow>(sql!(
        r#"
        INSERT INTO organization_members (org_id, user_id, role)
        VALUES ($1, $2, $3)
        RETURNING {OrganizationMemberRow}
        "#
    ))
    .bind(org_id)
    .bind(user_id)
    .bind(role)
    .fetch_one(&mut *tx)
    .await?;
    Ok(AddOrganizationMemberOutcome::Added(member))
}

impl Database {
    // ============================================
    // Organization Settings
    // ============================================

    /// Get organization settings
    pub async fn get_organization_settings(
        &self,
        org_id: i64,
    ) -> Result<Option<OrganizationSettingsRow>> {
        let row = sqlx::query_as::<_, OrganizationSettingsRow>(sql!(
            "SELECT {OrganizationSettingsRow} FROM organization_settings WHERE org_id = $1"
        ))
        .bind(org_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    /// Upsert organization settings (create or update)
    pub async fn upsert_organization_settings(
        &self,
        org_id: i64,
        default_model_id: Option<uuid::Uuid>,
    ) -> Result<OrganizationSettingsRow> {
        let row = sqlx::query_as::<_, OrganizationSettingsRow>(sql!(
            r#"
            INSERT INTO organization_settings (org_id, default_model_id)
            VALUES ($1, $2)
            ON CONFLICT (org_id) DO UPDATE SET
                default_model_id = EXCLUDED.default_model_id,
                default_model_request_defaults = CASE
                    WHEN organization_settings.default_model_id IS DISTINCT FROM EXCLUDED.default_model_id THEN '{}'::jsonb
                    ELSE organization_settings.default_model_request_defaults
                END,
                updated_at = NOW()
            RETURNING {OrganizationSettingsRow}
            "#
        ))
        .bind(org_id)
        .bind(default_model_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn patch_organization_settings(
        &self,
        org_id: i64,
        input: UpdateOrganizationSettings,
    ) -> Result<OrganizationSettingsRow> {
        // The per-service default map is replaced wholesale: `Set` overwrites,
        // `Clear` resets to `{}`, `Unchanged` keeps the stored value. A NULL bind
        // (Unchanged/Clear) collapses to `{}` only when the CASE selects it.
        // Compare model identity inside this write too: validation may have
        // observed an older selection before a concurrent update committed.
        let default_providers_changed = input.default_provider_per_service.is_changed();
        let default_providers_json: Option<serde_json::Value> =
            match input.default_provider_per_service.clone().into_value() {
                Some(map) => Some(serde_json::to_value(map)?),
                None => None,
            };

        let row = sqlx::query_as::<_, OrganizationSettingsRow>(
            sql!(r#"
            INSERT INTO organization_settings (org_id, default_model_id, default_harness_id, base_harness_id, default_provider_per_service, system_decisions, small_model_id, chat_model_id, research_model_id, coding_model_id, monthly_session_limit, monthly_agent_limit, default_model_request_defaults, small_model_request_defaults, coding_model_request_defaults, research_model_request_defaults)
            VALUES ($1, $2, $4, $6, COALESCE($9, '{}'::jsonb), COALESCE($10, 'deployment'), $11, $13, $15, $17, COALESCE($19, $20), COALESCE($21, $22), COALESCE($23, '{}'::jsonb), COALESCE($25, '{}'::jsonb), COALESCE($27, '{}'::jsonb), COALESCE($29, '{}'::jsonb))
            ON CONFLICT (org_id) DO UPDATE SET
                default_model_id = CASE
                    WHEN $3 THEN $2
                    ELSE organization_settings.default_model_id
                END,
                default_harness_id = CASE
                    WHEN $5 THEN $4
                    ELSE organization_settings.default_harness_id
                END,
                base_harness_id = CASE
                    WHEN $7 THEN $6
                    ELSE organization_settings.base_harness_id
                END,
                default_provider_per_service = CASE
                    WHEN $8 THEN COALESCE($9, '{}'::jsonb)
                    ELSE organization_settings.default_provider_per_service
                END,
                system_decisions = COALESCE($10, organization_settings.system_decisions),
                small_model_id = CASE WHEN $12 THEN $11 ELSE organization_settings.small_model_id END,
                chat_model_id = CASE WHEN $14 THEN $13 ELSE organization_settings.chat_model_id END,
                research_model_id = CASE WHEN $16 THEN $15 ELSE organization_settings.research_model_id END,
                coding_model_id = CASE WHEN $18 THEN $17 ELSE organization_settings.coding_model_id END,
                monthly_session_limit = COALESCE($19, organization_settings.monthly_session_limit),
                monthly_agent_limit = COALESCE($21, organization_settings.monthly_agent_limit),
                default_model_request_defaults = CASE
                    WHEN $24 THEN COALESCE($23, '{}'::jsonb)
                    WHEN $3 AND organization_settings.default_model_id IS DISTINCT FROM $2 THEN '{}'::jsonb
                    ELSE organization_settings.default_model_request_defaults
                END,
                small_model_request_defaults = CASE
                    WHEN $26 THEN COALESCE($25, '{}'::jsonb)
                    WHEN $12 AND organization_settings.small_model_id IS DISTINCT FROM $11 THEN '{}'::jsonb
                    ELSE organization_settings.small_model_request_defaults
                END,
                coding_model_request_defaults = CASE
                    WHEN $28 THEN COALESCE($27, '{}'::jsonb)
                    WHEN $18 AND organization_settings.coding_model_id IS DISTINCT FROM $17 THEN '{}'::jsonb
                    ELSE organization_settings.coding_model_request_defaults
                END,
                research_model_request_defaults = CASE
                    WHEN $30 THEN COALESCE($29, '{}'::jsonb)
                    WHEN $16 AND organization_settings.research_model_id IS DISTINCT FROM $15 THEN '{}'::jsonb
                    ELSE organization_settings.research_model_request_defaults
                END,
                updated_at = NOW()
            RETURNING {OrganizationSettingsRow}
            "#),
        )
        .bind(org_id)
        .bind(input.default_model_id.clone().into_value().map(|id| id.uuid()))
        .bind(input.default_model_id.is_changed())
        .bind(input.default_harness_id.clone().into_value().map(|id| id.uuid()))
        .bind(input.default_harness_id.is_changed())
        .bind(input.base_harness_id.clone().into_value().map(|id| id.uuid()))
        .bind(input.base_harness_id.is_changed())
        .bind(default_providers_changed)
        .bind(default_providers_json)
        .bind(input.system_decisions.map(crate::storage::SystemDecisions::as_str))
        .bind(input.small_model_id.clone().into_value().map(|id| id.uuid()))
        .bind(input.small_model_id.is_changed())
        .bind(input.chat_model_id.clone().into_value().map(|id| id.uuid()))
        .bind(input.chat_model_id.is_changed())
        .bind(input.research_model_id.clone().into_value().map(|id| id.uuid()))
        .bind(input.research_model_id.is_changed())
        .bind(input.coding_model_id.clone().into_value().map(|id| id.uuid()))
        .bind(input.coding_model_id.is_changed())
        .bind(input.monthly_session_limit)
        .bind(crate::domains::organizations::types::DEFAULT_MONTHLY_SESSION_LIMIT)
        .bind(input.monthly_agent_limit)
        .bind(crate::domains::organizations::types::DEFAULT_MONTHLY_AGENT_LIMIT)
        .bind(input.default_model_request_defaults.clone().into_value().map(sqlx::types::Json))
        .bind(input.default_model_request_defaults.is_changed())
        .bind(input.small_model_request_defaults.clone().into_value().map(sqlx::types::Json))
        .bind(input.small_model_request_defaults.is_changed())
        .bind(input.coding_model_request_defaults.clone().into_value().map(sqlx::types::Json))
        .bind(input.coding_model_request_defaults.is_changed())
        .bind(input.research_model_request_defaults.clone().into_value().map(sqlx::types::Json))
        .bind(input.research_model_request_defaults.is_changed())
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    /// Get a provider with its decrypted API key from database.
    ///
    /// Note: Environment variable fallback (DEFAULT_*_API_KEY) is handled
    /// at the service layer (ProviderResolverService), not here.
    pub fn get_provider_with_api_key(
        &self,
        provider: &ProviderRow,
        encryption: &super::super::EncryptionService,
    ) -> Result<ProviderWithApiKey> {
        let api_key = if let Some(ref encrypted) = provider.api_key_encrypted {
            Some(encryption.decrypt_to_string(encrypted)?)
        } else {
            None
        };

        // Convert settings from sqlx JsonValue to serde_json::Value
        let settings: serde_json::Value =
            serde_json::from_str(&provider.settings.to_string()).unwrap_or_default();

        Ok(ProviderWithApiKey {
            id: provider.id,
            name: provider.name.clone(),
            provider_type: provider.provider_type.clone(),
            base_url: provider.base_url.clone(),
            api_key,
            settings,
        })
    }

    // ============================================
    // Organizations
    // ============================================

    pub async fn create_organization(
        &self,
        input: CreateOrganizationRow,
    ) -> Result<OrganizationRow> {
        let row = sqlx::query_as::<_, OrganizationRow>(sql!(
            r#"
            INSERT INTO organizations (public_id, name, created_by)
            VALUES ($1, $2, $3)
            RETURNING {OrganizationRow}
            "#
        ))
        .bind(&input.public_id)
        .bind(&input.name)
        .bind(input.created_by)
        .fetch_one(&self.pool)
        .await?;

        Ok(row)
    }

    /// Create organization with specific org_id (for seeding).
    /// Returns None if org_id already exists.
    pub async fn create_organization_with_id(
        &self,
        org_id: i64,
        input: CreateOrganizationRow,
    ) -> Result<Option<OrganizationRow>> {
        let row = sqlx::query_as::<_, OrganizationRow>(sql!(
            r#"
            -- Seeded orgs (default org) are created already-onboarded so their
            -- members are never sent to /setup. See migration 090.
            INSERT INTO organizations (org_id, public_id, name, created_by, onboarding_completed_at)
            VALUES ($1, $2, $3, $4, NOW())
            ON CONFLICT (org_id) DO NOTHING
            RETURNING {OrganizationRow}
            "#
        ))
        .bind(org_id)
        .bind(&input.public_id)
        .bind(&input.name)
        .bind(input.created_by)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    pub async fn get_organization(&self, org_id: i64) -> Result<Option<OrganizationRow>> {
        let row = sqlx::query_as::<_, OrganizationRow>(
            r#"
            SELECT org_id, public_id, name, created_at, updated_at, external_id, onboarding_completed_at
            FROM organizations
            WHERE org_id = $1
            "#,
        )
        .bind(org_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    pub async fn get_organization_by_public_id(
        &self,
        public_id: &str,
    ) -> Result<Option<OrganizationRow>> {
        let row = sqlx::query_as::<_, OrganizationRow>(
            r#"
            SELECT org_id, public_id, name, created_at, updated_at, external_id, onboarding_completed_at
            FROM organizations
            WHERE public_id = $1
            "#,
        )
        .bind(public_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    pub async fn list_organizations(&self) -> Result<Vec<OrganizationRow>> {
        let rows = sqlx::query_as::<_, OrganizationRow>(
            r#"
            SELECT org_id, public_id, name, created_at, updated_at, external_id, onboarding_completed_at
            FROM organizations
            ORDER BY created_at DESC
            "#,
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(rows)
    }

    pub async fn update_organization(
        &self,
        org_id: i64,
        input: UpdateOrganization,
    ) -> Result<Option<OrganizationRow>> {
        let row = sqlx::query_as::<_, OrganizationRow>(
            r#"
            UPDATE organizations
            SET
                name = COALESCE($2, name),
                updated_at = NOW()
            WHERE org_id = $1
            RETURNING org_id, public_id, name, created_at, updated_at, external_id, onboarding_completed_at
            "#,
        )
        .bind(org_id)
        .bind(&input.name)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    /// Idempotently mark an org's onboarding complete. Sets the timestamp only
    /// when it is currently NULL, so a skip-then-finish sequence or duplicate
    /// calls never move the recorded completion time.
    pub async fn mark_org_onboarding_complete(&self, org_id: i64) -> Result<()> {
        sqlx::query(
            r#"
            UPDATE organizations
            SET onboarding_completed_at = NOW(), updated_at = NOW()
            WHERE org_id = $1 AND onboarding_completed_at IS NULL
            "#,
        )
        .bind(org_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_organization(&self, org_id: i64) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        // Required-initializer rollback must also remove the newly provisioned
        // operator Agent. Other authored resources retain their FK protection.
        sqlx::query(
            "DELETE FROM agents WHERE org_id = $1 AND is_built_in AND name = 'platform-chat'",
        )
        .bind(org_id)
        .execute(&mut *tx)
        .await?;
        let result = sqlx::query("DELETE FROM organizations WHERE org_id = $1")
            .bind(org_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(result.rows_affected() > 0)
    }

    // ============================================
    // Organization Members
    // ============================================

    pub async fn add_organization_member(
        &self,
        org_id: i64,
        user_id: Uuid,
        role: &str,
    ) -> Result<OrganizationMemberRow> {
        let row = sqlx::query_as::<_, OrganizationMemberRow>(sql!(
            r#"
            INSERT INTO organization_members (org_id, user_id, role)
            VALUES ($1, $2, $3)
            ON CONFLICT (org_id, user_id) DO UPDATE SET role = EXCLUDED.role
            RETURNING {OrganizationMemberRow}
            "#
        ))
        .bind(org_id)
        .bind(user_id)
        .bind(role)
        .fetch_one(&self.pool)
        .await?;

        Ok(row)
    }

    pub async fn add_organization_member_with_capacity(
        &self,
        org_id: i64,
        user_id: Uuid,
        role: &str,
        max_members: i64,
    ) -> Result<AddOrganizationMemberOutcome> {
        let mut tx = self.pool.begin().await?;
        let outcome = add_organization_member_with_capacity_in_transaction(
            &mut tx,
            org_id,
            user_id,
            role,
            max_members,
        )
        .await?;
        tx.commit().await?;
        Ok(outcome)
    }

    pub async fn remove_organization_member(&self, org_id: i64, user_id: Uuid) -> Result<bool> {
        let result =
            sqlx::query("DELETE FROM organization_members WHERE org_id = $1 AND user_id = $2")
                .bind(org_id)
                .bind(user_id)
                .execute(&self.pool)
                .await?;

        Ok(result.rows_affected() > 0)
    }

    pub async fn list_organization_members(
        &self,
        org_id: i64,
    ) -> Result<Vec<OrganizationMemberRow>> {
        let rows = sqlx::query_as::<_, OrganizationMemberRow>(sql!(
            r#"
            SELECT {OrganizationMemberRow}
            FROM organization_members
            WHERE org_id = $1
            ORDER BY created_at DESC
            "#
        ))
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows)
    }

    /// List members with user info (for API responses)
    pub async fn list_organization_members_with_users(
        &self,
        org_id: i64,
    ) -> Result<Vec<OrganizationMemberWithUserRow>> {
        let rows = sqlx::query_as::<_, OrganizationMemberWithUserRow>(
            r#"
            SELECT u.id as user_id, u.email, u.name, u.avatar_url, om.role, om.created_at as joined_at
            FROM organization_members om
            JOIN users u ON u.id = om.user_id
            WHERE om.org_id = $1
            ORDER BY om.created_at
            "#,
        )
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows)
    }

    /// Get a specific organization member with user info
    pub async fn get_organization_member(
        &self,
        org_id: i64,
        user_id: Uuid,
    ) -> Result<Option<OrganizationMemberWithUserRow>> {
        let row = sqlx::query_as::<_, OrganizationMemberWithUserRow>(
            r#"
            SELECT u.id as user_id, u.email, u.name, u.avatar_url, om.role, om.created_at as joined_at
            FROM organization_members om
            JOIN users u ON u.id = om.user_id
            WHERE om.org_id = $1 AND om.user_id = $2
            "#,
        )
        .bind(org_id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    /// Update a member's role
    pub async fn update_organization_member_role(
        &self,
        org_id: i64,
        user_id: Uuid,
        role: &str,
    ) -> Result<Option<OrganizationMemberRow>> {
        let row = sqlx::query_as::<_, OrganizationMemberRow>(sql!(
            r#"
            UPDATE organization_members SET role = $3
            WHERE org_id = $1 AND user_id = $2
            RETURNING {OrganizationMemberRow}
            "#
        ))
        .bind(org_id)
        .bind(user_id)
        .bind(role)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    /// Count owners in an organization (for preventing last owner removal)
    pub async fn count_organization_owners(&self, org_id: i64) -> Result<i64> {
        let row: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM organization_members WHERE org_id = $1 AND role = 'owner'",
        )
        .bind(org_id)
        .fetch_one(&self.pool)
        .await?;

        Ok(row.0)
    }

    /// Count organizations created by a user (for resource limits).
    pub async fn count_user_created_organizations(&self, user_id: Uuid) -> Result<i64> {
        let row: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organizations WHERE created_by = $1")
                .bind(user_id)
                .fetch_one(&self.pool)
                .await?;
        Ok(row.0)
    }

    /// Count members in an organization (for resource limits).
    pub async fn count_organization_members(&self, org_id: i64) -> Result<i64> {
        let row: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM organization_members WHERE org_id = $1")
                .bind(org_id)
                .fetch_one(&self.pool)
                .await?;
        Ok(row.0)
    }

    /// The user's memberships, earliest-joined first.
    ///
    /// The first row is the default org wherever a caller names none (MCP
    /// OAuth / JWT without `x-org-id` or the org cookie, login cookie minting).
    /// There is no stored default-org preference in the schema, so the default
    /// must come from something the user controls: the order they joined.
    /// Ordering by org name let any org admin who got a user into their org
    /// (an org named `!!!` sorts first) capture that user's default tenant
    /// (TM-AUTHZ-027). `org_id` breaks ties for a deterministic order.
    pub async fn list_user_organizations(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<OrganizationWithRoleRow>> {
        let rows = sqlx::query_as::<_, OrganizationWithRoleRow>(
            r#"
            SELECT o.org_id, o.public_id, o.name, om.role
            FROM organizations o
            JOIN organization_members om ON o.org_id = om.org_id
            WHERE om.user_id = $1
            ORDER BY om.created_at, o.org_id
            "#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows)
    }

    pub async fn is_organization_member(&self, org_id: i64, user_id: Uuid) -> Result<bool> {
        let row: Option<(i32,)> = sqlx::query_as(
            r#"
            SELECT 1 as exists_flag
            FROM organization_members
            WHERE org_id = $1 AND user_id = $2
            "#,
        )
        .bind(org_id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.is_some())
    }

    /// Get user by external identity provider ID
    pub async fn get_user_by_external_id(&self, external_id: &str) -> Result<Option<UserRow>> {
        let row = sqlx::query_as::<_, UserRow>(sql!(
            r#"
            SELECT {UserRow}
            FROM users
            WHERE external_id = $1
            "#
        ))
        .bind(external_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    /// Get organization by external identity provider ID
    pub async fn get_organization_by_external_id(
        &self,
        external_id: &str,
    ) -> Result<Option<OrganizationRow>> {
        let row = sqlx::query_as::<_, OrganizationRow>(
            r#"
            SELECT org_id, public_id, name, created_at, updated_at, external_id, onboarding_completed_at
            FROM organizations
            WHERE external_id = $1
            "#,
        )
        .bind(external_id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row)
    }

    /// Upsert organization by external ID (for external auth provider sync)
    pub async fn upsert_org_by_external_id(
        &self,
        external_id: &str,
        public_id: &str,
        name: &str,
    ) -> Result<OrganizationRow> {
        let row = sqlx::query_as::<_, OrganizationRow>(
            r#"
            -- Externally-synced orgs are managed by the identity provider and are
            -- created already-onboarded. See migration 090.
            INSERT INTO organizations (public_id, name, external_id, onboarding_completed_at)
            VALUES ($1, $2, $3, NOW())
            ON CONFLICT (external_id) DO UPDATE SET name = EXCLUDED.name, updated_at = NOW()
            RETURNING org_id, public_id, name, created_at, updated_at, external_id, onboarding_completed_at
            "#,
        )
        .bind(public_id)
        .bind(name)
        .bind(external_id)
        .fetch_one(&self.pool)
        .await?;

        Ok(row)
    }

    /// Ensure user is a member of organization with the given role (upsert).
    /// Updates the role if the membership already exists.
    pub async fn ensure_membership(&self, user_id: Uuid, org_id: i64, role: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO organization_members (org_id, user_id, role) VALUES ($1, $2, $3) \
             ON CONFLICT (org_id, user_id) DO UPDATE \
             SET role = EXCLUDED.role \
             WHERE organization_members.role IS DISTINCT FROM EXCLUDED.role",
        )
        .bind(org_id)
        .bind(user_id)
        .bind(role)
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Reconcile org memberships to match an authoritative list from an external
    /// identity provider. Adds missing members, updates changed roles, and
    /// removes members not present in the authoritative list.
    ///
    /// Runs inside a transaction for atomicity. Duplicate user_ids in the
    /// authoritative list are deduplicated (last wins).
    ///
    /// Returns `(added, updated, removed)` counts.
    pub async fn reconcile_memberships(
        &self,
        org_id: i64,
        authoritative: &[(Uuid, String)],
    ) -> Result<(usize, usize, usize)> {
        // Deduplicate authoritative input (last occurrence wins)
        let auth_map: std::collections::HashMap<Uuid, &str> = authoritative
            .iter()
            .map(|(uid, role)| (*uid, role.as_str()))
            .collect();

        let mut tx = self.pool.begin().await?;

        // Read current memberships inside the transaction (lock rows)
        let current: Vec<OrganizationMemberRow> = sqlx::query_as(sql!(
            "SELECT {OrganizationMemberRow} \
             FROM organization_members WHERE org_id = $1 FOR UPDATE"
        ))
        .bind(org_id)
        .fetch_all(&mut *tx)
        .await?;

        let current_map: std::collections::HashMap<Uuid, String> =
            current.into_iter().map(|m| (m.user_id, m.role)).collect();

        let mut added = 0usize;
        let mut updated = 0usize;
        let mut removed = 0usize;

        // Add or update from the deduped map
        for (user_id, role) in &auth_map {
            match current_map.get(user_id) {
                None => {
                    sqlx::query(
                        "INSERT INTO organization_members (org_id, user_id, role) VALUES ($1, $2, $3)",
                    )
                    .bind(org_id)
                    .bind(user_id)
                    .bind(role)
                    .execute(&mut *tx)
                    .await?;
                    added += 1;
                }
                Some(existing_role) if existing_role != role => {
                    sqlx::query(
                        "UPDATE organization_members SET role = $1 \
                         WHERE org_id = $2 AND user_id = $3",
                    )
                    .bind(role)
                    .bind(org_id)
                    .bind(user_id)
                    .execute(&mut *tx)
                    .await?;
                    updated += 1;
                }
                _ => {} // unchanged
            }
        }

        // Remove members not in authoritative list
        for user_id in current_map.keys() {
            if !auth_map.contains_key(user_id) {
                sqlx::query("DELETE FROM organization_members WHERE org_id = $1 AND user_id = $2")
                    .bind(org_id)
                    .bind(user_id)
                    .execute(&mut *tx)
                    .await?;
                removed += 1;
            }
        }

        tx.commit().await?;

        Ok((added, updated, removed))
    }

    // ============================================
    // Organization Task Webhooks
    // ============================================

    pub async fn list_org_task_webhooks(&self, org_id: i64) -> Result<Vec<OrgTaskWebhookRow>> {
        let rows = sqlx::query_as::<_, OrgTaskWebhookRow>(sql!(
            r#"
            SELECT {OrgTaskWebhookRow}
            FROM organization_task_webhooks
            WHERE org_id = $1
            ORDER BY created_at ASC
            "#
        ))
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn list_enabled_org_task_webhooks(
        &self,
        org_id: i64,
    ) -> Result<Vec<OrgTaskWebhookRow>> {
        let rows = sqlx::query_as::<_, OrgTaskWebhookRow>(sql!(
            r#"
            SELECT {OrgTaskWebhookRow}
            FROM organization_task_webhooks
            WHERE org_id = $1 AND enabled = TRUE
            ORDER BY created_at ASC
            "#
        ))
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn create_org_task_webhook(
        &self,
        input: CreateOrgTaskWebhook,
    ) -> Result<OrgTaskWebhookRow> {
        let row = sqlx::query_as::<_, OrgTaskWebhookRow>(sql!(
            r#"
            INSERT INTO organization_task_webhooks (public_id, org_id, url, secret, enabled)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING {OrgTaskWebhookRow}
            "#
        ))
        .bind(&input.public_id)
        .bind(input.org_id)
        .bind(&input.url)
        .bind(&input.secret)
        .bind(input.enabled)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn get_org_task_webhook(
        &self,
        org_id: i64,
        public_id: &str,
    ) -> Result<Option<OrgTaskWebhookRow>> {
        let row = sqlx::query_as::<_, OrgTaskWebhookRow>(sql!(
            r#"
            SELECT {OrgTaskWebhookRow}
            FROM organization_task_webhooks
            WHERE org_id = $1 AND public_id = $2
            "#
        ))
        .bind(org_id)
        .bind(public_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn update_org_task_webhook(
        &self,
        org_id: i64,
        public_id: &str,
        input: UpdateOrgTaskWebhook,
    ) -> Result<Option<OrgTaskWebhookRow>> {
        let row = sqlx::query_as::<_, OrgTaskWebhookRow>(sql!(
            r#"
            UPDATE organization_task_webhooks SET
                url = CASE WHEN $3 THEN $4 ELSE url END,
                secret = CASE WHEN $5 THEN $6 ELSE secret END,
                enabled = CASE WHEN $7 THEN $8 ELSE enabled END,
                updated_at = NOW()
            WHERE org_id = $1 AND public_id = $2
            RETURNING {OrgTaskWebhookRow}
            "#
        ))
        .bind(org_id)
        .bind(public_id)
        .bind(input.url.is_some())
        .bind(input.url.as_deref())
        .bind(input.secret.is_some())
        .bind(input.secret.as_ref().and_then(|s| s.as_deref()))
        .bind(input.enabled.is_some())
        .bind(input.enabled)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn delete_org_task_webhook(&self, org_id: i64, public_id: &str) -> Result<bool> {
        let result = sqlx::query(
            "DELETE FROM organization_task_webhooks WHERE org_id = $1 AND public_id = $2",
        )
        .bind(org_id)
        .bind(public_id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    // ============================================
    // Organization Invitations (EVE-602)
    // ============================================

    pub async fn create_org_invitation(
        &self,
        input: CreateOrgInvitation,
    ) -> Result<OrgInvitationRow> {
        let row = sqlx::query_as::<_, OrgInvitationRow>(
            sql!(r#"
            INSERT INTO org_invitations (public_id, org_id, email, role, invited_by, token_hash, expires_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            RETURNING {OrgInvitationRow}
            "#),
        )
        .bind(&input.public_id)
        .bind(input.org_id)
        .bind(&input.email)
        .bind(&input.role)
        .bind(input.invited_by)
        .bind(&input.token_hash)
        .bind(input.expires_at)
        .fetch_one(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn list_pending_org_invitations(&self, org_id: i64) -> Result<Vec<OrgInvitationRow>> {
        let rows = sqlx::query_as::<_, OrgInvitationRow>(sql!(
            r#"
            SELECT {OrgInvitationRow}
            FROM org_invitations
            WHERE org_id = $1 AND accepted_at IS NULL AND revoked_at IS NULL
            ORDER BY created_at DESC
            "#
        ))
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn get_org_invitation_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<OrgInvitationRow>> {
        let row = sqlx::query_as::<_, OrgInvitationRow>(sql!(
            r#"
            SELECT {OrgInvitationRow}
            FROM org_invitations
            WHERE token_hash = $1
            "#
        ))
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn get_org_invitation_by_public_id_and_email(
        &self,
        public_id: &str,
        email: &str,
    ) -> Result<Option<OrgInvitationRow>> {
        let row = sqlx::query_as::<_, OrgInvitationRow>(sql!(
            r#"
            SELECT {OrgInvitationRow}
            FROM org_invitations
            WHERE public_id = $1 AND email = $2
            "#
        ))
        .bind(public_id)
        .bind(email)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn list_outstanding_org_invitations_by_email(
        &self,
        email: &str,
    ) -> Result<Vec<OutstandingOrgInvitationRow>> {
        let rows = sqlx::query_as::<_, OutstandingOrgInvitationRow>(
            r#"
            SELECT i.public_id, i.org_id, o.name AS org_name, i.email, i.role,
                   i.expires_at, i.created_at
            FROM org_invitations i
            JOIN organizations o ON o.org_id = i.org_id
            WHERE i.email = $1
              AND i.accepted_at IS NULL
              AND i.revoked_at IS NULL
              AND i.expires_at > NOW()
            ORDER BY i.created_at DESC
            "#,
        )
        .bind(email)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// The outstanding (not accepted, not revoked) invitation for an email, if
    /// any. Matches the `idx_org_invitations_pending_email` partial unique index
    /// predicate exactly — including expired-but-unrevoked rows — so callers can
    /// reconcile with the constraint before inserting.
    pub async fn get_outstanding_org_invitation_by_email(
        &self,
        org_id: i64,
        email: &str,
    ) -> Result<Option<OrgInvitationRow>> {
        let row = sqlx::query_as::<_, OrgInvitationRow>(sql!(
            r#"
            SELECT {OrgInvitationRow}
            FROM org_invitations
            WHERE org_id = $1 AND email = $2
              AND accepted_at IS NULL AND revoked_at IS NULL
            "#
        ))
        .bind(org_id)
        .bind(email)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn revoke_org_invitation(&self, org_id: i64, public_id: &str) -> Result<bool> {
        let result = sqlx::query(
            r#"
            UPDATE org_invitations
            SET revoked_at = NOW()
            WHERE org_id = $1 AND public_id = $2
              AND accepted_at IS NULL AND revoked_at IS NULL
            "#,
        )
        .bind(org_id)
        .bind(public_id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }

    /// Atomically mark an actionable invitation accepted.
    pub async fn accept_org_invitation(
        &self,
        invitation_id: i64,
        accepted_by: Uuid,
    ) -> Result<Option<OrgInvitationRow>> {
        let row = sqlx::query_as::<_, OrgInvitationRow>(sql!(
            r#"
            UPDATE org_invitations
            SET accepted_at = NOW(), accepted_by = $2
            WHERE id = $1
              AND accepted_at IS NULL
              AND revoked_at IS NULL
              AND expires_at > NOW()
            RETURNING {OrgInvitationRow}
            "#
        ))
        .bind(invitation_id)
        .bind(accepted_by)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row)
    }

    pub async fn accept_org_invitation_with_membership(
        &self,
        invitation_id: i64,
        accepted_by: Uuid,
        max_members: i64,
    ) -> Result<AcceptOrgInvitationOutcome> {
        let mut tx = self.pool.begin().await?;
        let Some(invitation) = sqlx::query_as::<_, OrgInvitationRow>(sql!(
            r#"
            SELECT {OrgInvitationRow}
            FROM org_invitations
            WHERE id = $1
            FOR UPDATE
            "#
        ))
        .bind(invitation_id)
        .fetch_optional(&mut *tx)
        .await?
        else {
            tx.rollback().await?;
            return Ok(AcceptOrgInvitationOutcome::NotActionable);
        };

        if invitation.accepted_at.is_some()
            || invitation.revoked_at.is_some()
            || invitation.expires_at <= chrono::Utc::now()
        {
            tx.rollback().await?;
            return Ok(AcceptOrgInvitationOutcome::NotActionable);
        }

        let role = match add_organization_member_with_capacity_in_transaction(
            &mut tx,
            invitation.org_id,
            accepted_by,
            &invitation.role,
            max_members,
        )
        .await?
        {
            AddOrganizationMemberOutcome::Added(member)
            | AddOrganizationMemberOutcome::AlreadyMember(member) => member.role,
            AddOrganizationMemberOutcome::MemberLimitReached => {
                tx.rollback().await?;
                return Ok(AcceptOrgInvitationOutcome::MemberLimitReached);
            }
        };

        let claimed: Option<(i64,)> = sqlx::query_as(
            r#"
            UPDATE org_invitations
            SET accepted_at = NOW(), accepted_by = $2
            WHERE id = $1
              AND accepted_at IS NULL
              AND revoked_at IS NULL
              AND expires_at > NOW()
            RETURNING id
            "#,
        )
        .bind(invitation.id)
        .bind(accepted_by)
        .fetch_optional(&mut *tx)
        .await?;
        if claimed.is_none() {
            tx.rollback().await?;
            return Ok(AcceptOrgInvitationOutcome::NotActionable);
        }

        tx.commit().await?;
        Ok(AcceptOrgInvitationOutcome::Accepted {
            org_id: invitation.org_id,
            role,
        })
    }
}
