//! Raft type configuration for a shard.

/// A node within a shard.
pub type NodeId = u64;

openraft::declare_raft_types!(
    /// A shard's Raft types: commands in, responses out, JSON snapshots.
    pub TypeConfig:
        D = crate::state::Command,
        R = crate::state::Response,
        NodeId = NodeId,
        Node = openraft::BasicNode,
        Entry = openraft::Entry<TypeConfig>,
        SnapshotData = tokio::fs::File,
        AsyncRuntime = openraft::TokioRuntime,
);

pub type Raft = openraft::Raft<TypeConfig>;
pub type Entry = openraft::Entry<TypeConfig>;
pub type LogId = openraft::LogId<NodeId>;
pub type Vote = openraft::Vote<NodeId>;
pub type StorageError = openraft::StorageError<NodeId>;
