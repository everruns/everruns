//! Consolidated integration tests for `everruns-agentd-testkit`.
//!
//! Pure tests that do not mutate process-wide environment variables or rewrite
//! checked-in snapshots live here so `everruns-agentd-testkit` links once
//! instead of once per file. `qualification.rs` stays top-level for the custody
//! artifact extractor, `control_plane.rs` and `executors.rs` stay top-level for
//! `verifiers/agents-{1m,75k}/checks/fleettests.py`, and `capabilities.rs`,
//! `wiring.rs`, `durability.rs`, `stream.rs`, `detached.rs`, `recovery.rs`, and
//! `protocol_auto_finalize.rs` (process-global `FINALIZE_AFTER` `OnceLock`)
//! remain separate binaries.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

#[path = "../support/mod.rs"]
mod support;

mod allowance;
mod attachments;
mod big_session;
mod definitions;
mod edge;
mod fsd_mount;
mod inspect;
mod install;
mod integrations;
mod latency;
mod lookups;
mod mcp;
mod message_metadata;
mod mix;
mod mutable_projection;
mod org_admin;
mod protocol_upgrade;
mod providers;
mod sandbox_memory;
mod sandboxes;
mod schedule_quota;
mod schedule_quota_recovery;
mod schedules;
mod session_reads;
mod shapes;
mod subagents;
mod workspace_lists;
