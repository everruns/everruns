// Storage layer for Everruns server (control plane)
// Decision: Support both PostgreSQL (production) and in-memory (dev mode)
//
// Layout:
// - `repositories/`: PostgreSQL repositories (`impl Database`); an entity's
//   rows sit beside its repository in `repositories/<entity>/rows.rs` and are
//   re-exported here as `crate::storage::*`.
// - `models`: re-exports kept for saas only.
// - `runtime/`: adapters implementing the runtime's store and registry traits
//   (agents, harnesses, sessions, messages, providers, files, tasks, ...).

pub mod a2a_push_configs;
pub mod agent_avatars;
pub mod agent_trigger_deliveries;
pub mod agent_trigger_mcp_subscriptions;
mod agent_views;
pub mod backend;
pub mod blob_store;
pub mod command_idempotency;
pub mod connection_resolver;
pub(crate) mod embedded_postgres;
pub mod encryption;
pub mod encryption_rotation;
pub mod entity_changes;
mod health_issues;
mod ingress;
pub mod managed_dispatch;
pub mod manager_context;
pub use health_issues::*;
pub mod mcp_catalog;
pub mod mcp_event_subscriptions;
pub mod mcp_tool_cache;
mod message_history_timing;
mod system_decisions;
// Server storage updates share durable's `UpdateField`: the server already
// depends on `everruns-durable` and passes these fields to its schedule store.
pub use everruns_durable::UpdateField;
pub mod agentid;
pub mod background_limits;
pub mod background_work;
pub mod behavior_detectors;
pub mod costs;
pub mod eval_proposals;
pub mod finding_actions;
pub mod finding_fixes;
pub mod finding_investigations;
pub mod observer_monitoring;
pub mod org_egress_allowlist;
pub mod org_slack_connections;
pub mod org_tool_approval;
pub mod org_web_search;
pub mod pact_delegation;
pub mod password;
pub mod poppy;
pub mod poppy_agent;
pub mod repositories;
pub mod repository;
pub mod runtime;
pub mod runtime_identity;
pub mod session_classifications;
mod session_turn_claim;
pub use session_turn_claim::*;
pub mod test_database;
pub mod transaction;

#[cfg(test)]
mod backend_tests;
#[cfg(test)]
mod event_tests;
#[cfg(test)]
pub(crate) mod query_budget;
#[cfg(test)]
mod sql_columns_tests;

pub use a2a_push_configs::*;
pub use agent_avatars::*;
pub use backend::StorageBackend;
pub use backend::{
    CONFIG_ROWS_CHANNEL, ConfigRowCache, ConfigRowChange, ORG_FEATURE_FLAGS_CHANNEL,
    OrgFeatureFlagCache,
};
pub use connection_resolver::{
    DataPlaneGrant, DbConnectionResolver, GitHubAppTokenMinter, GrantHealth, NoopConnectionResolver,
};
pub use encryption::{
    ENCRYPTED_COLUMNS, EncryptedColumn, EncryptedPayload, EncryptionService,
    generate_encryption_key,
};
pub use ingress::{
    AgentChannelSummaryRow, CreateAgentChannelRow, IngressChannelRow, UpdateAgentChannelRow,
};
pub use mcp_catalog::*;
pub use mcp_event_subscriptions::*;
pub use mcp_tool_cache::*;
pub use org_slack_connections::*;
pub use repositories::*;
pub use repository::*;
pub use runtime::agent::{DbAgentStore, create_db_agent_store};
pub use runtime::compaction_checkpoint::DbCompactionCheckpointStore;
pub use runtime::durable_tool_results::PgDurableToolResultStore;
pub use runtime::harness::{DbHarnessStore, create_db_harness_store};
pub use runtime::leased_resource::{
    DbLeasedResourceStore, row_to_domain as leased_resource_row_to_domain,
};
pub use runtime::message::{DbMessageRetriever, create_db_message_retriever};
pub use runtime::native_async::PgNativeAsyncStore;
pub use runtime::partial_stream::PgPartialStreamStore;
pub use runtime::provider::{DbProviderStore, create_db_provider_store};
pub use runtime::sandbox_checkpoint::{PgSandboxCheckpointStore, PrimarySandboxRecord};
pub use runtime::session::{DbSessionStore, create_db_session_store};
pub use runtime::session_file::{DbSessionFileStore, create_db_session_file_store};
pub use runtime::session_resource::DbSessionResourceRegistry;
pub use runtime::session_schedule::DbSessionScheduleStore;
pub use runtime::session_storage::{
    DbSessionStorageStore, create_db_session_storage_store,
    create_db_session_storage_store_without_encryption,
};
pub use runtime::session_task::DbSessionTaskRegistry;
pub use runtime::subagent_spawn_handles::PgSubagentSpawnStore;
pub use system_decisions::SystemDecisions;

pub mod trace_exports;
