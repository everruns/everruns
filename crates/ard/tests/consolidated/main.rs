//! Consolidated offline integration tests for `everruns-ard`.
//!
//! `live_api_test.rs` stays separate behind `--features ard-live-tests`.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod plugin_registration;
mod tool_integration;
