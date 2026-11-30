//! Explicit enrollment grants agents room-only Application authority.
use super::*;
use crate::storage::ApplicationParticipant;
use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub fn secret_hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
/// Explicit enrollment and bounded authority for an external agent.
pub struct CreateApplicationAgentGrant {
    /// Application containing this resource.
    #[schema(example = "application_01940000000070008000000000000001")]
    pub application_id: ApplicationId,
    /// Human-readable display name.
    #[schema(example = "Incident reviewer")]
    pub name: String,
    /// Stable mention handle within this Application.
    #[schema(example = "reviewer", min_length = 3, max_length = 40)]
    pub handle: String,
    /// Allow this participant to post and edit shared content.
    #[serde(default = "can_post")]
    #[schema(example = true)]
    pub can_post: bool,
    /// Allow room creation within publisher policy.
    #[serde(default)]
    #[schema(example = true)]
    pub can_create: bool,
    /// Allow invitations of existing Application participants.
    #[serde(default)]
    #[schema(example = false)]
    pub can_invite: bool,
    /// Installation grant lifetime, at most 90 days. Access tokens last 15 minutes.
    #[serde(default = "grant_days")]
    #[schema(example = 30)]
    pub expires_in_days: i64,
}
fn grant_days() -> i64 {
    30
}
fn can_post() -> bool {
    true
}
#[derive(Serialize, ToSchema)]
/// Enrolled participant and the installation secret shown once.
pub struct CreatedApplicationAgentGrant {
    pub participant: ApplicationParticipant,
    /// Installation grant identifier.
    #[schema(example = "01940000-0000-7000-8000-000000000003")]
    pub grant_id: Uuid,
    /// Shown once; only its hash is stored. Exchange at the Application token endpoint.
    pub secret: String,
    /// Installation expiry time.
    #[schema(example = "2026-12-29T12:00:00Z")]
    pub expires_at: chrono::DateTime<Utc>,
}
#[command(name="create_application_agent_grant",category="applications",summary="Enroll Application agent",description="Enroll an external agent in one Application and return its installation secret once.",method="POST",path="/v1/platform/applications/{application_id}/agent-grants",policy=APPLICATION_MANAGE,http=created,cli=CliRoute::new(&["applications","agent-grants"],"create").with_examples(&[CliExample::new("Enroll an incident reviewer that can create rooms","everruns applications agent-grants create --application-id application_01940000000070008000000000000001 --name 'Incident reviewer' --handle reviewer --can-create --expires-in-days 30")]))]
impl Command for CreateApplicationAgentGrant {
    type Output = CreatedApplicationAgentGrant;
    fn transactional() -> bool {
        true
    }
    async fn execute(self, ctx: &Ctx) -> Result<Self::Output, CommandError> {
        let app = GetApplication {
            application_id: self.application_id,
        }
        .execute(ctx)
        .await?;
        if !app.config.collaboration.external_agents || app.status == "archived" {
            return Err(CommandError::forbidden(
                "External agent enrollment is disabled",
            ));
        }
        if !valid_slug(&self.handle)
            || self.handle.len() > 40
            || self.name.trim().is_empty()
            || self.name.chars().count() > 120
            || !(1..=90).contains(&self.expires_in_days)
        {
            return Err(CommandError::bad_request(
                "Invalid agent profile or grant lifetime",
            ));
        }
        let id = Uuid::now_v7();
        let user = ctx
            .db
            .resolve_runtime_identity(crate::storage::runtime_identity::VerifiedRuntimeIdentity {
                org_id: ctx.org_id(),
                provider: "application_agent".into(),
                realm: self.application_id.to_string(),
                subject: id.to_string(),
                name: self.name.trim().into(),
                avatar_url: None,
                management_user_id: None,
            })
            .await?;
        let p: ApplicationParticipant = sqlx::query_as("INSERT INTO application_participants(id,application_id,virtual_user_id,kind,handle,name,can_create,can_invite,can_post) VALUES($1,$2,$3,'agent',$4,$5,$6,$7,$8) RETURNING *")
            .bind(id).bind(self.application_id.uuid()).bind(user.id.uuid()).bind(self.handle).bind(self.name.trim()).bind(self.can_create).bind(self.can_invite).bind(self.can_post)
            .fetch_one(ctx.db.database().tx_pool()).await.map_err(|e| {
                if e.as_database_error().is_some_and(|e| e.is_unique_violation()) { CommandError::conflict("Handle is already enrolled") } else { CommandError::internal(e.into()) }
            })?;
        issue_grant(
            ctx,
            self.application_id,
            p,
            self.expires_in_days,
            "agent.enrolled",
        )
        .await
    }
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
/// Revoke one installation immediately.
pub struct RevokeApplicationAgentGrant {
    /// Application containing this resource.
    #[schema(example = "application_01940000000070008000000000000001")]
    pub application_id: ApplicationId,
    /// Installation grant identifier.
    #[schema(example = "01940000-0000-7000-8000-000000000003")]
    pub grant_id: Uuid,
}
#[command(name="revoke_application_agent_grant",category="applications",summary="Revoke agent installation",description="Revoke an agent installation and all access tokens naming it.",method="DELETE",path="/v1/platform/applications/{application_id}/agent-grants/{grant_id}",policy=APPLICATION_MANAGE,http=plain,cli=CliRoute::new(&["applications","agent-grants"],"revoke").with_examples(&[CliExample::new("Invalidate a compromised installation and its access tokens","everruns applications agent-grants revoke --application-id application_01940000000070008000000000000001 --grant-id 01940000-0000-7000-8000-000000000003")]))]
impl Command for RevokeApplicationAgentGrant {
    type Output = serde_json::Value;
    fn transactional() -> bool {
        true
    }
    async fn execute(self, ctx: &Ctx) -> Result<Self::Output, CommandError> {
        GetApplication {
            application_id: self.application_id,
        }
        .execute(ctx)
        .await?;
        let participant:Option<Uuid>=sqlx::query_scalar("UPDATE application_agent_grants SET revoked_at=COALESCE(revoked_at,now()) WHERE application_id=$1 AND id=$2 RETURNING participant_id")
            .bind(self.application_id.uuid()).bind(self.grant_id).fetch_optional(ctx.db.database().tx_pool()).await.map_err(anyhow::Error::from)?;
        if let Some(p) = participant {
            audit(
                ctx,
                self.application_id,
                p,
                Some(self.grant_id),
                "agent.revoked",
            )
            .await?;
        }
        Ok(serde_json::json!({"revoked":true}))
    }
}
#[derive(Debug, Deserialize, Serialize, ToSchema)]
/// List enrolled participants within one Application.
pub struct ListApplicationParticipants {
    /// Application containing this resource.
    #[schema(example = "application_01940000000070008000000000000001")]
    pub application_id: ApplicationId,
}
#[command(name="list_application_participants",category="applications",description="List the Application's enrolled participants.",method="GET",path="/v1/platform/applications/{application_id}/participants",policy=APPLICATION_VIEW,http=plain,cli=CliRoute::new(&["applications","participants"],"list").with_examples(&[CliExample::new("Inspect the agents and people enrolled in the workspace","everruns applications participants list --application-id application_01940000000070008000000000000001")]))]
impl Command for ListApplicationParticipants {
    type Output = Vec<ApplicationParticipant>;
    async fn execute(self, ctx: &Ctx) -> Result<Self::Output, CommandError> {
        GetApplication {
            application_id: self.application_id,
        }
        .execute(ctx)
        .await?;
        Ok(ctx.db.application_participants(self.application_id).await?)
    }
    fn read_only() -> bool {
        true
    }
}
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
/// Set a participant's suspension state and bounded permissions.
pub struct UpdateApplicationParticipant {
    /// Application containing this resource.
    #[schema(example = "application_01940000000070008000000000000001")]
    pub application_id: ApplicationId,
    /// Stable enrolled participant identifier.
    #[schema(example = "01940000-0000-7000-8000-000000000002")]
    pub participant_id: Uuid,
    /// Whether this participant may currently authenticate.
    #[schema(example = true)]
    pub active: bool,
    /// Allow this participant to post and edit shared content.
    #[serde(default = "can_post")]
    #[schema(example = true)]
    pub can_post: bool,
    /// Allow room creation within publisher policy.
    #[schema(example = true)]
    pub can_create: bool,
    /// Allow invitations of existing Application participants.
    #[schema(example = false)]
    pub can_invite: bool,
}
#[command(name="update_application_participant",category="applications",summary="Update Application participant",description="Suspend a participant or change its bounded collaboration permissions.",method="PATCH",path="/v1/platform/applications/{application_id}/participants/{participant_id}",policy=APPLICATION_MANAGE,http=plain,cli=CliRoute::new(&["applications","participants"],"update").with_examples(&[CliExample::new("Suspend an enrolled agent while preserving its rooms","everruns applications participants update --application-id application_01940000000070008000000000000001 --participant-id 01940000-0000-7000-8000-000000000002 --active false --can-create false --can-invite false")]))]
impl Command for UpdateApplicationParticipant {
    type Output = ApplicationParticipant;
    fn transactional() -> bool {
        true
    }
    async fn execute(self, ctx: &Ctx) -> Result<Self::Output, CommandError> {
        GetApplication {
            application_id: self.application_id,
        }
        .execute(ctx)
        .await?;
        let participant=sqlx::query_as("UPDATE application_participants SET active=$3,can_create=$4,can_invite=$5,can_post=$6 WHERE application_id=$1 AND id=$2 RETURNING *")
            .bind(self.application_id.uuid()).bind(self.participant_id).bind(self.active).bind(self.can_create).bind(self.can_invite).bind(self.can_post)
            .fetch_optional(ctx.db.database().tx_pool()).await.map_err(anyhow::Error::from)?
            .ok_or_else(|| CommandError::not_found("Participant"))?;
        audit(
            ctx,
            self.application_id,
            self.participant_id,
            None,
            "participant.updated",
        )
        .await?;
        Ok(participant)
    }
}

async fn audit(
    ctx: &Ctx,
    app: ApplicationId,
    participant: Uuid,
    grant: Option<Uuid>,
    action: &str,
) -> Result<(), CommandError> {
    sqlx::query("INSERT INTO application_access_audit(application_id,participant_id,grant_id,actor_user_id,action) VALUES($1,$2,$3,$4,$5)")
        .bind(app.uuid()).bind(participant).bind(grant).bind(ctx.caller.user_id).bind(action).execute(ctx.db.database().tx_pool()).await.map_err(anyhow::Error::from)?;
    Ok(())
}

/// Installation metadata for operator inventory; secret hashes never leave storage.
#[derive(Serialize, ToSchema, sqlx::FromRow)]
pub struct ApplicationGrantInfo {
    /// Installation identifier used for revocation.
    pub id: Uuid,
    /// Enrolled agent participant.
    #[schema(example = "01940000-0000-7000-8000-000000000002")]
    pub participant_id: Uuid,
    /// Installation expiry.
    #[schema(example = "2026-12-29T12:00:00Z")]
    pub expires_at: chrono::DateTime<Utc>,
    /// Revocation time, if revoked.
    pub revoked_at: Option<chrono::DateTime<Utc>>,
    /// Creation time.
    pub created_at: chrono::DateTime<Utc>,
}
/// List installation metadata for this Application.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct ListApplicationAgentGrants {
    /// Application to inspect.
    #[schema(example = "application_01940000000070008000000000000001")]
    pub application_id: ApplicationId,
}
#[command(name="list_application_agent_grants",category="applications",summary="List agent installations",description="List agent installation metadata without secrets or secret hashes.",method="GET",path="/v1/platform/applications/{application_id}/agent-grants",policy=APPLICATION_MANAGE,http=plain,cli=CliRoute::new(&["applications","agent-grants"],"list").with_examples(&[CliExample::new("Find active installations before rotating an agent secret","everruns applications agent-grants list --application-id application_01940000000070008000000000000001")]))]
impl Command for ListApplicationAgentGrants {
    type Output = Vec<ApplicationGrantInfo>;
    fn read_only() -> bool {
        true
    }
    async fn execute(self, ctx: &Ctx) -> Result<Self::Output, CommandError> {
        GetApplication {
            application_id: self.application_id,
        }
        .execute(ctx)
        .await?;
        Ok(sqlx::query_as("SELECT id,participant_id,expires_at,revoked_at,created_at FROM application_agent_grants WHERE application_id=$1 ORDER BY created_at DESC,id DESC LIMIT 200").bind(self.application_id.uuid()).fetch_all(ctx.db.database().tx_pool()).await.map_err(anyhow::Error::from)?)
    }
}
/// Issue a replacement installation while preserving the agent's identity and rooms.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateApplicationParticipantGrant {
    /// Application containing the participant.
    #[schema(example = "application_01940000000070008000000000000001")]
    pub application_id: ApplicationId,
    /// Existing external agent participant.
    #[schema(example = "01940000-0000-7000-8000-000000000002")]
    pub participant_id: Uuid,
    /// Lifetime in days, between 1 and 90; defaults to 30.
    #[serde(default = "grant_days")]
    #[schema(example = 30)]
    pub expires_in_days: i64,
}
#[command(name="create_application_participant_grant",category="applications",summary="Replace agent installation",description="Issue a new installation for an existing agent participant, preserving its identity and authority. Revoke the previous installation after switching clients.",method="POST",path="/v1/platform/applications/{application_id}/participants/{participant_id}/agent-grants",policy=APPLICATION_MANAGE,http=created,cli=CliRoute::new(&["applications","participants","agent-grants"],"create").with_examples(&[CliExample::new("Rotate an installation while keeping the agent identity and rooms","everruns applications participants agent-grants create --application-id application_01940000000070008000000000000001 --participant-id 01940000-0000-7000-8000-000000000002 --expires-in-days 30")]))]
impl Command for CreateApplicationParticipantGrant {
    type Output = CreatedApplicationAgentGrant;
    fn transactional() -> bool {
        true
    }
    async fn execute(self, ctx: &Ctx) -> Result<Self::Output, CommandError> {
        let app = GetApplication {
            application_id: self.application_id,
        }
        .execute(ctx)
        .await?;
        if !app.config.collaboration.external_agents || app.status == "archived" {
            return Err(CommandError::forbidden(
                "External agent enrollment is disabled",
            ));
        }
        if !(1..=90).contains(&self.expires_in_days) {
            return Err(CommandError::bad_request("Invalid grant lifetime"));
        }
        let p = ctx
            .db
            .application_participant(self.application_id, self.participant_id)
            .await?
            .filter(|p| p.active && p.kind == "agent")
            .ok_or_else(|| CommandError::not_found("Active agent participant"))?;
        issue_grant(
            ctx,
            self.application_id,
            p,
            self.expires_in_days,
            "agent.granted",
        )
        .await
    }
}
async fn issue_grant(
    ctx: &Ctx,
    app: ApplicationId,
    p: ApplicationParticipant,
    days: i64,
    action: &str,
) -> Result<CreatedApplicationAgentGrant, CommandError> {
    let grant_id = Uuid::now_v7();
    let secret = format!("evr_ap_{}", hex::encode(rand::random::<[u8; 32]>()));
    let expires_at = Utc::now() + Duration::days(days);
    sqlx::query("INSERT INTO application_agent_grants(id,application_id,participant_id,secret_hash,expires_at) VALUES($1,$2,$3,$4,$5)").bind(grant_id).bind(app.uuid()).bind(p.id).bind(secret_hash(&secret)).bind(expires_at).execute(ctx.db.database().tx_pool()).await.map_err(anyhow::Error::from)?;
    audit(ctx, app, p.id, Some(grant_id), action).await?;
    Ok(CreatedApplicationAgentGrant {
        participant: p,
        grant_id,
        secret,
        expires_at,
    })
}
