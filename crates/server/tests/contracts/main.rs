//! Single integration-test binary for the `TestServer` contract
//! suites that ride along with `--lib` in the server CI shard.
//!
//! Each `tests/*.rs` file is its own binary, and every binary links the whole
//! `everruns-server` crate from scratch (see `knowledge/project/ci-build-time.md`).
//! These suites use isolated test databases and run in parallel (no
//! `--test-threads=1`), so they are merged into one target and run alongside
//! the crate's unit tests in the same `cargo test` invocation.
//!
//! Run with: `cargo test -p everruns-server --lib --test contracts`
//! Run one module: `cargo test -p everruns-server --lib --test contracts <module>::`

#[path = "../support/test_harness.rs"]
mod test_harness;

mod data_plane_credentials_test;
mod injected_endpoint_test;
mod mcp_form_elicitation_test;
mod mcp_url_consent_test;
mod mcp_url_elicitation_test;
mod public_message_metadata_test;
mod question_answers_test;
mod session_schedules_policy_test;
mod session_storage_policy_test;
mod sse_replay_test;
mod tool_approvals_test;

mod database_isolation_test;
