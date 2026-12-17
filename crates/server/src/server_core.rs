// Everruns control plane, below the HTTP API: storage, domains, auth,
// channels, workers and background jobs.
//
// Decision (2026-12-17): `everruns-server` was one 560k-line crate; rustc
// compiles a crate as one unit, so its build needed ~13.6 GiB and any edit
// rebuilt all of it. This crate is everything the HTTP API (`api`,
// `app_builder`, `openapi`, `all_in_one`) builds on; `everruns-server`
// re-exports it at its root, so `everruns_server::domains::..` and
// `crate::domains::..` paths in the API keep working. Nothing here may name
// those modules. Its files stay under crates/server/src so history and
// in-flight work keep their paths.
// Decision: `result_large_err` allowed crate-wide — ErrorResponse carries the
//   full RFC 9457 Problem Details payload (title/detail/code/allowed_actions/...)
//   and is only ever moved once per request, so the lint's stack-size concern
//   doesn't reflect real overhead.
#![allow(clippy::result_large_err)]
// Decision: without the `openapi` feature the schema derives and
//   `#[utoipa::path]` operations expand to nothing (`openapi/mod.rs`), so a
//   type or import only the document names looks unused. The lint lane builds
//   with `openapi`, where both lints still apply.
#![cfg_attr(not(feature = "openapi"), allow(unused_imports, dead_code))]

// Shared low-level security primitives (constant-time comparison, etc.)
pub mod security;

// Deterministic credential-format detection for text a person typed.
pub mod credential_shape;

// HTTP response helpers shared by every route: errors, hypermedia links, lists.
pub mod api_common;

// Layer-neutral shared DTOs (error body, list wrapper, pagination).
pub mod common_dto;

// HTTP middleware (request ID, etc.)
pub mod middleware;
pub mod platform_compat;

// Authentication module
pub mod auth;
pub use auth::{AuthBackend, BuiltinAuthBackend};

// Shared application errors
pub mod errors;

// Domain modules (feature-oriented: commands + queries + types)
pub mod domains;

// Persistence/API entities belong to the control plane.
pub mod records;

// Services layer
pub mod services;
pub use services::CapabilityService;
pub use services::EventService;

// Storage layer
pub mod storage;

pub mod oauth_client;
pub mod openapi_document;
pub mod platform;
pub use platform::{
    oss_built_in_harnesses, oss_connector_registry, oss_host_composition,
    oss_host_composition_for_grade,
};
pub mod harness_chain;
pub mod harnesses;

pub mod execution_metadata;
pub mod injected;
pub mod kernel_imports;
pub mod knowledge_store;

// ATIF trajectory interchange (knowledge/evaluation/atif-adoption.md)
pub mod atif;
pub use worker_link::direct_worker_adapters::DirectWorkerAdapters;
pub mod max_iterations;
pub mod metrics_names;
pub mod resource_links;

// Push delivery: event fan-out and task/event/notification broadcasters
pub mod live_updates;
pub use live_updates::event_delivery::EventDelivery;
pub use live_updates::notification_notifications::NotificationNotificationBroadcaster;
pub use live_updates::task_notifications::{TaskBroadcaster, TaskNotificationBroadcaster};

// Server<->worker link: the custom worker listener and the in-process adapters
pub mod worker_link;

// What was the v1 worker crate: the `WorkerAdapters` contract, its runtime
// host, the internal commands and the control plane activity bodies the
// cluster job pool runs (folded in after data plane v1 retired, 2026-12-10).
pub mod worker_runtime;

// Event listeners with no single owning domain: run summaries, turn latency,
// coordination thread turns
pub mod listeners;

// Background sweeps, retention/GC jobs, durable reaping, task supervision
pub mod background;

// Startup and bootstrap: storage bring-up, seeding, org initialization
pub mod setup;
// kept for saas; remove after adoption
pub use setup::org_init;

pub mod platform_chat_agent;

// Guided agent templates (agent examples with a setup path)
pub mod agent_templates;

// Server-owned session-scoped SQLite implementation.
pub mod session_sqldb;

// The server's turn requests on the `TurnBackend` entry point
pub mod turns;

// `--health-check` probe for distroless container healthchecks
pub mod health_probe;

// Server configuration and router helpers
pub mod server;

// Graceful drain on SIGTERM: linger, close SSE, finish requests, stop gRPC
pub mod shutdown;
pub use server::ServerConfig;

// Valkey (Redis-compatible) client for distributed rate limiting
pub mod valkey;

// Per-agent GitHub Apps: manifest creation, installation, token minting
pub mod github_apps;
pub mod github_installation_token;
pub mod github_user_token;

// Channel-specific plumbing (Slack: delivery, actions, events, install)
pub mod channels;

// Response security headers (CSP per surface), applied by the app builder.
pub mod security_headers;

#[cfg(test)]
mod docs_catalog;

pub use setup::org_init::{
    OrgInitContext, OrgInitializer, OrgInitializerError, run_org_initializers,
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    #[test]
    fn migration_versions_are_unique() {
        let migrations_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../server/migrations");
        let mut files_by_version: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for entry in fs::read_dir(&migrations_dir).expect("Failed to read migrations directory") {
            let path = entry.expect("Failed to read migration entry").path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("sql") {
                continue;
            }

            let file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .expect("Migration file name must be valid UTF-8")
                .to_string();

            let (version, _) = file_name
                .split_once('_')
                .expect("Migration file names must start with '<version>_'");

            files_by_version
                .entry(version.to_string())
                .or_default()
                .push(file_name);
        }

        let duplicates: Vec<String> = files_by_version
            .into_iter()
            .filter_map(|(version, mut files)| {
                if files.len() <= 1 {
                    return None;
                }

                files.sort();
                Some(format!("{version}: {}", files.join(", ")))
            })
            .collect();

        assert!(
            duplicates.is_empty(),
            "Migration versions must be unique. Duplicates:\n{}",
            duplicates.join("\n")
        );
    }
}
