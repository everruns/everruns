//! What is left of the v1 worker, folded into the server: the control plane's
//! adapter contract (`WorkerAdapters`), its runtime host, the internal
//! commands, and the background activities the server's cluster job pool
//! runs. Decision (2026-12-10): data plane v1 is retired, and with it the
//! worker binary, its gRPC link and its turn loop; the rest moved here from
//! the `everruns-worker` crate so the server owns it outright.
// This module reaches core and the durable queue through these re-exports
// (`crate::worker_runtime::core`, `crate::worker_runtime::durable`, ...),
// never by crate name; see `scripts/lib/check-durable-isolation.sh`.
pub use everruns_core as core;
pub use everruns_core::{engine, host, mcp};
pub use everruns_durable as durable;
pub mod activities;
pub mod actor_lease_store;
pub mod adapters;
mod catalog_cli;
pub mod engine_sessions;
pub mod internal_commands;
pub mod leased_resource_cleanup;
pub mod mcp_elicitation_consent;
pub mod mcp_executor;
pub mod phase_reads;
pub mod platform;
mod reveal_storage;
pub mod runtime_host;
mod system_decisions;
pub mod task_driver;
pub mod turn_reads;
pub mod worker_adapters;
pub mod write_behind;

// Re-export LLM driver factory helpers
pub use adapters::{create_chat_driver, create_driver_registry};
pub use platform::{default_host_composition, default_host_composition_for_grade};
pub use system_decisions::{
    SystemDecisions, UTILITY_DECISION_DRIVER_ENV, UTILITY_DECISION_MODEL_ENV,
};

pub use actor_lease_store::{
    ACTOR_LEASE_LOST, ActorFence, ActorJournal, ActorLeaseLost, ActorLeaseStore, ActorRelease,
    ActorRenewal, LeasedActor, actor_lease_lost, is_actor_lease_lost,
};
pub use runtime_host::WorkerRuntimeHost;
pub use worker_adapters::{
    OrgAdapter, SessionAdapter, TurnContext as WorkerTurnContext, WorkerAdapters,
};

// Re-export OpenAI driver from the openai crate
pub use everruns_drivers::openai::OpenAIChatDriver;
