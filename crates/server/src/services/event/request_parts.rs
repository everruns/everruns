//! Model-call prompts on the event write path
//! (knowledge/execution/llm-request-store.md).
//!
//! Decisions:
//! - `prepare_request` stores an `llm.generation`'s prompt parts in the
//!   session's request store and sets the event's `request` reference; the
//!   stored row then leaves the prompt out.
//! - The in-process listeners (exporters recording content) still get the
//!   whole event: the row builder hands back the full data beside the row.
//! - Best effort, as with tool images: if the parts cannot be stored, the
//!   prompt stays inline and the event is still written.

use anyhow::Result;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_core::events::{EventData, EventRequest};

use super::EventService;
use crate::storage::CreateEventRow;

impl EventService {
    /// Store an `llm.generation`'s prompt in the session's request store and
    /// record where in `request` (knowledge/execution/llm-request-store.md).
    /// The prompt stays in the request for the in-process listeners (an
    /// exporter recording content); [`Self::create_row_keeping_prompt`] leaves it out of
    /// the stored row. Best effort, as with tool images: if the parts cannot
    /// be stored, the prompt stays inline and the event is still written.
    pub(super) async fn store_request_parts(&self, request: &mut EventRequest) {
        let EventData::LlmGeneration(data) = &mut request.data else {
            return;
        };
        let Some((refs, parts)) = data.split_request() else {
            return;
        };
        match self
            .db
            .store_llm_request_parts(request.session_id.uuid(), parts)
            .await
        {
            Ok(()) => data.request = Some(Box::new(refs)),
            Err(error) => tracing::warn!(
                session_id = %request.session_id,
                error = %error.with_causes(),
                "failed to store model call prompt; kept inline"
            ),
        }
    }

    /// The row to store for `request`, and, when the row leaves out a model
    /// call's prompt (stored apart, see [`Self::store_request_parts`]), the
    /// event data with the prompt for the in-process listeners.
    pub(super) fn create_row_keeping_prompt(
        request: EventRequest,
    ) -> Result<(CreateEventRow, Option<EventData>)> {
        let mut data = serde_json::to_value(&request.data)?;
        let full = match &request.data {
            EventData::LlmGeneration(generation) if generation.request.is_some() => {
                everruns_core::events::slim_generation_value(&mut data);
                Some(request.data)
            }
            _ => None,
        };
        Ok((
            CreateEventRow {
                session_id: request.session_id,
                event_type: request.event_type,
                ts: request.ts,
                context: serde_json::to_value(&request.context)?,
                data,
                metadata: request.metadata,
                tags: request.tags,
            },
            full,
        ))
    }
}
