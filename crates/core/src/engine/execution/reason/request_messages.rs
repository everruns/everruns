//! Materialize a request and its exact current input before reduction. Kept
//! together so attachment/actor labels and replay transitions survive recovery.
use super::*;

pub(super) struct View<'a> {
    pub context: &'a ExecutionContext,
    pub history: &'a [RuntimeMessage],
    pub system_prompt: &'a str,
    pub model: &'a crate::runtime_context::ResolvedModelExecution,
    pub reasoning: Option<&'a reasoning_updates::ReasoningReplay>,
    pub tools: &'a tool_changes::ToolChangeReplay,
    pub external_results: bool,
    pub supports_clear_at: bool,
}

pub(super) struct Prepared {
    pub llm_messages: Vec<Message>,
    pub input_wire: Option<Message>,
    pub has_system_prompt: bool,
    pub messages_for_event: Vec<RuntimeMessage>,
}

pub(super) async fn prepare(atom: &ReasonAtom, view: View<'_>) -> Prepared {
    let context_messages = view.history;
    let context = view.context;
    let session_id = context.session_id;
    let model_with_provider = view.model;
    let reasoning_replay = view.reasoning;
    let tool_changes = view.tools;
    let supports_clear_at = view.supports_clear_at;
    // 10. Resolve images from image_file references (if any)
    //
    // Image resolution converts image_file content parts (which only contain UUIDs)
    // into actual base64-encoded image data that can be sent to LLMs.
    let resolved_images = atom.resolve_images(context_messages).await;
    let resolved_files = atom.resolve_files(context_messages).await;

    // 11. Build LLM messages
    let (mut llm_messages, mut input_wire) = (Vec::new(), None);

    let has_system_prompt = !view.system_prompt.is_empty();
    if has_system_prompt {
        llm_messages.push(Message::text(
            MessageRole::System,
            view.system_prompt.to_owned(),
        ));
    }

    // Build messages for llm.generation event (includes system message)
    let messages_for_event: Vec<RuntimeMessage> = if has_system_prompt {
        std::iter::once(RuntimeMessage::system(view.system_prompt))
            .chain(context_messages.iter().cloned())
            .collect()
    } else {
        context_messages.to_vec()
    };

    // Add conversation messages with resolved images.
    // For user messages with an external_actor, prefix the first text part
    // with the actor's display label so the LLM knows who is speaking.
    // Skip error placeholder messages from prior failed turns — they add
    // no conversational value and inflate the request.
    let mut stripped_error_count = 0u32;
    for msg in context_messages {
        if is_error_placeholder_message(msg) {
            stripped_error_count += 1;
            continue;
        }
        let mut llm_msg = crate::engine::llm_conversions::llm_message_from_message_with_attachments(
            msg,
            &resolved_images,
            &resolved_files,
        );
        llm_msg.configuration_update =
            reasoning_replay.and_then(|replay| replay.transitions.get(&msg.id).copied());
        llm_msg.tool_changes = tool_changes.transitions.get(&msg.id).cloned();
        transcript::prepare_replay(&mut llm_msg, msg, model_with_provider);
        facts::mark_turn_scoped(&mut llm_msg, msg, supports_clear_at);
        if msg.id == context.input_message_id {
            input_wire = Some(llm_msg.clone());
        }
        llm_messages.push(llm_msg);
    }
    if stripped_error_count > 0 {
        tracing::info!(
            session_id = %session_id,
            stripped_error_count,
            "ReasonAtom: stripped error placeholder messages from LLM input"
        );
    }

    // Context reducers operate on prompt-facing copies and may select only
    // one side of a tool exchange at a window boundary. Stateless requests
    // must be self-contained; stateful Responses requests may retain
    // result-only deltas whose calls live behind `previous_response_id`.
    llm_messages =
        crate::engine::tool_call_integrity::retain_complete_llm_tool_exchanges_for_request(
            llm_messages,
            view.external_results,
        );

    Prepared {
        llm_messages,
        input_wire,
        has_system_prompt,
        messages_for_event,
    }
}
