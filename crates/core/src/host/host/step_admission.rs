//! What stands between a turn and its next model call: dependency checks, the
//! budget gate and prompt hooks, and what they add to the model's context.
//!
//! Decision: shared by the built-in reason and by a host's own loop
//! ([`TurnLoop`](crate::host::TurnLoop)), so a custom loop cannot skip a
//! policy the built-in one applies.
use super::*;
#[cfg(feature = "turn-loop")]
use crate::events::ReasonStartedData;

/// A model call every policy let through.
pub(super) struct StepAdmission {
    pub(super) phase: PhaseServices,
    budget_steer: Option<String>,
    prompt_message_overrides: Vec<(MessageId, String)>,
    /// Portable `additional_context` per prompt message, delivered with that
    /// message on this model request only (Agent Plugins §7.3.5 leaves
    /// persistence to the client; stored history keeps the original input).
    prompt_hook_context: Vec<(MessageId, &'static str, Vec<String>)>,
    prompt_hooks: Option<PromptHooks>,
}

/// Ask every policy whether the next model call may run. `Break` carries the
/// failed result that ends the turn.
pub(super) async fn admit<A: RuntimeHostAdapter>(
    lifecycle: &RuntimeSessionLifecycle<A>,
    input: &ReasonInput,
    prompt_message_ids: Vec<MessageId>,
) -> everruns_contracts::error::Result<ControlFlow<ReasonResult, StepAdmission>> {
    let adapter = &lifecycle.adapter;
    let org_id = lifecycle.org_id;
    if let Some(blocker) =
        detect_dependency_blocker(adapter, org_id, input.harness_id, input.agent_id).await?
    {
        lifecycle
            .dependency_blocked(
                input.context.turn_id,
                input.context.input_message_id,
                blocker,
            )
            .await?;
        return Ok(ControlFlow::Break(blocked_reason_result(
            blocker.message().to_string(),
            "dependency_unavailable",
        )));
    }

    let phase = PhaseServices::resolve(adapter, org_id, input.context.session_id, input.agent_id);
    let budget_steer =
        match crate::host::budget_gate::before_reason(adapter, &phase.policies, input).await? {
            crate::host::budget_gate::BeforeReason::Stop(stopped) => {
                return Ok(ControlFlow::Break(*stopped));
            }
            crate::host::budget_gate::BeforeReason::Go { steer } => steer,
        };

    // A `Block` aborts the turn via the `dependency_blocked` failure path. Hosts pass the
    // original input and later synthetic user messages, so every one crosses this boundary.
    let mut prompt_message_overrides = Vec::new();
    let mut prompt_hook_context: Vec<(MessageId, &'static str, Vec<String>)> = Vec::new();
    let mut prompt_hooks = None;
    if !prompt_message_ids.is_empty()
        && let Some(hooks) = PromptHooks::for_reason(adapter, &phase, input).await
    {
        for message_id in prompt_message_ids {
            let original = adapter
                .message_store()
                .get(phase.session_id, message_id)
                .await?
                .map(|m| m.content_to_llm_string())
                .unwrap_or_default();
            match hooks.check(&original).await {
                crate::lifecycle_hooks::UserPromptDecision::Block {
                    reason,
                    user_message,
                } => {
                    lifecycle
                        .user_prompt_blocked(
                            input.context.turn_id,
                            input.context.input_message_id,
                            &reason,
                            user_message.as_deref(),
                        )
                        .await?;
                    return Ok(ControlFlow::Break(blocked_reason_result(
                        user_message.unwrap_or(reason),
                        "blocked_by_user_prompt_hook",
                    )));
                }
                crate::lifecycle_hooks::UserPromptDecision::Continue { message, context } => {
                    if message != original {
                        prompt_message_overrides.push((message_id, message));
                    }
                    if !context.is_empty() {
                        prompt_hook_context.push((message_id, "UserPromptSubmit", context));
                    }
                }
            }
        }
        prompt_hooks = Some(hooks);
    }
    Ok(ControlFlow::Continue(StepAdmission {
        phase,
        budget_steer,
        prompt_message_overrides,
        prompt_hook_context,
        prompt_hooks,
    }))
}

impl StepAdmission {
    /// Apply what the policies added to the context of this model call only.
    pub(super) async fn apply(
        self,
        input: &ReasonInput,
        assembled: &mut AssembledTurnContext,
    ) -> everruns_contracts::error::Result<()> {
        for (message_id, message_override) in self.prompt_message_overrides {
            let message = assembled
                .messages
                .iter_mut()
                .find(|message| message.id == message_id)
                .ok_or_else(|| {
                    everruns_contracts::error::AgentLoopError::config(
                        "user_prompt_submit mutation: input message not found in assembled context",
                    )
                })?;

            // Apply enforcement mutations to provider context only, retaining
            // persisted history as an audit record of the original content.
            message
                .content
                .retain(|part| !matches!(part, ContentPart::Text(_)));
            message
                .content
                .insert(0, ContentPart::text(message_override));
        }
        let mut prompt_hook_context = self.prompt_hook_context;
        // Portable `SessionStart` runs once, before the first model request of a
        // root session: the first reason of a session that has no reply yet.
        if let Some(hooks) = &self.prompt_hooks
            && input.iteration <= 1
            && !hooks.session_start.is_empty()
            && !crate::lifecycle_hooks::has_reply(&assembled.messages)
        {
            let context = hooks.session_start_context().await;
            if !context.is_empty() {
                prompt_hook_context
                    .insert(0, (input.context.input_message_id, "SessionStart", context));
            }
        }
        for (message_id, event, context) in prompt_hook_context {
            append_hook_context(&mut assembled.messages, message_id, event, &context);
        }
        // A usage policy's rate rule saw this work spending fast: tell the model
        // on this request only, on the newest message (stored history is
        // untouched; the `budget.warning` event records the note).
        if let Some(note) = self.budget_steer
            && let Some(last) = assembled.messages.last_mut()
        {
            last.content.push(ContentPart::text(format!(
                "<usage_check>\n{note}\n</usage_check>"
            )));
        }
        Ok(())
    }
}

/// A model step a host's own loop runs: its context, and the event scope its
/// `reason.started` opened.
#[cfg(feature = "turn-loop")]
pub(in crate::host) struct ModelStep {
    pub(in crate::host) assembled: AssembledTurnContext,
    pub(in crate::host) event_context: EventContext,
}

/// Open a model step without calling a model: the same admission, context and
/// `reason.started` as a built-in reason. `reason.started` is stored before
/// this returns, so every model call has its record in the log.
#[cfg(feature = "turn-loop")]
pub(in crate::host) async fn open_model_step<A: RuntimeHostAdapter>(
    lifecycle: &RuntimeSessionLifecycle<A>,
    input: ReasonInput,
    prompt_message_ids: Vec<MessageId>,
) -> everruns_contracts::error::Result<ControlFlow<ReasonResult, ModelStep>> {
    let admission = match admit(lifecycle, &input, prompt_message_ids).await? {
        ControlFlow::Continue(admission) => admission,
        ControlFlow::Break(stopped) => return Ok(ControlFlow::Break(stopped)),
    };
    let adapter = &lifecycle.adapter;
    let session_id = input.context.session_id;
    let mut assembled = reason_turn_context(
        adapter,
        lifecycle.org_id,
        session_id,
        input.context.input_message_id,
    )
    .await?;
    let causes = causal::reason_causes(&assembled.messages, input.context.input_message_id);
    admission.apply(&input, &mut assembled).await?;
    if input.iteration <= 1 {
        emit_model_change_if_switched(adapter, lifecycle.org_id, &input, &assembled).await;
    }
    let trace_id = input.context.turn_id.to_string();
    let event_context = EventContext::from_execution_context(&input.context).with_span(
        trace_id.clone(),
        uuid::Uuid::now_v7().to_string(),
        Some(trace_id),
    );
    let emitter = adapter.event_emitter();
    emitter
        .emit(
            EventRequest::new(
                session_id,
                event_context.clone(),
                ReasonStartedData {
                    harness_id: input.harness_id,
                    agent_id: input.agent_id,
                    metadata: None,
                },
            )
            .with_causal_context(&causes),
        )
        .await?;
    crate::engine::emit_capability_usage_snapshot(
        emitter.as_ref(),
        &adapter.capability_registry(),
        session_id,
        &input.context,
        &assembled.resolved_capability_configs,
        &assembled.turn_agent.tools,
    )
    .await;
    emitter.wait_stored(session_id).await?;
    Ok(ControlFlow::Continue(ModelStep {
        assembled,
        event_context,
    }))
}
