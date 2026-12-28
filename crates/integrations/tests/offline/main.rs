//! Consolidated offline integration tests for `everruns-integrations`.
//!
//! Pure in-process, mock-server, registration, and narration suites live here
//! so a full offline run links `everruns-integrations` once instead of once
//! per file. Live tests and `std::env::set_var`-mutating files stay as their
//! own separate integration binaries.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

#[cfg(feature = "kubernetes-sandbox")]
#[path = "../common/mod.rs"]
mod common;

#[cfg(feature = "kubernetes-sandbox")]
#[path = "../mock_kubernetes/mod.rs"]
mod mock_kubernetes;

#[cfg(feature = "bashkit")]
mod bashkit_cpython;

#[cfg(feature = "brave-search-hosted")]
mod brave_search_plugin_registration;

#[cfg(feature = "browserless")]
mod browserless_plugin_registration;

#[cfg(all(feature = "daytona", feature = "daytona-test-util"))]
mod daytona_api_call_labels_and_tracking;

#[cfg(all(feature = "daytona", feature = "daytona-test-util"))]
mod daytona_plugin_registration;

#[cfg(all(feature = "daytona", feature = "daytona-test-util"))]
mod daytona_session_sandbox_provider;

#[cfg(all(feature = "daytona", feature = "daytona-test-util"))]
mod daytona_tool_integration;

#[cfg(all(feature = "daytona", feature = "daytona-test-util"))]
mod daytona_tool_narration;

#[cfg(feature = "duckduckgo")]
mod duckduckgo_plugin_registration;

#[cfg(feature = "github")]
mod github_plugin_registration;

#[cfg(feature = "github")]
mod github_tool_narration;

#[cfg(feature = "kubernetes-sandbox")]
mod kubernetes_sandbox;

#[cfg(feature = "parallel")]
mod parallel_plugin_registration;

#[cfg(all(unix, feature = "sandbox-guest"))]
mod sandbox_guest;

#[cfg(feature = "typesafe")]
mod typesafe_classifier;

#[cfg(feature = "typesafe")]
mod typesafe_client;

#[cfg(feature = "typesafe-hosted")]
mod typesafe_plugin_registration;

#[cfg(feature = "typesafe-hosted")]
mod typesafe_tool_narration;
