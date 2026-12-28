#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
mod atif;
mod focused_execution_contracts;
mod no_composition_root;
mod no_platform_dependency;
mod no_platform_store_symbol;
mod tool_calling_test;

#[cfg(feature = "ag-ui")]
mod ag_ui;
#[cfg(feature = "builtins")]
mod builtins;
#[cfg(feature = "engine")]
mod engine;
#[cfg(feature = "mcp")]
mod mcp;

#[cfg(feature = "host")]
mod host;
