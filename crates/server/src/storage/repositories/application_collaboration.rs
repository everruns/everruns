//! Application participants and runtime rooms. Publisher revisions never change here.
use super::Database;
use chrono::{DateTime, Utc};
use everruns_contracts::typed_id::{ApplicationId, RoomId, VirtualUserId};
use serde::Serialize;
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
/// Application-scoped participant profile and current collaboration authority.
pub struct ApplicationParticipant {
    /// Stable resource identifier.
    pub id: Uuid,
    /// Application containing this resource.
    pub application_id: Uuid,
    /// Canonical runtime identity for this participant.
    #[serde(rename = "identity_id")]
    pub virtual_user_id: Uuid,
    /// Participant kind: person or agent.
    pub kind: String,
    /// Stable mention handle within this Application.
    pub handle: String,
    /// Human-readable display name.
    pub name: String,
    /// Whether this participant may currently authenticate.
    pub active: bool,
    /// Allow this participant to post and edit shared content.
    pub can_post: bool,
    /// Allow room creation within publisher policy.
    pub can_create: bool,
    /// Allow invitations of existing Application participants.
    pub can_invite: bool,
    /// Creation time.
    pub created_at: DateTime<Utc>,
}
#[derive(Debug, Clone, FromRow)]
pub struct ApplicationAgentGrant {
    /// Stable resource identifier.
    pub id: Uuid,
    /// Application containing this resource.
    pub application_id: Uuid,
    /// Stable enrolled participant identifier.
    pub participant_id: Uuid,
    pub secret_hash: String,
    /// Installation expiry time.
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
}
#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
/// Runtime room ownership independent of navigation revisions.
pub struct ApplicationRoom {
    pub room_id: Uuid,
    /// Application containing this resource.
    pub application_id: Uuid,
    /// Stable room address within this Application.
    pub slug: String,
    /// Restricted to invited participants, or visible to the Application audience.
    pub visibility: String,
    pub creator_id: Option<Uuid>,
    pub dynamic: bool,
    /// Optional unique reference in the caller's system.
    pub external_ref: Option<String>,
    /// Stable client request key; reuse with the same body on retries.
    #[serde(skip)]
    pub idempotency_key: Option<String>,
    #[serde(skip)]
    pub request_hash: Option<String>,
}

/// Ownership and retry metadata committed with a newly created runtime room.
pub struct NewApplicationRoom<'a> {
    pub app: ApplicationId,
    pub room: RoomId,
    pub slug: &'a str,
    pub visibility: &'a str,
    pub creator: Uuid,
    pub key: &'a str,
    pub hash: &'a str,
    pub external_ref: Option<&'a str>,
}

impl Database {
    pub async fn ensure_application_participant(
        &self,
        app: ApplicationId,
        user: VirtualUserId,
        name: &str,
    ) -> anyhow::Result<ApplicationParticipant> {
        // An audience credential can establish only a person. Agent enrollment
        // is an independently authorized management operation.
        Ok(sqlx::query_as("INSERT INTO application_participants(application_id,virtual_user_id,kind,handle,name) VALUES($1,$2,'person',$3,$4) ON CONFLICT(application_id,virtual_user_id) DO UPDATE SET name=EXCLUDED.name RETURNING *")
            .bind(app.uuid()).bind(user.uuid()).bind(format!("u{}",user.uuid().simple())).bind(name)
            .fetch_one(&self.pool).await?)
    }
    pub async fn application_participant(
        &self,
        app: ApplicationId,
        id: Uuid,
    ) -> anyhow::Result<Option<ApplicationParticipant>> {
        Ok(sqlx::query_as(
            "SELECT * FROM application_participants WHERE application_id=$1 AND id=$2",
        )
        .bind(app.uuid())
        .bind(id)
        .fetch_optional(&self.pool)
        .await?)
    }
    pub async fn application_participant_for_user(
        &self,
        app: ApplicationId,
        user: VirtualUserId,
    ) -> anyhow::Result<Option<ApplicationParticipant>> {
        Ok(sqlx::query_as(
            "SELECT * FROM application_participants WHERE application_id=$1 AND virtual_user_id=$2",
        )
        .bind(app.uuid())
        .bind(user.uuid())
        .fetch_optional(&self.pool)
        .await?)
    }
    pub async fn application_participants(
        &self,
        app: ApplicationId,
    ) -> anyhow::Result<Vec<ApplicationParticipant>> {
        Ok(sqlx::query_as("SELECT * FROM application_participants WHERE application_id=$1 ORDER BY created_at,id LIMIT 200")
            .bind(app.uuid()).fetch_all(&self.pool).await?)
    }
    pub async fn application_grant(
        &self,
        app: ApplicationId,
        id: Uuid,
    ) -> anyhow::Result<Option<ApplicationAgentGrant>> {
        Ok(sqlx::query_as("SELECT * FROM application_agent_grants WHERE application_id=$1 AND id=$2 AND revoked_at IS NULL AND expires_at>now()")
            .bind(app.uuid()).bind(id).fetch_optional(&self.pool).await?)
    }
    pub async fn application_grant_by_hash(
        &self,
        app: ApplicationId,
        hash: &str,
    ) -> anyhow::Result<Option<ApplicationAgentGrant>> {
        Ok(sqlx::query_as("SELECT * FROM application_agent_grants WHERE application_id=$1 AND secret_hash=$2 AND revoked_at IS NULL AND expires_at>now()")
            .bind(app.uuid()).bind(hash).fetch_optional(&self.pool).await?)
    }
    pub async fn application_owned_room(
        &self,
        app: ApplicationId,
        slug: &str,
    ) -> anyhow::Result<Option<ApplicationRoom>> {
        Ok(
            sqlx::query_as("SELECT * FROM application_rooms WHERE application_id=$1 AND slug=$2")
                .bind(app.uuid())
                .bind(slug)
                .fetch_optional(&self.pool)
                .await?,
        )
    }
    pub async fn application_room_visible(
        &self,
        app: ApplicationId,
        room: RoomId,
        user: VirtualUserId,
    ) -> anyhow::Result<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM application_rooms r JOIN rooms room ON room.id=r.room_id WHERE r.application_id=$1 AND r.room_id=$2 AND room.archived_at IS NULL AND (r.visibility='application' OR EXISTS(SELECT 1 FROM application_room_members b JOIN room_members m ON m.id=b.member_id WHERE b.application_id=$1 AND b.room_id=r.room_id AND b.virtual_user_id=$3 AND m.left_at IS NULL)) AND NOT EXISTS(SELECT 1 FROM application_room_members b JOIN room_members m ON m.id=b.member_id WHERE b.application_id=$1 AND b.room_id=r.room_id AND b.virtual_user_id=$3 AND m.left_at IS NOT NULL))")
            .bind(app.uuid()).bind(room.uuid()).bind(user.uuid()).fetch_one(&self.pool).await?)
    }
    /// Called inside the creation transaction to serialize quota and key checks.
    pub async fn lock_application_rooms(&self, app: ApplicationId) -> anyhow::Result<()> {
        sqlx::query("SELECT id FROM applications WHERE id=$1 FOR UPDATE")
            .bind(app.uuid())
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    pub async fn application_room_retry(
        &self,
        app: ApplicationId,
        participant: Uuid,
        key: &str,
    ) -> anyhow::Result<Option<ApplicationRoom>> {
        Ok(sqlx::query_as("SELECT * FROM application_rooms WHERE application_id=$1 AND creator_id=$2 AND idempotency_key=$3")
            .bind(app.uuid()).bind(participant).bind(key).fetch_optional(&self.pool).await?)
    }
    pub async fn application_room_counts(
        &self,
        app: ApplicationId,
        participant: Uuid,
    ) -> anyhow::Result<(i64, i64)> {
        Ok(sqlx::query_as("SELECT count(*),count(*) FILTER(WHERE r.creator_id=$2) FROM application_rooms r JOIN rooms room ON room.id=r.room_id WHERE r.application_id=$1 AND room.archived_at IS NULL")
            .bind(app.uuid()).bind(participant).fetch_one(&self.pool).await?)
    }
    pub async fn bind_application_runtime_room(
        &self,
        input: NewApplicationRoom<'_>,
    ) -> anyhow::Result<ApplicationRoom> {
        Ok(sqlx::query_as("INSERT INTO application_rooms(application_id,room_id,slug,visibility,creator_id,dynamic,idempotency_key,request_hash,external_ref) VALUES($1,$2,$3,$4,$5,true,$6,$7,$8) RETURNING *")
            .bind(input.app.uuid()).bind(input.room.uuid()).bind(input.slug).bind(input.visibility).bind(input.creator).bind(input.key).bind(input.hash).bind(input.external_ref).fetch_one(&self.pool).await?)
    }
    pub async fn application_visible_rooms(
        &self,
        app: ApplicationId,
        user: VirtualUserId,
        after: Option<Uuid>,
        limit: i64,
    ) -> anyhow::Result<Vec<ApplicationRoom>> {
        let rows: Vec<ApplicationRoom> = sqlx::query_as("SELECT r.* FROM application_rooms r JOIN rooms room ON room.id=r.room_id WHERE r.application_id=$1 AND room.archived_at IS NULL AND ($3::uuid IS NULL OR r.room_id>$3) AND (r.visibility='application' OR EXISTS(SELECT 1 FROM application_room_members b JOIN room_members m ON m.id=b.member_id WHERE b.application_id=$1 AND b.room_id=r.room_id AND b.virtual_user_id=$2 AND m.left_at IS NULL)) AND NOT EXISTS(SELECT 1 FROM application_room_members b JOIN room_members m ON m.id=b.member_id WHERE b.application_id=$1 AND b.room_id=r.room_id AND b.virtual_user_id=$2 AND m.left_at IS NOT NULL) ORDER BY r.room_id LIMIT $4")
            .bind(app.uuid()).bind(user.uuid()).bind(after).bind(limit).fetch_all(&self.pool).await?;
        Ok(rows)
    }
}
