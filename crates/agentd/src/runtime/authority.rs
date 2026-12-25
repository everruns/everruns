//! Scoped runtime authority obtained only from the operator's catalog.
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::runtime::runtime_authority::{
    AUTHORIZE_DETACHED_TOOL, AuthorityReply, DetachedAuthorization, PREPARE_CHILD_TOOL,
    PrepareChild, PreparedChild, RuntimeAuthority,
};
use everruns_contracts::typed_id::{MessageId, SessionId};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::mcp::{Acting, ControllerServer};
use crate::providers::OrgMaterial;
use crate::turn_mcp::McpServiceHook;

#[derive(Clone)]
pub(crate) struct McpRuntimeAuthority {
    material: Weak<dyn OrgMaterial>,
    parent: SessionId,
    hook: McpServiceHook,
    input: Option<MessageId>,
}

impl McpRuntimeAuthority {
    pub(crate) fn for_session(
        material: Option<&Weak<dyn OrgMaterial>>,
        parent: SessionId,
    ) -> Option<Arc<dyn RuntimeAuthority>> {
        let material = material?.clone();
        let hook = material.upgrade()?.runtime_authority_hook()?;
        Some(Arc::new(Self {
            material,
            parent,
            hook,
            input: None,
        }))
    }

    fn scope(&self, parent: SessionId) -> Result<()> {
        if parent != self.parent {
            return Err(AgentLoopError::refused(
                "runtime authority is scoped to the current session",
            ));
        }
        Ok(())
    }

    async fn ask<T: DeserializeOwned>(&self, tool: &str, body: Value, acting: Acting) -> Result<T> {
        let server = ControllerServer::acting(
            Some(&self.material),
            self.parent,
            acting,
            self.hook.name(),
            self.hook.url(),
        )
        .ok_or_else(|| AgentLoopError::store("runtime authority has no signing material"))?;
        let text = tokio::time::timeout(Duration::from_secs(30), server.call_tool(tool, body))
            .await
            .map_err(|_| AgentLoopError::store("runtime authority timed out"))?
            .map_err(|error| AgentLoopError::store(format!("runtime authority failed: {error}")))?;
        if text.len() > 1024 * 1024 {
            return Err(AgentLoopError::store(
                "runtime authority answer exceeds its byte limit",
            ));
        }
        match serde_json::from_str::<AuthorityReply<T>>(&text)
            .map_err(|_| AgentLoopError::store("runtime authority answer did not parse"))?
        {
            AuthorityReply::Ok { value } => Ok(value),
            AuthorityReply::Refused { message } => Err(AgentLoopError::refused(message)),
        }
    }
}

#[async_trait]
impl RuntimeAuthority for McpRuntimeAuthority {
    fn for_execution(&self, input: MessageId) -> Arc<dyn RuntimeAuthority> {
        Arc::new(Self {
            input: Some(input),
            ..self.clone()
        })
    }

    async fn authorize_detached(&self, parent: SessionId) -> Result<DetachedAuthorization> {
        self.scope(parent)?;
        let input = self.input.ok_or_else(|| AgentLoopError::refused(
            "This run has no person behind it (a schedule, a trigger or a channel message), so it cannot start a detached session.",
        ))?;
        self.ask(
            AUTHORIZE_DETACHED_TOOL,
            serde_json::json!({}),
            Acting::Message(input),
        )
        .await
    }

    async fn prepare_child(
        &self,
        parent: SessionId,
        request: PrepareChild,
    ) -> Result<PreparedChild> {
        self.scope(parent)?;
        let acting = if request.detached {
            Acting::Message(self.input.ok_or_else(|| {
                AgentLoopError::refused("detached child preparation requires a bound input")
            })?)
        } else {
            Acting::NoOne
        };
        self.ask(
            PREPARE_CHILD_TOOL,
            serde_json::to_value(request)
                .map_err(|_| AgentLoopError::config("invalid child preparation"))?,
            acting,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cluster::controller_fixture::Fixture;
    use serde_json::json;

    const URL: &str = "https://93.184.215.14/authority/mcp";

    #[tokio::test]
    async fn authority_is_session_scoped_and_requires_a_bound_input() {
        let parent = SessionId::new();
        let root = SessionId::new();
        let fixture = Fixture::new(
            "authority",
            URL,
            &[(
                AUTHORIZE_DETACHED_TOOL,
                json!({"status":"ok","value":{"budget_root_session_id":root}}),
            )],
        );
        let authority = McpRuntimeAuthority::for_session(Some(&fixture.material), parent).unwrap();
        assert!(authority.authorize_detached(parent).await.is_err());
        let input = MessageId::new();
        fixture
            .executor
            .senders
            .lock()
            .insert(input, "person-a".into());
        let bound = authority.for_execution(input);
        assert!(bound.authorize_detached(SessionId::new()).await.is_err());
        assert!(fixture.asked.lock().is_empty());
        assert_eq!(
            bound
                .authorize_detached(parent)
                .await
                .unwrap()
                .budget_root_session_id,
            root
        );
        let asked = fixture.asked.lock();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].0, AUTHORIZE_DETACHED_TOOL);
        assert_eq!(asked[0].1, json!({}));
        assert_eq!(asked[0].2.as_ref().unwrap().sub, "person-a");
        assert_eq!(fixture.turns.lock()[0], Some(input.uuid().to_string()));
    }

    #[tokio::test]
    async fn child_preparation_is_typed_and_acts_as_no_person() {
        let parent = SessionId::new();
        let fixture = Fixture::new(
            "authority",
            URL,
            &[(
                PREPARE_CHILD_TOOL,
                json!({"status":"ok","value":{"sandbox":null}}),
            )],
        );
        let authority = McpRuntimeAuthority::for_session(Some(&fixture.material), parent).unwrap();
        let request = PrepareChild {
            child_id: SessionId::new(),
            harness_id: everruns_contracts::typed_id::HarnessId::new(),
            agent_id: None,
            title: None,
            locale: None,
            detached: false,
        };
        assert!(
            authority
                .prepare_child(parent, request)
                .await
                .unwrap()
                .sandbox
                .is_none()
        );
        let asked = fixture.asked.lock();
        assert_eq!(asked[0].0, PREPARE_CHILD_TOOL);
        assert!(asked[0].1.get("session_id").is_none());
        assert!(asked[0].1.get("operation").is_none());
        assert!(asked[0].2.is_none());
        assert!(fixture.turns.lock()[0].is_none());
    }

    #[tokio::test]
    async fn a_refused_or_invalid_authority_reply_has_no_fallback() {
        for answer in [
            json!({"status":"refused","message":"permission denied"}),
            json!({"ok":null}),
        ] {
            let parent = SessionId::new();
            let fixture = Fixture::new("authority", URL, &[(AUTHORIZE_DETACHED_TOOL, answer)]);
            let authority =
                McpRuntimeAuthority::for_session(Some(&fixture.material), parent).unwrap();
            assert!(
                authority
                    .for_execution(MessageId::new())
                    .authorize_detached(parent)
                    .await
                    .is_err()
            );
            assert_eq!(fixture.asked.lock().len(), 1);
        }
        assert!(McpRuntimeAuthority::for_session(None, SessionId::new()).is_none());
    }
}
