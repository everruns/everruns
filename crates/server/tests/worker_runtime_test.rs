#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! The control plane runtime's pure contracts: driver declarations, engine
//! execution conformance and resolved-turn parity. One test binary for what
//! were the v1 worker crate's four (each extra binary costs a link pass).

#[path = "worker_runtime/driver_capability_declarations.rs"]
mod driver_capability_declarations;
#[path = "worker_runtime/driver_env_declarations.rs"]
mod driver_env_declarations;
#[path = "worker_runtime/execution_conformance.rs"]
mod execution_conformance;
#[path = "worker_runtime/resolved_turn_parity_test.rs"]
mod resolved_turn_parity_test;
