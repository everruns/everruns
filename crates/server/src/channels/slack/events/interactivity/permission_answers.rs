//! A click on a permission card ([`crate::channels::slack::permission_cards`]).

use axum::Json;
use axum::http::StatusCode;
use everruns_contracts::error_causes::WithCauses as _;

use super::{
    ApiError, InteractionPayload, SlackState, ack, respond_ephemeral, respond_private_resolution,
};
use crate::api::ErrorResponse;
use crate::api::channel_ingress::{IngressChannel, IngressContext};
use crate::channels::slack::permission_cards::{PermissionBinding, answer};

/// A click on a permission card: answer the request as the person who clicked.
pub(super) async fn handle_permission_action(
    state: &SlackState,
    ingress: &IngressContext,
    slack_channel: &IngressChannel,
    payload: &InteractionPayload,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let ingress_id = ingress.public_id.to_string();
    let clicked = payload.actions.first().and_then(|a| a.value.as_deref());
    let (Some(clicker), Some(binding)) = (
        payload.user.as_ref().map(|user| user.id.as_str()),
        clicked.and_then(|value| serde_json::from_str::<PermissionBinding>(value).ok()),
    ) else {
        tracing::warn!(ingress_id = %ingress_id, "Slack permission click carried no usable binding");
        return Ok(ack());
    };
    let Ok(session_id) = binding
        .session_id
        .parse::<everruns_contracts::typed_id::SessionId>()
    else {
        return Ok(ack());
    };
    // THREAT[TM-TENANT-001]: the binding rode through Slack; the session must
    // be this org's and this endpoint's before anything is answered.
    match state.db.get_session(ingress.org_id, session_id).await {
        Ok(Some(session)) if session.channel_id == Some(slack_channel.internal_id) => {}
        Ok(_) => {
            tracing::warn!(ingress_id = %ingress_id, %session_id, "Slack permission click named a session this endpoint cannot reach");
            return Ok(ack());
        }
        Err(error) => {
            tracing::error!(ingress_id = %ingress_id, error = %error.with_causes(), "Failed to load session for Slack permission click");
            return Err(ErrorResponse::new("Internal server error")
                .into_response(StatusCode::INTERNAL_SERVER_ERROR));
        }
    }
    let settled = match answer(state, ingress.org_id, session_id, &binding, clicker).await {
        Ok(settled) => settled,
        Err(reason) => {
            respond_ephemeral(payload, &reason).await;
            return Ok(ack());
        }
    };
    if binding.private {
        respond_private_resolution(payload, &settled).await;
    } else if let (Some(client), Some(channel), Some(message)) = (
        payload.client.as_ref(),
        payload.channel.as_ref(),
        payload.message.as_ref(),
    ) {
        let edited = async {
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
                        text: settled,
                        actions: vec![],
                    },
                )
                .await
        }
        .await;
        if edited.is_err() {
            tracing::warn!("Failed to resolve Slack permission card");
        }
    }
    Ok(ack())
}
