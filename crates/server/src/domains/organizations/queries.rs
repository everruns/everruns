use super::types::OrganizationResponse;
use crate::domains::common::{CommandError, Ctx, classify_anyhow};
use crate::storage::{OrganizationRow, OrganizationWithRoleRow, StorageBackend};

pub fn require_user_id(ctx: &Ctx) -> Result<uuid::Uuid, CommandError> {
    ctx.caller
        .user_id
        .ok_or_else(|| CommandError::forbidden("Organizations require an authenticated user"))
}

pub async fn list_user_organizations(
    ctx: &Ctx,
) -> Result<Vec<OrganizationWithRoleRow>, CommandError> {
    ctx.db
        .list_user_organizations(require_user_id(ctx)?)
        .await
        .map_err(classify_anyhow)
}

pub async fn verify_membership(
    ctx: &Ctx,
    org_public_id: &str,
) -> Result<OrganizationWithRoleRow, CommandError> {
    list_user_organizations(ctx)
        .await?
        .into_iter()
        .find(|org| org.public_id == org_public_id)
        .ok_or_else(|| CommandError::not_found("Organization"))
}

pub async fn build_organization_response(
    db: &StorageBackend,
    org_id: i64,
    row: OrganizationRow,
) -> Result<OrganizationResponse, CommandError> {
    let settings = db.get_organization_settings(org_id).await?;

    Ok(OrganizationResponse {
        quality_monitoring: crate::domains::observers::system::policy(db, org_id).await?,
        id: row.public_id,
        name: row.name,
        default_model_id: settings.as_ref().and_then(|s| s.default_model_id),
        default_model_request_defaults: settings
            .as_ref()
            .map(|s| s.default_model_request_defaults.0)
            .unwrap_or_default(),
        small_model_request_defaults: settings
            .as_ref()
            .map(|s| s.small_model_request_defaults.0)
            .unwrap_or_default(),
        coding_model_request_defaults: settings
            .as_ref()
            .map(|s| s.coding_model_request_defaults.0)
            .unwrap_or_default(),
        research_model_request_defaults: settings
            .as_ref()
            .map(|s| s.research_model_request_defaults.0)
            .unwrap_or_default(),
        small_model_id: settings.as_ref().and_then(|s| s.small_model_id),
        chat_model_id: settings.as_ref().and_then(|s| s.chat_model_id),
        research_model_id: settings.as_ref().and_then(|s| s.research_model_id),
        coding_model_id: settings.as_ref().and_then(|s| s.coding_model_id),
        effective_research_model_id: super::research_model::effective_research_model_id(db, org_id)
            .await?,
        monthly_session_limit: settings.as_ref().map_or(
            crate::domains::organizations::types::DEFAULT_MONTHLY_SESSION_LIMIT,
            |s| s.monthly_session_limit,
        ),
        monthly_agent_limit: settings.as_ref().map_or(
            crate::domains::organizations::types::DEFAULT_MONTHLY_AGENT_LIMIT,
            |s| s.monthly_agent_limit,
        ),
        default_harness_id: settings.as_ref().and_then(|s| s.default_harness_id),
        base_harness_id: settings.as_ref().and_then(|s| s.base_harness_id),
        default_provider_per_service: settings
            .as_ref()
            .map(|s| s.default_provider_per_service.0.clone())
            .unwrap_or_default(),
        system_decisions: settings
            .as_ref()
            .map(|s| crate::storage::SystemDecisions::from_db(&s.system_decisions))
            .unwrap_or_default(),
        agentid_agents_per_owner: db.agentid_agents_per_owner_setting(org_id).await?,
        web_search_defaults: db.org_web_search_defaults(org_id).await?,
        background_limits: db.org_background_limits(org_id).await?,
        self_healing: crate::domains::health_issues::self_healing::policy(db, org_id).await,
        tool_approval_policy: db.org_tool_approval_policy(org_id).await?,
        created_at: row.created_at,
        updated_at: row.updated_at,
        onboarding_completed_at: row.onboarding_completed_at,
    })
}
