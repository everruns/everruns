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

pub mod api;
mod capabilities;
pub mod cli;
pub mod cluster;
mod execution;
pub mod gateway;
pub mod install;
mod observability;
mod raft;
mod runtime;
mod security;
mod session;
pub mod state;
mod storage;
pub mod stream;

pub use runtime::host::{Host, StandardHost};

// Preserve the original module paths for embedders and the hosted adapter.
pub use api::exec_api;
pub use api::files as api_files;
pub use api::sessions as api_session;
pub use capabilities::capability_catalog;
pub use capabilities::container;
pub use capabilities::mcp;
pub use capabilities::providers;
pub use capabilities::sandbox;
pub use capabilities::sandbox_mount;
pub use capabilities::turn_mcp;
pub use cli::inspect;
pub use cli::k8s;
pub use cli::push;
pub use cluster::catchup;
pub use cluster::control;
pub use cluster::network;
pub use cluster::node;
pub use cluster::node_control;
pub use cluster::protocol;
pub use cluster::remote;
pub use cluster::types;
pub use execution::detach;
pub use execution::dispatch;
pub use execution::executor;
pub use execution::lease_sweep;
pub use execution::model_listing;
pub use execution::schedule_quota;
pub use execution::senders;
pub use execution::subagents;
pub use execution::tasks;
pub use execution::thread_turns;
pub use execution::triggers;
pub use gateway::data_plane as gateway_dp;
pub use gateway::fs as gateway_fs;
pub use gateway::input as gateway_input;
pub use gateway::reads as gateway_reads;
pub use gateway::sse as gateway_sse;
pub use gateway::v1 as gateway_v1;
pub use gateway::work as gateway_work;
pub use install::auth as install_auth;
pub use install::linked;
pub use install::namespace_sessions;
pub use install::serve;
pub use install::stream as install_stream;
pub use install::tls as install_tls;
pub use observability::heap;
pub use observability::memwatch;
pub use observability::metrics;
pub use observability::pressure;
pub use observability::prof;
pub use observability::prom;
pub use raft::allowance;
pub use raft::authority;
pub use raft::batch;
pub use raft::group;
pub use raft::moves;
pub use raft::sm;
pub use runtime::dp;
pub use runtime::host;
pub use runtime::hosting;
pub use runtime::platform;
pub use runtime::platform_store;
pub use security::lookups;
pub use security::org_token;
pub use security::secret_sources;
pub use security::secrets;
pub use session::deleted_history;
pub use session::dto as session_dto;
pub use session::files;
pub use session::fsd;
pub use session::memory;
pub use session::record as session_record;
pub use session::records as session_records;
pub use session::scoped_records;
pub use session::spend_index;
pub use session::sqldb;
pub use session::storage as session_storage;
pub use session::tenants;
pub use session::trace_index;
pub use state::memory_usage as state_memory;
pub use storage::packs;
pub use storage::payload;
pub use storage::prompt_packs;
pub use storage::prompt_parts;
pub use storage::repack;
pub use storage::replay_manifest;
pub use storage::restore;
pub use storage::restore_points;
pub use storage::ship;
pub use storage::store;
pub use storage::store_check;
pub use storage::wal;
pub use stream::event_custody;
pub use stream::event_pages;

/// Explicit native-local custody profile; never selected by legacy Store::open.
#[cfg(unix)]
pub use storage::custody::{
    ArchiveCadence, NativeActivation, NativeBackup, NativeBackupReader, NativeBackupReceipt,
    NativeHandoff, NativeIntentPhase, NativePrepared, NativePrimary, NativeRecovery, NativeSeeded,
    NativeStatus, StockMigrationReceipt, StockRecoveryReceipt,
};
