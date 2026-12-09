// Actor commands — user-facing operations.
//
// Each struct is the request type, catalog entry, and execution logic.
// inventory::submit! auto-registers for MCP catalog.

use super::queries as q;
use super::types::{
    CreateActorRequest, CreateVirtualUserRow, UpdateActorRequest, UpdateVirtualUser,
};
use super::{VIRTUAL_USER_DANGEROUS, VIRTUAL_USER_MANAGE, VIRTUAL_USER_VIEW};
use crate::domains::common::*;
use crate::domains::users::PrincipalService;
use crate::domains::users::record::PrincipalStatus;
use crate::kernel_imports::{Actor, contracts::typed_id::VirtualUserId};
use serde::Deserialize;
use utoipa::ToSchema;

// ============================================================================
// CreateActor
// ============================================================================

/// Create a new actor (org-scoped runtime account for a consumer or service).
#[derive(Debug, Deserialize, serde::Serialize)]
pub struct CreateActor(pub CreateActorRequest);

impl CommandSchema for CreateActor {
    fn param_schema() -> serde_json::Value {
        delegated_param_schema::<CreateActorRequest>()
    }
}

#[command(
    name = "create_actor",
    category = "actors",
    description = "Create a new actor (org-scoped runtime account for a consumer or service).",
    method = "POST",
    path = "/v1/platform/actors",
    policy = VIRTUAL_USER_MANAGE,
    cli = CliRoute::new(&["actors"], "create").with_examples(&[CliExample::new("Create a service account for unattended agent runs", "everruns actors create --name ops-bot --usage service --description 'Runs the nightly triage' --reason 'Dedicated identity for nightly triage'",)]),
)]
impl Command for CreateActor {
    type Output = Actor;

    async fn execute(self, ctx: &Ctx) -> Result<Actor, CommandError> {
        let req = self.0;

        // Validate locale/timezone
        if let Some(ref locale) = req.locale {
            q::validate_locale(locale)?;
        }
        if let Some(ref tz) = req.timezone {
            q::validate_timezone(tz)?;
        }

        // Persist
        let row = ctx
            .db
            .create_virtual_user(CreateVirtualUserRow {
                usage: req.usage.to_string(),
                org_id: ctx.org_id(),
                id: VirtualUserId::new(),
                name: req.name,
                description: req.description,
                avatar_url: req.avatar_url,
                locale: req.locale,
                timezone: req.timezone,
            })
            .await?;
        let parent = PrincipalService::new(ctx.db.clone())
            .default_owner_principal(&ctx.caller, None)
            .await?;
        PrincipalService::new(ctx.db.clone())
            .ensure_virtual_user_principal(ctx.org_id(), row.id, parent.id)
            .await?;

        q::row_to_identity(&ctx.db, ctx.org_id(), row)
            .await
            .map_err(classify_anyhow)
    }
}

// ============================================================================
// ListActors
// ============================================================================

/// List actors. Supports search and include_archived.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct ListActors {
    /// Account purpose filter. Without one, only end users (people) are listed;
    /// agents' own service identities need `usage=service`.
    #[schema(example = "service")]
    pub usage: Option<crate::domains::virtual_users::record::ActorUsage>,
    /// Search runtime names and descriptions.
    #[schema(example = "Alex")]
    pub search: Option<String>,
    #[serde(default, deserialize_with = "deserialize_bool_lenient")]
    /// Include archived runtime accounts.
    #[schema(example = false)]
    pub include_archived: bool,
    /// Zero-based page offset.
    #[serde(default, deserialize_with = "deserialize_opt_u32_lenient")]
    #[schema(example = 0)]
    pub offset: Option<u32>,
    /// Maximum results per page, capped at the platform pagination limit.
    #[serde(default, deserialize_with = "deserialize_opt_u32_lenient")]
    #[schema(example = 20)]
    pub limit: Option<u32>,
}

#[command(
    name = "list_actors",
    category = "actors",
    description = "List actors by usage and search. Supports pagination (limit/offset) and include_archived.",
    method = "GET",
    path = "/v1/platform/actors",
    policy = VIRTUAL_USER_VIEW,
    cli = CliRoute::new(&["actors"], "list").with_examples(&[CliExample::new("Find service accounts by name", "everruns actors list --usage service --search ops",)]),
)]
impl Command for ListActors {
    type Output = Paginated<Actor>;

    fn output_schema() -> serde_json::Value {
        paginated_output_schema(output_schema_for::<Actor>())
    }
    fn output_shape() -> &'static str {
        "paginated"
    }
    async fn execute(self, ctx: &Ctx) -> Result<Paginated<Actor>, CommandError> {
        let pg = pagination(self.offset, self.limit);
        let usage = self.usage.map(|u| u.to_string());
        let (rows, total) = ctx
            .db
            .list_virtual_users(
                ctx.org_id(),
                self.search.as_deref(),
                self.include_archived,
                usage.as_deref(),
                pg,
            )
            .await?;
        let mut data = Vec::with_capacity(rows.len());
        for row in rows {
            data.push(q::row_to_identity(&ctx.db, ctx.org_id(), row).await?);
        }
        Ok(Paginated {
            data,
            total,
            offset: pg.offset,
            limit: pg.limit,
        })
    }
}

// ============================================================================
// GetActor
// ============================================================================

/// Get a single actor by ID.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct GetActor {
    /// Prefixed public identifier. See [ID Schema](https://everruns.com/docs/advanced/id-schema/).
    pub id: String,
}

#[command(
    name = "get_actor",
    category = "actors",
    description = "Get a single actor by ID.",
    method = "GET",
    path = "/v1/platform/actors/{identity_id}",
    policy = VIRTUAL_USER_VIEW,
    positional = "id",
    cli = CliRoute::new(&["actors"], "get").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Show an actor's profile and status", "everruns actors get identity_01h9",)]),
)]
impl Command for GetActor {
    type Output = Actor;

    async fn execute(self, ctx: &Ctx) -> Result<Actor, CommandError> {
        let identity_id: VirtualUserId = self
            .id
            .parse()
            .map_err(|e| CommandError::bad_request(format!("Invalid identity ID: {e}")))?;

        q::get_by_id(&ctx.db, ctx.org_id(), identity_id)
            .await?
            .ok_or_else(|| CommandError::not_found("Actor"))
    }
}

// ============================================================================
// UpdateVirtualUser
// ============================================================================

/// Update an actor. Only provided fields are changed.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct UpdateActorCmd {
    /// Prefixed public identifier. See [ID Schema](https://everruns.com/docs/advanced/id-schema/).
    pub id: String,
    #[serde(flatten)]
    pub req: UpdateActorRequest,
}

#[command(
    name = "update_actor",
    category = "actors",
    description = "Update an actor. Only provided fields are changed.",
    method = "PATCH",
    path = "/v1/platform/actors/{identity_id}",
    policy = VIRTUAL_USER_MANAGE,
    positional = "id",
    cli = CliRoute::new(&["actors"], "update").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Change an actor's display name", "everruns actors update identity_01h9 --name triage-bot --reason 'Match the team naming'",)]),
)]
impl Command for UpdateActorCmd {
    type Output = Actor;

    async fn execute(self, ctx: &Ctx) -> Result<Actor, CommandError> {
        let identity_id: VirtualUserId = self
            .id
            .parse()
            .map_err(|e| CommandError::bad_request(format!("Invalid identity ID: {e}")))?;

        ensure_visible(ctx, identity_id).await?;
        let req = self.req;

        // Validate locale/timezone if being set
        if let crate::storage::UpdateField::Set(ref locale) = req.locale {
            q::validate_locale(locale)?;
        }
        if let crate::storage::UpdateField::Set(ref tz) = req.timezone {
            q::validate_timezone(tz)?;
        }

        // Persist
        let row = ctx
            .db
            .update_virtual_user(
                ctx.org_id(),
                identity_id,
                UpdateVirtualUser {
                    name: req.name,
                    description: req.description,
                    avatar_url: req.avatar_url,
                    locale: req.locale,
                    timezone: req.timezone,
                    status: req.status.map(|s| s.to_string()),
                },
            )
            .await?
            .ok_or_else(|| CommandError::not_found("Actor"))?;
        let principal_service = PrincipalService::new(ctx.db.clone());
        let parent = match ctx
            .db
            .get_principal_by_subject(ctx.org_id(), "virtual_user", row.id.uuid())
            .await?
            .and_then(|principal| principal.parent_principal_id)
        {
            Some(parent_id) => parent_id,
            None => {
                principal_service
                    .default_owner_principal(&ctx.caller, None)
                    .await?
                    .id
            }
        };
        principal_service
            .ensure_virtual_user_principal(ctx.org_id(), row.id, parent)
            .await?;

        q::row_to_identity(&ctx.db, ctx.org_id(), row)
            .await
            .map_err(classify_anyhow)
    }
}

/// Identities another record manages (an agent key's application, the
/// organization's own) are not actors a person edits: their owner
/// renames and archives them.
async fn ensure_visible(ctx: &Ctx, identity_id: VirtualUserId) -> Result<(), CommandError> {
    match ctx.db.get_virtual_user(ctx.org_id(), identity_id).await? {
        Some(row) if row.usage == "organization" || row.usage == "application" => {
            Err(CommandError::not_found("Actor"))
        }
        _ => Ok(()),
    }
}

async fn ensure_no_live_references(
    ctx: &Ctx,
    identity_id: VirtualUserId,
) -> Result<(), CommandError> {
    ensure_visible(ctx, identity_id).await?;
    if ctx
        .db
        .has_agent_with_identity(ctx.org_id(), identity_id)
        .await?
    {
        return Err(CommandError::conflict(
            "Cannot archive or delete actor while agents still reference it",
        ));
    }

    Ok(())
}

// ============================================================================
// DeleteActor
// ============================================================================

/// Archive an actor (soft delete).
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct DeleteActor {
    /// Prefixed public identifier. See [ID Schema](https://everruns.com/docs/advanced/id-schema/).
    pub id: String,
}

#[command(
    name = "delete_actor",
    category = "actors",
    description = "Archive an actor (soft delete). Can be restored.",
    method = "DELETE",
    path = "/v1/platform/actors/{identity_id}",
    policy = VIRTUAL_USER_MANAGE,
    positional = "id",
    cli = CliRoute::new(&["actors"], "delete").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Archive an actor that is no longer needed; it can be restored", "everruns actors delete identity_01h9 --reason 'Integration decommissioned'",)]),
)]
impl Command for DeleteActor {
    type Output = serde_json::Value;

    async fn execute(self, ctx: &Ctx) -> Result<serde_json::Value, CommandError> {
        let identity_id: VirtualUserId = self
            .id
            .parse()
            .map_err(|e| CommandError::bad_request(format!("Invalid identity ID: {e}")))?;

        ensure_no_live_references(ctx, identity_id).await?;

        let deleted = ctx
            .db
            .delete_virtual_user(ctx.org_id(), identity_id)
            .await?;

        if deleted {
            PrincipalService::new(ctx.db.clone())
                .sync_virtual_user_status(ctx.org_id(), identity_id, PrincipalStatus::Archived)
                .await?;
            Ok(serde_json::json!({"deleted": true}))
        } else {
            Err(CommandError::not_found("Actor"))
        }
    }
}

// ============================================================================
// DestroyActor (hard delete)
// ============================================================================

/// Permanently delete an actor.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct DestroyActor {
    /// Prefixed public identifier. See [ID Schema](https://everruns.com/docs/advanced/id-schema/).
    pub id: String,
}

#[command(
    name = "destroy_actor",
    category = "actors",
    description = "Permanently delete an actor.",
    method = "POST",
    path = "/v1/platform/actors/{identity_id}/delete",
    policy = VIRTUAL_USER_DANGEROUS,
    positional = "id",
    cli = CliRoute::new(&["actors"], "destroy").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Permanently remove an actor", "everruns actors destroy identity_01h9 --reason 'Integration decommissioned'",)]),
)]
impl Command for DestroyActor {
    type Output = serde_json::Value;

    async fn execute(self, ctx: &Ctx) -> Result<serde_json::Value, CommandError> {
        let identity_id: VirtualUserId = self
            .id
            .parse()
            .map_err(|e| CommandError::bad_request(format!("Invalid identity ID: {e}")))?;

        ensure_no_live_references(ctx, identity_id).await?;

        let destroyed = ctx
            .db
            .destroy_virtual_user(ctx.org_id(), identity_id)
            .await?;

        if destroyed {
            PrincipalService::new(ctx.db.clone())
                .sync_virtual_user_status(ctx.org_id(), identity_id, PrincipalStatus::Deleted)
                .await?;
            Ok(serde_json::json!({"destroyed": true}))
        } else {
            Err(CommandError::not_found("Actor"))
        }
    }
}
