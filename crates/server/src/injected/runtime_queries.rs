//! Runtime query services with session authority supplied only by the token.
use super::{
    InjectedCapabilities,
    hosted::{Calls, HostedService},
};
use crate::domains::data_plane::calls::{Answer, KNOWLEDGE, SESSION_SPEND};
use anyhow::Result;
use async_trait::async_trait;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::capabilities::{
    DeclarativeCapabilityDefinition,
    injected::{InjectedAttach, InjectedCapabilityDefinition, InjectedServer, InjectedToolNames},
};
use everruns_contracts::runtime::mcp_runtime_queries::{
    KNOWLEDGE_QUERY_TOOL, KnowledgeRequest, SESSION_SPEND_TOOL, SpendRequest,
};
use everruns_contracts::runtime::mcp_saved_scripts::RuntimeServices;
use everruns_contracts::tools::ToolExecutionResult;
use everruns_contracts::typed_id::{OrgId, SessionId};
use everruns_core::mcp::injected_server::{InjectedCapabilityService, VerifiedSession};
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::Tool;
use serde_json::{Value, json};
pub(super) const NAME: &str = "runtime_context";
#[derive(Clone, Copy)]
enum Kind {
    Knowledge,
    Spend,
}
struct Query {
    kind: Kind,
    calls: Calls,
    org: OrgId,
    session: SessionId,
}
impl Query {
    fn params(&self, args: Value) -> Result<(&'static str, Value), String> {
        let mut params = json!({"session_id":self.session.to_string()});
        let call = match self.kind {
            Kind::Spend => {
                let request: SpendRequest =
                    serde_json::from_value(args).map_err(|_| "invalid spend query")?;
                params["turn_id"] =
                    serde_json::to_value(request.turn_id).map_err(|_| "invalid turn")?;
                SESSION_SPEND
            }
            Kind::Knowledge => {
                let request: KnowledgeRequest =
                    serde_json::from_value(args).map_err(|_| "invalid knowledge query")?;
                match request {
                    KnowledgeRequest::Search { query } => {
                        params["operation"] = json!("search");
                        params["query"] =
                            serde_json::to_value(query).map_err(|_| "invalid query")?;
                    }
                    KnowledgeRequest::Files { catalog } => {
                        params["operation"] = json!("files");
                        params["catalog"] =
                            serde_json::to_value(catalog).map_err(|_| "invalid catalog query")?;
                    }
                };
                KNOWLEDGE
            }
        };
        Ok((call, params))
    }
}
#[async_trait]
impl Tool for Query {
    fn name(&self) -> &str {
        match self.kind {
            Kind::Knowledge => KNOWLEDGE_QUERY_TOOL,
            Kind::Spend => SESSION_SPEND_TOOL,
        }
    }
    fn description(&self) -> &str {
        "A typed runtime query scoped to the authenticated session."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object"})
    }
    fn runtime_only(&self) -> bool {
        true
    }
    async fn execute(&self, args: Value) -> ToolExecutionResult {
        let (call, params) = match self.params(args) {
            Ok(request) => request,
            Err(error) => return ToolExecutionResult::tool_error(error),
        };
        match self.calls.answer(self.org, call, params).await {
            Ok(Answer::Value(answer)) => {
                ToolExecutionResult::success(Value::String(answer.to_string()))
            }
            Ok(Answer::Error { message, .. }) => ToolExecutionResult::tool_error(message),
            Err(error) => {
                tracing::warn!(error = %error.with_causes(),"runtime query failed");
                ToolExecutionResult::tool_error("Runtime query service unavailable")
            }
        }
    }
}
pub(super) struct Service {
    definition: InjectedCapabilityDefinition,
    calls: Calls,
}
pub(super) fn service(base: &str, calls: Calls) -> Service {
    Service {
        definition: InjectedCapabilityDefinition {
            capability: DeclarativeCapabilityDefinition {
                name: NAME.into(),
                description: "Session context runtime services".into(),
                runtime_services: RuntimeServices {
                    knowledge: true,
                    session_spend: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            server: InjectedServer {
                url: InjectedCapabilities::url_for(base, NAME),
                tool_timeout_ms: None,
            },
            attach: InjectedAttach::Always,
            match_labels: Default::default(),
            tools: InjectedToolNames::Native,
        },
        calls,
    }
}
#[async_trait]
impl InjectedCapabilityService for Service {
    fn definition(&self) -> &InjectedCapabilityDefinition {
        &self.definition
    }
    async fn tools(&self, verified: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
        let org = HostedService::org(verified)?;
        let session = SessionId::from_uuid(verified.session_id);
        Ok([Kind::Knowledge, Kind::Spend]
            .into_iter()
            .map(|kind| {
                Box::new(Query {
                    kind,
                    calls: self.calls.clone(),
                    org,
                    session,
                }) as Box<dyn Tool>
            })
            .collect())
    }
    async fn tool_context(&self, verified: &VerifiedSession) -> Result<ToolContext> {
        Ok(ToolContext::new(SessionId::from_uuid(verified.session_id))
            .with_org_id(HostedService::org(verified)?))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn query_body_cannot_choose_identity_or_arbitrary_operations() {
        let query = Query {
            kind: Kind::Spend,
            calls: Default::default(),
            org: OrgId::new(),
            session: SessionId::new(),
        };
        for body in [
            json!({"session_id":SessionId::new(),"turn_id":null}),
            json!({"operation":"delete"}),
        ] {
            assert!(query.params(body).is_err());
        }
        let (_, params) = query.params(json!({"turn_id":null})).unwrap();
        assert_eq!(params["session_id"], query.session.to_string());
    }
}
