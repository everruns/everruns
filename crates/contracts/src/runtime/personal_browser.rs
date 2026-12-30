//! What travels between the control plane and a person's machine for the
//! `personal_browser` capability: one action out, its answer back.
//!
//! The machine runs `everruns browser`, which asks for a [`BrowserWork`],
//! performs it with the same code as the hosted `browser` tool
//! ([`crate::runtime::browser_use`]) and returns a [`BrowserAnswer`].

use crate::runtime::network_access::NetworkAccessList;
use crate::typed_id::SessionId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// One action for the person's machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserWork {
    pub call_id: Uuid,
    /// The conversation it comes from; element refs and the current tab are
    /// kept per conversation.
    pub session_id: SessionId,
    /// The agent, as the person knows it.
    #[serde(default)]
    pub agent: String,
    /// The `browser` tool's arguments.
    pub arguments: Value,
    /// The capability's settings: viewport and action budget.
    #[serde(default)]
    pub config: Value,
    /// Where the agent's owner lets it go; none adds no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_access: Option<NetworkAccessList>,
}

/// What came back.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BrowserAnswer {
    /// The action's result, or `null` with an `error`.
    #[serde(default)]
    pub result: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<BrowserImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserImage {
    pub base64: String,
    pub media_type: String,
}
