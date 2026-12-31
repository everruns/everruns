// Seeing and taking back what people allowed (console, API, CLI, MCP).
//
// Decision: grants are only given by answering an agent's request, where the
// person reads what they allow. There is no command that creates one.

use super::store::{self, GrantRow, ListFilter};
use super::worker::agent_id;
use crate::domains::agents::{AGENT_MANAGE, AGENT_VIEW};
use crate::domains::audit_logs::record::{AgentAction, AuditEvent};
use crate::domains::common::*;
use crate::storage::CreateAuditLogRow;
use chrono::{DateTime, Utc};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::permissions::{PermissionAccount, PermissionScope, PermissionTarget};
use everruns_contracts::typed_id::{ActorId, AgentId, GrantId, SessionId};
use everruns_core::organization::OrgRole;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Something a person allowed an agent to do.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AgentPermissionGrant {
    /// Prefixed public identifier (`grant_...`).
    #[schema(example = "grant_01933b5a000070008000000000000001")]
    pub id: String,
    /// The agent (`agent_...`); absent for a chat without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "agent_01933b5a000070008000000000000001")]
    pub agent_id: Option<String>,
    /// The agent's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Housekeeping")]
    pub agent_name: Option<String>,
    /// The chat it was given in (`session_...`).
    #[schema(example = "session_01933b5a000070008000000000000001")]
    pub session_id: String,
    /// The permission or group that was allowed.
    #[schema(example = "github.pull_request.merge")]
    pub permission: String,
    /// What was allowed, as the card said it.
    #[schema(example = "Merge pull requests")]
    pub title: String,
    /// The permissions it covers, fixed when it was given.
    #[schema(example = json!(["github.pull_request.merge"]))]
    pub includes: Vec<String>,
    /// What it is limited to; absent means any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PermissionTarget>,
    /// How long it lasts.
    pub scope: PermissionScope,
    /// Whose account the agent uses with it.
    pub acts_as: PermissionAccount,
    /// The person it covers (`identity_...`); absent when it covers the agent
    /// for everyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "identity_01933b5a000070008000000000000001")]
    pub granted_for: Option<String>,
    /// That person's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Ann")]
    pub granted_for_name: Option<String>,
    /// The user who allowed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "01933b5a-0000-7000-8000-000000000001")]
    pub approved_by: Option<Uuid>,
    /// That user's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Bob")]
    pub approved_by_name: Option<String>,
    /// Why, in the agent's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "The checks passed and you asked me to land it.")]
    pub reason: Option<String>,
    /// When it was allowed.
    #[schema(example = "2026-12-29T18:00:00Z")]
    pub created_at: DateTime<Utc>,
    /// When the agent last used it, to the minute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-12-29T18:05:00Z")]
    pub last_used_at: Option<DateTime<Utc>>,
    /// When it was taken back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-12-30T09:00:00Z")]
    pub revoked_at: Option<DateTime<Utc>>,
}

impl From<GrantRow> for AgentPermissionGrant {
    fn from(row: GrantRow) -> Self {
        Self {
            id: GrantId::from_uuid(row.id).to_string(),
            agent_id: row.agent_id.map(agent_id),
            session_id: SessionId::from_uuid(row.session_id).to_string(),
            target: row.target(),
            scope: row.scope(),
            acts_as: if row.acts_as == "person" {
                PermissionAccount::Person
            } else {
                PermissionAccount::Agent
            },
            granted_for: row
                .granted_for_actor_id
                .map(|id| ActorId::from_uuid(id).to_string()),
            permission: row.permission,
            title: row.title,
            includes: row.includes,
            granted_for_name: row.granted_for_name,
            approved_by: row.approved_by_user_id,
            approved_by_name: row.approved_by_name,
            agent_name: row.agent_name,
            reason: row.reason,
            created_at: row.created_at,
            last_used_at: row.used_at,
            revoked_at: row.revoked_at,
        }
    }
}

/// Keep who allowed or took back what, beside the grant itself. Fire and
/// forget, like every audit record.
pub(super) async fn audit(ctx: &Ctx, row: &GrantRow, by: Option<Uuid>, granted: bool) {
    let action = if granted {
        AgentAction::PermissionGranted
    } else {
        AgentAction::PermissionRevoked
    };
    let mut event = AuditEvent::agent(action, ctx.org_id(), by)
        .target("permission_grant", GrantId::from_uuid(row.id).to_string())
        .detail("permission", row.permission.clone())
        .detail("scope", row.scope.clone())
        .detail("acts_as", row.acts_as.clone())
        .detail(
            "session_id",
            SessionId::from_uuid(row.session_id).to_string(),
        );
    if let Some(agent) = row.agent_id {
        event = event.detail("agent_id", agent_id(agent));
    }
    if let Some(target) = &row.target_id {
        event = event.detail("target", target.clone());
    }
    if let Some(person) = row.granted_for_actor_id {
        event = event.detail("granted_for", ActorId::from_uuid(person).to_string());
    }
    let event = event.build();
    let written = ctx
        .db
        .create_audit_log(CreateAuditLogRow {
            org_id: event.org_id,
            actor_id: event.actor_user_id,
            event_type: event.action.as_str().to_string(),
            ip_address: event.ip_address,
            metadata: event.details,
            domain: event.domain.as_str().to_string(),
            action: event.action.as_str().to_string(),
            target_type: event.target.as_ref().map(|t| t.target_type.clone()),
            target_id: event.target.as_ref().map(|t| t.target_id.clone()),
        })
        .await;
    if let Err(error) = written {
        tracing::warn!(error = %error.with_causes(), "permission audit record not written");
    }
}

fn is_admin(ctx: &Ctx) -> bool {
    ctx.caller.is_internal || matches!(ctx.caller.role, OrgRole::Owner | OrgRole::Admin)
}

// ============================================================================
// ListPermissionGrants
// ============================================================================

/// List what people allowed agents to do from chats.
#[derive(Debug, Default, Deserialize, ToSchema, utoipa::IntoParams, Serialize)]
#[into_params(parameter_in = Query)]
pub struct ListPermissionGrants {
    /// Only this agent's (`agent_...`).
    #[serde(default)]
    pub agent_id: Option<String>,
    /// Only those given in this chat (`session_...`).
    #[serde(default)]
    pub session_id: Option<String>,
    /// Only those you allowed.
    #[serde(default, deserialize_with = "deserialize_bool_lenient")]
    pub mine: bool,
    /// Include ones that were taken back.
    #[serde(default, deserialize_with = "deserialize_bool_lenient")]
    pub include_revoked: bool,
}

#[command(
    name = "list_permission_grants",
    http = plain,
    tag = "permissions",
    category = "permissions",
    summary = "List permission grants",
    description = "List what people allowed agents to do from chats, for a chat or from now on, newest first (at most 500). Grants for someone's own account are listed to that person and to organization admins.",
    method = "GET",
    path = "/v1/platform/permission-grants",
    policy = AGENT_VIEW,
    params(ListPermissionGrants),
    cli = CliRoute::new(&["permissions"], "list").with_examples(&[CliExample::new("See what people allowed an agent to do", "everruns permissions list --agent-id agent_01h9",)]),
)]
impl Command for ListPermissionGrants {
    type Output = Vec<AgentPermissionGrant>;

    async fn execute(self, ctx: &Ctx) -> Result<Vec<AgentPermissionGrant>, CommandError> {
        let agent_id = self
            .agent_id
            .as_deref()
            .map(|raw| raw.parse::<AgentId>())
            .transpose()
            .map_err(|e| CommandError::bad_request(format!("Invalid agent ID: {e}")))?;
        let session_id = self
            .session_id
            .as_deref()
            .map(|raw| raw.parse::<SessionId>())
            .transpose()
            .map_err(|e| CommandError::bad_request(format!("Invalid session ID: {e}")))?;
        let rows = store::list(
            ctx.db.pool(),
            ctx.org_id(),
            ListFilter {
                agent_id: agent_id.map(|id| id.uuid()),
                session_id: session_id.map(|id| id.uuid()),
                approved_by: self
                    .mine
                    .then(|| ctx.caller.user_id.unwrap_or_else(Uuid::nil)),
                viewer: ctx.caller.user_id,
                everyone: is_admin(ctx),
                include_revoked: self.include_revoked,
                limit: 500,
            },
        )
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }
}

// ============================================================================
// RevokePermissionGrant
// ============================================================================

/// Take back something a person allowed.
#[derive(Debug, Deserialize, ToSchema, Serialize)]
pub struct RevokePermissionGrant {
    /// Prefixed public identifier (`grant_...`).
    pub id: String,
}

#[command(
    name = "revoke_permission_grant",
    http = plain,
    tag = "permissions",
    category = "permissions",
    summary = "Revoke a permission grant",
    description = "Take back something a person allowed an agent to do. It counts from the agent's next call; the record stays. The person who allowed it, anyone who can edit the agent and organization admins may do it.",
    method = "DELETE",
    path = "/v1/platform/permission-grants/{id}",
    policy = AGENT_VIEW,
    positional = "id",
    cli = CliRoute::new(&["permissions"], "revoke").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Stop an agent from doing something you allowed", "everruns permissions revoke grant_01h9",)]),
)]
impl Command for RevokePermissionGrant {
    type Output = serde_json::Value;

    async fn execute(self, ctx: &Ctx) -> Result<serde_json::Value, CommandError> {
        let id: GrantId = self
            .id
            .parse()
            .map_err(|e| CommandError::bad_request(format!("Invalid grant ID: {e}")))?;
        let pool = ctx.db.pool();
        let row = store::get(pool, ctx.org_id(), id.uuid())
            .await?
            .ok_or_else(|| CommandError::not_found("Permission grant"))?;
        let own =
            row.approved_by_user_id.is_some() && row.approved_by_user_id == ctx.caller.user_id;
        if !own && !is_admin(ctx) {
            // Someone else's own account: not theirs to see or to change.
            if row.acts_as == "person" {
                return Err(CommandError::not_found("Permission grant"));
            }
            AGENT_MANAGE
                .evaluate_with(ctx.permission_resolver.as_ref(), &ctx.caller)
                .map_err(|_| {
                    CommandError::forbidden(
                        "Only someone who can edit the agent may take this back",
                    )
                })?;
        }
        let revoked = store::revoke(pool, ctx.org_id(), id.uuid(), ctx.caller.user_id).await?;
        if revoked {
            audit(ctx, &row, ctx.caller.user_id, false).await;
        }
        Ok(serde_json::json!({ "revoked": true, "changed": revoked }))
    }
}
