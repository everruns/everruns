// Role set and role assignment commands (console, API, CLI, MCP).
//
// Decision: managing roles from outside a conversation is an org
// administration act, gated like managing actors. Inside a
// conversation the `roles` capability changes roles as the turn's person,
// under the set's own `can_assign` grants (`worker.rs`).

use super::store::{self, ChangedBy, Holder, SetWrite};
use super::types::{HeldRoleView, RoleHolderView, RoleHoldersView, RoleSet, RoleSetInput};
use super::{ROLE_MANAGE, ROLE_VIEW};
use crate::domains::common::*;
use everruns_contracts::typed_id::{ActorId, RoleSetId};
use serde::Deserialize;
use utoipa::ToSchema;

fn parse_set_id(raw: &str) -> Result<RoleSetId, CommandError> {
    raw.parse()
        .map_err(|e| CommandError::bad_request(format!("Invalid role set ID: {e}")))
}

fn parse_user_id(raw: &str) -> Result<ActorId, CommandError> {
    raw.parse()
        .map_err(|e| CommandError::bad_request(format!("Invalid identity ID: {e}")))
}

pub(super) async fn load(ctx: &Ctx, id: RoleSetId) -> Result<RoleSet, CommandError> {
    let pool = ctx.db.pool();
    let row = store::get_set(pool, ctx.org_id(), id.uuid())
        .await?
        .ok_or_else(|| CommandError::not_found("Role set"))?;
    Ok(RoleSet {
        id: RoleSetId::from_uuid(row.id).to_string(),
        roles: store::definitions(pool, row.id).await?,
        name: row.name,
        description: row.description,
        everyone_steers: row.everyone_steers,
        created_at: row.created_at,
        updated_at: row.updated_at,
        archived_at: row.archived_at,
    })
}

// ============================================================================
// ListRoleSets
// ============================================================================

/// List the org's role sets with their roles.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct ListRoleSets {
    /// Include archived role sets.
    #[serde(default, deserialize_with = "deserialize_bool_lenient")]
    #[schema(example = false)]
    pub include_archived: bool,
}

#[command(
    name = "list_role_sets",
    http = plain,
    tag = "roles",
    category = "roles",
    description = "List the organization's role sets and their roles. An agent uses one through its `roles` capability.",
    method = "GET",
    path = "/v1/platform/role-sets",
    policy = ROLE_VIEW,
    cli = CliRoute::new(&["roles"], "sets").with_examples(&[CliExample::new("See which role sets agents can use", "everruns roles sets",)]),
)]
impl Command for ListRoleSets {
    type Output = Vec<RoleSet>;

    async fn execute(self, ctx: &Ctx) -> Result<Vec<RoleSet>, CommandError> {
        let rows = store::list_sets(ctx.db.pool(), ctx.org_id(), self.include_archived).await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(load(ctx, RoleSetId::from_uuid(row.id)).await?);
        }
        Ok(out)
    }
}

// ============================================================================
// GetRoleSet
// ============================================================================

/// Get one role set.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct GetRoleSet {
    /// Prefixed public identifier (`roleset_...`).
    pub id: String,
}

#[command(
    name = "get_role_set",
    http = plain,
    tag = "roles",
    category = "roles",
    description = "Get a role set and its roles.",
    method = "GET",
    path = "/v1/platform/role-sets/{id}",
    policy = ROLE_VIEW,
    positional = "id",
    cli = CliRoute::new(&["roles"], "get-set").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Show a role set", "everruns roles get-set roleset_01h9",)]),
)]
impl Command for GetRoleSet {
    type Output = RoleSet;

    async fn execute(self, ctx: &Ctx) -> Result<RoleSet, CommandError> {
        load(ctx, parse_set_id(&self.id)?).await
    }
}

// ============================================================================
// ListRoleHolders
// ============================================================================

/// List who holds each role of a set by assignment.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct ListRoleHolders {
    /// Prefixed public identifier (`roleset_...`).
    pub id: String,
}

#[command(
    name = "list_role_holders",
    http = plain,
    tag = "roles",
    category = "roles",
    summary = "List a role set's holders",
    description = "List the actors and agents each role of a set is assigned to. People a rule gives a role to are not listed; the role's rules say who they are.",
    method = "GET",
    path = "/v1/platform/role-sets/{id}/holders",
    policy = ROLE_VIEW,
    positional = "id",
    cli = CliRoute::new(&["roles"], "holders").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("See who holds each role of a set", "everruns roles holders roleset_01h9",)]),
)]
impl Command for ListRoleHolders {
    type Output = Vec<RoleHoldersView>;

    async fn execute(self, ctx: &Ctx) -> Result<Vec<RoleHoldersView>, CommandError> {
        let pool = ctx.db.pool();
        let id = parse_set_id(&self.id)?;
        if store::get_set(pool, ctx.org_id(), id.uuid())
            .await?
            .is_none()
        {
            return Err(CommandError::not_found("Role set"));
        }
        let roles = store::roles_of(pool, id.uuid()).await?;
        let assigned = store::assignments(pool, ctx.org_id(), id.uuid()).await?;
        Ok(roles
            .into_iter()
            .map(|role| RoleHoldersView {
                holders: assigned
                    .iter()
                    .filter(|a| a.role_id == role.id)
                    .filter_map(|a| match (a.actor_id, a.agent_id) {
                        (Some(actor), _) => Some(RoleHolderView {
                            id: ActorId::from_uuid(actor).to_string(),
                            name: a.holder_name.clone(),
                            kind: "actor".into(),
                        }),
                        (_, Some(agent)) => Some(RoleHolderView {
                            id: everruns_contracts::typed_id::AgentId::from_uuid(agent).to_string(),
                            name: a.holder_name.clone(),
                            kind: "agent".into(),
                        }),
                        _ => None,
                    })
                    .collect(),
                role: role.name,
            })
            .collect())
    }
}

// ============================================================================
// CreateRoleSet
// ============================================================================

/// Create a role set with its roles.
#[derive(Debug, Deserialize, serde::Serialize)]
pub struct CreateRoleSet(pub RoleSetInput);

impl CommandSchema for CreateRoleSet {
    fn param_schema() -> serde_json::Value {
        delegated_param_schema::<RoleSetInput>()
    }
}

#[command(
    name = "create_role_set",
    http = created,
    tag = "roles",
    category = "roles",
    summary = "Create a role set",
    description = "Create a role set: named roles, which may steer the agent, which may assign which, and rules that give a role by binding (provider + realm).",
    method = "POST",
    path = "/v1/platform/role-sets",
    policy = ROLE_MANAGE,
    cli = CliRoute::new(&["roles"], "create-set").with_examples(&[CliExample::new("Create a set where only maintainers may give the agent work", "everruns roles create-set --name Repository --everyone-steers false --roles '[{\"name\":\"Maintainer\",\"can_assign\":[\"Maintainer\"]}]' --reason 'Housekeeping takes work from maintainers only'",)]),
)]
impl Command for CreateRoleSet {
    type Output = RoleSet;

    async fn execute(self, ctx: &Ctx) -> Result<RoleSet, CommandError> {
        let input = self.0;
        input.validate()?;
        let id = store::create_set(
            ctx.db.pool(),
            ctx.org_id(),
            SetWrite {
                name: &input.name,
                description: input.description.as_deref(),
                everyone_steers: input.everyone_steers,
                roles: &input.roles,
            },
        )
        .await
        .map_err(classify_anyhow)?;
        load(ctx, RoleSetId::from_uuid(id)).await
    }
}

// ============================================================================
// UpdateRoleSet
// ============================================================================

/// Replace a role set's fields and roles.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct UpdateRoleSet {
    /// Prefixed public identifier (`roleset_...`).
    pub id: String,
    #[serde(flatten)]
    pub set: RoleSetInput,
}

#[command(
    name = "update_role_set",
    http = plain,
    tag = "roles",
    category = "roles",
    summary = "Replace a role set",
    description = "Replace a role set's name, description, steering default and roles. A role kept by name keeps its holders; a role left out is archived and its assignments stop counting.",
    method = "PUT",
    path = "/v1/platform/role-sets/{id}",
    policy = ROLE_MANAGE,
    positional = "id",
    cli = CliRoute::new(&["roles"], "update-set").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Let everyone give the agent work again", "everruns roles update-set roleset_01h9 --name Repository --everyone-steers true --roles '[{\"name\":\"Maintainer\"}]' --reason 'Open the agent to the whole team'",)]),
)]
impl Command for UpdateRoleSet {
    type Output = RoleSet;

    async fn execute(self, ctx: &Ctx) -> Result<RoleSet, CommandError> {
        let id = parse_set_id(&self.id)?;
        self.set.validate()?;
        let updated = store::update_set(
            ctx.db.pool(),
            ctx.org_id(),
            id.uuid(),
            SetWrite {
                name: &self.set.name,
                description: self.set.description.as_deref(),
                everyone_steers: self.set.everyone_steers,
                roles: &self.set.roles,
            },
        )
        .await
        .map_err(classify_anyhow)?;
        if !updated {
            return Err(CommandError::not_found("Role set"));
        }
        load(ctx, id).await
    }
}

// ============================================================================
// DeleteRoleSet
// ============================================================================

/// Archive a role set.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct DeleteRoleSet {
    /// Prefixed public identifier (`roleset_...`).
    pub id: String,
}

#[command(
    name = "delete_role_set",
    http = plain,
    tag = "roles",
    category = "roles",
    description = "Archive a role set. Agents that still name it hold no role and nobody may steer them until they name another set.",
    method = "DELETE",
    path = "/v1/platform/role-sets/{id}",
    policy = ROLE_MANAGE,
    positional = "id",
    cli = CliRoute::new(&["roles"], "delete-set").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Archive a role set no agent uses", "everruns roles delete-set roleset_01h9 --reason 'Replaced by the Repository set'",)]),
)]
impl Command for DeleteRoleSet {
    type Output = serde_json::Value;

    async fn execute(self, ctx: &Ctx) -> Result<serde_json::Value, CommandError> {
        let id = parse_set_id(&self.id)?;
        if store::archive_set(ctx.db.pool(), ctx.org_id(), id.uuid()).await? {
            Ok(serde_json::json!({ "deleted": true }))
        } else {
            Err(CommandError::not_found("Role set"))
        }
    }
}

// ============================================================================
// AssignRole / RemoveRole
// ============================================================================

/// Give a role to an actor (a person) or an agent.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct AssignRole {
    /// The role set (`roleset_...`).
    pub id: String,
    /// Role name in the set.
    #[schema(example = "Maintainer")]
    pub role: String,
    /// The holder: an actor (`identity_...`) or an agent (`agent_...`).
    pub holder: String,
}

/// An actor or an agent of the org, by its prefixed id.
async fn parse_holder(ctx: &Ctx, raw: &str) -> Result<Holder, CommandError> {
    let pool = ctx.db.pool();
    if let Ok(agent) = raw.trim().parse::<everruns_contracts::typed_id::AgentId>() {
        store::agent_name(pool, ctx.org_id(), agent.uuid())
            .await?
            .ok_or_else(|| CommandError::not_found("Agent"))?;
        return Ok(Holder::Agent(agent.uuid()));
    }
    // The console asks what the person reading a card may answer.
    if raw.trim() == "me" {
        let user = ctx
            .caller
            .user_id
            .ok_or_else(|| CommandError::bad_request("`me` needs a signed-in person"))?;
        return super::worker::approver_identity(ctx, user)
            .await
            .map(Holder::Actor)
            .ok_or_else(|| CommandError::not_found("Actor"));
    }
    let actor = parse_user_id(raw.trim())?;
    store::active_user(pool, ctx.org_id(), actor)
        .await?
        .ok_or_else(|| CommandError::not_found("Actor"))?;
    Ok(Holder::Actor(actor))
}

async fn target(
    ctx: &Ctx,
    set: &str,
    role: &str,
    holder: &str,
) -> Result<(uuid::Uuid, Holder), CommandError> {
    let set = parse_set_id(set)?;
    let holder = parse_holder(ctx, holder).await?;
    let pool = ctx.db.pool();
    let set_row = store::get_set(pool, ctx.org_id(), set.uuid())
        .await?
        .filter(|row| row.archived_at.is_none())
        .ok_or_else(|| CommandError::not_found("Role set"))?;
    let role = store::role_by_name(pool, set_row.id, role)
        .await?
        .ok_or_else(|| CommandError::not_found("Role"))?;
    Ok((role.id, holder))
}

fn changed_by(ctx: &Ctx) -> Result<ChangedBy, CommandError> {
    ctx.caller
        .user_id
        .map(ChangedBy::User)
        .ok_or_else(|| CommandError::forbidden("Roles are assigned by a person"))
}

#[command(
    name = "assign_role",
    http = plain,
    tag = "roles",
    category = "roles",
    summary = "Assign a role",
    description = "Give a role of a role set to an actor (a person) or an agent. Org membership is untouched.",
    method = "POST",
    path = "/v1/platform/role-sets/{id}/assignments",
    policy = ROLE_MANAGE,
    positional = "id",
    cli = CliRoute::new(&["roles"], "assign").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Make a Slack person a maintainer", "everruns roles assign roleset_01h9 --role Maintainer --holder identity_01h9 --reason 'Owns the repository'",)]),
)]
impl Command for AssignRole {
    type Output = serde_json::Value;

    async fn execute(self, ctx: &Ctx) -> Result<serde_json::Value, CommandError> {
        let (role, user) = target(ctx, &self.id, &self.role, &self.holder).await?;
        let changed = store::assign(
            ctx.db.pool(),
            ctx.org_id(),
            role,
            user,
            changed_by(ctx)?,
            None,
        )
        .await?;
        Ok(serde_json::json!({ "assigned": true, "changed": changed }))
    }
}

/// Take a role from an actor or an agent.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct RemoveRole {
    /// The role set (`roleset_...`).
    pub id: String,
    /// Role name in the set.
    #[schema(example = "Maintainer")]
    pub role: String,
    /// The holder: an actor (`identity_...`) or an agent (`agent_...`).
    pub holder: String,
}

#[command(
    name = "remove_role",
    http = plain,
    tag = "roles",
    category = "roles",
    description = "Take an assigned role from an actor or an agent. A role a rule gives stays until the rule or the binding goes.",
    method = "POST",
    path = "/v1/platform/role-sets/{id}/assignments/remove",
    policy = ROLE_MANAGE,
    positional = "id",
    cli = CliRoute::new(&["roles"], "remove").with_args(&[CliArg::new("id").at(1)]).with_examples(&[CliExample::new("Take the maintainer role away", "everruns roles remove roleset_01h9 --role Maintainer --holder identity_01h9 --reason 'Left the team'",)]),
)]
impl Command for RemoveRole {
    type Output = serde_json::Value;

    async fn execute(self, ctx: &Ctx) -> Result<serde_json::Value, CommandError> {
        let (role, user) = target(ctx, &self.id, &self.role, &self.holder).await?;
        let changed =
            store::remove(ctx.db.pool(), ctx.org_id(), role, user, changed_by(ctx)?).await?;
        Ok(serde_json::json!({ "removed": true, "changed": changed }))
    }
}

// ============================================================================
// ListHolderRoles
// ============================================================================

/// The roles an actor or an agent holds in every role set.
#[derive(Debug, Deserialize, ToSchema, serde::Serialize)]
pub struct ListHolderRoles {
    /// An actor (`identity_...`), an agent (`agent_...`), or `me`.
    pub holder: String,
}

#[command(
    name = "list_holder_roles",
    http = plain,
    tag = "roles",
    category = "roles",
    summary = "List a holder's roles",
    description = "List the roles an actor (a person) or an agent holds in every role set, assigned or given by a rule.",
    method = "GET",
    path = "/v1/platform/role-holders/{holder}/roles",
    policy = ROLE_VIEW,
    positional = "holder",
    cli = CliRoute::new(&["roles"], "of").with_args(&[CliArg::new("holder").at(1)]).with_examples(&[CliExample::new("See what a person may ask agents to do", "everruns roles of identity_01h9",)]),
)]
impl Command for ListHolderRoles {
    type Output = Vec<HeldRoleView>;

    async fn execute(self, ctx: &Ctx) -> Result<Vec<HeldRoleView>, CommandError> {
        let holder = parse_holder(ctx, &self.holder).await?;
        Ok(store::held_everywhere(ctx.db.pool(), ctx.org_id(), holder)
            .await?
            .into_iter()
            .map(|row| HeldRoleView {
                role_set_id: RoleSetId::from_uuid(row.role_set_id).to_string(),
                role_set: row.role_set,
                role: row.role,
                source: row.source,
            })
            .collect())
    }
}
