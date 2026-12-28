#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! Shared turn planning and Reason/Act execution for hosts in the
//! [Everruns](https://everruns.com) ecosystem.
//!
//! [`TurnExecution`](crate::engine::TurnExecution) owns the serializable state machine shared by every
//! execution driver. It returns a turn plan and ordered
//! [`TurnLifecycleEffect`](crate::engine::TurnLifecycleEffect)s. Framework applications use `everruns`; this
//! optional `engine` module lets in-process, durable, and custom hosts share
//! one turn model.
//!
//! Planning is sans I/O: hosts pass resolved facts and perform returned
//! lifecycle effects. The execution phases are portable async algorithms over
//! injected core/provider contracts such as [`crate::MessageRetriever`],
//! [`crate::EventEmitter`], and [`crate::ToolExecutor`]. The
//! module does not select stores, transports, processes, or deployment services.
//! Both the embedded runtime and the session actor drive [`TurnExecution`].
//! The actor resumes by folding the session log.
//!
//! # Example
//!
//! ```
//! use everruns_core::engine::{TurnPlan, TurnState};
//!
//! fn accepts_plan(_state: &TurnState, _plan: &TurnPlan) {}
//! # let _ = accepts_plan;
//! ```

/// What the engine does when a provider refuses a request for lack of credits.
pub mod credit_shortfall;
pub mod dependency_outage;
/// Bounded background consolidation over host-owned Memory and durable stores.
pub mod dreaming;
mod execution;
pub use execution::{configured_max_tool_calls_per_act, configured_max_tool_concurrency};
pub(crate) mod async_results;
mod interaction;
pub use interaction::InteractionPolicy;
mod machine;
pub mod native_async;
mod phase_effects;
pub(crate) mod rate_limit_auto_retry;
#[cfg(test)]
mod test_fixtures;
mod turn;

// Internal aliases keep the execution algorithms focused on their contracts
// while preserving the one-way engine -> core/provider/capability boundary.
pub(crate) use crate::{
    ANTHROPIC_COMPACTION_CHECKPOINT_FORMAT_VERSION, COMPACTION_CHECKPOINT_FORMAT_VERSION,
    CompactionCheckpoint, CompactionCheckpointPayload, CompactionCheckpointStore, DecisionsService,
    McpToolInvoker, MessageQuery, ProactiveCompactionAttempt, TurnAgent, UtilityLlmService,
    annotation_hook, capabilities, compaction_policy, durability, event_emitter, events,
    file_services, finalized_tool_calls, image_services, llm_conversions, llm_error_hook,
    localization, message, message_retriever, mount_fs, network_access, output_guardrail,
    runtime_context, session_files, session_services, session_task, tool_context, tool_execution,
    tool_fingerprint, tool_narration, tools,
};
pub(crate) use everruns_contracts::CapabilityRef;
pub(crate) use everruns_contracts::user_facing_error::{
    ErrorDisclosure, UserFacingError, UserFacingErrorContext, codes as user_facing_error_codes,
};
pub(crate) use everruns_contracts::{
    ChatDriver, CompactInputItem, ProviderEndpoint, ProviderOpaqueContext, compact,
    driver_registry, error, llm_retry, model_profiles, tool_types, typed_id,
};

pub(crate) mod tool_call_integrity {
    pub(crate) use crate::{
        retain_complete_llm_tool_exchanges_for_request, retain_complete_message_tool_exchanges,
    };
}

pub(crate) use execution::ToolScheduler;
pub use execution::capability_usage_records;
pub use execution::tool_cancel;
pub use execution::tool_detach;
pub use execution::tool_steering;
pub use execution::{
    ActAtom, ActInput, ActResult, ExecutionContext, NativeExecutionCounts, OutputHardLimitHook,
    ReasonAtom, ReasonInput, ReasonResult, StepContinuation, ThreadCpuClock, ToolCallResult,
    answer_continues_turn, has_pending_tool_approval,
};
#[cfg(any(feature = "host", feature = "execution-host"))]
pub(crate) use execution::{emit_capability_usage_snapshot, turn_error_disclosure};
pub use machine::{ExecutionTransition, TurnExecution};
pub use phase_effects::{PhaseEffect, PhaseEffectSink};
#[cfg(any(feature = "host", feature = "execution-host"))]
pub(crate) use turn::ReasonDecision;
pub use turn::{
    ActOutcome, ActPlan, MAX_TURN_DURATION, TurnLifecycleEffect, TurnPlan, TurnProjection,
    TurnState, plan_after_act, plan_after_reason, state_turn_limits,
};
