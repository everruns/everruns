// The runtime's permission lookup: is something already allowed, who may
// allow it, and does a person's yes count.
//
// THREAT[TM-AUTHZ]: the agent, its role set, the session and the person come
// from this side's records, never from the question. The runtime says which
// permission a call needs and passes on who answered, as the host that took
// the answer verified them; whether that person may give it is decided here,
// when it is used, so a role lost in between counts.

use super::rules::RoleRules;
use super::store::{self, NewGrant, Standpoint};
use crate::domains::agents::AGENT_MANAGE;
use crate::domains::common::*;
use crate::domains::roles::store::{self as role_store, Holder};
use crate::domains::roles::worker::approver_identity;
use crate::domains::sessions::SESSION_VIEW;
use crate::domains::user_connections::commands::worker::owned_session;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::permissions::{
    AuthorizePermission, PermissionAccount, PermissionApprovers, PermissionScope,
    PermissionsAnswer, PermissionsQuery, PermissionsRequest,
};
use everruns_contracts::roles::{ROLES_ASSIGN_PERMISSION, holds_any};
use everruns_contracts::typed_id::{AgentId, SessionId};
use everruns_core::builtins::roles::RolesConfig;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Most permissions one yes may cover.
const MAX_INCLUDES: usize = 100;

#[derive(Debug, Deserialize, ToSchema, Serialize)]
pub struct WorkerPermissions {
    /// Session's prefixed public identifier.
    pub session_id: String,
    /// The turn's input message.
    #[serde(default)]
    pub input_message_id: Option<Uuid>,
    /// The permission and what is asked about it.
    #[schema(value_type = Object)]
    pub query: PermissionsQuery,
}

#[command(
    name = "worker_permissions",
    category = "connections",
    description = "Internal: whether something is already allowed for the turn's person and who may allow it, or whether a person's yes counts, recording it when it does.",
    method = "POST",
    path = "/internal/sessions/{session_id}/permissions",
    policy = SESSION_VIEW
)]
impl Command for WorkerPermissions {
    type Output = PermissionsAnswer;

    async fn execute(self, ctx: &Ctx) -> Result<PermissionsAnswer, CommandError> {
        let session = owned_session(ctx, &self.session_id).await?;
        let turn = Turn::load(ctx, session, self.input_message_id).await?;
        let answer = match &self.query.request {
            PermissionsRequest::Check => turn.check(ctx, &self.query).await?,
            PermissionsRequest::Authorize(yes) => turn.authorize(ctx, &self.query, yes).await?,
        };
        Ok(answer.unwrap_or_else(|reason| PermissionsAnswer::Refused { reason }))
    }
}

/// `Err` inside is why not, said to a person.
type Answered = Result<Result<PermissionsAnswer, String>, CommandError>;

/// Who a call runs for, and what the agent's role set says.
struct Turn {
    at: Standpoint,
    actor: Option<Holder>,
    /// The person's name, as the card shows it.
    person: Option<String>,
    roles: Option<RoleSet>,
}

struct RoleSet {
    /// `None` when the agent names a set that is not there: nobody holds a
    /// role of it, so nobody may answer.
    id: Option<Uuid>,
    rules: RoleRules,
    can_assign: Vec<(String, Vec<String>)>,
}

impl Turn {
    async fn load(
        ctx: &Ctx,
        session: SessionId,
        message: Option<Uuid>,
    ) -> Result<Self, CommandError> {
        let (pool, org) = (ctx.db.pool(), ctx.org_id());
        let actor = role_store::turn_actor(pool, org, session, message).await?;
        let agent_id = store::session_agent(pool, org, session.uuid()).await?;
        let (person, name) = match actor {
            Some(Holder::Actor(id)) => (
                Some(id),
                role_store::active_user(pool, org, id)
                    .await?
                    .map(|(name, _)| name),
            ),
            _ => (None, None),
        };
        let config = match agent_id {
            Some(agent) => role_store::agent_roles_config(pool, agent).await?,
            None => None,
        };
        let roles = match config {
            None => None,
            Some(config) => {
                let config = RolesConfig::from_value(&config).map_err(|error| {
                    tracing::warn!(error = %error.with_causes(), "roles config unreadable");
                    CommandError::unavailable("The agent's role settings could not be read")
                })?;
                let set = role_store::set_by_name(pool, org, &config.role_set).await?;
                let rows = match &set {
                    Some(set) => role_store::roles_of(pool, set.id).await?,
                    None => Vec::new(),
                };
                Some(RoleSet {
                    id: set.map(|set| set.id),
                    can_assign: rows
                        .iter()
                        .map(|row| (row.name.clone(), row.assignable_roles.clone()))
                        .collect(),
                    rules: RoleRules {
                        config,
                        roles: rows
                            .into_iter()
                            .map(|row| (row.name, row.can_approve.0))
                            .collect(),
                    },
                })
            }
        };
        Ok(Self {
            at: Standpoint {
                org_id: org,
                agent_id,
                session_id: session.uuid(),
                person,
            },
            actor,
            person: name,
            roles,
        })
    }

    /// The names of the set's roles `holder` holds now.
    async fn held(&self, ctx: &Ctx, holder: Option<Holder>) -> Result<Vec<String>, CommandError> {
        let Some((id, holder)) = self.roles.as_ref().and_then(|r| r.id).zip(holder) else {
            return Ok(Vec::new());
        };
        Ok(
            role_store::held_roles(ctx.db.pool(), ctx.org_id(), id, holder)
                .await?
                .into_iter()
                .map(|held| held.name)
                .collect(),
        )
    }

    fn standing(&self, approvers: PermissionApprovers, longest: PermissionScope) -> Answered {
        Ok(Ok(PermissionsAnswer::Standing {
            allowed: false,
            grant: None,
            requested_for: self.person.clone(),
            approvers,
            longest,
        }))
    }

    async fn check(&self, ctx: &Ctx, query: &PermissionsQuery) -> Answered {
        if query.permission == ROLES_ASSIGN_PERMISSION {
            return self.check_assign(ctx, query).await;
        }
        let found = store::live(
            ctx.db.pool(),
            &self.at,
            &query.permission,
            query.target.as_ref(),
            query.acts_as,
        )
        .await?;
        if let Some(row) = found {
            store::touch(ctx.db.pool(), row.id).await?;
            return Ok(Ok(PermissionsAnswer::Standing {
                allowed: false,
                grant: Some(row.wire()),
                requested_for: self.person.clone(),
                approvers: PermissionApprovers::default(),
                longest: row.scope(),
            }));
        }
        let widest = if self.at.agent_id.is_some() {
            PermissionScope::Always
        } else {
            PermissionScope::Chat
        };
        if query.acts_as == PermissionAccount::Person {
            let Some(person) = self.at.person else {
                return Ok(Err(
                    "this uses a person's own account, and nobody in particular asked for it"
                        .into(),
                ));
            };
            let users = store::users_of(ctx.db.pool(), ctx.org_id(), person).await?;
            if users.is_empty() {
                return Ok(Err(
                    "this uses a person's own account, and only they can allow it, from an \
                     Everruns account linked to the identity they write from"
                        .into(),
                ));
            }
            let approvers = PermissionApprovers {
                roles: Vec::new(),
                people: users.iter().map(Uuid::to_string).collect(),
            };
            return self.standing(approvers, widest);
        }
        // Somebody spoke without an identity: a longer yes would have nobody
        // to belong to.
        let widest = if self.actor.is_none() {
            PermissionScope::Once
        } else {
            widest
        };
        let Some(roles) = &self.roles else {
            return self.standing(PermissionApprovers::default(), widest);
        };
        match roles.rules.approvers(query) {
            Some((names, longest)) => self.standing(
                PermissionApprovers {
                    roles: names,
                    people: Vec::new(),
                },
                longest.min(widest),
            ),
            None => Ok(Err(format!(
                "no role of \"{}\" can approve `{}`. Someone who manages the roles can add it to \
                 a role's `can_approve`",
                roles.rules.config.role_set, query.permission
            ))),
        }
    }

    async fn authorize(
        &self,
        ctx: &Ctx,
        query: &PermissionsQuery,
        yes: &AuthorizePermission,
    ) -> Answered {
        let option = &yes.option;
        let covers =
            option.permission == query.permission || option.includes.contains(&query.permission);
        let same_target = option.target.is_none() || option.target == query.target;
        if !covers
            || !same_target
            || option.includes.is_empty()
            || option.includes.len() > MAX_INCLUDES
        {
            return Ok(Err("the answer is about something else".into()));
        }
        let Some(user) = yes
            .approver
            .as_deref()
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            return Ok(Err("the answer does not say who gave it".into()));
        };
        let Some(approver) = approver_identity(ctx, user).await else {
            return Ok(Err(
                "the person who answered is not a member of this organization".into(),
            ));
        };
        if yes.scope != PermissionScope::Once && self.actor.is_none() {
            return Ok(Err("it can be allowed only once here".into()));
        }
        if yes.scope == PermissionScope::Always && self.at.agent_id.is_none() {
            return Ok(Err("this chat has no agent to keep it for".into()));
        }
        if query.acts_as == PermissionAccount::Person {
            if self.at.person != Some(approver) {
                return Ok(Err(
                    "only the person whose account this uses can allow it".into()
                ));
            }
        } else {
            if let Err(why) = self.may_approve(ctx, query, yes, approver).await? {
                return Ok(Err(why));
            }
            // THREAT[TM-AUTHZ]: "always" outlives the chat and covers
            // schedules, which is what editing the agent would do.
            if yes.scope == PermissionScope::Always && !manages_agents(ctx, user).await? {
                return Ok(Err(
                    "allowing it from now on takes someone who can edit the agent".into(),
                ));
            }
        }
        let own = query.acts_as == PermissionAccount::Person;
        let (row, new) = store::insert(
            ctx.db.pool(),
            NewGrant {
                org_id: ctx.org_id(),
                agent_id: self.at.agent_id,
                session_id: self.at.session_id,
                granted_for: self
                    .at
                    .person
                    .filter(|_| own || yes.scope != PermissionScope::Always),
                permission: &option.permission,
                title: &option.title,
                includes: &option.includes,
                target: option.target.as_ref(),
                acts_as: query.acts_as,
                scope: yes.scope,
                request_id: &yes.request_id,
                fingerprint: &yes.fingerprint,
                reason: yes.reason.as_deref(),
                approved_by: Some(user),
            },
        )
        .await?;
        if row.revoked_at.is_some() {
            return Ok(Err("it was taken back".into()));
        }
        if new {
            super::commands::audit(ctx, &row, Some(user), true).await;
        }
        Ok(Ok(PermissionsAnswer::Granted { grant: row.wire() }))
    }

    /// Whether `approver` may allow everything the yes covers for that long.
    async fn may_approve(
        &self,
        ctx: &Ctx,
        query: &PermissionsQuery,
        yes: &AuthorizePermission,
        approver: everruns_contracts::typed_id::ActorId,
    ) -> Result<Result<(), String>, CommandError> {
        if query.permission == ROLES_ASSIGN_PERMISSION {
            return self.may_assign(ctx, query, approver).await;
        }
        let Some(roles) = &self.roles else {
            return Ok(Ok(()));
        };
        let held = self.held(ctx, Some(Holder::Actor(approver))).await?;
        // A role that names the group covers what is in it.
        let mut asked = query.clone();
        if yes.option.permission != query.permission {
            asked.groups = vec![yes.option.permission.clone()];
        }
        let short = yes.option.includes.iter().find(|permission| {
            roles
                .rules
                .longest(&held, &asked, permission)
                .is_none_or(|longest| longest < yes.scope)
                && roles
                    .rules
                    .longest(&held, &asked, &yes.option.permission)
                    .is_none_or(|longest| longest < yes.scope)
        });
        Ok(match short {
            None => Ok(()),
            Some(permission) => Err(format!(
                "the person who answered holds no role that may allow `{permission}` for that long"
            )),
        })
    }

    async fn check_assign(&self, ctx: &Ctx, query: &PermissionsQuery) -> Answered {
        let Some((roles, role)) = self.roles.as_ref().zip(assigned_role(query)) else {
            return Ok(Err("this agent has no roles to give".into()));
        };
        let held = self.held(ctx, self.actor).await?;
        if roles.may_assign(&held, role) {
            return Ok(Ok(PermissionsAnswer::Standing {
                allowed: true,
                grant: None,
                requested_for: self.person.clone(),
                approvers: PermissionApprovers::default(),
                longest: PermissionScope::Once,
            }));
        }
        let able: Vec<String> = roles
            .can_assign
            .iter()
            .filter(|(_, gives)| holds_any(gives, &[role.to_string()]))
            .map(|(name, _)| name.clone())
            .collect();
        if able.is_empty() {
            return Ok(Err(format!("no role may assign `{role}` from a chat")));
        }
        self.standing(
            PermissionApprovers {
                roles: able,
                people: Vec::new(),
            },
            PermissionScope::Once,
        )
    }

    async fn may_assign(
        &self,
        ctx: &Ctx,
        query: &PermissionsQuery,
        approver: everruns_contracts::typed_id::ActorId,
    ) -> Result<Result<(), String>, CommandError> {
        let Some((roles, role)) = self.roles.as_ref().zip(assigned_role(query)) else {
            return Ok(Err("this agent has no roles to give".into()));
        };
        let held = self.held(ctx, Some(Holder::Actor(approver))).await?;
        Ok(if roles.may_assign(&held, role) {
            Ok(())
        } else {
            Err(format!(
                "the person who answered holds no role that may assign `{role}`"
            ))
        })
    }
}

impl RoleSet {
    fn may_assign(&self, held: &[String], role: &str) -> bool {
        self.can_assign.iter().any(|(name, gives)| {
            holds_any(held, std::slice::from_ref(name)) && holds_any(gives, &[role.to_string()])
        })
    }
}

/// The role a `roles.assign` target names (`Maintainer for slack:U07`).
fn assigned_role(query: &PermissionsQuery) -> Option<&str> {
    let (role, _) = query.target.as_ref()?.id.rsplit_once(" for ")?;
    Some(role.trim())
}

/// The user who allowed this turn's person to give `role` to `user`, using
/// that yes up. `None` when nobody did.
pub async fn take_assignment(
    ctx: &Ctx,
    session: SessionId,
    person: Option<Holder>,
    role: &str,
    user: &str,
) -> Result<Option<Uuid>, CommandError> {
    let at = Standpoint {
        org_id: ctx.org_id(),
        agent_id: None,
        session_id: session.uuid(),
        person: match person {
            Some(Holder::Actor(id)) => Some(id),
            _ => None,
        },
    };
    let target = format!("{} for {}", role.trim(), user.trim());
    let taken = store::take_once(ctx.db.pool(), &at, ROLES_ASSIGN_PERMISSION, &target, 10).await?;
    Ok(taken.and_then(|row| row.approved_by_user_id))
}

/// How long after a yes for one call the call's own credentials may still be
/// handed out: a merge asks GitHub for a token more than once.
const ONCE_CREDENTIAL_MINUTES: i32 = 15;

/// Whether a person's yes covers what a call of this turn is doing now.
///
/// THREAT[TM-GHAPP-016]: used to widen a credential, so it goes by the grants
/// kept here and never by the caller's word.
pub async fn person_allowed(
    pool: &sqlx::PgPool,
    org_id: i64,
    session: SessionId,
    input_message: Option<Uuid>,
    permission: &str,
    target: &everruns_contracts::permissions::PermissionTarget,
) -> anyhow::Result<bool> {
    let person = match role_store::turn_actor(pool, org_id, session, input_message).await? {
        Some(Holder::Actor(id)) => Some(id),
        _ => None,
    };
    let at = Standpoint {
        org_id,
        agent_id: store::session_agent(pool, org_id, session.uuid()).await?,
        session_id: session.uuid(),
        person,
    };
    for account in [PermissionAccount::Agent, PermissionAccount::Person] {
        if store::live(pool, &at, permission, Some(target), account)
            .await?
            .is_some()
        {
            return Ok(true);
        }
    }
    store::allowed_lately(pool, &at, permission, target, ONCE_CREDENTIAL_MINUTES).await
}

/// The org member who is the person a turn runs for, preferring one of
/// `named`. `None` for a visitor, and for a turn nobody started.
pub async fn person_user(
    pool: &sqlx::PgPool,
    org_id: i64,
    session: SessionId,
    input_message: Option<Uuid>,
    named: &[String],
) -> anyhow::Result<Option<Uuid>> {
    let Some(Holder::Actor(person)) =
        role_store::turn_actor(pool, org_id, session, input_message).await?
    else {
        return Ok(None);
    };
    let users = store::users_of(pool, org_id, person).await?;
    Ok(users
        .iter()
        .find(|user| named.contains(&user.to_string()))
        .or(users.first())
        .copied())
}

/// Whether `user` may edit agents of this org.
async fn manages_agents(ctx: &Ctx, user: Uuid) -> Result<bool, CommandError> {
    let caller =
        crate::auth::caller_resolution::caller_for_user(&ctx.db, ctx.org_id(), user).await?;
    Ok(AGENT_MANAGE
        .evaluate_with(ctx.permission_resolver.as_ref(), &caller)
        .is_ok())
}

/// The public id of an agent row.
pub(super) fn agent_id(id: Uuid) -> String {
    AgentId::from_uuid(id).to_string()
}
