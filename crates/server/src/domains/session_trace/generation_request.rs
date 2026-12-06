//! The prompt of one model call, for the Events view
//! (knowledge/execution/llm-request-store.md): an `llm.generation` event
//! names its prompt's parts, and this read puts them back together.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::{IntoParams, ToSchema};

use super::commands::{messages, public_message, session_uuid};
use super::types::TraceGenerationRequest;
use crate::domains::common::*;
use crate::domains::sessions::SESSION_VIEW;

// ============================================================================
// GetSessionGenerationRequest
// ============================================================================

#[derive(Debug, Deserialize, ToSchema, IntoParams, Serialize)]
#[into_params(parameter_in = Query)]
pub struct GetSessionGenerationRequest {
    /// Session's prefixed public identifier (a path parameter).
    #[param(ignore)]
    pub session_id: String,
    /// Sequence of the `llm.generation` event (a path parameter).
    #[param(ignore)]
    pub sequence: i32,
}

#[command(
    name = "get_session_generation_request",
    category = "sessions",
    description = "Get what one model call was sent: its messages, tools and provider request body, from the session's request store.",
    summary = "Get the prompt of one model call",
    method = "GET",
    path = "/v1/platform/sessions/{session_id}/trace/generations/{sequence}/request",
    policy = SESSION_VIEW,
    cli = CliRoute::new(&["sessions", "trace", "generations", "request"], "get").with_examples(&[CliExample::new("See the prompt an llm.generation event points to", "everruns sessions trace generations request get --session-id session_01h9 --sequence 42")]),
    positional = "session_id",
    http = plain,
    params(GetSessionGenerationRequest),
)]
impl Command for GetSessionGenerationRequest {
    type Output = TraceGenerationRequest;

    async fn execute(self, ctx: &Ctx) -> Result<TraceGenerationRequest, CommandError> {
        let (session, db) = session_uuid(ctx, &self.session_id).await?;
        let (event_type, data) = db
            .trace_event_data(session, self.sequence)
            .await?
            .ok_or_else(|| CommandError::not_found("Event"))?;
        if event_type != "llm.generation" {
            return Err(CommandError::bad_request("Event is not a model call"));
        }
        Ok(TraceGenerationRequest {
            messages: messages(&data).iter().filter_map(public_message).collect(),
            tools: data
                .get("tools")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            request_body: data
                .get("request_body")
                .filter(|b| !b.is_null())
                .cloned()
                .map(everruns_core::events::public_request_body),
        })
    }
}
