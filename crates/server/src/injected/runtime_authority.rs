//! Fixed delegation decisions for executor authority hooks. The signed token,
//! never body fields, supplies parent, organization, actor and input message.
use everruns_contracts::error_causes::WithCauses as _;
use std::collections::BTreeMap;

use anyhow::Result;
use async_trait::async_trait;
use everruns_contracts::runtime::capabilities::DeclarativeCapabilityDefinition;
use everruns_contracts::runtime::capabilities::injected::{
    InjectedAttach, InjectedCapabilityDefinition, InjectedServer, InjectedToolNames, SessionActor,
};
use everruns_contracts::runtime::runtime_authority::{
    AUTHORIZE_DETACHED_TOOL, AuthorityReply, DetachedAuthorization, PREPARE_CHILD_TOOL,
    PrepareChild, PreparedChild,
};
use everruns_contracts::tools::ToolExecutionResult;
use everruns_contracts::typed_id::{OrgId, SessionId};
use everruns_core::mcp::injected_server::{InjectedCapabilityService, VerifiedSession};
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::Tool;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::InjectedCapabilities;
use super::hosted::Calls;
use crate::domains::data_plane::calls::{Answer, SESSION_CREATION, SUBAGENT_SANDBOX};

pub(super) const NAME: &str = "runtime_authority";

#[derive(Clone, Copy)]
enum Decision {
    Detached,
    ChildSandbox,
}

struct AuthorityTool {
    decision: Decision,
    calls: Calls,
    org: OrgId,
    parent: SessionId,
    actor: Option<SessionActor>,
    turn: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

impl AuthorityTool {
    fn params(&self, body: Value) -> Result<Value> {
        let mut params = match self.decision {
            Decision::Detached => {
                let _: Empty = serde_json::from_value(body)?;
                json!({})
            }
            Decision::ChildSandbox => {
                let request: PrepareChild = serde_json::from_value(body)?;
                anyhow::ensure!(
                    request.child_id != self.parent,
                    "a child cannot be its own parent"
                );
                serde_json::to_value(request)?
            }
        };
        // No request-side actor, organization, parent or turn fields survive.
        params["session_id"] = json!(self.parent);
        params["acting_user"] = self
            .actor
            .as_ref()
            .map(|actor| json!(actor.sub))
            .unwrap_or(Value::Null);
        params["input_message_id"] = self
            .turn
            .as_ref()
            .map(|turn| json!(turn))
            .unwrap_or(Value::Null);
        Ok(params)
    }

    async fn answer<T: DeserializeOwned + serde::Serialize>(
        &self,
        call: &str,
        body: Value,
    ) -> ToolExecutionResult {
        let params = match self.params(body) {
            Ok(params) => params,
            Err(_) => return ToolExecutionResult::tool_error("Invalid runtime authority request."),
        };
        // A caller cannot turn child preparation into a detached-create bypass.
        // Re-derive authority from this token before recording/pinning the peer.
        if matches!(self.decision, Decision::ChildSandbox) && params["detached"] == true {
            match self
                .calls
                .answer(self.org, SESSION_CREATION, params.clone())
                .await
            {
                Ok(Answer::Value(_)) => {}
                Ok(Answer::Error { message, .. }) => {
                    return ToolExecutionResult::success(Value::String(
                        json!({"status":"refused","message":message}).to_string(),
                    ));
                }
                Err(error) => {
                    tracing::warn!(error = %error.with_causes(),"detached child authority failed");
                    return ToolExecutionResult::tool_error(
                        "Runtime authority is unavailable right now.",
                    );
                }
            }
        }
        let reply = match self.calls.answer(self.org, call, params).await {
            Ok(Answer::Value(value)) => match serde_json::from_value::<T>(value) {
                Ok(value) => AuthorityReply::Ok { value },
                Err(error) => {
                    tracing::warn!(error = %error.with_causes(), "runtime authority produced an invalid answer");
                    return ToolExecutionResult::tool_error(
                        "Runtime authority is unavailable right now.",
                    );
                }
            },
            Ok(Answer::Error { message, .. }) => AuthorityReply::Refused { message },
            Err(error) => {
                tracing::warn!(error = %error.with_causes(), "runtime authority failed");
                return ToolExecutionResult::tool_error(
                    "Runtime authority is unavailable right now.",
                );
            }
        };
        match serde_json::to_string(&reply) {
            Ok(text) => ToolExecutionResult::success(Value::String(text)),
            Err(_) => {
                ToolExecutionResult::tool_error("Runtime authority is unavailable right now.")
            }
        }
    }
}

#[async_trait]
impl Tool for AuthorityTool {
    fn name(&self) -> &str {
        match self.decision {
            Decision::Detached => AUTHORIZE_DETACHED_TOOL,
            Decision::ChildSandbox => PREPARE_CHILD_TOOL,
        }
    }
    fn description(&self) -> &str {
        "A scoped delegation authority decision."
    }
    fn parameters_schema(&self) -> Value {
        match self.decision {
            Decision::Detached => {
                json!({"type":"object","properties":{},"additionalProperties":false})
            }
            Decision::ChildSandbox => json!({
                "type":"object", "additionalProperties":false,
                "properties":{
                    "child_id":{"type":"string"}, "harness_id":{"type":"string"},
                    "agent_id":{"type":["string","null"]}, "title":{"type":["string","null"]},
                    "locale":{"type":["string","null"]}, "detached":{"type":"boolean"}
                }, "required":["child_id","harness_id"]
            }),
        }
    }
    async fn execute(&self, arguments: Value) -> ToolExecutionResult {
        match self.decision {
            Decision::Detached => {
                self.answer::<DetachedAuthorization>(SESSION_CREATION, arguments)
                    .await
            }
            Decision::ChildSandbox => {
                self.answer::<PreparedChild>(SUBAGENT_SANDBOX, arguments)
                    .await
            }
        }
    }
}

pub(super) struct AuthorityService {
    definition: InjectedCapabilityDefinition,
    calls: Calls,
}

pub(super) fn service(base_url: &str, calls: Calls) -> AuthorityService {
    AuthorityService {
        definition: InjectedCapabilityDefinition {
            capability: DeclarativeCapabilityDefinition {
                name: NAME.into(),
                display_name: Some("Runtime authority".into()),
                description: "Scoped delegation decisions for an executor.".into(),
                ..Default::default()
            },
            server: InjectedServer {
                url: InjectedCapabilities::url_for(base_url, NAME),
                tool_timeout_ms: None,
            },
            attach: InjectedAttach::OnRequest,
            match_labels: BTreeMap::new(),
            tools: InjectedToolNames::Native,
        },
        calls,
    }
}

#[async_trait]
impl InjectedCapabilityService for AuthorityService {
    fn definition(&self) -> &InjectedCapabilityDefinition {
        &self.definition
    }
    async fn tools(&self, session: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
        let org = session
            .claims
            .grp
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("session token has no tenant"))?
            .parse()?;
        Ok([Decision::Detached, Decision::ChildSandbox]
            .into_iter()
            .map(|decision| {
                Box::new(AuthorityTool {
                    decision,
                    calls: self.calls.clone(),
                    org,
                    parent: SessionId::from_uuid(session.session_id),
                    actor: session.claims.act.clone(),
                    turn: session.claims.turn().map(str::to_owned),
                }) as Box<dyn Tool>
            })
            .collect())
    }
    async fn tool_context(&self, session: &VerifiedSession) -> Result<ToolContext> {
        let org: OrgId = session
            .claims
            .grp
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("session token has no tenant"))?
            .parse()?;
        Ok(ToolContext::new(SessionId::from_uuid(session.session_id)).with_org_id(org))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn catalog_exports_authority_as_an_operator_hook_without_an_agent_mapping() {
        let service = service("https://controller.example/api", Calls::default());
        let catalog =
            crate::injected::runtime_catalog::catalog(&[service.definition().clone()]).unwrap();
        let hook = catalog.hooks.authority.unwrap();
        assert_eq!(hook.name, NAME);
        assert_eq!(hook.url, service.definition().server.url);
        assert!(catalog.mappings.is_empty());
        assert!(catalog.always.is_empty());
    }

    struct Decisions(Arc<parking_lot::Mutex<Vec<String>>>);
    #[async_trait]
    impl super::super::hosted::CallRunner for Decisions {
        async fn answer(
            &self,
            _org: OrgId,
            call: &'static crate::domains::data_plane::calls::Call,
            params: Value,
        ) -> Result<Answer> {
            self.0.lock().push(call.name.to_owned());
            if call.name == SESSION_CREATION {
                if params["acting_user"].is_null() {
                    return Ok(Answer::Error {
                        kind: 0,
                        message: "no person may authorize this peer".into(),
                    });
                }
                assert_eq!(params["acting_user"], "verified-person");
                assert_eq!(params["input_message_id"], "verified-input");
                return Ok(Answer::Value(
                    json!({"budget_root_session_id":SessionId::new()}),
                ));
            }
            assert_eq!(call.name, SUBAGENT_SANDBOX);
            Ok(Answer::Value(json!({"sandbox":null})))
        }
    }

    #[tokio::test]
    async fn detached_preparation_cannot_skip_person_authorization() {
        for person in [false, true] {
            let seen = Arc::new(parking_lot::Mutex::new(Vec::new()));
            let calls = Calls::default();
            calls.bind(Arc::new(Decisions(seen.clone())));
            let tool = AuthorityTool {
                decision: Decision::ChildSandbox,
                calls,
                org: OrgId::new(),
                parent: SessionId::new(),
                actor: person.then(|| SessionActor {
                    sub: "verified-person".into(),
                    turn: Some("verified-input".into()),
                }),
                turn: Some("verified-input".into()),
            };
            let request = json!({"child_id":SessionId::new(),"harness_id":everruns_contracts::typed_id::HarnessId::new(),"detached":true});
            let ToolExecutionResult::Success(Value::String(text)) = tool.execute(request).await
            else {
                panic!("typed decision")
            };
            let reply: AuthorityReply<PreparedChild> = serde_json::from_str(&text).unwrap();
            if person {
                assert!(matches!(reply, AuthorityReply::Ok { .. }));
                assert_eq!(
                    *seen.lock(),
                    vec![SESSION_CREATION.to_owned(), SUBAGENT_SANDBOX.to_owned()]
                );
            } else {
                assert!(matches!(reply, AuthorityReply::Refused { .. }));
                assert_eq!(*seen.lock(), vec![SESSION_CREATION.to_owned()]);
            }
        }
    }
    #[test]
    fn body_cannot_name_actor_parent_or_arbitrary_operation() {
        let tool = AuthorityTool {
            decision: Decision::Detached,
            calls: Calls::default(),
            org: OrgId::new(),
            parent: SessionId::new(),
            actor: None,
            turn: None,
        };
        for body in [
            json!({"session_id":SessionId::new()}),
            json!({"acting_user":"other"}),
            json!({"operation":"execute"}),
        ] {
            assert!(tool.params(body).is_err());
        }
        let params = tool.params(json!({})).unwrap();
        assert_eq!(params["session_id"], json!(tool.parent));
        assert!(params["acting_user"].is_null());
    }
}
