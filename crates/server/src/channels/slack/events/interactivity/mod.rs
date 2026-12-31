//! `POST /v1/channels/{channel_id}/slack/interactivity` — a click on an approval card.
//!
//! Mirrors the events endpoint exactly: same signing secret, same unscoped
//! endpoint lookup, same generic 404 for anything not published. It accepts
//! state-changing input from the internet, so it runs the same signature and
//! replay checks and gives away nothing about what does or does not exist.
//!
//! Slack posts interactivity as `application/x-www-form-urlencoded` with a
//! single `payload` field holding the JSON, which is why this cannot reuse the
//! events endpoint's JSON parse. The signature still covers the raw body, so
//! verification is unchanged and happens *before* the body is interpreted.
//!
//! What a click does is deliberately small: it posts a message into the session.
//! `soft_approval`'s pause is answered by the user's next message, so a click
//! that becomes that message resumes the turn through the path that already
//! exists. The verified click also writes a deduplicated org audit row with
//! the Slack identity; a model-authored approval cannot supply that identity.
//! See [`crate::channels::slack::approvals`].

mod permission_answers;
mod stuck_notices;

use crate::domains::agent_channels::record::slack_channel::SlackChannelConfig;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Json};
use everruns_contracts::error_causes::WithCauses as _;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{SlackState, SlackTarget, resolve_slack_channel, verify_slack_signature};
use crate::api::ErrorResponse;
use crate::api::channel_ingress::{IngressChannel, IngressContext};
use crate::channels::slack::approvals::{
    ApprovalBinding, ApprovalDecision, ApprovalPolicy, ApprovalPrompt,
};
use crate::middleware::RequestId;

type ApiError = (StatusCode, Json<ErrorResponse>);

/// Slack's interactivity envelope, narrowed to the parts a card click uses.
#[derive(Deserialize)]
struct InteractionPayload {
    #[serde(rename = "type")]
    interaction_type: String,
    #[serde(default)]
    user: Option<SlackUserRef>,
    #[serde(default)]
    actions: Vec<SlackAction>,
    #[serde(default)]
    channel: Option<SlackChannelRef>,
    #[serde(default)]
    message: Option<SlackMessageRef>,
    #[serde(default)]
    container: Option<SlackContainerRef>,
    #[serde(skip)]
    response: Option<channelkit_slack::SlackResponseUrl>,
    #[serde(skip)]
    client: Option<std::sync::Arc<channelkit_slack::Slack>>,
    #[serde(skip)]
    conversation: Option<channelkit::ConversationKey>,
}

#[derive(Debug, Deserialize)]
struct SlackContainerRef {
    message_ts: String,
}

#[derive(Debug, Deserialize)]
struct SlackUserRef {
    id: String,
}

#[derive(Debug, Deserialize)]
struct SlackChannelRef {
    id: String,
}

#[derive(Debug, Deserialize)]
struct SlackMessageRef {
    ts: String,
    #[serde(default)]
    thread_ts: Option<String>,
}

impl InteractionPayload {
    fn from_ingress(
        ingress: channelkit_slack::SlackIngress,
        client: std::sync::Arc<channelkit_slack::Slack>,
    ) -> Option<Self> {
        let action = ingress
            .ingress
            .events
            .into_iter()
            .find_map(|event| match event.kind {
                channelkit::EventKind::Action(action) => Some(action),
                _ => None,
            })?;
        let context = ingress.context.interaction.unwrap_or_default();
        Some(Self {
            interaction_type: "block_actions".into(),
            user: Some(SlackUserRef {
                id: action.actor.id,
            }),
            actions: vec![SlackAction {
                action_id: action.id,
                value: Some(action.value),
            }],
            channel: Some(SlackChannelRef {
                id: action.conversation.channel.clone(),
            }),
            message: context.message_ts.map(|ts| SlackMessageRef {
                ts,
                thread_ts: context.thread_ts,
            }),
            container: None,
            response: ingress.interaction_response,
            client: Some(client),
            conversation: Some(action.conversation),
        })
    }

    fn approval_event(
        &self,
        clicker: &str,
        binding: &ApprovalBinding,
    ) -> Option<super::SlackEvent> {
        if !binding.private {
            let event = self.decision_event(clicker)?;
            // Keep legacy signed public cards usable, but bind every newly
            // rendered card to its original conversation before claiming it.
            if let Some((channel, thread)) = &binding.reply_destination {
                // A scheduled, top-level card has no original thread yet;
                // only that card's own root may become the resumed thread.
                let expected_thread = if thread.is_empty() {
                    event.ts.as_deref()?
                } else {
                    thread.as_str()
                };
                if channel.is_empty()
                    || event.channel.as_ref() != Some(channel)
                    || event.thread_ts.as_deref() != Some(expected_thread)
                {
                    return None;
                }
            }
            return Some(event);
        }
        let (channel, thread) = binding.reply_destination.as_ref()?;
        if channel.is_empty() || thread.is_empty() || self.channel.as_ref()?.id != *channel {
            return None;
        }
        let ts = self
            .message
            .as_ref()
            .map(|m| &m.ts)
            .or_else(|| self.container.as_ref().map(|c| &c.message_ts))?;
        if ts.is_empty() {
            return None;
        }
        // Reuse the standard envelope construction with the signed original
        // destination, never the ephemeral message's synthetic timestamp.
        let routed = InteractionPayload {
            interaction_type: self.interaction_type.clone(),
            user: None,
            actions: vec![],
            container: None,
            response: None,
            client: None,
            conversation: None,
            channel: Some(SlackChannelRef {
                id: channel.clone(),
            }),
            message: Some(SlackMessageRef {
                ts: ts.clone(),
                thread_ts: Some(thread.clone()),
            }),
        };
        routed.decision_event(clicker)
    }

    /// The verified click carries the card's conversation, including its root
    /// thread. Never use the session's last conversation for a resumed turn.
    fn decision_event(&self, clicker: &str) -> Option<super::SlackEvent> {
        let channel = self.channel.as_ref()?;
        let message = self.message.as_ref()?;
        if channel.id.is_empty() || message.ts.is_empty() {
            return None;
        }
        Some(super::SlackEvent {
            event_type: "message".into(),
            user: Some(clicker.into()),
            channel: Some(channel.id.clone()),
            ts: Some(message.ts.clone()),
            thread_ts: Some(
                message
                    .thread_ts
                    .clone()
                    .unwrap_or_else(|| message.ts.clone()),
            ),
            text: None,
            title: None,
            bot_id: None,
            subtype: None,
            channel_type: None,
            assistant_thread: None,
            files: vec![],
            attachments: vec![],
            reaction: None,
            item: None,
        })
    }
}

#[derive(Debug, Deserialize)]
struct SlackAction {
    action_id: String,
    #[serde(default)]
    value: Option<String>,
}

pub(crate) async fn handle_slack_interactivity_channel(
    State(state): State<SlackState>,
    Path(channel_id): Path<String>,
    req_id: Option<Extension<RequestId>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    handle_slack_interactivity(
        state,
        SlackTarget::Channel(channel_id),
        req_id,
        headers,
        body,
    )
    .await
}

/// Acknowledge without acting.
///
/// Slack retries anything that is not a prompt 200, and a retry cannot fix a
/// click we have decided not to honour. Every non-actionable outcome — an
/// interaction we do not handle, a stale card, a refusal — is a 200 whose
/// meaning is carried in the thread instead.
fn ack() -> (StatusCode, Json<serde_json::Value>) {
    (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
}

async fn handle_slack_interactivity(
    state: SlackState,
    target: SlackTarget,
    req_id: Option<Extension<RequestId>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let request_id = req_id.map(|Extension(r)| r.0);
    let (ingress, slack_channel) = resolve_slack_channel(&state, target).await?;
    let ingress_id = ingress.public_id.to_string();

    let slack_config: SlackChannelConfig =
        serde_json::from_value(slack_channel.channel_config.clone()).map_err(|e| {
            tracing::error!(ingress_id = %ingress_id, error = %e.with_causes(), "Invalid Slack channel config");
            ErrorResponse::new("Invalid Slack channel configuration")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?;

    // THREAT[TM-SLACK-001]: reject forged requests before parsing or provider discovery.
    verify_slack_signature(&headers, &body, &slack_config.signing_secret).map_err(|e| {
        tracing::warn!(ingress_id = %ingress_id, error = %e.with_causes(), "Slack interactivity signature verification failed");
        ErrorResponse::new("Invalid signature").into_response(StatusCode::UNAUTHORIZED)
    })?;

    let request = everruns_contracts::runtime::channel_driver::ChannelRequest {
        path: String::new(),
        headers: headers
            .iter()
            .filter_map(|(key, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|value| (key.to_string(), value.into()))
            })
            .collect(),
        body: body.to_vec(),
    };
    let egress = super::super::provider::egress(&state, ingress.org_id);
    let received = super::super::provider::receive(
        &slack_channel.public_id.to_string(),
        &slack_config,
        &request,
        egress.clone(),
    )
    .await
    .map_err(|error| {
        ErrorResponse::new("Invalid or unavailable Slack interaction").into_response(
            StatusCode::from_u16(error.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        )
    })?;
    let everruns_integrations::slack_channel::ingress::VerifiedHttpIngress::Events {
        ingress: slack_ingress,
        ..
    } = received
    else {
        return Ok(ack());
    };
    if !slack_ingress
        .ingress
        .events
        .iter()
        .any(|event| matches!(event.kind, channelkit::EventKind::Action(_)))
    {
        return Ok(ack());
    }
    // Identity discovery must fit Slack's acknowledgement deadline. A failed
    // read has made no decision/write: refuse intake so Slack can redeliver.
    let client = tokio::time::timeout(
        std::time::Duration::from_millis(1500),
        interaction_client(&slack_channel, &slack_config, egress),
    )
    .await
    .ok()
    .flatten()
    .ok_or_else(|| {
        ErrorResponse::new("Slack interaction temporarily unavailable")
            .into_response(StatusCode::SERVICE_UNAVAILABLE)
    })?;
    let Some(payload) = InteractionPayload::from_ingress(*slack_ingress, client) else {
        return Ok(ack());
    };

    handle_block_action(
        &state,
        &ingress,
        &slack_channel,
        &slack_config,
        payload,
        request_id,
    )
    .await
}

/// A button click delivered over Socket Mode: the same handling as the HTTP
/// route after its signature check, which the socket replaces (the
/// connection was opened with the channel's own ingress token).
pub(crate) async fn handle_socket_interaction(
    state: &SlackState,
    ingress: &IngressContext,
    slack_channel: &IngressChannel,
    slack_config: &SlackChannelConfig,
    payload: serde_json::Value,
) {
    let request = everruns_contracts::runtime::channel_driver::ChannelRequest {
        path: super::super::socket_mode::SOCKET_MODE_PATH.into(),
        headers: vec![],
        body: payload.to_string().into_bytes(),
    };
    let egress = super::super::provider::egress(state, ingress.org_id);
    let received = super::super::provider::receive(
        &slack_channel.public_id.to_string(),
        slack_config,
        &request,
        egress.clone(),
    )
    .await;
    let Ok(everruns_integrations::slack_channel::ingress::VerifiedHttpIngress::Events {
        ingress: slack_ingress,
        ..
    }) = received
    else {
        return;
    };
    let Some(client) = interaction_client(slack_channel, slack_config, egress).await else {
        return;
    };
    let Some(payload) = InteractionPayload::from_ingress(*slack_ingress, client) else {
        return;
    };
    if let Err(error) =
        handle_block_action(state, ingress, slack_channel, slack_config, payload, None).await
    {
        tracing::warn!(channel_id = %slack_channel.public_id, status = %error.0, detail = ?error.1.detail, "Slack Socket Mode interaction failed");
    }
}

/// Slack posts `payload=<json>` as form-encoded, not as a JSON body.
async fn interaction_client(
    channel: &IngressChannel,
    config: &SlackChannelConfig,
    egress: Option<std::sync::Arc<dyn everruns_contracts::runtime::egress::EgressService>>,
) -> Option<std::sync::Arc<channelkit_slack::Slack>> {
    everruns_integrations::slack_channel::bridge::direct_factory()
        .ok()?
        .for_credentials(
            &channel.public_id.to_string(),
            config.team_id.as_deref(),
            &config.bot_token,
            super::SLACK_API_BASE,
            egress,
        )
        .await
        .ok()
}

#[cfg(test)]
fn parse_interaction(body: &[u8]) -> Option<InteractionPayload> {
    let form = std::str::from_utf8(body).ok()?;
    let raw = url::form_urlencoded::parse(form.as_bytes())
        .find(|(key, _)| key == "payload")
        .map(|(_, value)| value.into_owned())?;
    serde_json::from_str(&raw).ok()
}

async fn handle_block_action(
    state: &SlackState,
    ingress: &IngressContext,
    slack_channel: &IngressChannel,
    slack_config: &SlackChannelConfig,
    payload: InteractionPayload,
    request_id: Option<String>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ingress_id = ingress.public_id.to_string();

    let Some(action) = payload.actions.first() else {
        return Ok(ack());
    };
    if action
        .action_id
        .starts_with(everruns_integrations::channelkit_ui::UI_ACTION_PREFIX)
    {
        return handle_ui_action(
            state,
            ingress,
            slack_channel,
            slack_config,
            &payload,
            request_id,
        )
        .await;
    }
    if action
        .action_id
        .starts_with(super::super::permission_cards::PERMISSION_ACTION_PREFIX)
    {
        return permission_answers::handle_permission_action(
            state,
            ingress,
            slack_channel,
            &payload,
        )
        .await;
    }
    if action
        .action_id
        .starts_with(super::super::stuck_agents::ACTION_PREFIX)
    {
        return stuck_notices::handle_notice_action(state, ingress, slack_channel, &payload).await;
    }
    let Some(decision) = ApprovalDecision::from_action_id(&action.action_id) else {
        // A block action from some other card. Not ours to answer.
        return Ok(ack());
    };
    let Some(clicker) = payload.user.as_ref().map(|user| user.id.as_str()) else {
        // Slack always names the clicking user on a block action. Without one
        // there is no identity to authorize, so the click cannot be honoured.
        tracing::warn!(ingress_id = %ingress_id, "Slack block action carried no user");
        return Ok(ack());
    };
    let Some(binding) = action
        .value
        .as_deref()
        .and_then(|value| serde_json::from_str::<ApprovalBinding>(value).ok())
    else {
        tracing::warn!(ingress_id = %ingress_id, "Slack approval click carried no usable binding");
        return Ok(ack());
    };

    // THREAT[TM-TENANT-001]: the binding rode through Slack, so it names a
    // session this endpoint has not yet proven belongs to this endpoint's org.
    // Resolve it org-scoped before anything is written.
    let Ok(session_id) = binding
        .session_id
        .parse::<everruns_contracts::typed_id::SessionId>()
    else {
        tracing::warn!(ingress_id = %ingress_id, "Slack approval click named an unparseable session");
        return Ok(ack());
    };
    let session = match state.db.get_session(ingress.org_id, session_id).await {
        Ok(Some(session)) => session,
        Ok(None) => {
            tracing::warn!(
                ingress_id = %ingress_id,
                %session_id,
                "Slack approval click named a session this endpoint cannot reach"
            );
            return Ok(ack());
        }
        Err(error) => {
            tracing::error!(ingress_id = %ingress_id, error = %error.with_causes(), "Failed to load session for Slack approval");
            return Err(ErrorResponse::new("Internal server error")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR));
        }
    };

    // The session must belong to *this* endpoint, not merely to the same org:
    // one agent can carry two Slack endpoints, and a click on one must not
    // answer a pause raised through the other.
    if session.channel_id != Some(slack_channel.internal_id) {
        tracing::warn!(
            ingress_id = %ingress_id,
            %session_id,
            "Slack approval click named a session from another endpoint"
        );
        return Ok(ack());
    }

    let policy = ApprovalPolicy::default();
    if !policy.allows(&binding, clicker) {
        // Refusals are visible rather than silent: the person who clicked is
        // told why, in the thread, and the decision is not recorded.
        tracing::info!(
            ingress_id = %ingress_id,
            %session_id,
            clicker = %clicker,
            "Refused a Slack approval click from someone other than the requester"
        );
        respond_ephemeral(&payload, &policy.refusal(&binding)).await;
        return Ok(ack());
    }

    let Some(turn_id) = binding.turn_id.as_deref() else {
        tracing::warn!(ingress_id = %ingress_id, %session_id, "Slack approval click had no originating turn");
        return Ok(ack());
    };

    let Some(event) = payload.approval_event(clicker, &binding) else {
        tracing::warn!(ingress_id = %ingress_id, %session_id, "Slack approval click had no reply destination");
        return Ok(ack());
    };
    if slack_config
        .channel_id
        .as_deref()
        .is_some_and(|id| event.channel.as_deref() != Some(id))
    {
        return Ok(ack());
    }

    // THREAT[TM-SLACK-004]: claim the exact pending card before creating the
    // consent message. The session authority orders this with event creation, so retries,
    // concurrent clicks, prose replies, and superseding asks all fail closed.
    let claimed = crate::channels::slack::approvals::claim_card(
        &state.db,
        ingress.org_id,
        session.id,
        &binding.card_id,
        turn_id,
    )
        .await
        .map_err(|error| {
            tracing::error!(ingress_id = %ingress_id, %session_id, error = %error.with_causes(), "Failed to claim Slack approval card");
            ErrorResponse::new("Internal server error")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR)
        })?;
    if !claimed {
        tracing::info!(ingress_id = %ingress_id, %session_id, card_id = %binding.card_id, "Ignored stale or already answered Slack approval card");
        respond_ephemeral(&payload, "This approval request is no longer pending.").await;
        return Ok(ack());
    }

    let action_text = binding.action.clone();

    // Post the decision as the next user message. That is what `soft_approval`
    // is waiting for, so the turn resumes with no approval-specific plumbing.
    if let Err(error) = post_decision_message(
        state,
        ingress,
        slack_channel,
        &session,
        &event,
        clicker,
        slack_config,
        &decision.as_message(&action_text),
        request_id,
    )
    .await
    {
        tracing::error!(ingress_id = %ingress_id, %session_id, error = %error.with_causes(), "Failed to record Slack approval decision");
        return Err(ErrorResponse::new("Internal server error")
            .into_response(StatusCode::INTERNAL_SERVER_ERROR));
    }

    // The session may run on a data plane, whose events do not flow through
    // the v1 approval listener. The provider-authenticated callback is the
    // trusted source of the clicker's Slack identity on either plane.
    if let Err(error) = audit_approval_click(
        state,
        ingress,
        slack_channel,
        slack_config,
        &session,
        &binding,
        decision,
        clicker,
    )
    .await
    {
        tracing::warn!(ingress_id = %ingress_id, %session_id, error = %error.with_causes(), "Failed to audit Slack approval click");
    }

    // Rewrite the card for clarity. Single-use enforcement is server-side, so
    // a failed update cannot make the already-consumed card actionable again.
    if binding.private {
        // Ephemeral cards cannot be updated with chat.update. Even if the
        // response URL expired, never copy their contents into the channel.
        respond_private_resolution(&payload, decision.as_resolution()).await;
    } else if let (Some(channel), Some(message)) =
        (payload.channel.as_ref(), payload.message.as_ref())
    {
        let request = ApprovalPrompt {
            action: action_text.clone(),
            question: None,
            turn_id: None,
        };
        if let Some(client) = &payload.client {
            let result = async {
                let target = channelkit::ConversationKey::new(
                    channelkit::Provider::Slack,
                    slack_channel.public_id.to_string(),
                    &channel.id,
                    message.thread_ts.clone(),
                )?;
                client
                    .edit_card(
                        &channelkit::MessageRef {
                            conversation: target,
                            id: message.ts.clone(),
                        },
                        &channelkit_slack::SlackCard {
                            title: None,
                            text: format!("{}\n{}", request.action, decision.as_resolution()),
                            actions: vec![],
                        },
                    )
                    .await
            }
            .await;
            if result.is_err() {
                tracing::warn!("Failed to resolve Slack approval card");
            }
        }
    }

    tracing::info!(
        ingress_id = %ingress_id,
        %session_id,
        clicker = %clicker,
        approved = decision == ApprovalDecision::Approved,
        "Recorded a Slack approval decision"
    );
    Ok(ack())
}

/// A click on an agent's generative-UI button: post its message as the clicker.
///
/// It carries no authority beyond what the clicker could type in the thread:
/// the message is attributed to them, lands in the card's own thread, and Slack
/// showed its exact text before sending whenever it differed from the label.
/// The buttons are replaced with a note first, so the card is visibly answered.
async fn handle_ui_action(
    state: &SlackState,
    ingress: &IngressContext,
    slack_channel: &IngressChannel,
    slack_config: &SlackChannelConfig,
    payload: &InteractionPayload,
    request_id: Option<String>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    use everruns_integrations::channelkit_ui::UiActionBinding;
    let ingress_id = ingress.public_id.to_string();
    let Some(clicker) = payload.user.as_ref().map(|user| user.id.as_str()) else {
        return Ok(ack());
    };
    let Some(binding) = payload
        .actions
        .first()
        .and_then(|action| action.value.as_deref())
        .and_then(|value| serde_json::from_str::<UiActionBinding>(value).ok())
        .filter(|binding| !binding.text.trim().is_empty())
    else {
        tracing::warn!(ingress_id = %ingress_id, "Slack UI click carried no usable binding");
        return Ok(ack());
    };
    // THREAT[TM-TENANT-001]: the binding rode through Slack; resolve the
    // session org-scoped and require this endpoint before anything is written.
    let Ok(session_id) = binding
        .session_id
        .parse::<everruns_contracts::typed_id::SessionId>()
    else {
        return Ok(ack());
    };
    let session = match state.db.get_session(ingress.org_id, session_id).await {
        Ok(Some(session)) if session.channel_id == Some(slack_channel.internal_id) => session,
        Ok(_) => {
            tracing::warn!(ingress_id = %ingress_id, %session_id, "Slack UI click named a session this endpoint cannot reach");
            return Ok(ack());
        }
        Err(error) => {
            tracing::error!(ingress_id = %ingress_id, error = %error.with_causes(), "Failed to load session for Slack UI click");
            return Err(ErrorResponse::new("Internal server error")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR));
        }
    };
    let Some(event) = payload.decision_event(clicker) else {
        return Ok(ack());
    };
    if slack_config
        .channel_id
        .as_deref()
        .is_some_and(|id| event.channel.as_deref() != Some(id))
    {
        return Ok(ack());
    }
    if let (Some(client), Some(channel), Some(message)) = (
        payload.client.as_ref(),
        payload.channel.as_ref(),
        payload.message.as_ref(),
    ) {
        let note = format!("<@{clicker}> sent: {}", slack_escape(&binding.text));
        let clicked = payload.actions.first();
        let settled = settle_clicked_row(client, &channel.id, message, clicked, &note).await;
        if settled.is_err() {
            tracing::warn!(ingress_id = %ingress_id, %session_id, "Could not settle Slack UI buttons");
        }
    }
    if let Err(error) = post_decision_message(
        state,
        ingress,
        slack_channel,
        &session,
        &event,
        clicker,
        slack_config,
        &binding.text,
        request_id,
    )
    .await
    {
        tracing::error!(ingress_id = %ingress_id, %session_id, error = %error.with_causes(), "Failed to post Slack UI choice");
        return Err(ErrorResponse::new("Internal server error")
            .into_response(StatusCode::INTERNAL_SERVER_ERROR));
    }
    Ok(ack())
}

/// Replace only the clicked button row with `note`.
///
/// Decision: an agent's message can carry several button rows (a daily
/// report asking about two blocked items). Settling every row on one click
/// dropped the other questions' buttons before anyone answered them, so only
/// the row holding the clicked button is answered; the rest stay clickable.
/// The row is found by the clicked button's action id and value (channelkit
/// does not pass Slack's block id through). When no row matches, every row is
/// settled, as before.
async fn settle_clicked_row(
    client: &channelkit_slack::Slack,
    channel: &str,
    message: &SlackMessageRef,
    clicked: Option<&SlackAction>,
    note: &str,
) -> anyhow::Result<()> {
    let mut query = match &message.thread_ts {
        Some(thread) => (
            "conversations.replies",
            json!({"channel": channel, "ts": thread}),
        ),
        None => ("conversations.history", json!({"channel": channel})),
    };
    query.1["latest"] = json!(message.ts);
    query.1["inclusive"] = json!(true);
    query.1["limit"] = json!(1);
    let response = client.api_call(query.0, query.1, false).await?;
    let current = response["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| m["ts"] == message.ts.as_str())
        .ok_or_else(|| anyhow::anyhow!("Slack message to settle not found"))?;
    let blocks = settle_blocks(
        current["blocks"].as_array().cloned().unwrap_or_default(),
        clicked,
        note,
    );
    let text = current["text"].as_str().unwrap_or(note);
    client
        .api_call(
            "chat.update",
            json!({"channel": channel, "ts": message.ts, "text": text, "blocks": blocks}),
            true,
        )
        .await?;
    Ok(())
}

/// `blocks` with the actions row holding the clicked button (or every row,
/// when none matches) replaced in place by a context line carrying `note`.
fn settle_blocks(blocks: Vec<Value>, clicked: Option<&SlackAction>, note: &str) -> Vec<Value> {
    let holds_click = |block: &Value| {
        let Some(clicked) = clicked else {
            return false;
        };
        block["type"] == "actions"
            && block["elements"].as_array().is_some_and(|elements| {
                elements.iter().any(|element| {
                    element["action_id"] == clicked.action_id.as_str()
                        && clicked
                            .value
                            .as_deref()
                            .is_none_or(|value| element["value"] == value)
                })
            })
    };
    let note_block = json!({"type": "context", "elements": [{"type": "mrkdwn", "text": note}]});
    if blocks.iter().any(holds_click) {
        return blocks
            .into_iter()
            .map(|block| {
                if holds_click(&block) {
                    note_block.clone()
                } else {
                    block
                }
            })
            .collect();
    }
    let mut kept: Vec<Value> = blocks
        .into_iter()
        .filter(|block| block["type"] != "actions")
        .collect();
    kept.push(note_block);
    kept
}

fn slack_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[allow(clippy::too_many_arguments)]
async fn audit_approval_click(
    state: &SlackState,
    ingress: &IngressContext,
    slack_channel: &IngressChannel,
    slack_config: &SlackChannelConfig,
    session: &crate::storage::SessionRow,
    binding: &ApprovalBinding,
    decision: ApprovalDecision,
    clicker: &str,
) -> anyhow::Result<()> {
    use crate::domains::audit_logs::record::{AgentAction, AuditEvent};

    let decision = match decision {
        ApprovalDecision::Approved => "approved",
        ApprovalDecision::Declined => "declined",
    };
    let mut audit = AuditEvent::agent(AgentAction::ApprovalClicked, ingress.org_id, None)
        .target("session", session.id.to_string())
        .detail("session_id", session.id.to_string())
        .detail("channel_id", slack_channel.public_id.to_string())
        .detail("card_id", binding.card_id.clone())
        .detail("turn_id", binding.turn_id.clone().unwrap_or_default())
        .detail("slack_user_id", clicker.to_string())
        .detail("decision", decision);
    if let Some(team_id) = &slack_config.team_id {
        audit = audit.detail("slack_team_id", team_id.clone());
    }
    let row = audit.build();
    // A Slack identity is not a management user UUID. Store the verified
    // provider identity in details rather than asserting the wrong actor_id.
    let id = uuid::Uuid::new_v5(
        &session.id.uuid(),
        format!("slack.approval.clicked:{}", binding.card_id).as_bytes(),
    );
    state
        .db
        .create_audit_log_once(
            id,
            crate::storage::CreateAuditLogRow {
                org_id: row.org_id,
                actor_id: row.actor_user_id,
                event_type: row.action.as_str().to_string(),
                ip_address: row.ip_address,
                metadata: row.details,
                domain: row.domain.as_str().to_string(),
                action: row.action.as_str().to_string(),
                target_type: row.target.as_ref().map(|target| target.target_type.clone()),
                target_id: row.target.as_ref().map(|target| target.target_id.clone()),
            },
        )
        .await?;
    Ok(())
}

/// Tell the clicker something only they need to see.
///
/// Best effort: `response_url` is Slack's own ephemeral channel and needs no
/// token, but a refusal that fails to render is still a refusal — nothing was
/// recorded either way.
async fn respond_ephemeral(payload: &InteractionPayload, text: &str) {
    send_private_response(payload, text, false).await;
}

/// Retire a private card using Slack's short-lived callback. Its URL is never
/// persisted; durable single-use enforcement does not depend on this update.
async fn respond_private_resolution(payload: &InteractionPayload, text: &str) {
    send_private_response(payload, text, true).await;
}

async fn send_private_response(payload: &InteractionPayload, text: &str, replace: bool) {
    let Some(client) = &payload.client else {
        return;
    };
    let card = channelkit_slack::SlackCard {
        title: None,
        text: everruns_integrations::slack_channel::markdown::neutralize_broadcasts(text)
            .into_owned(),
        actions: vec![],
    };
    let result = if replace {
        // Replacing a private card requires its verified callback. A missing
        // callback must never turn that card into a public message.
        let Some(response) = &payload.response else {
            return;
        };
        client.replace_ephemeral(response, &card).await
    } else if let (Some(conversation), Some(user)) = (&payload.conversation, &payload.user) {
        client
            .post_ephemeral(conversation, &user.id, &card)
            .await
            .map(|_| ())
    } else {
        return;
    };
    if result.is_err() {
        tracing::warn!("Failed to post private Slack approval response");
    }
}

#[cfg(test)]
fn private_response_body(text: &str, replace: bool) -> serde_json::Value {
    let mut body = serde_json::json!({
        "response_type": "ephemeral",
        "replace_original": replace,
        "text": text,
    });
    if replace {
        body["blocks"] = serde_json::json!([]);
    }
    body
}

#[cfg(test)]
fn slack_response_url(raw: &str) -> Option<url::Url> {
    let url = url::Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && matches!(
            url.host_str(),
            Some("hooks.slack.com" | "hooks.slack-gov.com")
        )
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.path().starts_with("/actions/"))
    .then_some(url)
}

/// Post a decision into the session as the clicking Slack user.
///
/// Carries the same `ExternalActor` an ordinary Slack message would. The
/// verified callback records the clicker's provider identity in the org audit
/// log after admission. It goes through the channel host
/// like any message, so the clicker joins the session and the turn it resumes
/// is delivered back to the thread.
#[allow(clippy::too_many_arguments)]
async fn post_decision_message(
    state: &SlackState,
    ingress: &IngressContext,
    slack_channel: &IngressChannel,
    session: &crate::storage::SessionRow,
    event: &super::SlackEvent,
    clicker: &str,
    slack_config: &SlackChannelConfig,
    text: &str,
    request_id: Option<String>,
) -> anyhow::Result<()> {
    use crate::channels::host::ServerChannelScope;
    use crate::channels::slack::delivery::{SLACK_RECIPIENT_TEAM_ID, SLACK_RECIPIENT_USER_ID};
    use everruns_contracts::runtime::channel::DeliveryTarget;
    use everruns_contracts::runtime::message_retriever::InputMessage;

    let channels = state
        .channels
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Slack has no channel host"))?;
    let resolved = channels
        .resolver
        .channel_for(ServerChannelScope {
            request_id,
            ..ServerChannelScope::new(ingress.clone(), slack_channel.clone())
        })
        .ok_or_else(|| anyhow::anyhow!("Slack channel config did not deserialize"))?;

    let mut actor_metadata = std::collections::HashMap::new();
    if let Some(team_id) = slack_config.team_id.as_ref() {
        actor_metadata.insert("team_id".to_string(), team_id.clone());
    }
    let actor = everruns_core::ExternalActor {
        actor_id: clicker.to_string(),
        // The click carries an id, not a profile. Resolving a display name here
        // would cost a `users.info` round trip on the interactivity path, whose
        // budget is Slack's 3-second timeout; the id is enough to attribute.
        actor_name: None,
        source: "slack".to_string(),
        metadata: (!actor_metadata.is_empty()).then_some(actor_metadata),
    };
    let mut message = InputMessage::user(text);
    message.metadata = Some(super::slack_message_metadata(ingress, slack_channel, event));
    message.external_actor = Some(actor);

    let mut target = DeliveryTarget::new(
        event.channel.clone().unwrap_or_default(),
        event.thread_ts.clone().unwrap_or_default(),
    );
    target
        .extra
        .insert(SLACK_RECIPIENT_USER_ID.into(), clicker.to_string());
    if let Some(team) = &slack_config.team_id {
        target
            .extra
            .insert(SLACK_RECIPIENT_TEAM_ID.into(), team.clone());
    }
    channels
        .host
        .send(&resolved, &session.id.to_string(), message, target)
        .await
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_click_settles_only_its_own_button_row() {
        use super::{SlackAction, settle_blocks};
        use serde_json::json;
        let row = |id: &str, value: &str| {
            json!({"type": "actions", "block_id": id, "elements": [
                {"type": "button", "action_id": "ui", "value": value}
            ]})
        };
        let blocks = vec![
            json!({"type": "markdown", "text": "report"}),
            row("a", "retry"),
            json!({"type": "markdown", "text": "second item"}),
            row("b", "pin"),
        ];
        let click = SlackAction {
            action_id: "ui".into(),
            value: Some("retry".into()),
        };
        let settled = settle_blocks(blocks.clone(), Some(&click), "sent: retry");
        assert_eq!(settled.len(), 4);
        assert_eq!(settled[1]["type"], "context");
        assert_eq!(
            settled[3],
            row("b", "pin"),
            "the other question keeps its buttons"
        );
        // No matching row: every row is settled, with the note at the end.
        let settled = settle_blocks(blocks, None, "sent");
        assert_eq!(settled.len(), 3);
        assert!(settled.iter().all(|b| b["type"] != "actions"));
        assert_eq!(settled[2]["type"], "context");
    }

    use super::*;
    use crate::channels::slack::approvals::APPROVE_ACTION_ID;
    use crate::channels::slack::events::verify_slack_signature;

    /// Slack posts interactivity as `payload=<url-encoded json>`, not as JSON.
    /// Getting this wrong makes every click a 400, so it is pinned against the
    /// wire shape rather than against our own serializer.
    #[tokio::test]
    async fn private_approval_checks_requester_endpoint_and_durable_single_use() {
        use crate::channels::slack::host_tests::{Slack, message, session_of, slack_config};
        use crate::domains::agent_channels::record::SessionBinding;
        use everruns_contracts::typed_id::SessionId;
        let mut config = slack_config(SessionBinding::Thread);
        config.private_approvals = true;
        let slack = Slack::new(config.clone()).await;
        let response = slack.send(message("C1", "1.0", None)).await.unwrap();
        let session_id: SessionId = session_of(&response).parse().unwrap();
        sqlx::query("INSERT INTO events (session_id, sequence, event_type, ts, context, data, metadata, tags) VALUES ($1, allocate_event_sequence($1), 'tool.completed', NOW(), $2, $3, NULL, '{}')")
            .bind(session_id.uuid())
            .bind(serde_json::json!({"turn_id": "private-turn"}))
            .bind(serde_json::json!({"tool_name": "request_approval"}))
            .execute(slack.db.database().pool()).await.unwrap();
        let mut binding = ApprovalBinding::for_new_card(
            session_id.uuid(),
            "U1",
            Some("private-turn".into()),
            "private action".into(),
        );
        binding.private = true;
        binding.reply_destination = Some(("C1".into(), "1.0".into()));
        let mut body = click(APPROVE_ACTION_ID, "U2", "U1");
        body.as_object_mut().unwrap().remove("response_url");
        body.as_object_mut().unwrap().remove("message");
        body["container"] = serde_json::json!({"message_ts": "private-message"});
        body["actions"][0]["value"] = serde_json::json!(serde_json::to_string(&binding).unwrap());
        let handle =
            |body: serde_json::Value| serde_json::from_value::<InteractionPayload>(body).unwrap();
        // Unauthorized click must not consume the pending request.
        let _ = handle_block_action(
            &slack.state,
            &slack.context,
            &slack.channel,
            &config,
            handle(body.clone()),
            None,
        )
        .await
        .unwrap();
        let consumed = || {
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM events WHERE session_id = $1 AND event_type = 'slack.approval.consumed'").bind(session_id.uuid())
        };
        let audited = || {
            sqlx::query_scalar::<_, serde_json::Value>(
                "SELECT metadata FROM audit_logs WHERE org_id = $1 AND action = 'agent.approval.clicked' AND target_id = $2",
            )
            .bind(slack.context.org_id)
            .bind(session_id.to_string())
        };
        assert_eq!(
            consumed()
                .fetch_one(slack.db.database().pool())
                .await
                .unwrap(),
            0
        );
        assert!(
            audited()
                .fetch_optional(slack.db.database().pool())
                .await
                .unwrap()
                .is_none()
        );
        // A different endpoint in the same organization cannot consume it.
        body["user"]["id"] = serde_json::json!("U1");
        let other = Slack::new(config.clone()).await;
        let _ = handle_block_action(
            &slack.state,
            &slack.context,
            &other.channel,
            &config,
            handle(body.clone()),
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            consumed()
                .fetch_one(slack.db.database().pool())
                .await
                .unwrap(),
            0
        );
        // Changing delivery settings does not change the signed card's visibility.
        config.private_approvals = false;
        let _ = handle_block_action(
            &slack.state,
            &slack.context,
            &slack.channel,
            &config,
            handle(body.clone()),
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            consumed()
                .fetch_one(slack.db.database().pool())
                .await
                .unwrap(),
            1
        );
        let audit = audited()
            .fetch_one(slack.db.database().pool())
            .await
            .unwrap();
        assert_eq!(audit["slack_user_id"], "U1");
        assert_eq!(audit["decision"], "approved");
        // The single-use decision is in storage, not in the ephemeral message.
        let _ = handle_block_action(
            &slack.state,
            &slack.context,
            &slack.channel,
            &config,
            handle(body),
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            consumed()
                .fetch_one(slack.db.database().pool())
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM audit_logs WHERE org_id = $1 AND action = 'agent.approval.clicked' AND target_id = $2")
                .bind(slack.context.org_id)
                .bind(session_id.to_string())
                .fetch_one(slack.db.database().pool())
                .await
                .unwrap(),
            1
        );
    }

    #[test]
    fn public_approval_checks_original_conversation_and_legacy_format() {
        let mut body = click(APPROVE_ACTION_ID, "U_R", "U_R");
        body["message"]["thread_ts"] = serde_json::json!("1.0");
        let mut binding: ApprovalBinding = serde_json::from_str(&binding_value("U_R")).unwrap();
        binding.reply_destination = Some(("C1".into(), "1.0".into()));
        let payload = parse_interaction(&form_body(&body)).unwrap();
        assert!(payload.approval_event("U_R", &binding).is_some());
        body["message"]["thread_ts"] = serde_json::json!("2.0");
        let redirected = parse_interaction(&form_body(&body)).unwrap();
        assert!(redirected.approval_event("U_R", &binding).is_none());
        body["channel"]["id"] = serde_json::json!("C_OTHER");
        assert!(
            parse_interaction(&form_body(&body))
                .unwrap()
                .approval_event("U_R", &binding)
                .is_none()
        );
        // The previous wire format is still accepted with its signed reference.
        binding.reply_destination = None;
        assert!(payload.approval_event("U_R", &binding).is_some());
    }

    #[test]
    fn top_level_public_card_resumes_only_its_own_root() {
        let mut body = click(APPROVE_ACTION_ID, "U_R", "U_R");
        let mut binding: ApprovalBinding = serde_json::from_str(&binding_value("U_R")).unwrap();
        binding.reply_destination = Some(("C1".into(), String::new()));
        let payload = parse_interaction(&form_body(&body)).unwrap();
        assert_eq!(
            payload
                .approval_event("U_R", &binding)
                .unwrap()
                .thread_ts
                .as_deref(),
            Some("1.2")
        );
        body["message"]["thread_ts"] = serde_json::json!("OTHER");
        assert!(
            parse_interaction(&form_body(&body))
                .unwrap()
                .approval_event("U_R", &binding)
                .is_none()
        );
    }

    #[test]
    fn ephemeral_click_resumes_original_thread_without_message_body() {
        let mut body = click(APPROVE_ACTION_ID, "U_R", "U_R");
        body.as_object_mut().unwrap().remove("message");
        body["container"] = serde_json::json!({"message_ts": "ephemeral-ts"});
        let mut binding: ApprovalBinding = serde_json::from_str(&binding_value("U_R")).unwrap();
        binding.private = true;
        binding.reply_destination = Some(("C1".into(), "1.0".into()));
        let payload = parse_interaction(&form_body(&body)).unwrap();
        let event = payload.approval_event("U_R", &binding).unwrap();
        assert_eq!(event.thread_ts.as_deref(), Some("1.0"));
        assert_eq!(event.channel.as_deref(), Some("C1"));
        binding.reply_destination = Some(("C_OTHER".into(), "1.0".into()));
        assert!(payload.approval_event("U_R", &binding).is_none());
        binding.reply_destination = None;
        assert!(payload.approval_event("U_R", &binding).is_none());
    }

    #[test]
    fn private_resolution_keeps_visibility_and_removes_controls() {
        let body = private_response_body("Approved", true);
        assert_eq!(body["response_type"], "ephemeral");
        assert_eq!(body["replace_original"], true);
        assert_eq!(body["blocks"], serde_json::json!([]));
        assert_eq!(body["text"], "Approved");
    }

    #[test]
    fn private_callback_accepts_only_slack_action_urls() {
        assert!(slack_response_url("https://hooks.slack.com/actions/T1/secret").is_some());
        for url in [
            "http://hooks.slack.com/actions/secret",
            "https://hooks.slack.com.evil.test/actions/secret",
            "https://user@hooks.slack.com/actions/secret",
            "https://hooks.slack.com:444/actions/secret",
            "https://example.com/actions/secret",
        ] {
            assert!(slack_response_url(url).is_none());
        }
    }

    fn form_body(payload: &serde_json::Value) -> Vec<u8> {
        let encoded = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("payload", &payload.to_string())
            .finish();
        encoded.into_bytes()
    }

    fn binding_value(requester: &str) -> String {
        serde_json::json!({
            "i": "0199-card-id",
            "s": "session_01a0277cffc07f42805458ce29db93a7",
            "u": requester,
            "t": "0199-turn-id",
            "a": "delete the staging database",
        })
        .to_string()
    }

    fn click(action_id: &str, clicker: &str, requester: &str) -> serde_json::Value {
        serde_json::json!({
            "type": "block_actions",
            "user": { "id": clicker },
            "channel": { "id": "C1" },
            "message": { "ts": "1.2" },
            "response_url": "https://hooks.slack.example/actions/1",
            "actions": [{
                "action_id": action_id,
                "value": binding_value(requester),
            }]
        })
    }

    #[test]
    fn a_slack_form_body_parses() {
        let payload =
            parse_interaction(&form_body(&click(APPROVE_ACTION_ID, "U_R", "U_R"))).expect("parses");
        assert_eq!(payload.interaction_type, "block_actions");
        assert_eq!(payload.user.as_ref().map(|u| u.id.as_str()), Some("U_R"));
        assert_eq!(payload.channel.as_ref().map(|c| c.id.as_str()), Some("C1"));
        assert_eq!(payload.message.as_ref().map(|m| m.ts.as_str()), Some("1.2"));
        assert_eq!(payload.actions.len(), 1);
        assert_eq!(payload.actions[0].action_id, APPROVE_ACTION_ID);
    }

    #[test]
    fn approval_resume_keeps_the_signed_card_thread() {
        let mut body = click(APPROVE_ACTION_ID, "U_R", "U_R");
        body["message"]["thread_ts"] = serde_json::json!("1.0");
        let payload = parse_interaction(&form_body(&body)).unwrap();
        let event = payload.decision_event("U_R").unwrap();
        assert_eq!(event.channel.as_deref(), Some("C1"));
        assert_eq!(event.thread_ts.as_deref(), Some("1.0"));
        assert_eq!(event.user.as_deref(), Some("U_R"));
        assert_eq!(event.ts.as_deref(), Some("1.2"));
        body["message"].as_object_mut().unwrap().remove("thread_ts");
        let payload = parse_interaction(&form_body(&body)).unwrap();
        assert_eq!(
            payload.decision_event("U_R").unwrap().thread_ts.as_deref(),
            Some("1.2")
        );
        body.as_object_mut().unwrap().remove("channel");
        assert!(
            parse_interaction(&form_body(&body))
                .unwrap()
                .decision_event("U_R")
                .is_none()
        );
    }

    #[test]
    fn a_json_body_is_not_mistaken_for_a_form() {
        // Slack never posts interactivity as raw JSON. Accepting it would mean
        // the endpoint has a second, unsigned-in-practice shape.
        assert!(parse_interaction(br#"{"type":"block_actions"}"#).is_none());
    }

    #[test]
    fn a_body_without_a_payload_field_parses_to_nothing() {
        assert!(parse_interaction(b"not_payload=%7B%7D").is_none());
    }

    /// The binding survives the round trip through Slack's form encoding — the
    /// one place an escaping bug would silently unbind every card.
    #[test]
    fn the_binding_survives_form_encoding() {
        let payload =
            parse_interaction(&form_body(&click(APPROVE_ACTION_ID, "U_CLICKER", "U_REQ")))
                .expect("parses");
        let binding: ApprovalBinding =
            serde_json::from_str(payload.actions[0].value.as_deref().expect("value"))
                .expect("the value is still the binding");
        assert_eq!(binding.requester, "U_REQ");
        assert_eq!(binding.action, "delete the staging database");

        // And the authorization it exists for still refuses the bystander.
        assert!(!ApprovalPolicy::default().allows(&binding, "U_CLICKER"));
        assert!(ApprovalPolicy::default().allows(&binding, "U_REQ"));
    }

    #[test]
    fn an_interaction_we_do_not_handle_still_parses() {
        // Shortcuts and view submissions reach the same URL. They must parse
        // (so they can be acknowledged) and be recognisable as not ours.
        let payload = parse_interaction(&form_body(&serde_json::json!({
            "type": "view_submission",
            "user": { "id": "U_R" }
        })))
        .expect("parses");
        assert_eq!(payload.interaction_type, "view_submission");
        assert!(payload.actions.is_empty());
    }

    /// The signed-click path's gate: the same body with a wrong signature must
    /// not verify, and with the right one must.
    #[test]
    fn the_signature_covers_the_form_body() {
        use axum::http::{HeaderMap, HeaderValue};

        let secret = "test_signing_secret";
        let body = form_body(&click(APPROVE_ACTION_ID, "U_R", "U_R"));
        let timestamp = chrono::Utc::now().timestamp().to_string();
        let signature = super::super::tests_support::make_signature(
            secret,
            &timestamp,
            &String::from_utf8_lossy(&body),
        );

        let mut headers = HeaderMap::new();
        headers.insert(
            "X-Slack-Request-Timestamp",
            HeaderValue::from_str(&timestamp).unwrap(),
        );
        headers.insert(
            "X-Slack-Signature",
            HeaderValue::from_str(&signature).unwrap(),
        );
        assert!(verify_slack_signature(&headers, &body, secret).is_ok());

        // A body edited after signing — the shape a forged binding would take.
        let tampered = form_body(&click(APPROVE_ACTION_ID, "U_ATTACKER", "U_ATTACKER"));
        assert!(verify_slack_signature(&headers, &tampered, secret).is_err());
    }
}
