//! Operator-provided authority for delegation. Identity comes from the signed
//! session/turn context, never from a request field or an agent-selected URL.
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Result;
use crate::typed_id::{AgentId, HarnessId, MessageId, SessionId};

pub const AUTHORIZE_DETACHED_TOOL: &str = "authorize_detached_session";
pub const PREPARE_CHILD_TOOL: &str = "prepare_child_sandbox";

/// Exactly one child preparation. The authenticated parent is not body data.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepareChild {
    pub child_id: SessionId,
    pub harness_id: HarnessId,
    #[serde(default)]
    pub agent_id: Option<AgentId>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub detached: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachedAuthorization {
    pub budget_root_session_id: SessionId,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedChild {
    /// A validated sandbox capability entry, including sealed references only.
    pub sandbox: Option<Value>,
}

/// Semantic failures remain separate from transport/decoding errors.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum AuthorityReply<T> {
    Ok { value: T },
    Refused { message: String },
}

/// Two authority decisions, not an arbitrary operation/command transport.
#[async_trait]
pub trait RuntimeAuthority: Send + Sync {
    fn for_execution(&self, input: MessageId) -> Arc<dyn RuntimeAuthority>;
    async fn authorize_detached(&self, parent: SessionId) -> Result<DetachedAuthorization>;
    async fn prepare_child(
        &self,
        parent: SessionId,
        request: PrepareChild,
    ) -> Result<PreparedChild>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn child_requests_do_not_accept_identity_or_command_fields() {
        let valid = json!({"child_id":SessionId::new(),"harness_id":HarnessId::new()});
        assert!(serde_json::from_value::<PrepareChild>(valid.clone()).is_ok());
        for key in [
            "session_id",
            "parent",
            "org",
            "acting_user",
            "input_message_id",
            "operation",
            "url",
        ] {
            let mut forged = valid.clone();
            forged[key] = json!("untrusted");
            assert!(serde_json::from_value::<PrepareChild>(forged).is_err());
        }
    }
}
