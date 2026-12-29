//! Consolidated offline integration tests for `everruns`.
//!
//! `tls_startup.rs` (process-global crypto provider), `trybuild.rs`
//! (compile-fail harness), `hosted_sessions.rs` (`current_exe()` takeover
//! tests), `local/`, `backend_conformance/`, `host/`, and `facade/` stay
//! separate targets.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(all(feature = "anthropic", feature = "builtins"))]
mod anthropic_message_threads;
mod atif;
#[cfg(feature = "capabilities")]
mod brave_search_framework;
#[cfg(feature = "builtins")]
mod compaction_defaults;
mod dreaming;
#[cfg(feature = "github")]
mod github_framework;
mod hibernation;
mod idempotency;
#[cfg(feature = "anthropic")]
mod provider_batch;
#[cfg(all(feature = "mistral", feature = "fireworks", feature = "groq"))]
mod provider_batch_additional;
#[cfg(all(feature = "openai", feature = "gemini"))]
mod provider_batch_multi;
mod provider_setup;
mod service_parity;
mod session_replay;
#[cfg(feature = "typesafe")]
mod typesafe_framework;
