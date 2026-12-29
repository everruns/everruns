//! Consolidated offline integration tests for `everruns-capabilities`.
//!
//! `capability_boundary.rs` stays separate because CI executes it under
//! `--features environment-capabilities,portable-builtins`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(feature = "environment-capabilities")]
mod background_execution_test;
mod citation_pipeline_test;
mod prompt_budget;
mod subagent_test;
