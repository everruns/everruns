//! A click on a stuck agent notice ([`crate::channels::slack::stuck_agents`]).

use axum::Json;
use axum::http::StatusCode;
use everruns_contracts::error_causes::WithCauses as _;

use super::{ApiError, InteractionPayload, SlackState, ack, respond_ephemeral};
use crate::api::channel_ingress::{IngressChannel, IngressContext};

pub(super) async fn handle_notice_action(
    state: &SlackState,
    ingress: &IngressContext,
    slack_channel: &IngressChannel,
    payload: &InteractionPayload,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    // The button that opens the run carries a link and no value.
    let (Some(clicker), Some(value)) = (
        payload.user.as_ref().map(|user| user.id.as_str()),
        payload.actions.first().and_then(|a| a.value.as_deref()),
    ) else {
        return Ok(ack());
    };
    match crate::channels::slack::stuck_agents::handle(
        state,
        ingress.org_id,
        slack_channel.internal_id,
        payload.channel.as_ref().map(|channel| channel.id.as_str()),
        value,
        clicker,
    )
    .await
    {
        Ok(Some(update)) => {
            if let Some(client) = &payload.client
                && let Err(error) = client.api_call("chat.update", update, true).await
            {
                tracing::warn!(error = %error.with_causes(), "could not close a stuck agent notice");
            }
        }
        Ok(None) => {}
        Err(reason) => respond_ephemeral(payload, &reason).await,
    }
    Ok(ack())
}
