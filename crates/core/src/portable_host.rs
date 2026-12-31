//! Portable host orchestration over injected services, without native filesystem or process backends.
//!
//! The implementation files are shared with the native host. Isolate hosts
//! implement the same adapter and use the same actor recovery and turn loop.

#[path = "host/actor.rs"]
mod actor;
#[path = "host/backends.rs"]
mod backends;
#[path = "host/builders.rs"]
mod builders;
#[path = "host/capabilities/mod.rs"]
pub mod capabilities;
#[path = "host/command_host.rs"]
mod command_host;
#[path = "host/composition.rs"]
mod composition;
#[path = "host/compute.rs"]
pub mod compute;
#[cfg(feature = "turn-loop")]
#[path = "host/custom_loop.rs"]
mod custom_loop;
#[path = "host/decisions/mod.rs"]
pub mod decisions;
#[path = "host/dreaming.rs"]
pub mod dreaming;
#[path = "host/environment_preamble.rs"]
pub mod environment_preamble;
#[path = "host/events.rs"]
pub mod events;
#[path = "host/file_store_decorators.rs"]
mod file_store_decorators;
#[path = "host/grep_limits.rs"]
mod grep_limits;
#[path = "host/in_memory.rs"]
mod in_memory;
#[path = "host/partial_stream.rs"]
mod partial_stream;
#[path = "host/runtime/mod.rs"]
mod runtime;
#[path = "host/session_file_system_factory.rs"]
mod session_file_system_factory;
#[path = "host/session_services/mod.rs"]
pub mod session_services;
#[path = "host/turn_backend.rs"]
mod turn_backend;
#[path = "host/virtual_files.rs"]
pub mod virtual_files;
#[path = "host/workspace.rs"]
mod workspace;

#[path = "host/ask_user_lifecycle.rs"]
mod ask_user_lifecycle;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/async_results.rs"]
mod async_results;
#[path = "host/attachment_files.rs"]
mod attachment_files;
#[path = "host/attachment_zip.rs"]
pub mod attachment_zip;
#[path = "host/background_call.rs"]
mod background_call;
#[path = "host/budget_gate.rs"]
mod budget_gate;
#[path = "host/execution_snapshot.rs"]
pub mod execution_snapshot;
#[path = "host/extensions.rs"]
mod extensions;
#[path = "host/native_async.rs"]
pub mod native_async;
#[path = "host/reason_backend.rs"]
mod reason_backend;
#[path = "host/runtime_context.rs"]
mod runtime_context;
#[path = "host/host.rs"]
mod runtime_host;
#[path = "host/script_run.rs"]
mod script_run;
#[cfg(feature = "actor-runtime")]
#[path = "host/session_actor/mod.rs"]
pub mod session_actor;
#[path = "host/trusted_extensions.rs"]
mod trusted_extensions;
#[path = "host/turn_completion_check.rs"]
mod turn_completion_check;
#[path = "host/turn_loop.rs"]
mod turn_loop;
#[path = "host/turn_resume.rs"]
mod turn_resume;
#[path = "host/turn_strategy.rs"]
mod turn_strategy;
#[path = "host/turn_tool_context.rs"]
mod turn_tool_context;

// The native clock reads the OS thread CPU time through libc, which the
// portable host does not depend on; tool CPU stays unknown here.
mod thread_cpu {
    pub(super) fn clock() -> Option<std::sync::Arc<dyn crate::engine::ThreadCpuClock>> {
        None
    }
}

pub use actor::{
    ActorRunner, DEFAULT_SESSION_LEASE_TTL, InMemorySessionLeases, SessionLease, SessionLeases,
};
pub use attachment_files::{SessionAttachmentFiles, stage_attachment};
pub use backends::{
    HostBackends, RuntimeAgentStore, RuntimeHarnessStore, RuntimeProviderStore, RuntimeSessionStore,
};
pub use builders::{
    AgentBuilder, HarnessBuilder, SeededHarness, SessionBuilder, SingleSessionBuilder,
};
pub use capabilities::{runtime_capability_registry, runtime_egress_service};
pub use command_host::StoreCommandHost;
pub use composition::{HostComposition, HostCompositionBuilder};
#[cfg(feature = "turn-loop")]
pub use custom_loop::{
    InMemoryTurnLoopStore, LoopEnd, LoopOutput, LoopStep, LoopTurn, StepInput, TurnLoop,
    TurnLoopStore,
};
pub use events::*;
pub use execution_snapshot::{load_execution_snapshot, load_execution_snapshot_for_session};
pub use extensions::{
    BashHookDispatcherFactory, SubagentDelegateFactory, ToolContextExtensionsFactory,
};
pub use extensions::{DisabledBashHookDispatcher, HostToolAugmentor};
pub use file_store_decorators::PolicyFileStore;
pub(crate) use file_store_decorators::apply_workspace_policy;
pub use in_memory::{
    InMemoryAgentStore, InMemoryCompactionCheckpointStore, InMemoryHarnessStore,
    InMemoryProviderStore, InMemorySessionFileStore, InMemorySessionFileSystemFactory,
    InMemorySessionStorageStore, InMemorySessionStore,
};
pub use runtime::{
    AcceptedTurnInput, InProcessRuntime, InProcessRuntimeBuilder, ParkedToolCalls, TurnSteering,
    TurnSteeringPushError, in_process_internal_org_id,
};
pub use runtime_context::{
    assemble_turn_context, assemble_turn_context_from_snapshot, inspect_turn_context,
};
pub use runtime_host::{
    BackgroundServices, HostTurnEndListener, ModelServices, ReasoningControl, RecoveryStores,
    ResolvedTurnInputs, RuntimeHostAdapter, RuntimeSessionLifecycle, SessionGate, SessionServices,
    ToolContextRequest, ToolServices, TurnCancellation, TurnPolicies, execute_act_activity,
    execute_reason_activity, execute_reason_activity_with_prompt_messages,
};
pub use session_file_system_factory::{
    DisabledSessionFileSystemFactory, FixedSessionFileSystemFactory, SessionFileSystemFactory,
    SessionFileSystemFactoryContext,
};
pub use session_services::{
    SESSION_CAPABILITY_ID, SESSION_STORAGE_CAPABILITY_ID, SessionCapability, SessionMutator,
    SessionMutatorExt, SessionStorageCapability, is_internal_session_kv_key,
    is_internal_session_secret_name,
};
pub use trusted_extensions::{
    AuthorityExtensions, CompositionExtensions, HookExtensions, HostExtensions, PerAgent, PerInput,
    StoreExtensions, add_automatic_knowledge, automatic_knowledge,
};
pub use turn_backend::{
    InProcessBackend, TurnBackend, TurnInput, TurnRequest, TurnScope, TurnTicket,
};
pub use turn_completion_check::{COMPLETION_REVIEW_PURPOSE, REVIEW_TIMEOUT};
pub use turn_loop::{
    PendingInput, TurnDrive, TurnInbox, TurnResult, drive_turn, handed_off, is_handed_off,
    turn_entry_plan,
};
pub use turn_resume::{
    InterruptedToolCalls, OpenTurn, TurnLogFold, WaitsOnPerson, WaitsOnPersonFn,
    interrupted_tool_calls, resume_entry_plan, resume_open_turn, resume_plan_from_log,
};
pub use turn_strategy::{advance_after_act, apply_transition};

pub use compute::{
    Compute, ComputeCapabilities, ComputeError, ComputeKind, ComputeSession, Containment,
    ContainmentLevel, Durability, ExecRequest, ExecResult, NetworkPolicy,
};
pub use decisions::{DecisionRouter, LLM_DECISION_DRIVER_ID, LlmDecisionDriver};
pub use workspace::{
    Environment, EnvironmentBindingError, EnvironmentBindingStore, EnvironmentBuilder,
    EnvironmentError, InMemoryEnvironmentBindingStore, Workspace, WorkspaceBackend,
    WorkspaceBackendId, WorkspaceBinding, WorkspaceCheckpoint, WorkspaceDescriptor, WorkspaceDiff,
    WorkspaceError, WorkspaceHead, WorkspaceHeadAccess, WorkspaceHeadBuilder,
    WorkspaceHeadDescriptor, WorkspaceHeadId, WorkspaceHeadRequest, WorkspaceHeadResource,
    WorkspaceHeadStatus,
};
