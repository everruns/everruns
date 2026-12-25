//! Shards: in-memory, Raft-replicated session authorities for Everruns
//! Engine (data plane v2). Ported from funout `0a0c0ec`.
//!
//! A fleet is made of shards. A shard is a few nodes running one Raft group;
//! each session lives in exactly one shard as part of its replicated state
//! machine ([`state::ShardState`]): the session's canonical Everruns event
//! log, its inbox and the claim naming the executor of its current turn. The
//! Raft log is the write-ahead log ([`wal::Wal`]); snapshots bound it.
//!
//! Each shard is an Everruns Engine hosting profile ([`hosting::RaftHosting`]):
//! admission, execution epochs, receipts and commands are Raft commands
//! applied by [`authority`], and executors run Engine's own session driver
//! (`Engine::activate`), so every step's events are committed on a quorum
//! before the turn moves on, and a turn cut off anywhere resumes from the
//! journal on another node. Execution is separate from leadership: a leader
//! change does not stop in-flight model calls. A directory (the state of
//! shard 0) maps sessions to shards, so capacity grows by adding shards, and
//! sessions can move.
//!
//! Design: `knowledge/execution/data-plane-v2/design.md`.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod allowance;
pub mod api;
pub mod api_files;
pub mod api_session;
pub mod authority;
pub mod batch;
mod capability_files;
pub mod catchup;
pub mod cli;
pub mod cluster;
pub mod container;
pub mod control;
mod controller;
#[cfg(test)]
mod controller_fixture;
mod credential_resolver;
pub mod deleted_history;
pub mod detach;
pub mod dispatch;
pub mod dp;
mod event_buffer;
pub mod event_custody;
pub mod event_pages;
mod event_previews;
pub mod exec_api;
pub mod executor;
pub(crate) mod feed_hold;
mod feed_replay_api;
pub mod files;
pub mod fsd;
pub mod gateway;
pub mod gateway_dp;
pub mod gateway_fs;
pub mod gateway_input;
pub mod gateway_reads;
pub mod gateway_sse;
mod gateway_storage;
mod gateway_storage_batch;
pub mod gateway_v1;
mod gateway_wait;
pub mod gateway_work;
pub mod group;
pub mod heap;
pub mod host;
pub mod hosting;
pub mod inspect;
pub mod install;
pub mod install_auth;
pub mod install_stream;
pub mod install_tls;
pub mod k8s;
pub mod lease_sweep;
pub mod linked;
pub mod lookups;
pub mod mcp;
mod mcp_files;
pub mod memory;
pub mod memwatch;
pub mod metrics;
pub mod moves;
pub mod namespace_sessions;
pub mod network;
pub mod node;
pub mod node_control;
mod node_health_transport;
mod node_restore;
pub mod org_token;
pub mod packs;
pub mod payload;
pub mod platform;
pub mod platform_store;
pub mod pressure;
pub mod prof;
pub mod prom;
pub mod prompt_packs;
pub mod prompt_parts;
pub mod protocol;
pub mod providers;
pub mod push;
mod read_cpu;
pub mod remote;
pub mod repack;
pub mod restore;
pub mod restore_points;
mod run_chat;
mod runtime_services;
pub mod sandbox;
pub mod sandbox_mount;
pub mod scoped_records;
pub mod secret_sources;
pub mod secrets;
pub mod senders;
pub mod serve;
pub mod session_dto;
mod session_fork;
mod session_fork_source;
mod session_lifecycle;
pub mod session_record;
pub mod session_records;
pub mod session_storage;
mod shard_http;
pub mod ship;
mod single_node;
pub mod sm;
mod snapshot_file;
pub mod spend_index;
pub mod sqldb;
pub mod state;
pub mod state_memory;
pub mod store;
pub mod store_check;
mod store_throttle;
pub mod stream;
pub mod subagents;
pub mod tasks;
pub mod tenants;
pub mod thread_turns;
pub mod trace_index;
pub mod turn_mcp;
pub mod types;
pub mod wal;
#[cfg(feature = "store-faults")]
mod wal_faults;

pub use host::{Host, StandardHost};

#[cfg(test)]
mod runtime_claim_tests;

pub mod capability_catalog;

mod runtime_conversation;
mod runtime_queries;

mod runtime_authority;

mod mutable_projection;

mod node_mutable_projection;

mod mutable_catalog;

mod schedule_inventory;
pub mod schedule_quota;
mod schedule_quota_api;
mod schedule_quota_client;
mod schedule_quota_session;

mod node_schedule_quota;

mod mutable_recovery;
mod mutable_recovery_api;
