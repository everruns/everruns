//! Single integration-test binary for the "domain" CI shard.
//!
//! Each `tests/*.rs` file is its own binary, and every binary links the whole
//! `everruns-server` crate from scratch (see `knowledge/project/ci-build-time.md`):
//! most of the shard's wall-clock was compiling, not testing. Merging these
//! modules into one target pays that link cost once instead of once per file.
//!
//! Local A2A fixtures require `DEPLOYMENT_GRADE=dev` to permit loopback URLs.
//! Run with: `DEPLOYMENT_GRADE=dev cargo test -p everruns-server --test domain -- --test-threads=1`
//! Run one module: `DEPLOYMENT_GRADE=dev cargo test -p everruns-server --test domain <module>:: -- --test-threads=1`
//!
//! A handful of `tests/*.rs` files stay as their own binaries and are not
//! listed here: some install process-global state (a metrics recorder, an
//! env var) that only one process may touch, and others are already carved
//! out for unrelated reasons (a dedicated S3 job, strict-mode env mutation).
//! See the "Run domain integration tests" step in `.github/workflows/ci.yml`
//! for the current list.

// Nothing cancels a test mid-`BEGIN`; see the root clippy.toml.
#![allow(clippy::disallowed_methods)]

#[path = "../test_harness.rs"]
mod test_harness;

mod ag_ui_capabilities_test;
mod ag_ui_integration_test;
mod ag_ui_interrupts_test;
mod agent_api_channel_test;
mod agent_api_end_user_test;
mod agent_api_retry_cors_test;
mod agent_api_spend_members_test;
mod agent_trigger_invocation_integration_test;
mod agent_versions_retirement_migration_test;
mod api_endpoint_check_migration_test;
mod api_endpoint_conversion_test;
mod applications_test;
mod auth_integration_test;
mod automated_coordination_test;
mod change_history_test;
mod channel_a2a_ask_user_test;
mod channel_a2a_http_json_test;
mod channel_a2a_integration_test;
mod channel_a2a_pact_delegated_send_test;
mod channel_a2a_pact_delegation_test;
mod channel_a2a_pact_test;
mod channel_a2a_protocol_test;
mod channel_a2a_reactions_test;
mod channel_coordination_test;
mod channel_invocation_integration_test;
mod channel_poppy_test;
mod channel_rename_test;
mod cli_auth_no_org_test;
mod cli_auth_test;
mod client_side_tools_test;
mod command_dispatch_test;
mod command_policy_enforcement_test;
mod command_transaction_test;
mod concurrent_session_create_test;
mod db_pool_isolation_test;
mod dev_grade;
mod ergo_catalog_test;
mod evals_experiments_test;
mod evals_integration_test;
mod evals_multistep_test;
mod evals_trials_test;
mod fcp_integration_test;
mod github_person_installs_migration_test;
mod guardrails_integration_test;
mod llm_model_default_test;
mod mcp_acts_as_grpc_test;
mod mcp_apps_test;
mod mcp_browser_page_test;
mod mcp_connected_clients_test;
mod mcp_endpoint_test;
mod mcp_event_triggers_test;
mod mcp_events_conformance_test;
mod mcp_events_test;
mod mcp_files_test;
mod mcp_oauth_user_switch_test;
mod mcp_tasks_interop_test;
mod mcp_tool_labels_test;
mod migration_baseline_test;
mod migration_history_test;
mod models_listed_spelling_migration_test;
mod narrow_pat_cleanup_migration_test;
mod oauth_grants_migration_test;
mod observers_integration_test;
mod openapi_coverage_test;
mod openapi_descriptions_test;
mod openapi_sdk_metadata_test;
mod org_creation_test;
mod org_invitations_test;
mod org_isolation_test;
mod org_lifecycle_test;
mod pat_scope_coverage_test;
mod platform_command_line_test;
mod platform_compatibility_test;
mod poppy_agent_test;
mod schedule_integration_test;
mod service_mcp_oauth_lifecycle_test;
mod session_git_integration_test;
mod session_tab_counts_integration_test;
mod session_workspace_attach_test;
mod skills_integration_test;
mod stale_models_repair_migration_test;
mod subagent_spawn_handles_test;
mod thread_binding_ambiguity_migration_test;
mod trigger_budget_subject_test;
mod webhook_trigger_migration_test;
mod work_chat_mcp_test;
mod work_chat_test;
mod workspace_files_integration_test;

mod virtual_users_migration_test;

mod virtual_users_api_test;

mod slack_install_integration_test;

mod health_issues_test;

mod agent_packages_test;

mod user_mcp_servers_from_grants_migration_test;

mod retired_apps_removal_test;
