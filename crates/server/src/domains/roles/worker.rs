// The runtime's roles lookup: a turn's authority, the agent's role list, and
// role changes made in conversation.
//
// THREAT[TM-AUTHZ]: the person is always the turn's own, read from the
// invocation the control plane recorded when the message arrived, never named
// by the runtime. A change made in conversation needs a role whose
// `can_assign` names the changed role, held by the turn's person or by someone
// who said yes to that one change; org admin rights do not apply here,
// since the console is where admins manage roles.

use super::store::{self, ChangedBy, Holder};
use crate::domains::common::*;
use crate::domains::sessions::SESSION_VIEW;
use crate::domains::user_connections::commands::worker::owned_session;
use everruns_contracts::roles::{RolesQuery, RolesRequest, RolesResponse, holds_any};
use everruns_contracts::typed_id::{ActorId, MessageId, SessionId};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Deserialize, ToSchema, Serialize)]
pub struct WorkerRoles {
    /// Session's prefixed public identifier.
    pub session_id: String,
    /// The turn's input message (prefixed or a bare UUID).
    #[serde(default)]
    pub input_message_id: Option<String>,
    /// The role set and what is asked of it.
    #[schema(value_type = Object)]
    pub request: RolesQuery,
}

fn refused(reason: impl Into<String>) -> RolesResponse {
    RolesResponse::Refused {
        reason: reason.into(),
    }
}

#[command(
    name = "worker_roles",
    category = "connections",
    description = "Internal: the turn's authority under the agent's role set, the set's roles, or a role change made in conversation as the turn's person.",
    method = "POST",
    path = "/internal/sessions/{session_id}/roles",
    policy = SESSION_VIEW
)]
impl Command for WorkerRoles {
    type Output = RolesResponse;

    async fn execute(self, ctx: &Ctx) -> Result<RolesResponse, CommandError> {
        let session = owned_session(ctx, &self.session_id).await?;
        let message = self.input_message_id.as_deref().and_then(|id| {
            MessageId::parse(id)
                .ok()
                .map(|m| m.uuid())
                .or_else(|| uuid::Uuid::parse_str(id).ok())
        });
        let pool = ctx.db.pool();
        let org = ctx.org_id();
        let actor = store::turn_actor(pool, org, session, message).await?;
        let RolesQuery { role_set, request } = self.request;
        let authority = store::authority(pool, org, &role_set, actor).await?;
        match request {
            RolesRequest::Authority => Ok(RolesResponse::Authority(authority)),
            RolesRequest::Approver { user_id } => {
                // The approver is a console or API user of this org, as the
                // host verified them; their roles are their own identity's.
                let approver = match uuid::Uuid::parse_str(&user_id) {
                    Ok(user) => approver_identity(ctx, user).await.map(Holder::Actor),
                    Err(_) => None,
                };
                Ok(RolesResponse::Authority(
                    store::authority(pool, org, &role_set, approver).await?,
                ))
            }
            RolesRequest::List => {
                let Some(set) = store::set_by_name(pool, org, &role_set).await? else {
                    return Ok(refused(format!("Role set `{role_set}` does not exist")));
                };
                Ok(RolesResponse::List {
                    role_set: Some(set.name.clone()),
                    everyone_steers: set.everyone_steers,
                    roles: store::summaries(pool, org, &set).await?,
                })
            }
            RolesRequest::Assign { role, user, reason } => {
                change(
                    ctx,
                    session,
                    &role_set,
                    actor,
                    &authority.can_assign,
                    role,
                    user,
                    reason,
                    true,
                )
                .await
            }
            RolesRequest::Remove { role, user, reason } => {
                change(
                    ctx,
                    session,
                    &role_set,
                    actor,
                    &authority.can_assign,
                    role,
                    user,
                    reason,
                    false,
                )
                .await
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn change(
    ctx: &Ctx,
    session: SessionId,
    role_set: &str,
    actor: Option<Holder>,
    can_assign: &[String],
    role: String,
    user: String,
    reason: Option<String>,
    assign: bool,
) -> Result<RolesResponse, CommandError> {
    let pool = ctx.db.pool();
    let org = ctx.org_id();
    let Some(actor) = actor else {
        return Ok(refused("This turn acts for nobody who could change roles"));
    };
    // Someone who may give the role said yes to exactly this from the chat.
    let mut allowed_by = None;
    if assign && !holds_any(can_assign, std::slice::from_ref(&role)) {
        allowed_by = crate::domains::permissions::worker::take_assignment(
            ctx,
            session,
            Some(actor),
            &role,
            &user,
        )
        .await?;
    }
    if allowed_by.is_none() && !holds_any(can_assign, std::slice::from_ref(&role)) {
        return Ok(refused(format!(
            "The person this turn acts for holds no role that may assign or remove `{role}`"
        )));
    }
    let Some(set) = store::set_by_name(pool, org, role_set).await? else {
        return Ok(refused(format!("Role set `{role_set}` does not exist")));
    };
    let Some(role_row) = store::role_by_name(pool, set.id, &role).await? else {
        return Ok(refused(format!("`{role}` is not a role of `{}`", set.name)));
    };
    let target = match resolve_user(ctx, &user).await? {
        Some(target) => target,
        None => {
            return Ok(refused(format!(
                "No identity is known for `{user}` yet. Name it as `identity_...`, or as \
                 `<provider>:<subject>` once that person has talked to an agent of this org."
            )));
        }
    };
    let by = match (allowed_by, actor) {
        (Some(user), _) => ChangedBy::User(user),
        (None, Holder::Actor(id)) => ChangedBy::Actor(id),
        (None, Holder::Agent(_)) => ChangedBy::Agent,
    };
    let changed = if assign {
        store::assign(pool, org, role_row.id, target, by, reason.as_deref()).await?
    } else {
        store::remove(pool, org, role_row.id, target, by).await?
    };
    tracing::info!(
        org_id = org,
        role = %role_row.name,
        user = ?target,
        by = ?actor,
        assign,
        changed,
        "role changed in conversation"
    );
    Ok(RolesResponse::Changed {
        role: role_row.name,
        user: match target {
            Holder::Actor(id) => id.to_string(),
            Holder::Agent(id) => everruns_contracts::typed_id::AgentId::from_uuid(id).to_string(),
        },
        changed,
    })
}

/// A member's own identity; `None` for anyone who is not a member now.
pub(crate) async fn approver_identity(ctx: &Ctx, user: uuid::Uuid) -> Option<ActorId> {
    match ctx.db.is_org_member(ctx.org_id(), user).await {
        Ok(true) => {}
        _ => return None,
    }
    ctx.db
        .default_actor(ctx.org_id(), user)
        .await
        .ok()
        .map(|row| row.id)
}

/// `identity_...`, `agent_...`, or `<provider>:<subject>` through an
/// active binding.
async fn resolve_user(ctx: &Ctx, user: &str) -> Result<Option<Holder>, CommandError> {
    let user = user.trim();
    if let Ok(id) = user.parse::<ActorId>() {
        return Ok(store::active_user(ctx.db.pool(), ctx.org_id(), id)
            .await?
            .map(|_| Holder::Actor(id)));
    }
    if let Ok(id) = user.parse::<everruns_contracts::typed_id::AgentId>() {
        return Ok(store::agent_name(ctx.db.pool(), ctx.org_id(), id.uuid())
            .await?
            .map(|_| Holder::Agent(id.uuid())));
    }
    let Some((provider, subject)) = user.split_once(':') else {
        return Ok(None);
    };
    Ok(
        store::user_by_binding(ctx.db.pool(), ctx.org_id(), provider.trim(), subject.trim())
            .await?
            .map(Holder::Actor),
    )
}
