// Grant records. A row is written once per answered request and never edited:
// taking it back and using it up are timestamps on it.

use anyhow::Result;
use chrono::{DateTime, Utc};
use everruns_contracts::permissions::{
    PermissionAccount, PermissionGrant, PermissionScope, PermissionTarget,
};
use everruns_contracts::typed_id::{ActorId, GrantId};
use sqlx::PgPool;
use uuid::Uuid;

const COLUMNS: &str = "g.id, g.agent_id, g.session_id, g.granted_for_actor_id, g.permission, \
    g.title, g.includes, g.target_type, g.target_id, g.acts_as, g.scope, g.reason, \
    g.approved_by_user_id, g.created_at, g.used_at, g.revoked_at, \
    p.name AS granted_for_name, u.name AS approved_by_name, \
    COALESCE(a.display_name, a.name) AS agent_name";

const JOINS: &str = "FROM permission_grants g \
    LEFT JOIN actors p ON p.id = g.granted_for_actor_id \
    LEFT JOIN users u ON u.id = g.approved_by_user_id \
    LEFT JOIN agents a ON a.id = g.agent_id";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct GrantRow {
    pub id: Uuid,
    pub agent_id: Option<Uuid>,
    pub session_id: Uuid,
    pub granted_for_actor_id: Option<Uuid>,
    pub permission: String,
    pub title: String,
    pub includes: Vec<String>,
    pub target_type: Option<String>,
    pub target_id: Option<String>,
    pub acts_as: String,
    pub scope: String,
    pub reason: Option<String>,
    pub approved_by_user_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub granted_for_name: Option<String>,
    pub approved_by_name: Option<String>,
    pub agent_name: Option<String>,
}

impl GrantRow {
    pub fn target(&self) -> Option<PermissionTarget> {
        self.target_type
            .clone()
            .zip(self.target_id.clone())
            .map(|(kind, id)| PermissionTarget { kind, id })
    }

    /// The table allows no other scope.
    pub fn scope(&self) -> PermissionScope {
        PermissionScope::parse(&self.scope).unwrap_or(PermissionScope::Once)
    }

    pub fn wire(&self) -> PermissionGrant {
        PermissionGrant {
            id: GrantId::from_uuid(self.id).to_string(),
            permission: self.permission.clone(),
            title: self.title.clone(),
            includes: self.includes.clone(),
            target: self.target(),
            scope: self.scope(),
            approved_by: self.approved_by_user_id.map(|id| id.to_string()),
            granted_for: self.granted_for_name.clone(),
            created_at: self.created_at,
        }
    }
}

pub struct NewGrant<'a> {
    pub org_id: i64,
    pub agent_id: Option<Uuid>,
    pub session_id: Uuid,
    pub granted_for: Option<ActorId>,
    pub permission: &'a str,
    pub title: &'a str,
    pub includes: &'a [String],
    pub target: Option<&'a PermissionTarget>,
    pub acts_as: PermissionAccount,
    pub scope: PermissionScope,
    pub request_id: &'a str,
    pub fingerprint: &'a str,
    pub reason: Option<&'a str>,
    pub approved_by: Option<Uuid>,
}

pub fn account(acts_as: PermissionAccount) -> &'static str {
    match acts_as {
        PermissionAccount::Agent => "agent",
        PermissionAccount::Person => "person",
    }
}

/// Record a yes, and whether this call recorded it. A request already
/// recorded returns its grant as it stands, taken back or not.
pub async fn insert(pool: &PgPool, new: NewGrant<'_>) -> Result<(GrantRow, bool)> {
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO permission_grants (org_id, agent_id, session_id, granted_for_actor_id, \
         permission, title, includes, target_type, target_id, acts_as, scope, request_id, \
         fingerprint, reason, approved_by_user_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) \
         ON CONFLICT (session_id, request_id) DO NOTHING RETURNING id",
    )
    .bind(new.org_id)
    .bind(new.agent_id)
    .bind(new.session_id)
    .bind(new.granted_for.map(|id| id.uuid()))
    .bind(new.permission)
    .bind(new.title)
    .bind(new.includes)
    .bind(new.target.map(|target| target.kind.as_str()))
    .bind(new.target.map(|target| target.id.as_str()))
    .bind(account(new.acts_as))
    .bind(new.scope.as_str())
    .bind(new.request_id)
    .bind(new.fingerprint)
    .bind(new.reason)
    .bind(new.approved_by)
    .fetch_optional(pool)
    .await?;
    let row = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {JOINS} WHERE g.session_id = $1 AND g.request_id = $2"
    )))
    .bind(new.session_id)
    .bind(new.request_id)
    .fetch_one(pool)
    .await?;
    Ok((row, inserted.is_some()))
}

/// Where and for whom a call runs.
pub struct Standpoint {
    pub org_id: i64,
    pub agent_id: Option<Uuid>,
    pub session_id: Uuid,
    /// The turn's person; `None` when it acts for the agent itself.
    pub person: Option<ActorId>,
}

/// A live grant for `permission` on `target`, from where the call runs.
///
/// Decision: a chat grant covers only the person it was given for, and an
/// agent-wide one covers everybody the agent works for, schedules included.
/// A yes for one call is never found here: only the retry of that exact call
/// may use it.
pub async fn live(
    pool: &PgPool,
    at: &Standpoint,
    permission: &str,
    target: Option<&PermissionTarget>,
    acts_as: PermissionAccount,
) -> Result<Option<GrantRow>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {JOINS} \
          WHERE g.org_id = $1 AND g.revoked_at IS NULL AND g.acts_as = $6 \
            AND (g.permission = $4 OR $4 = ANY(g.includes)) \
            AND (g.target_type IS NULL OR (g.target_type = $7 AND g.target_id = $8)) \
            AND ((g.scope = 'chat' AND g.session_id = $3 \
                  AND g.granted_for_actor_id IS NOT DISTINCT FROM $5) \
              OR (g.scope = 'always' AND g.agent_id = $2 \
                  AND (g.granted_for_actor_id = $5 \
                    OR (g.granted_for_actor_id IS NULL AND g.acts_as = 'agent')))) \
          ORDER BY g.created_at LIMIT 1"
    )))
    .bind(at.org_id)
    .bind(at.agent_id)
    .bind(at.session_id)
    .bind(permission)
    .bind(at.person.map(|id| id.uuid()))
    .bind(account(acts_as))
    .bind(target.map(|target| target.kind.as_str()))
    .bind(target.map(|target| target.id.as_str()))
    .fetch_optional(pool)
    .await?)
}

/// Note a use, at most once a minute: it answers "is this still needed", not
/// "how often".
pub async fn touch(pool: &PgPool, id: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE permission_grants SET used_at = now() \
         WHERE id = $1 AND (used_at IS NULL OR used_at < now() - interval '1 minute')",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Use up a yes for one call that this side has to act on itself: the newest
/// unused one for the same person, given within `minutes`.
pub async fn take_once(
    pool: &PgPool,
    at: &Standpoint,
    permission: &str,
    target: &str,
    minutes: i32,
) -> Result<Option<GrantRow>> {
    let taken: Option<Uuid> = sqlx::query_scalar(
        "UPDATE permission_grants SET used_at = now() WHERE id = ( \
           SELECT id FROM permission_grants \
            WHERE org_id = $1 AND session_id = $2 AND scope = 'once' AND permission = $3 \
              AND target_id = $4 AND granted_for_actor_id IS NOT DISTINCT FROM $5 \
              AND used_at IS NULL AND revoked_at IS NULL \
              AND created_at > now() - make_interval(mins => $6) \
            ORDER BY created_at DESC LIMIT 1 FOR UPDATE SKIP LOCKED) \
         RETURNING id",
    )
    .bind(at.org_id)
    .bind(at.session_id)
    .bind(permission)
    .bind(target)
    .bind(at.person.map(|id| id.uuid()))
    .bind(minutes)
    .fetch_optional(pool)
    .await?;
    match taken {
        Some(id) => get(pool, at.org_id, id).await,
        None => Ok(None),
    }
}

/// Whether a person allowed this exact kind of call within `minutes`. Reads
/// without using the yes up, for a side effect that belongs to a call already
/// checked, such as the token it runs with.
pub async fn allowed_lately(
    pool: &PgPool,
    at: &Standpoint,
    permission: &str,
    target: &PermissionTarget,
    minutes: i32,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM permission_grants \
          WHERE org_id = $1 AND session_id = $2 AND scope = 'once' AND permission = $3 \
            AND target_type = $4 AND target_id = $5 \
            AND granted_for_actor_id IS NOT DISTINCT FROM $6 \
            AND revoked_at IS NULL AND created_at > now() - make_interval(mins => $7))",
    )
    .bind(at.org_id)
    .bind(at.session_id)
    .bind(permission)
    .bind(&target.kind)
    .bind(&target.id)
    .bind(at.person.map(|id| id.uuid()))
    .bind(minutes)
    .fetch_one(pool)
    .await?)
}

pub async fn get(pool: &PgPool, org_id: i64, id: Uuid) -> Result<Option<GrantRow>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {JOINS} WHERE g.org_id = $1 AND g.id = $2"
    )))
    .bind(org_id)
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub struct ListFilter {
    pub agent_id: Option<Uuid>,
    pub session_id: Option<Uuid>,
    pub approved_by: Option<Uuid>,
    /// Who is looking: someone else's grants for their own account are left
    /// out unless `everyone`.
    pub viewer: Option<Uuid>,
    pub everyone: bool,
    pub include_revoked: bool,
    pub limit: i64,
}

/// Grants that last longer than one call, newest first.
pub async fn list(pool: &PgPool, org_id: i64, filter: ListFilter) -> Result<Vec<GrantRow>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} {JOINS} \
          WHERE g.org_id = $1 AND g.scope <> 'once' \
            AND ($2::uuid IS NULL OR g.agent_id = $2) \
            AND ($3::uuid IS NULL OR g.session_id = $3) \
            AND ($4::uuid IS NULL OR g.approved_by_user_id = $4) \
            AND ($5 OR g.acts_as = 'agent' OR g.approved_by_user_id = $6) \
            AND ($7 OR g.revoked_at IS NULL) \
          ORDER BY g.created_at DESC, g.id DESC LIMIT $8"
    )))
    .bind(org_id)
    .bind(filter.agent_id)
    .bind(filter.session_id)
    .bind(filter.approved_by)
    .bind(filter.everyone)
    .bind(filter.viewer)
    .bind(filter.include_revoked)
    .bind(filter.limit)
    .fetch_all(pool)
    .await?)
}

/// Take a grant back; `false` when it already was.
pub async fn revoke(pool: &PgPool, org_id: i64, id: Uuid, by: Option<Uuid>) -> Result<bool> {
    Ok(sqlx::query(
        "UPDATE permission_grants SET revoked_at = now(), revoked_by_user_id = $3 \
         WHERE org_id = $1 AND id = $2 AND revoked_at IS NULL",
    )
    .bind(org_id)
    .bind(id)
    .bind(by)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// The session's agent, when it has one.
pub async fn session_agent(pool: &PgPool, org_id: i64, session: Uuid) -> Result<Option<Uuid>> {
    let agent: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT agent_id FROM sessions WHERE org_id = $1 AND id = $2")
            .bind(org_id)
            .bind(session)
            .fetch_optional(pool)
            .await?;
    Ok(agent.flatten())
}

/// The org members who are this person.
pub async fn users_of(pool: &PgPool, org_id: i64, person: ActorId) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT b.management_user_id FROM actor_bindings b \
           JOIN organization_members m ON m.org_id = b.org_id AND m.user_id = b.management_user_id \
          WHERE b.org_id = $1 AND b.actor_id = $2 AND b.status = 'active' LIMIT 8",
    )
    .bind(org_id)
    .bind(person.uuid())
    .fetch_all(pool)
    .await?)
}
