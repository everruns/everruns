//! The seed topology: which nodes formed which shard at start, and which
//! shard holds the directory.
//!
//! Decision: the file only seeds. After start, a shard's nodes are its Raft
//! membership and the fleet's shards are the directory's shard registry (see
//! `Gateway::topology`), so nodes and shards are added without editing it.

pub mod catchup;
pub mod control;
pub(crate) mod controller;
#[cfg(test)]
pub(crate) mod controller_fixture;
pub mod network;
pub mod node;
pub mod node_control;
pub(crate) mod node_health_transport;
pub(crate) mod node_mutable_projection;
pub(crate) mod node_restore;
pub(crate) mod node_schedule_quota;
pub mod protocol;
pub mod remote;
pub mod types;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::state::ShardId;
use crate::types::NodeId;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Topology {
    /// The shard whose state machine holds the directory.
    #[serde(default)]
    pub directory_shard: ShardId,
    /// shard -> node -> `host:port`.
    pub shards: BTreeMap<ShardId, BTreeMap<NodeId, String>>,
}

impl Topology {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        Ok(serde_json::from_slice(&std::fs::read(path)?)?)
    }

    pub fn nodes(&self, shard: ShardId) -> Vec<String> {
        self.shards
            .get(&shard)
            .map(|nodes| nodes.values().cloned().collect())
            .unwrap_or_default()
    }
}

/// Split fleets reload operator edits. An embedded node owns its listener
/// for the process lifetime and writes a file only for recovery tools.
/// Both seeds still have the live registry overlaid by the gateway.
#[derive(Debug, Clone)]
pub enum TopologySource {
    File(PathBuf),
    Fixed(Topology),
}

impl TopologySource {
    pub fn read(&self) -> anyhow::Result<Topology> {
        match self {
            Self::File(path) => Topology::load(path),
            Self::Fixed(seed) => Ok(seed.clone()),
        }
    }
}
