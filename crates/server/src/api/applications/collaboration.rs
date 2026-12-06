//! Transport-independent participant operations. HTTP and MCP enter the same
//! authorization path; no participant can dispatch a platform command.
use super::*;
use crate::domains::common::Command;
use crate::domains::rooms;
use crate::storage::{ApplicationParticipant, ApplicationRoom};
use axum::extract::Query;
use everruns_contracts::typed_id::{RoomId, VirtualUserId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub struct Actor {
    pub account: crate::auth::runtime::RuntimeAccount,
    pub participant: ApplicationParticipant,
    pub config: ApplicationConfig,
}
pub async fn actor(
    state: &AppState,
    app: ApplicationId,
    headers: &HeaderMap,
) -> Result<Actor, StatusCode> {
    let account = account(state, app, headers).await?;
    let participant = state
        .rooms
        .db
        .application_participant_for_user(app, account.id)
        .await
        .map_err(internal)?
        .filter(|p| p.active)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let row = state
        .rooms
        .db
        .application(account.org_id, app)
        .await
        .map_err(internal)?
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(Actor {
        account,
        participant,
        config: serde_json::from_value(row.config).map_err(internal)?,
    })
}

#[utoipa::path(post,description="Exchange a live installation secret for a short-lived room-only participant token.",path="/v1/applications/{application_id}/agent-token",params(("application_id"=String,Path)),responses((status=200,description="Short-lived room-only access token",body=Value),(status=401,description="Invalid installation")),tag="applications")]
pub async fn application_agent_token(
    State(state): State<AppState>,
    Path(app): Path<ApplicationId>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    let secret = super::super::channel_auth::extract_bearer(&headers)
        .filter(|s| s.len() == 71 && s.starts_with("evr_ap_"))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let grant = state
        .rooms
        .db
        .application_grant_by_hash(app, &participants::secret_hash(secret))
        .await
        .map_err(internal)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let participant = state
        .rooms
        .db
        .application_participant(app, grant.participant_id)
        .await
        .map_err(internal)?
        .filter(|p| p.active && p.kind == "agent")
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let org = state
        .rooms
        .db
        .get_application_organization_id(&app.to_string())
        .await
        .map_err(internal)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let row = state
        .rooms
        .db
        .application(org, app)
        .await
        .map_err(internal)?
        .filter(|r| r.status == "published")
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let config: ApplicationConfig = serde_json::from_value(row.config).map_err(internal)?;
    if !config.collaboration.external_agents {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let token = crate::auth::jwt::JwtService::new(state.auth.config.jwt.clone())
        .generate_application_agent_token(app, participant.id, grant.id)
        .map_err(internal)?;
    // Validate the live identity binding as well as the installation before renewal.
    let mut check = HeaderMap::new();
    check.insert(
        axum::http::header::AUTHORIZATION,
        format!("Bearer {token}").parse().map_err(internal)?,
    );
    account(&state, app, &check).await?;
    Ok(Json(
        json!({"access_token":token,"token_type":"Bearer","expires_in":900,"participant_id":participant.id}),
    ))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
/// Idempotent request to create a bounded Application room.
pub struct CreateRoomInput {
    /// Human-readable display name.
    #[schema(example = "Incident reviewer")]
    pub name: String,
    /// Stable room address within this Application.
    #[schema(example = "incident-review")]
    pub slug: String,
    /// Publisher template name; defaults to conversation.
    #[serde(default = "template_name")]
    #[schema(example = "conversation")]
    pub template: String,
    /// Restricted to invited participants, or visible to the Application audience.
    #[serde(default = "restricted")]
    #[schema(example = "restricted")]
    pub visibility: String,
    /// Stable client request key; reuse with the same body on retries.
    #[schema(example = "incident-492-create")]
    pub idempotency_key: String,
    /// Optional unique reference in the caller's system.
    #[serde(default)]
    #[schema(example = "incident-492")]
    pub external_ref: Option<String>,
    /// Hosted agent identifiers permitted by the selected template.
    #[serde(default)]
    pub agents: Vec<String>,
    /// Existing Application participant identifiers to invite.
    #[serde(default)]
    pub participants: Vec<Uuid>,
}
fn template_name() -> String {
    "conversation".into()
}
fn restricted() -> String {
    "restricted".into()
}

fn bad() -> StatusCode {
    StatusCode::BAD_REQUEST
}
fn parse_input<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, StatusCode> {
    serde_json::from_value(v).map_err(|_| bad())
}
fn value<T: Serialize>(v: T) -> Result<Value, StatusCode> {
    serde_json::to_value(v).map_err(internal)
}
fn key_ok(key: &str) -> bool {
    !key.is_empty() && key.len() <= 128 && !key.chars().any(char::is_control)
}

pub async fn create(
    state: &AppState,
    app: ApplicationId,
    actor: &Actor,
    input: CreateRoomInput,
) -> Result<Value, StatusCode> {
    let policy = &actor.config.collaboration;
    if !policy.allow_room_creation || !actor.participant.can_create {
        return Err(StatusCode::FORBIDDEN);
    }
    let template = policy
        .templates
        .iter()
        .find(|t| t.name == input.template)
        .ok_or(bad())?;
    if !valid_slug(&input.slug)
        || !key_ok(&input.idempotency_key)
        || input.name.trim().is_empty()
        || input.name.chars().count() > 120
        || !["application", "restricted"].contains(&input.visibility.as_str())
        || (input.visibility == "application" && !template.allow_application_visibility)
        || input.agents.len() > 20
        || input.participants.len() > 100
        || input.agents.iter().any(|a| !template.agents.contains(a))
        || input
            .external_ref
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.len() > 200)
    {
        return Err(bad());
    }
    let can_invite = policy.allow_participant_invites && actor.participant.can_invite;
    if !input.participants.is_empty() && !can_invite {
        return Err(StatusCode::FORBIDDEN);
    }
    let hash = participants::secret_hash(&serde_json::to_string(&input).map_err(internal)?);
    let db = &state.rooms.db;
    crate::storage::transaction::scope(
        db,
        async {
            db.lock_application_rooms(app).await.map_err(internal)?;
            // A policy edit or suspension may have committed while we waited
            // for the quota lock. Never create under an obsolete permission.
            let current = db
                .application(actor.account.org_id, app)
                .await
                .map_err(internal)?
                .ok_or(StatusCode::NOT_FOUND)?;
            if current.status != "published"
                || current.config != serde_json::to_value(&actor.config).map_err(internal)?
            {
                return Err(StatusCode::CONFLICT);
            }
            if !db
                .application_participant(app, actor.participant.id)
                .await
                .map_err(internal)?
                .is_some_and(|p| p.active && p.can_create)
            {
                return Err(StatusCode::FORBIDDEN);
            }
            if let Some(room) = db
                .application_room_retry(app, actor.participant.id, &input.idempotency_key)
                .await
                .map_err(internal)?
            {
                if room.request_hash.as_deref() != Some(&hash) {
                    return Err(StatusCode::CONFLICT);
                }
                if !db
                    .application_room_visible(
                        app,
                        RoomId::from_uuid(room.room_id),
                        actor.account.id,
                    )
                    .await
                    .map_err(internal)?
                {
                    return Err(StatusCode::NOT_FOUND);
                }
                return room_projection(state, &room, actor).await;
            }
            let (total, own) = db
                .application_room_counts(app, actor.participant.id)
                .await
                .map_err(internal)?;
            if total >= policy.max_active_rooms || own >= policy.max_rooms_per_participant {
                return Err(StatusCode::TOO_MANY_REQUESTS);
            }
            if db
                .application_owned_room(app, &input.slug)
                .await
                .map_err(internal)?
                .is_some()
            {
                return Err(StatusCode::CONFLICT);
            }
            let mut invited = vec![actor.participant.clone()];
            for p in &input.participants {
                let p = db
                    .application_participant(app, *p)
                    .await
                    .map_err(internal)?
                    .filter(|p| p.active)
                    .ok_or(StatusCode::NOT_FOUND)?;
                if !invited.iter().any(|i| i.id == p.id) {
                    invited.push(p);
                }
            }
            let members: Vec<_> = input
                .agents
                .iter()
                .map(|id| json!({"kind":"agent","agent_id":id,"wake":"mentions"}))
                .collect();
            let command: rooms::CreateRoom = parse_input(
                json!({"name":input.name,"members":members,"loop_limits":template.loop_limits}),
            )?;
            let room = command
                .run(&state.consumer_ctx(actor.account.org_id))
                .await
                .map_err(command_error)?;
            let room_id: RoomId = room.id.parse().map_err(internal)?;
            let owned = db
                .bind_application_runtime_room(crate::storage::NewApplicationRoom {
                    app,
                    room: room_id,
                    slug: &input.slug,
                    visibility: &input.visibility,
                    creator: actor.participant.id,
                    key: &input.idempotency_key,
                    hash: &hash,
                    external_ref: input.external_ref.as_deref(),
                })
                .await
                .map_err(|e| {
                    if e.downcast_ref::<sqlx::Error>()
                        .and_then(|e| e.as_database_error())
                        .is_some_and(|e| e.is_unique_violation())
                    {
                        StatusCode::CONFLICT
                    } else {
                        internal(e)
                    }
                })?;
            for p in invited {
                let member = db
                    .application_room_member(
                        actor.account.org_id,
                        app,
                        VirtualUserId::from_uuid(p.virtual_user_id),
                        room_id,
                        &p.name,
                    )
                    .await
                    .map_err(internal)?;
                if p.id == actor.participant.id {
                    sqlx::query("UPDATE room_members SET role='owner' WHERE id=$1")
                        .bind(member.uuid())
                        .execute(db.database().tx_pool())
                        .await
                        .map_err(internal)?;
                }
            }
            room_projection(state, &owned, actor).await
        },
        internal,
    )
    .await
}

pub async fn owned(
    state: &AppState,
    app: ApplicationId,
    actor: &Actor,
    slug: &str,
) -> Result<(ApplicationRoom, crate::storage::RoomMemberRow), StatusCode> {
    let db = &state.rooms.db;
    let owned = db
        .application_owned_room(app, slug)
        .await
        .map_err(internal)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let room = RoomId::from_uuid(owned.room_id);
    if !db
        .application_room_visible(app, room, actor.account.id)
        .await
        .map_err(internal)?
    {
        return Err(StatusCode::NOT_FOUND);
    }
    let member = db
        .application_room_member(
            actor.account.org_id,
            app,
            actor.account.id,
            room,
            &actor.participant.name,
        )
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    let member = db
        .get_room_member(room, member)
        .await
        .map_err(internal)?
        .filter(|m| m.left_at.is_none())
        .ok_or(StatusCode::FORBIDDEN)?;
    Ok((owned, member))
}
async fn room_projection(
    state: &AppState,
    r: &ApplicationRoom,
    actor: &Actor,
) -> Result<Value, StatusCode> {
    let room = state
        .rooms
        .db
        .get_room(actor.account.org_id, RoomId::from_uuid(r.room_id))
        .await
        .map_err(internal)?
        .ok_or(StatusCode::NOT_FOUND)?;
    // The roster is part of discovery: external runtimes need the actual
    // handles selected for hosted agents, without their private instructions.
    let members: Vec<_> = state
        .rooms
        .db
        .list_room_members(room.id, false)
        .await
        .map_err(internal)?
        .into_iter()
        .map(|m| json!({"id":m.id,"kind":m.kind,"handle":m.handle,"display_name":m.display_name}))
        .collect();
    Ok(
        json!({"room_id":room.id,"slug":r.slug,"name":room.name,"visibility":r.visibility,"external_ref":r.external_ref,"archived":room.archived_at.is_some(),"members":members}),
    )
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
/// One operation on the participant collaboration surface.
pub struct Call {
    /// Name of one supported participant operation.
    #[schema(example = "room_create")]
    pub operation: String,
    /// Arguments for the selected operation.
    #[serde(default = "empty")]
    pub arguments: Value,
}
fn empty() -> Value {
    json!({})
}
#[utoipa::path(post,description="Execute one allowlisted participant operation using current room authority.",path="/v1/applications/{application_id}/collaboration",params(("application_id"=String,Path)),request_body=Call,responses((status=200,description="Participant operation result",body=Value),(status=403,description="Operation not permitted")),tag="applications")]
pub async fn application_collaboration(
    State(state): State<AppState>,
    Path(app): Path<ApplicationId>,
    headers: HeaderMap,
    Json(call): Json<Call>,
) -> Result<Json<Value>, StatusCode> {
    execute(&state, app, &headers, &call.operation, call.arguments)
        .await
        .map(Json)
}
#[derive(Default, Deserialize, utoipa::ToSchema)]
/// Cursor and page size for runtime room discovery.
pub struct RoomPage {
    /// Resume after this room identifier.
    pub after: Option<Uuid>,
    /// Maximum number of results, bounded by the service.
    #[schema(example = 50)]
    pub limit: Option<i64>,
}
#[utoipa::path(get,description="List the current participant's visible runtime rooms with a resumable cursor.",path="/v1/applications/{application_id}/rooms",params(("application_id"=String,Path),("after"=Option<Uuid>,Query),("limit"=Option<i64>,Query)),responses((status=200,description="Visible rooms",body=Value)),tag="applications")]
pub async fn application_room_collection(
    State(state): State<AppState>,
    Path(app): Path<ApplicationId>,
    headers: HeaderMap,
    Query(page): Query<RoomPage>,
) -> Result<Json<Value>, StatusCode> {
    execute(
        &state,
        app,
        &headers,
        "room_list",
        json!({"after":page.after,"limit":page.limit}),
    )
    .await
    .map(Json)
}
#[utoipa::path(post,description="Create an idempotent runtime room within publisher policy and participant quotas.",path="/v1/applications/{application_id}/rooms",params(("application_id"=String,Path)),request_body=CreateRoomInput,responses((status=200,description="Created or retried room",body=Value),(status=409,description="Idempotency or slug conflict")),tag="applications")]
pub async fn application_create_room(
    State(state): State<AppState>,
    Path(app): Path<ApplicationId>,
    headers: HeaderMap,
    Json(body): Json<CreateRoomInput>,
) -> Result<Json<Value>, StatusCode> {
    let a = actor(&state, app, &headers).await?;
    create(&state, app, &a, body).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoomArg {
    slug: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
    slug: String,
    participant_id: Uuid,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Post {
    slug: String,
    text: String,
    #[serde(default)]
    reply_to: Option<String>,
    idempotency_key: String,
}

pub async fn execute(
    state: &AppState,
    app: ApplicationId,
    headers: &HeaderMap,
    op: &str,
    args: Value,
) -> Result<Value, StatusCode> {
    let a = actor(state, app, headers).await?;
    let db = &state.rooms.db;
    let ctx = state.consumer_ctx(a.account.org_id);
    match op {
        "participant_list" => {
            let participants = db.application_participants(app).await.map_err(internal)?;
            Ok(
                json!({"data":participants.into_iter().filter(|p|p.active).map(|p|json!({"id":p.id,"handle":p.handle,"name":p.name,"kind":p.kind})).collect::<Vec<_>>()}),
            )
        }
        "whoami" => Ok(
            json!({"id":a.participant.id,"handle":a.participant.handle,"name":a.participant.name,"kind":a.participant.kind,"can_post":a.participant.can_post,"can_create":a.participant.can_create && a.config.collaboration.allow_room_creation,"can_invite":a.participant.can_invite && a.config.collaboration.allow_participant_invites,"templates":a.config.collaboration.templates}),
        ),
        "room_create" => create(state, app, &a, parse_input(args)?).await,
        "room_list" => {
            let page: RoomPage = parse_input(args)?;
            let limit = page.limit.unwrap_or(50).clamp(1, 100);
            let rows = db
                .application_visible_rooms(app, a.account.id, page.after, limit + 1)
                .await
                .map_err(internal)?;
            let has_more = rows.len() > limit as usize;
            let mut data = Vec::new();
            let mut next = None;
            for r in rows.into_iter().take(limit as usize) {
                next = Some(r.room_id);
                data.push(room_projection(state, &r, &a).await?);
            }
            Ok(json!({"data":data,"next":if has_more{next}else{None}}))
        }
        "room_join" | "room_get" | "room_leave" | "room_archive" => {
            let arg: RoomArg = parse_input(args)?;
            let (r, m) = owned(state, app, &a, &arg.slug).await?;
            let room = RoomId::from_uuid(r.room_id);
            if op == "room_leave" {
                db.remove_room_member(room, m.id).await.map_err(internal)?;
                return Ok(json!({"left":true}));
            }
            if op == "room_archive" {
                if r.creator_id != Some(a.participant.id) {
                    return Err(StatusCode::FORBIDDEN);
                }
                db.set_room_archived(a.account.org_id, room, true)
                    .await
                    .map_err(internal)?;
            }
            room_projection(state, &r, &a).await
        }
        "room_invite" => {
            let arg: Invite = parse_input(args)?;
            if !a.participant.can_invite || !a.config.collaboration.allow_participant_invites {
                return Err(StatusCode::FORBIDDEN);
            }
            let (r, _) = owned(state, app, &a, &arg.slug).await?;
            if r.creator_id != Some(a.participant.id) {
                return Err(StatusCode::FORBIDDEN);
            }
            let p = db
                .application_participant(app, arg.participant_id)
                .await
                .map_err(internal)?
                .filter(|p| p.active)
                .ok_or(StatusCode::NOT_FOUND)?;
            let m = db
                .invite_application_room_member(
                    a.account.org_id,
                    app,
                    VirtualUserId::from_uuid(p.virtual_user_id),
                    RoomId::from_uuid(r.room_id),
                    &p.name,
                )
                .await
                .map_err(|_| StatusCode::FORBIDDEN)?;
            Ok(json!({"member_id":m}))
        }
        "room_post" => {
            let arg: Post = parse_input(args)?;
            if !a.participant.can_post {
                return Err(StatusCode::FORBIDDEN);
            }
            if !key_ok(&arg.idempotency_key) {
                return Err(bad());
            }
            let (r, m) = owned(state, app, &a, &arg.slug).await?;
            let command = rooms::PostRoomMessage {
                room_id: RoomId::from_uuid(r.room_id).to_string(),
                text: arg.text,
                reply_to: arg.reply_to,
                as_member: Some(m.id.to_string()),
            };
            let reference = format!("application:{}:{}", a.participant.id, arg.idempotency_key);
            let result=crate::storage::transaction::scope(db,async {
                sqlx::query("SELECT id FROM application_participants WHERE id=$1 FOR UPDATE").bind(a.participant.id).execute(db.database().tx_pool()).await.map_err(internal)?;
                let retry:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM room_messages WHERE room_id=$1 AND source_ref=$2)").bind(r.room_id).bind(&reference).fetch_one(db.database().tx_pool()).await.map_err(internal)?;
                if !retry {
                    let count:i64=sqlx::query_scalar("SELECT count(*) FROM room_messages msg JOIN room_members author ON author.id=msg.author_member_id JOIN application_rooms r ON r.room_id=msg.room_id JOIN application_participants p ON p.application_id=r.application_id AND p.handle=author.handle WHERE r.application_id=$1 AND p.virtual_user_id=$2 AND author.kind IN ('guest','outside_agent') AND msg.created_at>now()-interval '1 hour'").bind(app.uuid()).bind(a.account.id.uuid()).fetch_one(db.database().tx_pool()).await.map_err(internal)?;
                    if count>=a.config.collaboration.max_posts_per_hour{return Err(StatusCode::TOO_MANY_REQUESTS);}
                }
                command.execute_idempotent(&ctx,Some(reference)).await.map_err(command_error)
            },internal).await?;
            let mut result = value(result.message)?;
            if let Some(r) = result.as_object_mut() {
                r.remove("session_id");
                r.remove("url");
            }
            Ok(result)
        }
        _ => super::collaboration_content::execute(state, app, &a, op, args).await,
    }
}
