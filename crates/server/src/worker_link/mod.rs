//! The server's side of the worker link: the adapters the control plane's
//! own jobs run on, the platform command surfaces, and the listener for
//! customer-hosted workers. The trusted v1 worker link is gone (data plane
//! v1 retired 2026-12-10).

// The control plane's own `WorkerAdapters` (cluster jobs, session commands).
pub mod direct_worker_adapters;

// gRPC settings of the custom worker listener
pub mod grpc;

// Catalog-backed platform tools (MCP and the Platform capability) and the
// portable delegation projection runtime callers opt into.
pub mod platform_command_surface;
pub(crate) mod runtime_command_view;

pub(crate) mod consumer_delegation;

// Restricted customer-hosted execution, separate from the trusted worker link.
pub mod custom_workers;

/// The refusal a run with no person behind it gets for a command that acts
/// for a person. Agents read it as a tool error (`AgentLoopError::Refused`),
/// so it says what happened in their terms and nothing internal.
pub(crate) const NO_PERSON_REFUSAL: &str = "This run has no person behind it (a schedule, \
     webhook or event started it), so it cannot use commands that act for a person. Do the \
     work without this command, or tell the person who set up this run that it needs it.";
