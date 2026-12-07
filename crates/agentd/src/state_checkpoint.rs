//! A context compaction checkpoint replicated with its session.

use serde::{Deserialize, Serialize};

/// Replacement model input for the history up to `source_sequence`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Checkpoint {
    pub id: uuid::Uuid,
    pub source_sequence: i64,
    pub provider_type: String,
    pub model: String,
    pub format_version: u32,
    pub payload: everruns_core::CompactionCheckpointPayload,
}
