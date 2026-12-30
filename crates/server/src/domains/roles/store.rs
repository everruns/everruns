// Role records and the one place a person's roles are worked out.
//
// Decision: every answer about who holds what comes from `held_roles`, the
// console's lists and a turn's authority alike, so a rule and an assignment
// can never count in one place and not the other.

use anyhow::Result;
use chrono::{DateTime, Utc};
use everruns_contracts::roles::{RoleApproval, RoleHolder, RoleSummary, TurnAuthority};
use everruns_contracts::typed_id::ActorId;
use sqlx::PgPool;
use sqlx::types::Json;
use uuid::Uuid;

use super::types::{RoleDefinition, RoleRule};

/// Who holds roles: a person (an actor, today an actor) or an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    Actor(ActorId),
    Agent(Uuid),
}

impl Holder {
    fn split(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            Self::Actor(id) => (Some(id.uuid()), None),
            Self::Agent(id) => (None, Some(id)),
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RoleSetRow {
    pub id: Uuid,
    pub org_id: i64,
    pub name: String,
    pub description: Option<String>,
    pub everyone_steers: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RoleRow {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub can_steer: bool,
    pub assignable_roles: Vec<String>,
    pub can_approve: Json<Vec<RoleApproval>>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct RuleRow {
    role_id: Uuid,
    provider: String,
    realm: String,
}

/// A role a person holds, and why.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct HeldRole {
    pub id: Uuid,
    pub name: String,
    pub can_steer: bool,
    pub assignable_roles: Vec<String>,
    pub can_approve: Json<Vec<RoleApproval>>,
    /// `assigned`, or `rule:<provider>/<realm>`.
    pub source: String,
}

pub async fn list_sets(
    pool: &PgPool,
    org_id: i64,
    include_archived: bool,
) -> Result<Vec<RoleSetRow>> {
    Ok(sqlx::query_as(
        "SELECT id, org_id, name, description, everyone_steers, created_at, updated_at, archived_at FROM role_sets WHERE org_id = $1 AND ($2 OR archived_at IS NULL) \
         ORDER BY lower(name), created_at",
    )
    .bind(org_id)
    .bind(include_archived)
    .fetch_all(pool)
    .await?)
}

pub async fn get_set(pool: &PgPool, org_id: i64, id: Uuid) -> Result<Option<RoleSetRow>> {
    Ok(sqlx::query_as("SELECT id, org_id, name, description, everyone_steers, created_at, updated_at, archived_at FROM role_sets WHERE org_id = $1 AND id = $2")
    .bind(org_id)
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

/// The active set named `name` (any case).
pub async fn set_by_name(pool: &PgPool, org_id: i64, name: &str) -> Result<Option<RoleSetRow>> {
    Ok(sqlx::query_as(
        "SELECT id, org_id, name, description, everyone_steers, created_at, updated_at, archived_at FROM role_sets \
         WHERE org_id = $1 AND lower(name) = lower($2) AND archived_at IS NULL",
    )
    .bind(org_id)
    .bind(name.trim())
    .fetch_optional(pool)
    .await?)
}

pub async fn roles_of(pool: &PgPool, set_id: Uuid) -> Result<Vec<RoleRow>> {
    Ok(sqlx::query_as(
        "SELECT id, name, description, can_steer, assignable_roles, can_approve FROM roles \
         WHERE role_set_id = $1 AND archived_at IS NULL ORDER BY created_at, name",
    )
    .bind(set_id)
    .fetch_all(pool)
    .await?)
}

/// The set's roles as the API shows them, rules included.
pub async fn definitions(pool: &PgPool, set_id: Uuid) -> Result<Vec<RoleDefinition>> {
    let roles = roles_of(pool, set_id).await?;
    let rules: Vec<RuleRow> = sqlx::query_as(
        "SELECT rr.role_id, rr.provider, rr.realm FROM role_rules rr \
         JOIN roles r ON r.id = rr.role_id \
         WHERE r.role_set_id = $1 AND r.archived_at IS NULL AND rr.archived_at IS NULL \
         ORDER BY rr.provider, rr.realm",
    )
    .bind(set_id)
    .fetch_all(pool)
    .await?;
    Ok(roles
        .into_iter()
        .map(|role| RoleDefinition {
            rules: rules
                .iter()
                .filter(|rule| rule.role_id == role.id)
                .map(|rule| RoleRule {
                    provider: rule.provider.clone(),
                    realm: rule.realm.clone(),
                })
                .collect(),
            name: role.name,
            description: role.description,
            can_steer: role.can_steer,
            can_assign: role.assignable_roles,
            can_approve: role.can_approve.0,
        })
        .collect())
}

pub struct SetWrite<'a> {
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub everyone_steers: bool,
    pub roles: &'a [RoleDefinition],
}

/// Create a set with its roles, in one transaction.
pub async fn create_set(pool: &PgPool, org_id: i64, write: SetWrite<'_>) -> Result<Uuid> {
    let mut tx = everruns_durable::begin_transaction(pool).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO role_sets (org_id, name, description, everyone_steers) \
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(org_id)
    .bind(write.name.trim())
    .bind(write.description)
    .bind(write.everyone_steers)
    .fetch_one(&mut *tx)
    .await
    .map_err(unique_name)?;
    replace_roles(&mut tx, org_id, id, write.roles).await?;
    everruns_durable::commit_transaction(tx).await?;
    Ok(id)
}

/// Replace a set's fields and roles. A role kept by name keeps its holders;
/// a role left out is archived, and its assignments stop counting with it.
pub async fn update_set(pool: &PgPool, org_id: i64, id: Uuid, write: SetWrite<'_>) -> Result<bool> {
    let mut tx = everruns_durable::begin_transaction(pool).await?;
    let updated = sqlx::query(
        "UPDATE role_sets SET name = $3, description = $4, everyone_steers = $5, updated_at = now() \
         WHERE org_id = $1 AND id = $2 AND archived_at IS NULL",
    )
    .bind(org_id)
    .bind(id)
    .bind(write.name.trim())
    .bind(write.description)
    .bind(write.everyone_steers)
    .execute(&mut *tx)
    .await
    .map_err(unique_name)?
    .rows_affected()
        == 1;
    if !updated {
        return Ok(false);
    }
    replace_roles(&mut tx, org_id, id, write.roles).await?;
    everruns_durable::commit_transaction(tx).await?;
    Ok(true)
}

fn unique_name(error: sqlx::Error) -> anyhow::Error {
    if let sqlx::Error::Database(db) = &error
        && db.is_unique_violation()
    {
        return anyhow::Error::new(crate::errors::ConflictError::new(
            "A role set with this name already exists",
        ));
    }
    error.into()
}

async fn replace_roles(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    org_id: i64,
    set_id: Uuid,
    roles: &[RoleDefinition],
) -> Result<()> {
    let names: Vec<String> = roles.iter().map(|r| r.name.trim().to_lowercase()).collect();
    sqlx::query(
        "UPDATE roles SET archived_at = now() \
         WHERE role_set_id = $1 AND archived_at IS NULL AND NOT (lower(name) = ANY($2))",
    )
    .bind(set_id)
    .bind(&names)
    .execute(&mut **tx)
    .await?;
    for role in roles {
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM roles WHERE role_set_id = $1 AND lower(name) = lower($2) AND archived_at IS NULL",
        )
        .bind(set_id)
        .bind(role.name.trim())
        .fetch_optional(&mut **tx)
        .await?;
        let role_id = match existing {
            Some(id) => {
                sqlx::query(
                    "UPDATE roles SET name = $2, description = $3, can_steer = $4, \
                     assignable_roles = $5, can_approve = $6, updated_at = now() WHERE id = $1",
                )
                .bind(id)
                .bind(role.name.trim())
                .bind(role.description.as_deref())
                .bind(role.can_steer)
                .bind(&role.can_assign)
                .bind(Json(&role.can_approve))
                .execute(&mut **tx)
                .await?;
                id
            }
            None => {
                sqlx::query_scalar(
                    "INSERT INTO roles (org_id, role_set_id, name, description, can_steer, assignable_roles, can_approve) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
                )
                .bind(org_id)
                .bind(set_id)
                .bind(role.name.trim())
                .bind(role.description.as_deref())
                .bind(role.can_steer)
                .bind(&role.can_assign)
                .bind(Json(&role.can_approve))
                .fetch_one(&mut **tx)
                .await?
            }
        };
        sqlx::query(
            "UPDATE role_rules SET archived_at = now() WHERE role_id = $1 AND archived_at IS NULL",
        )
        .bind(role_id)
        .execute(&mut **tx)
        .await?;
        for rule in &role.rules {
            sqlx::query(
                "INSERT INTO role_rules (org_id, role_id, provider, realm) VALUES ($1, $2, $3, $4)",
            )
            .bind(org_id)
            .bind(role_id)
            .bind(rule.provider.trim())
            .bind(rule.realm.trim())
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(())
}

pub async fn archive_set(pool: &PgPool, org_id: i64, id: Uuid) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE role_sets SET archived_at = now(), updated_at = now() \
         WHERE org_id = $1 AND id = $2 AND archived_at IS NULL",
    )
    .bind(org_id)
    .bind(id)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// The roles of `set_id` that `holder` holds, by assignment or (for an
/// actor) by a rule over one of their active bindings.
pub async fn held_roles(
    pool: &PgPool,
    org_id: i64,
    set_id: Uuid,
    holder: Holder,
) -> Result<Vec<HeldRole>> {
    let (actor, agent) = holder.split();
    Ok(sqlx::query_as(
        "SELECT r.id, r.name, r.can_steer, r.assignable_roles, r.can_approve, 'assigned' AS source \
           FROM roles r \
           JOIN role_assignments a ON a.role_id = r.id AND a.revoked_at IS NULL \
           LEFT JOIN actors v ON v.id = a.actor_id \
           LEFT JOIN agents g ON g.id = a.agent_id \
          WHERE r.org_id = $1 AND r.role_set_id = $2 AND r.archived_at IS NULL \
            AND ((a.actor_id = $3 AND v.org_id = r.org_id AND v.status = 'active') \
              OR (a.agent_id = $4 AND g.org_id = r.org_id AND g.deleted_at IS NULL)) \
         UNION ALL \
         SELECT r.id, r.name, r.can_steer, r.assignable_roles, r.can_approve, 'rule:' || rr.provider || '/' || rr.realm \
           FROM roles r \
           JOIN role_rules rr ON rr.role_id = r.id AND rr.archived_at IS NULL \
           JOIN actor_bindings b ON b.org_id = r.org_id AND b.provider = rr.provider \
                AND b.realm = rr.realm AND b.status = 'active' \
           JOIN actors v ON v.id = b.actor_id AND v.status = 'active' \
          WHERE r.org_id = $1 AND r.role_set_id = $2 AND r.archived_at IS NULL AND b.actor_id = $3",
    )
    .bind(org_id)
    .bind(set_id)
    .bind(actor)
    .bind(agent)
    .fetch_all(pool)
    .await?)
}

/// Everyone's assigned roles in a set, for the role list.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AssignmentRow {
    pub role_id: Uuid,
    pub actor_id: Option<Uuid>,
    pub agent_id: Option<Uuid>,
    pub holder_name: String,
}

pub async fn assignments(pool: &PgPool, org_id: i64, set_id: Uuid) -> Result<Vec<AssignmentRow>> {
    Ok(sqlx::query_as(
        "SELECT a.role_id, a.actor_id, a.agent_id, \
                COALESCE(v.name, g.display_name, g.name, '') AS holder_name \
           FROM role_assignments a \
           JOIN roles r ON r.id = a.role_id \
           LEFT JOIN actors v ON v.id = a.actor_id \
           LEFT JOIN agents g ON g.id = a.agent_id \
          WHERE r.org_id = $1 AND r.role_set_id = $2 AND r.archived_at IS NULL AND a.revoked_at IS NULL \
          ORDER BY a.created_at",
    )
    .bind(org_id)
    .bind(set_id)
    .fetch_all(pool)
    .await?)
}

/// A holder's roles in every active set.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UserRoleRow {
    pub role_set_id: Uuid,
    pub role_set: String,
    pub role: String,
    pub source: String,
}

pub async fn held_everywhere(
    pool: &PgPool,
    org_id: i64,
    holder: Holder,
) -> Result<Vec<UserRoleRow>> {
    let sets = list_sets(pool, org_id, false).await?;
    let mut out = Vec::new();
    for set in sets {
        for held in held_roles(pool, org_id, set.id, holder).await? {
            out.push(UserRoleRow {
                role_set_id: set.id,
                role_set: set.name.clone(),
                role: held.name,
                source: held.source,
            });
        }
    }
    Ok(out)
}

/// Who assigns or removes a role.
#[derive(Debug, Clone, Copy)]
pub enum ChangedBy {
    User(Uuid),
    Actor(ActorId),
    /// The agent itself, for a turn nobody started (a schedule).
    Agent,
}

impl ChangedBy {
    fn split(self) -> (Option<Uuid>, Option<Uuid>) {
        match self {
            Self::User(id) => (Some(id), None),
            Self::Actor(id) => (None, Some(id.uuid())),
            Self::Agent => (None, None),
        }
    }
}

/// Give `role_id` to `holder`; `false` when they already hold it by assignment.
pub async fn assign(
    pool: &PgPool,
    org_id: i64,
    role_id: Uuid,
    holder: Holder,
    by: ChangedBy,
    reason: Option<&str>,
) -> Result<bool> {
    let (by_user, by_actor) = by.split();
    let (actor, agent) = holder.split();
    // The partial unique indexes keep one active assignment per holder; a
    // repeat is a no-op, not an error.
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM role_assignments WHERE role_id = $1 AND revoked_at IS NULL \
         AND (actor_id = $2 OR agent_id = $3))",
    )
    .bind(role_id)
    .bind(actor)
    .bind(agent)
    .fetch_one(pool)
    .await?;
    if exists {
        return Ok(false);
    }
    let inserted = sqlx::query(
        "INSERT INTO role_assignments (org_id, role_id, actor_id, agent_id, assigned_by_user_id, \
         assigned_by_actor_id, reason) VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(org_id)
    .bind(role_id)
    .bind(actor)
    .bind(agent)
    .bind(by_user)
    .bind(by_actor)
    .bind(reason)
    .execute(pool)
    .await;
    match inserted {
        Ok(done) => Ok(done.rows_affected() == 1),
        // Lost a race with the same assignment.
        Err(sqlx::Error::Database(db)) if db.is_unique_violation() => Ok(false),
        Err(error) => Err(anyhow::Error::from(error).context("assigning the role")),
    }
}

/// Revoke `holder`'s assignment of `role_id`; `false` when there was none.
pub async fn remove(
    pool: &PgPool,
    org_id: i64,
    role_id: Uuid,
    holder: Holder,
    by: ChangedBy,
) -> Result<bool> {
    let (by_user, by_actor) = by.split();
    let (actor, agent) = holder.split();
    Ok(sqlx::query(
        "UPDATE role_assignments SET revoked_at = now(), revoked_by_user_id = $5, \
         revoked_by_actor_id = $6 \
         WHERE org_id = $1 AND role_id = $2 AND revoked_at IS NULL \
           AND (actor_id = $3 OR agent_id = $4)",
    )
    .bind(org_id)
    .bind(role_id)
    .bind(actor)
    .bind(agent)
    .bind(by_user)
    .bind(by_actor)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// The active role named `name` (any case) of a set.
pub async fn role_by_name(pool: &PgPool, set_id: Uuid, name: &str) -> Result<Option<RoleRow>> {
    Ok(sqlx::query_as(
        "SELECT id, name, description, can_steer, assignable_roles, can_approve FROM roles \
         WHERE role_set_id = $1 AND lower(name) = lower($2) AND archived_at IS NULL",
    )
    .bind(set_id)
    .bind(name.trim())
    .fetch_optional(pool)
    .await?)
}

/// The active actor with an active binding for `provider` and
/// `subject` (any realm) in the org.
pub async fn user_by_binding(
    pool: &PgPool,
    org_id: i64,
    provider: &str,
    subject: &str,
) -> Result<Option<ActorId>> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT b.actor_id FROM actor_bindings b \
           JOIN actors v ON v.id = b.actor_id AND v.status = 'active' \
          WHERE b.org_id = $1 AND b.provider = $2 AND b.subject = $3 AND b.status = 'active' LIMIT 2",
    )
    .bind(org_id)
    .bind(provider)
    .bind(subject)
    .fetch_all(pool)
    .await?;
    // Two realms with the same subject cannot be told apart: name the
    // identity instead.
    Ok(match ids.as_slice() {
        [one] => Some(ActorId::from_uuid(*one)),
        _ => None,
    })
}

/// An active actor of the org, with its name.
pub async fn active_user(
    pool: &PgPool,
    org_id: i64,
    user: ActorId,
) -> Result<Option<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT name, usage FROM actors WHERE org_id = $1 AND id = $2 AND status = 'active'",
    )
    .bind(org_id)
    .bind(user.uuid())
    .fetch_optional(pool)
    .await?)
}

/// An agent of the org that is not deleted, by its display name.
pub async fn agent_name(pool: &PgPool, org_id: i64, agent: Uuid) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(display_name, name) FROM agents \
         WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL",
    )
    .bind(org_id)
    .bind(agent)
    .fetch_optional(pool)
    .await?)
}

/// The role set an agent's `roles` capability names, when it names one.
pub async fn agent_role_set(pool: &PgPool, agent_id: Uuid) -> Result<Option<String>> {
    Ok(agent_roles_config(pool, agent_id)
        .await?
        .as_ref()
        .and_then(|c| c.get("role_set"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string))
}

/// The config of an agent's `roles` capability, when it has one.
pub async fn agent_roles_config(
    pool: &PgPool,
    agent_id: Uuid,
) -> Result<Option<serde_json::Value>> {
    Ok(sqlx::query_scalar(
        "SELECT config FROM agent_capabilities WHERE agent_id = $1 AND capability_id = $2 LIMIT 1",
    )
    .bind(agent_id)
    .bind(everruns_contracts::roles::ROLES_CAPABILITY_ID)
    .fetch_optional(pool)
    .await?)
}

/// The authority of `actor` under the set named `role_set`.
///
/// A set that does not exist grants nothing and lets nobody steer: the
/// agent's managers asked for roles, so a typo must not mean "anyone".
pub async fn authority(
    pool: &PgPool,
    org_id: i64,
    role_set: &str,
    actor: Option<Holder>,
) -> Result<TurnAuthority> {
    let Some(set) = set_by_name(pool, org_id, role_set).await? else {
        return Ok(TurnAuthority {
            role_set: None,
            actor: None,
            roles: Vec::new(),
            can_steer: false,
            can_assign: Vec::new(),
        });
    };
    let mut authority = TurnAuthority {
        role_set: Some(set.name.clone()),
        actor: None,
        roles: Vec::new(),
        can_steer: set.everyone_steers,
        can_assign: Vec::new(),
    };
    let Some(actor) = actor else {
        return Ok(authority);
    };
    let label = match actor {
        Holder::Actor(id) => active_user(pool, org_id, id)
            .await?
            .map(|(name, usage)| format!("{name} ({usage}, {id})")),
        Holder::Agent(id) => agent_name(pool, org_id, id)
            .await?
            .map(|name| format!("{name} (agent, this agent itself)")),
    };
    let Some(label) = label else {
        return Ok(authority);
    };
    authority.actor = Some(label);
    for held in held_roles(pool, org_id, set.id, actor).await? {
        authority.can_steer |= held.can_steer;
        for role in held.assignable_roles {
            if !authority
                .can_assign
                .iter()
                .any(|r| r.eq_ignore_ascii_case(&role))
            {
                authority.can_assign.push(role);
            }
        }
        if !authority
            .roles
            .iter()
            .any(|r| r.eq_ignore_ascii_case(&held.name))
        {
            authority.roles.push(held.name);
        }
    }
    Ok(authority)
}

/// The set's roles and their holders, as the `roles` tools list them.
pub async fn summaries(pool: &PgPool, org_id: i64, set: &RoleSetRow) -> Result<Vec<RoleSummary>> {
    let definitions = definitions(pool, set.id).await?;
    let roles = roles_of(pool, set.id).await?;
    let assigned = assignments(pool, org_id, set.id).await?;
    Ok(definitions
        .into_iter()
        .zip(roles)
        .map(|(definition, row)| RoleSummary {
            holders: assigned
                .iter()
                .filter(|a| a.role_id == row.id)
                .map(|a| RoleHolder {
                    user: match (a.actor_id, a.agent_id) {
                        (Some(actor), _) => ActorId::from_uuid(actor).to_string(),
                        (_, Some(agent)) => {
                            everruns_contracts::typed_id::AgentId::from_uuid(agent).to_string()
                        }
                        _ => String::new(),
                    },
                    name: a.holder_name.clone(),
                    source: "assigned".into(),
                })
                .collect(),
            rules: definition
                .rules
                .iter()
                .map(|r| format!("{}/{}", r.provider, r.realm))
                .collect(),
            name: definition.name,
            description: definition.description,
            can_steer: definition.can_steer,
            can_assign: definition.can_assign,
            can_approve: definition.can_approve,
        })
        .collect())
}

/// Who a turn acts for: the person whose message started it, or the
/// agent's own identity when nobody did (a schedule, a trigger, a child
/// session without a recorded speaker).
pub async fn turn_actor(
    pool: &PgPool,
    org_id: i64,
    session: everruns_contracts::typed_id::SessionId,
    input_message: Option<Uuid>,
) -> Result<Option<Holder>> {
    if let Some(message) = input_message {
        let speaker: Option<(Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
            "SELECT actor_id, management_user_id FROM runtime_invocations \
             WHERE org_id = $1 AND session_id = $2 AND input_message_id = $3",
        )
        .bind(org_id)
        .bind(session.uuid())
        .bind(message)
        .fetch_optional(pool)
        .await?;
        match speaker {
            Some((Some(user), _)) => {
                return Ok(Some(Holder::Actor(ActorId::from_uuid(user))));
            }
            // Someone spoke without an identity: they hold nothing, and do
            // not borrow the agent's roles.
            Some((None, Some(_))) => return Ok(None),
            _ => {}
        }
    }
    let agent: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT agent_id FROM sessions WHERE org_id = $1 AND id = $2")
            .bind(org_id)
            .bind(session.uuid())
            .fetch_optional(pool)
            .await?;
    Ok(agent.flatten().map(Holder::Agent))
}
