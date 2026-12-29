//! Consolidated offline integration tests for `everruns-cli`.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod auth_integration_test;
#[cfg(target_os = "linux")]
mod k8s_unreachable_cluster_test;
mod pat_scope_integration_test;
