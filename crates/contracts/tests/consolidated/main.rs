//! Consolidated integration tests for `everruns-contracts`.
//!
//! `tls_startup.rs` (process-global crypto provider install) and
//! `provider_proxy.rs` (`current_exe()` probe) stay as separate binaries.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(feature = "http")]
mod batch_codecs;

#[cfg(feature = "http")]
mod embedder_surface_wire;

mod env_declaration_contract;

mod ergo_profiles;

mod model_profiles_enumeration;

#[cfg(feature = "http")]
mod model_refusal_wire;

#[cfg(feature = "http")]
mod openai_computer_wire;

#[cfg(feature = "http")]
mod openai_hosted_tools_wire;

#[cfg(feature = "http")]
mod openai_protocol_wire;

#[cfg(feature = "http")]
mod openai_reconnect_wire;

#[cfg(feature = "http")]
mod openai_stream_contract_wire;

#[cfg(feature = "http")]
mod openresponses_background_wire;

#[cfg(feature = "http")]
mod openresponses_protocol_wire;

#[cfg(feature = "http")]
mod prompt_cache_retention;

#[cfg(feature = "http")]
mod provider_request_id;

#[cfg(feature = "http")]
mod structured_output_wire;
