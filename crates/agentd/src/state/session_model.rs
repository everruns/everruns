//! Replicated session data; behavioral rules stay in the state modules.

use super::*;

/// One session: its canonical log, inbox and current turn.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionState {
    #[serde(
        default,
        skip_serializing_if = "crate::session_record::SessionRecord::is_empty"
    )]
    pub record: crate::session_record::SessionRecord,
    /// The agent's name, from its definition (for metrics and listings).
    pub agent: String,
    /// The agent this session runs: an Everruns agent package manifest,
    /// exactly as the client sent it. Every turn rebuilds the agent from it,
    /// so the runtime knows no agents of its own.
    ///
    /// Sessions of the same agent share one copy in memory (see
    /// [`definitions`]), and a snapshot stores each definition once.
    #[serde(default, with = "definitions")]
    pub definition: std::sync::Arc<serde_json::Value>,
    /// In a snapshot: the key of `definition` in [`ShardState::definitions`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition_ref: Option<String>,
    /// The definition the session runs from its next turn
    /// ([`Command::Redefine`]), until a claim takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_definition: Option<serde_json::Value>,
    pub created_ms: i64,
    /// Events `1..=offloaded` are only in the object store; `events` holds
    /// the rest, in order. A replica unloads an idle session by flushing its
    /// events to segments and raising this; it never changes the history.
    #[serde(default)]
    pub offloaded: i32,
    /// The session's segments in the object store, contiguous from
    /// sequence 1. Replicated: only the leader writes segments, and records
    /// each with a `Stored` command, so the shard keeps one copy.
    #[serde(default)]
    pub segments: Vec<crate::store::SegRef>,
    pub events: Vec<Event>,
    /// What Engine's hosting contract asks the shard to own for the session:
    /// binding, admission, epoch, receipts, values (see `authority`).
    #[serde(default)]
    pub authority: crate::authority::SharedAuthority,
    pub placement: Placement,
    /// The tenant this session's spend is billed to (`None`: unmetered).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant: Option<String>,
    /// Placement generation of this copy. It only grows: every move takes
    /// the next one, an abandoned move the one after.
    #[serde(default)]
    pub generation: u64,
    /// The shard this session is being moved to, while frozen for a move.
    #[serde(default)]
    pub moving_to: Option<ShardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revert_pending: Option<u64>,
    /// Sequence of the latest `turn.started` event (0: none yet). A turn
    /// resumes from the log after it, so an executor reads every event from
    /// here on and only the messages before (see `Shared::context`).
    #[serde(default)]
    pub turn_start: i32,
    /// The latest compaction checkpoint per provider, model and format.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkpoints: Vec<Checkpoint>,
    /// The session's workspace (see `files`).
    #[serde(default, skip_serializing_if = "crate::files::Files::is_empty")]
    pub files: crate::files::Files,
    /// The session's schedules (`platform.rs`).
    #[serde(default, skip_serializing_if = "crate::platform::Platform::is_empty")]
    pub platform: crate::platform::Platform,
    /// The session's SQL databases (see `sqldb`).
    #[serde(default, skip_serializing_if = "crate::sqldb::Databases::is_empty")]
    pub sqldb: crate::sqldb::Databases,
    /// Closed to messages while a moved v1 session is imported into it
    /// ([`Command::Importing`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub importing: bool,
    /// The session's history branch: 0 until a restore takes it back to an
    /// earlier point, then a newer number no earlier branch of it used
    /// (`new_branch`). The segments it writes carry it (`store::SegRef`).
    #[serde(default, skip_serializing_if = "branch::is_zero")]
    pub branch: u64,
    /// The labels it was created with ([`Command::Assign`]); copied onto
    /// every feed record about it, so agentd's stream filters on them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    /// Some event holds a payload by reference (`payload.rs`): readers
    /// that hand events out resolve them. Never unset.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blobs: bool,
    /// A causal counter copied across moves, never a local Raft index.
    #[serde(default, skip_serializing_if = "revision_is_zero")]
    pub mutation_revision: u64,
    /// Sticky protocol4 CP opt-in. Legacy peers never enable it implicitly.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mutable_projection: bool,
    #[serde(default, skip_serializing_if = "revision_is_zero")]
    pub mutable_baseline_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mutable_catalog_size: Option<MutableCatalogSize>,
    /// Last committed session mutation, for consistent bounded fork reads.
    /// Emitted only after protocol four is finalized.
    #[serde(default, skip_serializing_if = "revision_is_zero")]
    pub state_revision: u64,
}

fn revision_is_zero(value: &u64) -> bool {
    *value == 0
}

impl SessionState {
    pub fn next_mutation_revision(&self) -> Option<u64> {
        self.mutation_revision.checked_add(1)
    }
    pub fn advance_mutation_revision(&mut self) -> Option<u64> {
        self.mutation_revision = self.next_mutation_revision()?;
        Some(self.mutation_revision)
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct MutableCatalogSize {
    pub catalog_bytes: usize,
    pub notice_bytes: usize,
}
