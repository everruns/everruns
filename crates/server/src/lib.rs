// Everruns Control Plane Library
// Decision: Shared library for binaries (API server, CLI tools)
// Decision: Pluggable auth backend for SaaS wrapper repos
// Decision: App builder pattern (ServerAppBuilder) for composable server configurations
// Decision (2026-12-17): the HTTP API builds on `everruns-server-core`
//   (`server_core.rs`: storage, domains, auth, channels, workers), split out
//   so neither crate needs the old single crate's compile memory and an API
//   edit rebuilds only this one. Its modules are re-exported here, so
//   `crate::domains::..` here and `everruns_server::..` paths outside work
//   unchanged.
#![allow(clippy::result_large_err)]
// Decision: without the `openapi` feature the schema derives and
//   `#[utoipa::path]` operations expand to nothing (`openapi/mod.rs`), so a
//   type or import only the document names looks unused. The lint lane builds
//   with `openapi`, where both lints still apply.
#![cfg_attr(not(feature = "openapi"), allow(unused_imports, dead_code))]

pub use everruns_server_core::*;

// Everruns in one process (`everruns-server all-in-one`).
pub mod all_in_one;

// API routes and types (shared for OpenAPI generation)
pub mod api;

// OpenAPI spec generation
pub mod openapi;

// App builder for composable server configurations
pub mod app_builder;

pub use app_builder::{ServerAppBuilder, ServerContext};

// Org creation policy extension point (EVE-607) — wrappers gate org creation
// before any DB write without forking the OSS handler. See `knowledge/foundations/embedding.md`.
pub use api::organizations::{OrgCreateContext, OrgCreatePolicy, OrgCreateRejection};
