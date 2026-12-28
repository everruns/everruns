//! Runtime integration modules in the facade's single `host` test binary.
//!
//! Combining these modules with MCP, policy, and dependency-direction tests
//! pays the host link cost once (see `knowledge/project/ci-build-time.md`).
//!
//! Run with: `cargo test -p everruns --features bashkit,host-shell --test host -- --test-threads=1`
//! Run one module: `cargo test -p everruns --features bashkit,host-shell --test host integration::<module>:: -- --test-threads=1`

mod active_worker_recovery_test;
mod compaction_test;
mod custom_loop_test;
mod durable_ask_user_pause_test;
mod engine_planned_turn_test;
mod event_log_contract;
mod execution_contract_guard;
mod file_store_grep_conformance_test;
mod filesystem_narration_paths_test;
mod in_process_runtime_test;
mod mid_turn_wake_test;
mod model_change_event_test;
mod model_visible_path_identity_test;
#[cfg(feature = "openai")]
mod native_async_http;
mod pre_tool_policy_recheck_test;
mod progress_guard_evidence_test;
mod resolved_snapshot_test;
mod runtime_artifact_store_test;
mod runtime_host_test;
#[cfg(feature = "openrouter")]
mod summary_policy_wire;
mod tool_scheduler_e2e_test;
mod turn_loop_test;
mod turn_recovery_test;
mod usage_limit_auto_continue_test;
mod wake_check_test;
mod workspace_paths_conformance_test;
