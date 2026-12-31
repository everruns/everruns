// Agent Execution API on an `api` channel: who is calling, which sessions are
// theirs, and what of a session's events they may see.
//
// Decisions (see knowledge/integrations/agent-execution-api.md):
// - Order of checks: the channel resolves and is live, then the agent key, then
//   the rate limit, then the session. A wrong key and a missing channel are both
//   generic, so a caller cannot probe which channels exist with a bad key.
// - A session belongs to a caller when it was started by this channel
//   (`sessions.channel_id`, which only ingress sets) and carries the caller's
//   key tag. Both are required: tags alone can be written through the
//   management API, the channel id cannot. A session of another caller or
//   another channel answers 404, like one that does not exist.
// - Visibility is applied to the stored events, never to a copy the caller
//   could ask for in another way: `messages` and `activity` drop reasoning,
//   tool arguments and results, usage and internal error text.
// THREAT[TM-AGENTKEY-002]: caller confinement by channel id and key tag.
// - Questions and held-back tool calls surface at every visibility, since the
//   caller is who must answer them. The Agent's approval gate decides which
//   calls wait; the person using the agent answers them, on every channel.
// THREAT[TM-AGENTKEY-003]: event visibility filter.
// THREAT[TM-AGENTKEY-006]: who may approve a held-back tool call.

use chrono::{DateTime, Utc};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::execution_phase::ExecutionPhase;
use everruns_contracts::runtime::work_report::WorkReport;
use everruns_contracts::tool_types::ToolApprovalRequired;
use everruns_contracts::typed_id::{ActorId, PrincipalId, SessionId};
use everruns_core::Event;
use everruns_core::builtins::ask_user::ASK_USER_TOOL_NAME;
use everruns_core::events::{
    INPUT_MESSAGE, OUTPUT_MESSAGE_COMPLETED, TOOL_CALL_REQUESTED, TOOL_COMPLETED, TOOL_STARTED,
    TURN_CANCELLED, TURN_COMPLETED, TURN_FAILED, TURN_STARTED,
};
use serde::Serialize;
use serde_json::{Value, json};
use utoipa::ToSchema;
use uuid::Uuid;

use super::ingress::{IngressChannel, IngressContext};
use super::record::api::{
    AgentApiChannelConfig, AgentKeyPermission, ApiErrorDetail, ApiVisibility,
    MAX_END_USER_ID_CHARS, agent_key_public_id, hash_agent_key, is_agent_key_shaped,
};
use crate::domains::common::CommandError;
use crate::domains::common::public_error::PublicError;
use crate::domains::messages::types::{CreateMessageRequest, InputMessage, MessageRole};
use crate::domains::messages::{CreateMessageContext, MessageService};
use crate::domains::sessions::SessionService;
use crate::domains::sessions::record::{SessionSource, SessionStatus};
use crate::domains::sessions::run_requests::{RequestingAgent, waiting_agents};
use crate::domains::sessions::types::CreateSessionRequest;
use crate::execution_metadata;
use crate::storage::runtime_identity::VerifiedRuntimeIdentity;
use crate::storage::{SessionRow, StorageBackend};
use std::sync::Arc;

/// One of the application's users, or one of the customer's, as Everruns
/// knows them: an end-user actor and its principal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndUser {
    pub actor_id: ActorId,
    pub principal_id: PrincipalId,
}

/// Who a request comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallerIdentity {
    /// An agent key acting as itself: the application.
    Key { key_id: Uuid },
    /// An end user: asserted by a key with `end_user`, proven by the
    /// customer's identity provider, or carried by a runtime token. Sessions
    /// belong to the end user, so a backend and a browser acting for the same
    /// person see the same sessions.
    EndUser { key_id: Option<Uuid>, user: EndUser },
}

/// The caller behind one request, with the channel config as it applies to
/// them.
#[derive(Debug, Clone)]
pub struct ApiCaller {
    pub identity: CallerIdentity,
    pub config: AgentApiChannelConfig,
}

impl ApiCaller {
    pub fn key(key_id: Uuid, config: AgentApiChannelConfig) -> Self {
        Self {
            identity: CallerIdentity::Key { key_id },
            config,
        }
    }

    /// A caller acting for `user`. Failures reachable by end users say only
    /// the public codes, whatever the channel allows a developer key.
    pub fn end_user(
        key_id: Option<Uuid>,
        user: EndUser,
        mut config: AgentApiChannelConfig,
    ) -> Self {
        config.errors = ApiErrorDetail::Public;
        Self {
            identity: CallerIdentity::EndUser { key_id, user },
            config,
        }
    }

    pub fn key_id(&self) -> Option<Uuid> {
        match self.identity {
            CallerIdentity::Key { key_id } => Some(key_id),
            CallerIdentity::EndUser { key_id, .. } => key_id,
        }
    }

    pub fn end_user_id(&self) -> Option<EndUser> {
        match self.identity {
            CallerIdentity::Key { .. } => None,
            CallerIdentity::EndUser { user, .. } => Some(user),
        }
    }

    /// Whose `Idempotency-Key`s a request's key is one of: the end user (so a
    /// backend and a browser acting for one person share them), else the key.
    pub fn idempotency_owner(&self) -> Uuid {
        match self.identity {
            CallerIdentity::Key { key_id } => key_id,
            CallerIdentity::EndUser { user, .. } => user.principal_id.uuid(),
        }
    }

    /// What one rate-limit bucket is keyed on: the end user, else the key.
    pub fn rate_scope(&self) -> String {
        match self.identity {
            CallerIdentity::Key { key_id } => agent_key_public_id(key_id),
            CallerIdentity::EndUser { user, .. } => user.actor_id.to_string(),
        }
    }

    /// Tags every session this caller starts carries. Always two: the
    /// channel and exactly one identity.
    pub fn session_tags(&self, channel: &IngressChannel) -> Vec<String> {
        let identity = match self.identity {
            CallerIdentity::Key { key_id } => format!("api_key:{}", agent_key_public_id(key_id)),
            CallerIdentity::EndUser { user, .. } => format!("api_user:{}", user.actor_id),
        };
        vec![format!("api_channel:{}", channel.public_id), identity]
    }
}

/// Why a request was turned away before reaching a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiAuthError {
    /// No credential, an unknown one, or one of another channel.
    Unauthorized,
    /// A credential that may not do what it asked, such as an `End-User`
    /// header from a key without `end_user` or from an end user.
    Forbidden,
    /// A personal access token narrower than `*` calling as an org member:
    /// running an agent is a write (knowledge/security/pat-scopes.md).
    InsufficientScope,
    /// The channel's stored config does not parse.
    Misconfigured,
    /// A verified identity the Work Chat membership does not include.
    NotAdmitted,
}

/// The channel's config, or `Misconfigured`.
pub fn api_channel_config(channel: &IngressChannel) -> Result<AgentApiChannelConfig, ApiAuthError> {
    if channel.channel_type == super::record::ChannelType::WorkChat {
        let mut config: super::record::work_chat::WorkChatConfig =
            serde_json::from_value(channel.channel_config.clone())
                .map_err(|_| ApiAuthError::Misconfigured)?;
        if config.execution.auth_methods.is_empty()
            && let (Ok(issuer), Ok(client_id)) = (
                std::env::var("CHAT_OIDC_ISSUER"),
                std::env::var("CHAT_OIDC_CLIENT_ID"),
            )
        {
            config.execution.auth_methods.push(serde_json::from_value(serde_json::json!({
                    "mode":"oidc","provider":{"type":"oidc","issuer":issuer},"requirements":{"audiences":[client_id]}
                })).map_err(|_| ApiAuthError::Misconfigured)?);
        }
        return Ok(config.execution);
    }
    serde_json::from_value::<AgentApiChannelConfig>(channel.channel_config.clone())
        .map_err(|_| ApiAuthError::Misconfigured)
}

/// An agent key of this channel that may call the session routes.
#[derive(Debug, Clone, Copy)]
pub struct VerifiedAgentKey {
    pub key_id: Uuid,
    /// The key holds `end_user`.
    pub may_act_for_end_users: bool,
}

/// Resolve the agent key `secret` to a key of `channel`, or `None`.
pub async fn verify_agent_key(
    db: &StorageBackend,
    context: &IngressContext,
    channel: &IngressChannel,
    secret: &str,
) -> anyhow::Result<Option<VerifiedAgentKey>> {
    if !is_agent_key_shaped(secret) {
        return Ok(None);
    }
    // THREAT[TM-AGENTKEY-001]: only the SHA-256 hash is stored; the lookup is
    // an indexed equality on that hash, so the secret is never compared in a
    // data-dependent loop.
    let Some(key) = db.find_agent_key_by_hash(&hash_agent_key(secret)).await? else {
        return Ok(None);
    };
    let holds =
        |permission: AgentKeyPermission| key.permissions.iter().any(|p| p == permission.as_str());
    if key.org_id != context.org_id
        || key.channel_id != channel.internal_id
        || !holds(AgentKeyPermission::Sessions)
    {
        return Ok(None);
    }
    if let Err(error) = db.touch_agent_key(key.id).await {
        tracing::warn!(error = %error.with_causes(), "failed to record agent key use");
    }
    Ok(Some(VerifiedAgentKey {
        key_id: key.id,
        may_act_for_end_users: holds(AgentKeyPermission::EndUser),
    }))
}

/// A valid `End-User` id: 1 to 256 visible characters.
pub fn valid_end_user_id(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_END_USER_ID_CHARS
        && id.chars().all(|c| !c.is_control())
        && id.trim() == id
}

/// The end user a verified identity names, created on first sight, or `None`
/// when that user was deactivated.
pub async fn resolve_end_user(
    db: &Arc<StorageBackend>,
    org_id: i64,
    provider: &str,
    realm: &str,
    subject: &str,
) -> anyhow::Result<Option<EndUser>> {
    let user = db
        .resolve_runtime_identity(VerifiedRuntimeIdentity {
            org_id,
            provider: provider.into(),
            realm: realm.into(),
            subject: subject.into(),
            name: "User".into(),
            avatar_url: None,
            management_user_id: None,
        })
        .await?;
    end_user_principal(db, org_id, user.id, &user.status).await
}

/// The principal an active end user runs as; `None` when it is not active.
pub async fn end_user_principal(
    db: &Arc<StorageBackend>,
    org_id: i64,
    actor_id: ActorId,
    status: &str,
) -> anyhow::Result<Option<EndUser>> {
    if status != "active" {
        return Ok(None);
    }
    let principals = crate::domains::users::PrincipalService::new(db.clone());
    let parent = principals.ensure_org_principal(org_id).await?;
    let principal = principals
        .ensure_actor_principal(org_id, actor_id, parent.id)
        .await?;
    Ok(Some(EndUser {
        actor_id,
        principal_id: principal.id,
    }))
}

/// The principal an agent key's application speaks as on a turn it starts
/// without an end user; `None` when the key or its identity is gone.
///
/// Decision: the application is a speaker, not a person. It is recorded as
/// the turn's subject so the conversation shows who spoke and roles can
/// attach to it, while tools that act as the person (`actsAs: user`) and
/// the agent's own service connections behave as on an unattended turn
/// (`runtime_invocation_subject` returns only end users).
pub async fn application_principal(
    db: &Arc<StorageBackend>,
    org_id: i64,
    key_id: Uuid,
) -> anyhow::Result<Option<PrincipalId>> {
    let Some(identity) = db.agent_key_application(org_id, key_id).await? else {
        return Ok(None);
    };
    let principals = crate::domains::users::PrincipalService::new(db.clone());
    let parent = principals.ensure_org_principal(org_id).await?;
    Ok(Some(
        principals
            .ensure_actor_principal(org_id, identity, parent.id)
            .await?
            .id,
    ))
}

/// Whether `session` belongs to `caller` on `channel`.
pub fn session_is_callers(
    session: &SessionRow,
    channel: &IngressChannel,
    caller: &ApiCaller,
) -> bool {
    session.channel_id == Some(channel.internal_id)
        && (session.archived_at.is_none()
            || channel.channel_type
                == crate::domains::agent_channels::record::ChannelType::WorkChat)
        && caller
            .session_tags(channel)
            .iter()
            .all(|tag| session.tags.contains(tag))
}

/// A session as an execution caller sees it: no instructions, tools, owners
/// or costs, which are management's.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentSessionView {
    pub archived: bool,
    pub pinned: bool,
    #[schema(example = "session_01933b5a000070008000000000000001")]
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    /// `started`, `active`, `idle`, `waitingforinput` or `failed`.
    #[schema(example = "idle")]
    pub status: String,
    /// Outcome of the last finished turn: `completed`, `failed` or `cancelled`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_turn_status: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Question sets the session waits on. Only `GET …/sessions/{id}` reads
    /// them; a list leaves them out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_questions: Option<Vec<PendingQuestionView>>,
    /// Held-back tool calls the session waits on. Same rule as
    /// `pending_questions`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_approvals: Option<Vec<PendingApprovalView>>,
    /// What the latest turn is doing or got done. Only `GET …/sessions/{id}`
    /// reads it. Under `full` visibility it is the whole report; otherwise
    /// the public view: state, plan counts, facts, the agent's own summary
    /// and links, never step labels or approval prompts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<WorkReport>,
    /// Sign-ins the latest turn stopped on: an MCP server or connection
    /// nobody is signed in to. Only `GET …/sessions/{id}` reads it. A
    /// published chat shows a Connect button for `subject: user`
    /// (`POST /v1/actors/me/connections/{provider}/authorize`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sign_in_needed: Option<Vec<crate::domains::sessions::sign_in::SignInNeededView>>,
}

impl AgentSessionView {
    pub fn with_pending(mut self, pending: PendingInput) -> Self {
        self.pending_questions = Some(pending.pending_questions);
        self.pending_approvals = Some(pending.pending_approvals);
        self
    }
}

impl From<&SessionRow> for AgentSessionView {
    fn from(row: &SessionRow) -> Self {
        Self {
            archived: row.archived_at.is_some(),
            pinned: row.tags.iter().any(|tag| tag == "work_chat:pinned"),
            id: row.id.to_string(),
            title: row.title.clone(),
            parent_session_id: row.parent_session_id.map(|id| id.to_string()),
            status: row.status.clone(),
            last_turn_status: row.last_turn_status.clone(),
            created_at: row.created_at,
            updated_at: row.updated_at,
            pending_questions: None,
            pending_approvals: None,
            work: None,
            sign_in_needed: None,
        }
    }
}

/// Start a session for `caller`. It runs as the channel, like every other
/// channel session, and is tagged so only this caller reaches it. An end
/// user's session is owned by the end user, as on AG-UI, so the agent's
/// `actsAs: user` connections are theirs, never the key holder's.
pub async fn create_api_session(
    db: &StorageBackend,
    session_service: &SessionService,
    context: &IngressContext,
    channel: &IngressChannel,
    caller: &ApiCaller,
    title: Option<String>,
) -> Result<SessionRow, CommandError> {
    if title.as_ref().is_some_and(|t| t.chars().count() > 200) {
        return Err(CommandError::bad_request(
            "title must be at most 200 characters",
        ));
    }
    let (owner_principal_id, resolved_owner_user_id) = match caller.end_user_id() {
        Some(user) => (user.principal_id, None),
        None => (context.owner_principal_id, context.resolved_owner_user_id),
    };
    let capabilities = personal_plugins(db, context, channel, caller).await?;
    let session = session_service
        .create_from_channel(
            &everruns_core::Caller::internal(context.org_id),
            context.harness_id.uuid(),
            Some(context.agent_internal_id),
            context.agent_id,
            Some(channel.internal_id),
            None,
            owner_principal_id,
            resolved_owner_user_id,
            SessionSource::Api,
            CreateSessionRequest {
                playground_user_id: None,
                source: None,
                workspace_id: None,
                harness_id: Some(context.harness_id),
                harness_name: None,
                agent_id: context.agent_id,
                agent_name: None,
                actor_id: context.actor_id,
                title,
                goal: None,
                locale: None,
                tags: caller.session_tags(channel),
                model_id: None,
                capabilities,
                sandbox: None,
                tools: vec![],
                mcp_servers: Default::default(),
                system_prompt: None,
                initial_files: vec![],
                // Work Chat (standalone or in an Application) renders question
                // cards. Without this hint the runtime silently uses defaults.
                hints: (channel.channel_type == super::record::ChannelType::WorkChat)
                    .then(|| std::collections::HashMap::from([("ask_user".into(), json!(true))])),
                network_access: None,
                max_iterations: None,
                parallel_tool_calls: None,
                parent_session_id: None,
                forked_from_session_id: None,
                budget_root_session_id: None,
                seed: everruns_core::SessionSeedMode::Fresh,
                fork_up_to_sequence: None,
                helper_model: None,
            },
        )
        .await?;
    db.get_session(context.org_id, session.id)
        .await?
        .ok_or_else(|| CommandError::not_found("Session"))
}

/// A Work Chat person's own plugin choices, as session-level refs for a new
/// conversation, when the channel lets them make any. Other channels and key
/// callers get none.
async fn personal_plugins(
    db: &StorageBackend,
    context: &IngressContext,
    channel: &IngressChannel,
    caller: &ApiCaller,
) -> Result<Vec<everruns_contracts::CapabilityRef>, CommandError> {
    use crate::domains::plugins::choices;
    let (Some(user), super::record::ChannelType::WorkChat) =
        (caller.end_user_id(), &channel.channel_type)
    else {
        return Ok(Vec::new());
    };
    let Ok(config) = serde_json::from_value::<super::record::work_chat::WorkChatConfig>(
        channel.channel_config.clone(),
    ) else {
        return Ok(Vec::new());
    };
    if config.plugins.is_locked() {
        return Ok(Vec::new());
    }
    let owner = choices::choice_owner(db, context.org_id, user.principal_id).await?;
    let refs = choices::agent_refs(
        db,
        context.org_id,
        context.harness_id,
        context.agent_internal_id,
    )
    .await?;
    let options =
        choices::options(db, context.org_id, owner, Some((&refs, config.plugins))).await?;
    Ok(choices::session_capabilities(&options))
}

/// Check a caller's message before anything is stored for it: a user
/// message of text and inline image parts, with some content or files.
/// Uploaded ids are refused because an execution caller has no upload route
/// and ids are scoped to the org, not the caller; files go in `files`.
pub fn check_api_message(message: &InputMessage, has_files: bool) -> Result<(), CommandError> {
    if message.role != MessageRole::User {
        return Err(CommandError::bad_request("only user messages can be sent"));
    }
    if message.content.is_empty() && !has_files {
        return Err(CommandError::bad_request(
            "message content must have at least one part",
        ));
    }
    if !message.content.iter().all(|part| {
        matches!(
            part,
            everruns_core::InputContentPart::Text(_) | everruns_core::InputContentPart::Image(_)
        )
    }) {
        return Err(CommandError::bad_request(
            "message content must be text and image parts; send files in `files`",
        ));
    }
    Ok(())
}

/// Send the caller's message, followed by `files` (parts [`receive_files`]
/// made from the caller's files): starts a turn when the session is idle and
/// steers it when one is running.
///
/// [`receive_files`]: crate::domains::messages::intake::receive_files
#[allow(clippy::too_many_arguments)]
pub async fn send_api_message(
    db: &Arc<StorageBackend>,
    message_service: &MessageService,
    context: &IngressContext,
    channel: &IngressChannel,
    caller: &ApiCaller,
    session_id: SessionId,
    mut message: InputMessage,
    files: Vec<everruns_core::InputContentPart>,
    request_id: Option<String>,
    controls: Option<everruns_contracts::runtime::Controls>,
) -> Result<crate::domains::messages::types::Message, CommandError> {
    check_api_message(&message, !files.is_empty())?;
    message.content.extend(files);
    let mut metadata: std::collections::HashMap<String, Value> = [
        ("source", json!("api_channel")),
        ("api_channel_id", json!(channel.public_id.to_string())),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    if let Some(key_id) = caller.key_id() {
        metadata.insert("api_key_id".into(), json!(agent_key_public_id(key_id)));
    }
    if let Some(user) = caller.end_user_id() {
        metadata.insert("api_end_user".into(), json!(user.actor_id.to_string()));
    }
    let speaker = match caller.identity {
        CallerIdentity::EndUser { user, .. } => Some(user.principal_id),
        CallerIdentity::Key { key_id } => {
            let principal = application_principal(db, context.org_id, key_id)
                .await
                .map_err(CommandError::internal)?;
            if let Some(principal) = principal {
                metadata.insert("api_application".into(), json!(principal.to_string()));
            }
            principal
        }
    };
    Ok(Box::pin(message_service.create(
        CreateMessageContext {
            runtime_subject_principal_id: speaker,
            org_id: context.org_id,
            user_id: None,
            harness_id: context.harness_id.uuid(),
            agent_id: Some(context.agent_internal_id),
            session_id: session_id.uuid(),
            event_metadata: Some(execution_metadata::channel_message_metadata(
                context.public_id,
                context.owner_principal_id,
                context.actor_id,
            )),
            request_id,
        },
        CreateMessageRequest {
            message,
            addressed_participant_id: None,
            controls,
            metadata: Some(metadata),
            tags: None,
            external_actor: None,
            client_message_id: None,
        },
    ))
    .await?)
}

/// Event types each visibility reads from storage. `None` reads every type.
///
/// `tool.call_requested` is read at every visibility because a question or an
/// approval the caller must see arrives in it; [`project_event`] keeps only
/// those calls.
pub fn visible_event_types(visibility: ApiVisibility) -> Option<Vec<String>> {
    let mut types = vec![
        INPUT_MESSAGE,
        OUTPUT_MESSAGE_COMPLETED,
        TURN_STARTED,
        TURN_COMPLETED,
        TURN_FAILED,
        TURN_CANCELLED,
        TOOL_CALL_REQUESTED,
        everruns_core::MESSAGE_REACTION_ADDED,
        everruns_core::MESSAGE_REACTION_REMOVED,
    ];
    match visibility {
        ApiVisibility::Full => return None,
        ApiVisibility::Activity => types.extend([TOOL_STARTED, TOOL_COMPLETED]),
        ApiVisibility::Messages => {}
    }
    Some(types.into_iter().map(str::to_string).collect())
}

/// An event as every API surface publishes it: the canonical envelope after
/// [`Event::into_public`], which projects metadata and strips replay state. Projection
/// starts from this, so no visibility can return more than `/v1` would.
pub fn public_event_json(event: &Event) -> Option<Value> {
    if event.metadata.is_some() || event.data.needs_public_projection() {
        serde_json::to_value(event.clone().into_public()).ok()
    } else {
        serde_json::to_value(event).ok()
    }
}

/// One public event envelope ([`public_event_json`]) as the caller may see
/// it, or `None` when it is hidden.
pub fn project_event(mut event: Value, config: &AgentApiChannelConfig) -> Option<Value> {
    let event_type = event["type"].as_str()?.to_string();
    if config.visibility == ApiVisibility::Full {
        if config.errors == ApiErrorDetail::Public && event_type == TURN_FAILED {
            event["data"] = public_turn_failure(&event["data"]);
        }
        return Some(event);
    }
    let raw = &event["data"];
    let data = match event_type.as_str() {
        INPUT_MESSAGE | OUTPUT_MESSAGE_COMPLETED => visible_message(raw)?,
        TURN_STARTED | TURN_COMPLETED | TURN_CANCELLED => json!({ "turn_id": raw["turn_id"] }),
        TURN_FAILED => match config.errors {
            ApiErrorDetail::Public => public_turn_failure(raw),
            ApiErrorDetail::Detailed => json!({
                "turn_id": raw["turn_id"],
                "error": raw["error"],
                "error_code": raw["error_code"],
            }),
        },
        TOOL_STARTED if config.visibility == ApiVisibility::Activity => json!({
            "tool_call_id": raw["tool_call"]["id"],
            "activity": config.activity_text(),
        }),
        TOOL_COMPLETED if config.visibility == ApiVisibility::Activity => json!({
            "tool_call_id": raw["tool_call_id"],
            "success": raw["success"],
        }),
        // Who reacted is shown by kind and name only: a caller never learns
        // another person's ids from a reaction.
        everruns_core::MESSAGE_REACTION_ADDED | everruns_core::MESSAGE_REACTION_REMOVED => json!({
            "message_id": raw["message_id"],
            "emoji": raw["emoji"],
            "actor": {"kind": raw["actor"]["kind"], "name": raw["actor"]["name"]},
        }),
        TOOL_CALL_REQUESTED => {
            let pending = pending_input(raw);
            if pending.is_empty() {
                return None;
            }
            serde_json::to_value(pending).ok()?
        }
        _ => return None,
    };
    // Reduced visibility withholds even the reviewed provenance and tags.
    Some(json!({
        "id": event["id"],
        "type": event["type"],
        "ts": event["ts"],
        "session_id": event["session_id"],
        "sequence": event["sequence"],
        "context": event["context"],
        "data": data,
    }))
}

/// An `ask_user` question set the session waits on. Same shape as serve's
/// `pending_questions` item.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PendingQuestionView {
    /// The `ask_user` call to name in `POST …/question-answers`.
    pub tool_call_id: String,
    /// The questions as asked: `kind`, `id`, `header`, `question`, `options`,
    /// `multi_select`, `allow_other`.
    #[schema(value_type = Vec<Object>)]
    pub questions: Value,
    /// When the server stops waiting (RFC 3339).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// The asking agent's session, when another agent in the run asked.
    /// Answer on this session; the server routes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub session_id: Option<SessionId>,
    /// The asking agent, when another agent in the run asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<RequestingAgent>,
}

/// A held-back tool call the session waits on. Same shape as serve's
/// `pending_approvals` item, plus `answerable`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PendingApprovalView {
    /// The request to name in `POST …/tool-approvals`.
    pub tool_call_id: String,
    /// Always `true`: the person using the agent answers its approvals.
    pub answerable: bool,
    pub tool_name: String,
    #[schema(value_type = Object)]
    pub arguments: Value,
    /// `arguments` is a truncated preview; the decision still binds to the
    /// full arguments.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub arguments_truncated: bool,
    /// Why the gate asked: `destructive`, `open_world`, `mutating` or `policy`.
    pub risk: String,
    /// What the agent asks to be allowed, when the call waits for a
    /// permission: the facts to show, what may be allowed and for how long.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission: Option<everruns_contracts::permissions::PermissionRequest>,
    /// When the request counts as rejected (RFC 3339).
    pub expires_at: String,
    /// The asking agent's session, when another agent in the run asked.
    /// Answer on this session; the server routes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub session_id: Option<SessionId>,
    /// The asking agent, when another agent in the run asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<RequestingAgent>,
}

/// What a parked session waits on from outside.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct PendingInput {
    pub pending_questions: Vec<PendingQuestionView>,
    pub pending_approvals: Vec<PendingApprovalView>,
}

impl PendingInput {
    pub fn is_empty(&self) -> bool {
        self.pending_questions.is_empty() && self.pending_approvals.is_empty()
    }
}

/// The questions and approvals in a `tool.call_requested` payload. Every
/// other call in the batch is the agent's own and stays hidden.
pub fn pending_input(requested: &Value) -> PendingInput {
    let mut pending = PendingInput::default();
    let Some(calls) = requested["tool_calls"].as_array() else {
        return pending;
    };
    for call in calls {
        let (Some(id), Some(name)) = (call["id"].as_str(), call["name"].as_str()) else {
            continue;
        };
        if name == ASK_USER_TOOL_NAME {
            pending.pending_questions.push(PendingQuestionView {
                tool_call_id: id.to_string(),
                questions: call["arguments"]["questions"].clone(),
                expires_at: call["arguments"]["expires_at"].as_str().map(str::to_string),
                session_id: None,
                agent: None,
            });
        } else if let Some(request) =
            ToolApprovalRequired::from_request_call(id, name, &call["arguments"])
        {
            // THREAT[TM-AGENTKEY-006]: the caller decides, so it sees the
            // tool and its arguments.
            pending.pending_approvals.push(PendingApprovalView {
                tool_call_id: id.to_string(),
                answerable: true,
                tool_name: request.tool,
                arguments: request.arguments,
                arguments_truncated: request.arguments_truncated,
                risk: request.risk,
                permission: request.permission.map(|mut asked| {
                    // Whose Everruns login it takes is not the caller's.
                    asked.approvers.people.clear();
                    *asked
                }),
                expires_at: request.expires_at,
                session_id: None,
                agent: None,
            });
        }
    }
    pending
}

/// What `session` waits on, read from its last `tool.call_requested`.
pub async fn session_pending_input(
    db: &std::sync::Arc<StorageBackend>,
    session: &SessionRow,
) -> anyhow::Result<PendingInput> {
    if SessionStatus::from(session.status.as_str()) != SessionStatus::WaitingForToolResults {
        return Ok(PendingInput::default());
    }
    let requested = crate::domains::sessions::events::list(
        db,
        session.id,
        None,
        None,
        &[TOOL_CALL_REQUESTED.to_string()],
        &[],
        None,
        Some(1),
    )
    .await?;
    Ok(requested
        .last()
        .map(|row| pending_input(&row.data))
        .unwrap_or_default())
}

/// What `session` waits on, plus, on a run's first session, what the agents it
/// handed work to wait on (`knowledge/runtime-resources/agents-using-agents.md`).
pub async fn run_pending_input(
    db: &std::sync::Arc<StorageBackend>,
    session: &SessionRow,
) -> anyhow::Result<PendingInput> {
    let mut pending = session_pending_input(db, session).await?;
    let waiting = waiting_agents(
        db,
        session.org_id,
        session.id,
        session.parent_session_id.is_none(),
    )
    .await?;
    for agent in waiting {
        let mut theirs = pending_input(&agent.requested.data);
        for question in &mut theirs.pending_questions {
            question.session_id = Some(agent.session_id);
            question.agent = agent.agent.clone();
        }
        for approval in &mut theirs.pending_approvals {
            approval.session_id = Some(agent.session_id);
            approval.agent = agent.agent.clone();
        }
        pending.pending_questions.extend(theirs.pending_questions);
        pending.pending_approvals.extend(theirs.pending_approvals);
    }
    Ok(pending)
}

/// A message event's text parts. Commentary and messages with no text are
/// hidden: they are the agent's working notes and tool calls.
fn visible_message(data: &Value) -> Option<Value> {
    let message = &data["message"];
    let commentary = serde_json::to_value(ExecutionPhase::Commentary).ok()?;
    if message["phase"] == commentary {
        return None;
    }
    let content: Vec<Value> = message["content"]
        .as_array()?
        .iter()
        .filter(|part| part["type"] == "text")
        .map(|part| json!({ "type": "text", "text": part["text"] }))
        .collect();
    if content.is_empty() {
        return None;
    }
    Some(json!({
        "message": {
            "id": message["id"],
            "role": message["role"],
            "content": content,
        }
    }))
}

fn public_turn_failure(data: &Value) -> Value {
    let public = PublicError::from_internal_code(data["error_code"].as_str());
    json!({
        "turn_id": data["turn_id"],
        "error": public.message,
        "error_code": public.code.as_str(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_visibility_modes_hide_internal_metadata() {
        let mut message = everruns_core::RuntimeMessage::assistant("answer");
        message.metadata = Some(
            serde_json::from_value(
                json!({"tool_changes":{"system_prompt":"CANARY"}, "model":"test"}),
            )
            .unwrap(),
        );
        let event = Event::new(
            SessionId::new(),
            everruns_core::EventContext::empty(),
            everruns_core::events::OutputMessageCompletedData::new(message),
        )
        .with_metadata(json!({"authority":"CANARY"}));
        for visibility in [
            ApiVisibility::Messages,
            ApiVisibility::Activity,
            ApiVisibility::Full,
        ] {
            let public = project_event(
                public_event_json(&event).unwrap(),
                &config(visibility, ApiErrorDetail::Detailed),
            )
            .unwrap();
            assert!(!public.to_string().contains("CANARY"));
            assert!(public.to_string().contains("answer"));
        }
    }

    fn event(event_type: &str, data: Value) -> Value {
        json!({
            "id": "event_01933b5a000070008000000000000001",
            "type": event_type,
            "ts": "2026-10-10T00:00:00Z",
            "session_id": "session_01933b5a000070008000000000000001",
            "sequence": 1,
            "context": {},
            "data": data,
            "metadata": {"acting_principal": "secret"},
        })
    }

    fn config(visibility: ApiVisibility, errors: ApiErrorDetail) -> AgentApiChannelConfig {
        AgentApiChannelConfig {
            visibility,
            errors,
            ..Default::default()
        }
    }

    fn assistant(phase: &str, content: Value) -> Value {
        json!({"message": {"id": "message_1", "role": "assistant", "content": content, "phase": phase}})
    }

    #[test]
    fn messages_visibility_shows_only_final_text() {
        let config = config(ApiVisibility::Messages, ApiErrorDetail::Public);
        let final_answer = event(
            OUTPUT_MESSAGE_COMPLETED,
            assistant(
                "final_answer",
                json!([
                    {"type": "text", "text": "the answer"},
                    {"type": "tool_call", "id": "c1", "name": "secret_tool", "arguments": {"k": "v"}}
                ]),
            ),
        );
        let projected = project_event(final_answer, &config).unwrap();
        let text = projected.to_string();
        assert!(text.contains("the answer"));
        assert!(!text.contains("secret_tool"));
        assert!(!text.contains("acting_principal"));

        let commentary = event(
            OUTPUT_MESSAGE_COMPLETED,
            assistant("commentary", json!([{"type": "text", "text": "thinking"}])),
        );
        assert!(project_event(commentary, &config).is_none());

        let tool = event(
            TOOL_STARTED,
            json!({"tool_call": {"id": "c1", "name": "secret_tool"}}),
        );
        assert!(project_event(tool, &config).is_none());
    }

    #[test]
    fn activity_visibility_shows_tools_without_names() {
        let config = config(ApiVisibility::Activity, ApiErrorDetail::Public);
        let started = event(
            TOOL_STARTED,
            json!({"tool_call": {"id": "c1", "name": "secret_tool", "arguments": {"k": "v"}}}),
        );
        let projected = project_event(started, &config).unwrap();
        assert_eq!(projected["data"]["tool_call_id"], "c1");
        assert!(!projected.to_string().contains("secret_tool"));
        let completed = event(
            TOOL_COMPLETED,
            json!({"tool_call_id": "c1", "tool_name": "secret_tool", "success": true, "result": [{"type": "text", "text": "private"}]}),
        );
        let projected = project_event(completed, &config).unwrap();
        assert_eq!(
            projected["data"],
            json!({"tool_call_id": "c1", "success": true})
        );
        assert!(project_event(event("reason.started", json!({})), &config).is_none());
    }

    #[test]
    fn public_errors_hide_internal_failure_text() {
        let failed = event(
            TURN_FAILED,
            json!({"turn_id": "turn_1", "error": "db password wrong at 10.0.0.1", "error_code": "nope"}),
        );
        for visibility in [ApiVisibility::Messages, ApiVisibility::Full] {
            let projected =
                project_event(failed.clone(), &config(visibility, ApiErrorDetail::Public)).unwrap();
            assert!(!projected.to_string().contains("10.0.0.1"));
            assert_eq!(projected["data"]["error_code"], "internal_error");
        }
        let detailed = project_event(
            failed,
            &config(ApiVisibility::Messages, ApiErrorDetail::Detailed),
        )
        .unwrap();
        assert!(detailed.to_string().contains("10.0.0.1"));
    }

    #[test]
    fn full_visibility_keeps_raw_events() {
        let config = config(ApiVisibility::Full, ApiErrorDetail::Detailed);
        let started = event(
            TOOL_STARTED,
            json!({"tool_call": {"id": "c1", "name": "secret_tool"}}),
        );
        assert!(
            project_event(started, &config)
                .unwrap()
                .to_string()
                .contains("secret_tool")
        );
        assert_eq!(visible_event_types(ApiVisibility::Full), None);
    }

    fn approval_call() -> Value {
        json!({
            "id": "tool_approval_call_1",
            "name": "approve_tool_call",
            "arguments": {
                "code": "tool_approval_required", "error": "Waiting", "tool_call_id": "call_1",
                "tool": "send_email", "arguments": {"to": "a@example.com"},
                "fingerprint": "sha256:ab", "risk": "open_world", "mode": "normal",
                "asked_at": "2026-10-01T00:00:00Z", "expires_at": "2026-10-01T00:15:00Z"
            }
        })
    }

    fn requested() -> Value {
        event(
            TOOL_CALL_REQUESTED,
            json!({"tool_calls": [
                {"id": "q1", "name": "ask_user", "arguments": {
                    "questions": [{"kind": "text", "id": "name", "header": "Name", "question": "Your name?"}],
                    "expires_at": "2026-10-01T00:05:00Z"
                }},
                approval_call(),
                {"id": "c9", "name": "internal_lookup", "arguments": {"secret": "s3cr3t"}}
            ]}),
        )
    }

    #[test]
    fn requested_calls_show_only_questions_and_approvals() {
        let config = config(ApiVisibility::Messages, ApiErrorDetail::Public);
        let projected = project_event(requested(), &config).unwrap();
        let data = &projected["data"];
        assert_eq!(data["pending_questions"][0]["tool_call_id"], "q1");
        assert_eq!(
            data["pending_questions"][0]["questions"][0]["question"],
            "Your name?"
        );
        // The person using the agent decides, so it sees the held-back call,
        // never the agent's own calls in the same batch.
        let approval = &data["pending_approvals"][0];
        assert_eq!(approval["tool_call_id"], "tool_approval_call_1");
        assert_eq!(approval["answerable"], true);
        assert_eq!(approval["tool_name"], "send_email");
        assert_eq!(approval["arguments"]["to"], "a@example.com");
        assert!(!projected.to_string().contains("s3cr3t"));

        let only_agent_calls = event(
            TOOL_CALL_REQUESTED,
            json!({"tool_calls": [{"id": "c9", "name": "internal_lookup", "arguments": {}}]}),
        );
        assert!(project_event(only_agent_calls, &config).is_none());
    }
}
