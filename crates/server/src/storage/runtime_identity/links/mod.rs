//! Self-service linking: a person proves they own an external identity and
//! joins it to their console identity (knowledge/identity/actors.md).
//!
//! Decision: linking never rewrites history. The external identity's own actor
//! is archived with `merged_into_actor_id` pointing at the person; its
//! bindings and role assignments move, and readers that list the
//! person's sessions include actors merged into them. Connections never move:
//! connection ownership is immutable (a transfer is not a grant), so they stay
//! with the archived actor and the person connects again as themselves. Unlinking moves the
//! binding to a fresh actor, so the account starts over as a separate person
//! and everything already merged stays with the person.
use super::{ActorBindingRow, StorageBackend};
use anyhow::Result;
use chrono::{DateTime, Utc};
use everruns_contracts::typed_id::ActorId;
use uuid::Uuid;

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct ActorLinkRequestRow {
    pub id: Uuid,
    pub org_id: i64,
    pub user_id: Uuid,
    pub actor_id: ActorId,
    pub provider: String,
    #[serde(skip)]
    pub code_hash: Option<Vec<u8>>,
    pub status: String,
    pub realm: Option<String>,
    pub subject: Option<String>,
    pub display_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub proved_at: Option<DateTime<Utc>>,
    pub expires_at: DateTime<Utc>,
}

/// What a proved link would join, for the confirm screen.
#[derive(Debug, Clone, Default, serde::Serialize, utoipa::ToSchema)]
pub struct LinkPreview {
    /// The external identity's own actor, when agents have already met it.
    pub existing_actor_id: Option<ActorId>,
    /// That actor's display name.
    #[schema(example = "Slack U02GHIJKL")]
    pub existing_actor_name: Option<String>,
    /// Sessions that actor took part in.
    #[schema(example = 3)]
    pub sessions: i64,
    /// Connections the account had; they stay behind (ownership is immutable).
    #[schema(example = 0)]
    pub connections: i64,
    /// Names of the roles the actor holds.
    #[schema(example = json!(["reviewer"]))]
    pub roles: Vec<String>,
}

/// Why a link cannot be completed; each maps to a message for the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkRefusal {
    NotFound,
    NotProved,
    Expired,
    /// An admin revoked this external identity in the organization.
    Revoked,
    /// The external identity is another console user's own identity.
    AnotherPerson,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkOutcome {
    Linked {
        binding_id: Uuid,
        merged_actor_id: Option<ActorId>,
    },
    AlreadyLinked {
        binding_id: Uuid,
    },
    Refused(LinkRefusal),
}

/// Normalize a link code the way a person may type it: case and dashes free.
pub fn link_code_hash(code: &str) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let normalized: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    Sha256::digest(normalized.as_bytes()).to_vec()
}

const PROOF_TTL_MINUTES: i64 = 15;

impl StorageBackend {
    pub async fn create_actor_link_request(
        &self,
        org: i64,
        user: Uuid,
        actor: ActorId,
        provider: &str,
        code_hash: Option<Vec<u8>>,
    ) -> Result<ActorLinkRequestRow> {
        let db = self.database();
        // A new attempt replaces any earlier pending one of the same person.
        sqlx::query("UPDATE actor_link_requests SET status='cancelled' WHERE org_id=$1 AND user_id=$2 AND provider=$3 AND status IN ('pending','proved')")
            .bind(org).bind(user).bind(provider).execute(db.pool()).await?;
        Ok(sqlx::query_as("INSERT INTO actor_link_requests (org_id,user_id,actor_id,provider,code_hash,expires_at) VALUES ($1,$2,$3,$4,$5,now() + make_interval(mins => $6)) RETURNING *")
            .bind(org).bind(user).bind(actor).bind(provider).bind(code_hash).bind(PROOF_TTL_MINUTES as i32)
            .fetch_one(db.pool()).await?)
    }

    pub async fn get_actor_link_request(
        &self,
        org: i64,
        user: Uuid,
        id: Uuid,
    ) -> Result<Option<ActorLinkRequestRow>> {
        let db = self.database();
        Ok(sqlx::query_as(
            "SELECT * FROM actor_link_requests WHERE id=$1 AND org_id=$2 AND user_id=$3",
        )
        .bind(id)
        .bind(org)
        .bind(user)
        .fetch_optional(db.pool())
        .await?)
    }

    /// Record who proved a pending request. With `code_hash` the request is
    /// found by its code (a Slack DM names only the code); with `id` it is the
    /// caller's own request (a GitHub sign-in in the same browser).
    pub async fn prove_actor_link_request(
        &self,
        org: i64,
        find: LinkProofKey<'_>,
        provider: &str,
        realm: &str,
        subject: &str,
        display_name: &str,
    ) -> Result<Option<ActorLinkRequestRow>> {
        let db = self.database();
        const BY_CODE: &str = "UPDATE actor_link_requests SET status='proved',realm=$3,subject=$4,display_name=$5,proved_at=now(),code_hash=NULL WHERE org_id=$1 AND provider=$6 AND status='pending' AND expires_at>now() AND code_hash=$2 RETURNING *";
        const BY_ID: &str = "UPDATE actor_link_requests SET status='proved',realm=$3,subject=$4,display_name=$5,proved_at=now(),code_hash=NULL WHERE org_id=$1 AND provider=$6 AND status='pending' AND expires_at>now() AND id=$2 RETURNING *";
        let query = match find {
            LinkProofKey::Code(hash) => sqlx::query_as(BY_CODE).bind(org).bind(hash.to_vec()),
            LinkProofKey::Id(id) => sqlx::query_as(BY_ID).bind(org).bind(id),
        };
        Ok(query
            .bind(realm)
            .bind(subject)
            .bind(display_name)
            .bind(provider)
            .fetch_optional(db.pool())
            .await?)
    }

    /// The GitHub account the person signed in to after `since`: their own
    /// connection, written by the GitHub sign-in callback.
    pub async fn github_sign_in_since(
        &self,
        actor: ActorId,
        since: DateTime<Utc>,
    ) -> Result<Option<(String, Option<String>)>> {
        let db = self.database();
        Ok(sqlx::query_as("SELECT provider_user_id, provider_username FROM actor_connections WHERE actor_id=$1 AND provider='github' AND owner_scope='actor' AND provider_user_id IS NOT NULL AND updated_at>=$2")
            .bind(actor).bind(since).fetch_optional(db.pool()).await?)
    }

    pub async fn actor_link_preview(
        &self,
        org: i64,
        provider: &str,
        realm: &str,
        subject: &str,
    ) -> Result<LinkPreview> {
        let db = self.database();
        let binding: Option<(ActorId, String)> = sqlx::query_as("SELECT a.id, a.name FROM actor_bindings b JOIN actors a ON a.org_id=b.org_id AND a.id=b.actor_id WHERE b.org_id=$1 AND b.provider=$2 AND b.realm=$3 AND b.subject=$4")
            .bind(org).bind(provider).bind(realm).bind(subject).fetch_optional(db.pool()).await?;
        let Some((actor, name)) = binding else {
            return Ok(LinkPreview::default());
        };
        let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions s WHERE s.org_id=$1 AND s.deleted_at IS NULL AND (s.actor_id=$2 OR s.owner_principal_id IN (SELECT id FROM principals WHERE org_id=$1 AND kind='actor' AND subject_id=$2))")
            .bind(org).bind(actor).fetch_one(db.pool()).await?;
        let connections: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM actor_connections WHERE actor_id=$1 AND owner_scope='actor'",
        )
        .bind(actor)
        .fetch_one(db.pool())
        .await?;
        let roles: Vec<String> = sqlx::query_scalar("SELECT r.name FROM role_assignments ra JOIN roles r ON r.id=ra.role_id WHERE ra.org_id=$1 AND ra.actor_id=$2 AND ra.revoked_at IS NULL ORDER BY r.name")
            .bind(org).bind(actor).fetch_all(db.pool()).await?;
        Ok(LinkPreview {
            existing_actor_id: Some(actor),
            existing_actor_name: Some(name),
            sessions,
            connections,
            roles,
        })
    }

    /// Join a proved external identity to the person's own actor.
    pub async fn confirm_actor_link(
        &self,
        org: i64,
        user: Uuid,
        request: Uuid,
    ) -> Result<LinkOutcome> {
        let db = self.database();
        let mut tx = everruns_durable::begin_transaction(db.pool()).await?;
        let row: Option<ActorLinkRequestRow> = sqlx::query_as(
            "SELECT * FROM actor_link_requests WHERE id=$1 AND org_id=$2 AND user_id=$3 FOR UPDATE",
        )
        .bind(request)
        .bind(org)
        .bind(user)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            return Ok(LinkOutcome::Refused(LinkRefusal::NotFound));
        };
        if row.status != "proved" {
            return Ok(LinkOutcome::Refused(LinkRefusal::NotProved));
        }
        // A proof is fresh for the same window as the code that produced it.
        if row
            .proved_at
            .is_none_or(|at| at + chrono::Duration::minutes(PROOF_TTL_MINUTES) < Utc::now())
        {
            return Ok(LinkOutcome::Refused(LinkRefusal::Expired));
        }
        let (Some(realm), Some(subject)) = (row.realm.as_deref(), row.subject.as_deref()) else {
            return Ok(LinkOutcome::Refused(LinkRefusal::NotProved));
        };
        let me = row.actor_id;
        let existing: Option<ActorBindingRow> = sqlx::query_as("SELECT * FROM actor_bindings WHERE org_id=$1 AND provider=$2 AND realm=$3 AND subject=$4 FOR UPDATE")
            .bind(org).bind(&row.provider).bind(realm).bind(subject).fetch_optional(&mut *tx).await?;
        let outcome = match existing {
            Some(b) if b.status != "active" => LinkOutcome::Refused(LinkRefusal::Revoked),
            Some(b) if b.management_user_id.is_some() => {
                LinkOutcome::Refused(LinkRefusal::AnotherPerson)
            }
            Some(b) if b.actor_id == me => LinkOutcome::AlreadyLinked { binding_id: b.id },
            Some(b) => {
                let old = b.actor_id;
                // A console user's own actor is never merged away.
                let owned: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM actor_bindings WHERE org_id=$1 AND actor_id=$2 AND management_user_id IS NOT NULL)")
                    .bind(org).bind(old).fetch_one(&mut *tx).await?;
                if owned {
                    LinkOutcome::Refused(LinkRefusal::AnotherPerson)
                } else {
                    merge_actor(&mut tx, org, user, old, me).await?;
                    LinkOutcome::Linked {
                        binding_id: b.id,
                        merged_actor_id: Some(old),
                    }
                }
            }
            None => {
                let id: Uuid = sqlx::query_scalar("INSERT INTO actor_bindings (org_id,actor_id,provider,realm,subject,linked_at,linked_by_user_id) VALUES ($1,$2,$3,$4,$5,now(),$6) RETURNING id")
                    .bind(org).bind(me).bind(&row.provider).bind(realm).bind(subject).bind(user).fetch_one(&mut *tx).await?;
                LinkOutcome::Linked {
                    binding_id: id,
                    merged_actor_id: None,
                }
            }
        };
        if matches!(
            outcome,
            LinkOutcome::Linked { .. } | LinkOutcome::AlreadyLinked { .. }
        ) {
            sqlx::query("UPDATE actor_link_requests SET status='linked' WHERE id=$1")
                .bind(request)
                .execute(&mut *tx)
                .await?;
        }
        everruns_durable::commit_transaction(tx).await?;
        Ok(outcome)
    }

    /// Detach a linked external identity from `actor`: the binding moves to a
    /// fresh actor named after the account. Returns the new actor, or `None`
    /// when the binding is not a linked one of this actor.
    pub async fn unlink_actor_binding(
        &self,
        org: i64,
        actor: ActorId,
        binding: Uuid,
    ) -> Result<Option<ActorId>> {
        let db = self.database();
        let mut tx = everruns_durable::begin_transaction(db.pool()).await?;
        let row: Option<ActorBindingRow> = sqlx::query_as("SELECT * FROM actor_bindings WHERE id=$1 AND org_id=$2 AND actor_id=$3 AND status='active' AND management_user_id IS NULL AND linked_at IS NOT NULL FOR UPDATE")
            .bind(binding).bind(org).bind(actor).fetch_optional(&mut *tx).await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let fresh = ActorId::new();
        let name = format!("{} {}", provider_label(&row.provider), row.subject);
        sqlx::query("INSERT INTO actors (org_id,id,name,status,usage) VALUES ($1,$2,$3,'active','end_user')")
            .bind(org)
            .bind(fresh)
            .bind(&name)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE actor_bindings SET actor_id=$2, linked_at=NULL, linked_by_user_id=NULL WHERE id=$1")
            .bind(binding)
            .bind(fresh)
            .execute(&mut *tx)
            .await?;
        everruns_durable::commit_transaction(tx).await?;
        Ok(Some(fresh))
    }
}

/// How [`StorageBackend::prove_actor_link_request`] finds the request.
#[derive(Debug, Clone, Copy)]
pub enum LinkProofKey<'a> {
    Code(&'a [u8]),
    Id(Uuid),
}

fn provider_label(provider: &str) -> &str {
    match provider {
        "slack" => "Slack",
        "github" => "GitHub",
        other => other,
    }
}

async fn merge_actor(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    org: i64,
    user: Uuid,
    old: ActorId,
    me: ActorId,
) -> Result<()> {
    // Every external identity the old actor answered to now answers to the person.
    sqlx::query("UPDATE actor_bindings SET actor_id=$3, linked_at=now(), linked_by_user_id=$4 WHERE org_id=$1 AND actor_id=$2 AND status='active' AND management_user_id IS NULL")
        .bind(org).bind(old).bind(me).bind(user).execute(&mut **tx).await?;
    // Roles merge: the person keeps every role either held. Duplicates are
    // revoked on the archived actor, never deleted.
    sqlx::query("UPDATE role_assignments SET revoked_at=now(), revoked_by_user_id=$3 WHERE org_id=$1 AND actor_id=$2 AND revoked_at IS NULL AND role_id IN (SELECT role_id FROM role_assignments WHERE actor_id=$4 AND revoked_at IS NULL)")
        .bind(org).bind(old).bind(user).bind(me).execute(&mut **tx).await?;
    sqlx::query("UPDATE role_assignments SET actor_id=$3 WHERE org_id=$1 AND actor_id=$2 AND revoked_at IS NULL")
        .bind(org).bind(old).bind(me).execute(&mut **tx).await?;
    // What they set up for themselves with an agent, unless the person
    // already has a setup of their own there.
    sqlx::query("UPDATE agent_personal_setups s SET actor_id=$3, updated_at=now() WHERE org_id=$1 AND actor_id=$2 AND NOT EXISTS (SELECT 1 FROM agent_personal_setups o WHERE o.agent_id=s.agent_id AND o.actor_id=$3)")
        .bind(org).bind(old).bind(me).execute(&mut **tx).await?;
    // Their own MCP servers. The sign-ins those use stay behind like every
    // connection, so each asks the person to sign in again.
    sqlx::query("UPDATE mcp_servers s SET owner_actor_id=$3, updated_at=now() WHERE org_id=$1 AND owner_actor_id=$2 AND NOT EXISTS (SELECT 1 FROM mcp_servers o WHERE o.org_id=$1 AND o.owner_actor_id=$3 AND o.name=s.name AND o.status IN ('active','disabled'))")
        .bind(org).bind(old).bind(me).execute(&mut **tx).await?;
    // Their schedules; one whose name the person already uses is told apart.
    sqlx::query("UPDATE agent_triggers t SET owner_actor_id=$3, package_name=CASE WHEN EXISTS (SELECT 1 FROM agent_triggers o WHERE o.agent_id=t.agent_id AND o.owner_actor_id=$3 AND o.package_name=t.package_name AND o.archived_at IS NULL AND o.deleted_at IS NULL) THEN t.package_name || '-' || left(md5(t.id::text), 6) ELSE t.package_name END, updated_at=now() WHERE org_id=$1 AND owner_actor_id=$2")
        .bind(org).bind(old).bind(me).execute(&mut **tx).await?;
    // What agents remembered about them. A person who has notes already keeps
    // theirs; files under other names join them.
    let notes: Option<Uuid> = sqlx::query_scalar("SELECT id FROM memories WHERE org_id=$1 AND scope='user' AND owner_user_id=$2 AND status<>'deleted'")
        .bind(org).bind(user).fetch_optional(&mut **tx).await?;
    if let Some(notes) = notes {
        sqlx::query("UPDATE memory_files f SET memory_id=$3 FROM memories m WHERE m.id=f.memory_id AND m.org_id=$1 AND m.scope='user' AND m.owner_actor_id=$2 AND m.status<>'deleted' AND NOT EXISTS (SELECT 1 FROM memory_files o WHERE o.memory_id=$3 AND o.path=f.path)")
            .bind(org).bind(old).bind(notes).execute(&mut **tx).await?;
    } else {
        sqlx::query("UPDATE memories SET owner_user_id=$3, owner_actor_id=NULL, updated_at=now() WHERE org_id=$1 AND scope='user' AND owner_actor_id=$2 AND status<>'deleted'")
            .bind(org).bind(old).bind(user).execute(&mut **tx).await?;
    }
    // The browser on their machine.
    sqlx::query("UPDATE personal_browsers SET actor_id=$3 WHERE org_id=$1 AND actor_id=$2 AND NOT EXISTS (SELECT 1 FROM personal_browsers o WHERE o.org_id=$1 AND o.actor_id=$3 AND o.closed_at IS NULL)")
        .bind(org).bind(old).bind(me).execute(&mut **tx).await?;
    // Anything already merged into the old actor follows it.
    sqlx::query(
        "UPDATE actors SET merged_into_actor_id=$3 WHERE org_id=$1 AND merged_into_actor_id=$2",
    )
    .bind(org)
    .bind(old)
    .bind(me)
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE actors SET status='archived', archived_at=now(), merged_into_actor_id=$3 WHERE org_id=$1 AND id=$2")
        .bind(org).bind(old).bind(me).execute(&mut **tx).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
