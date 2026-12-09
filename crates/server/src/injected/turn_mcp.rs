//! Neutral per-turn discovery for an operator-configured agentd hook. The
//! verified JWT names the owning plane, group, session, principal and turn;
//! the request contributes bounded MCP records, never identity or role.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use everruns_contracts::runtime::capabilities::DeclarativeCapabilityDefinition;
use everruns_contracts::runtime::capabilities::injected::{
    InjectedAttach, InjectedCapabilityDefinition, InjectedServer, InjectedToolNames, SessionActor,
};
use everruns_contracts::runtime::mcp_discovery::{TURN_MCP_TOOL, TurnMcpContext};
use everruns_contracts::tools::ToolExecutionResult;
use everruns_contracts::typed_id::{OrgId, SessionId};
use everruns_core::mcp::injected_server::{InjectedCapabilityService, VerifiedSession};
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::Tool;
use serde_json::{Value, json};

use super::InjectedCapabilities;
use super::hosted::{Calls, HostedService};
use crate::domains::data_plane::calls::{Answer, USER_MCP_SERVERS};

const NAME: &str = "turn_mcp";

struct Discover {
    calls: Calls,
    org: OrgId,
    session: SessionId,
    actor: Option<SessionActor>,
    turn: Option<String>,
}

impl Discover {
    fn params(&self, arguments: Value) -> Result<Value, &'static str> {
        let context: TurnMcpContext = serde_json::from_value(
            arguments
                .get("context")
                .cloned()
                .ok_or("missing turn MCP context")?,
        )
        .map_err(|_| "invalid turn MCP context")?;
        context.validate().map_err(|_| "invalid turn MCP context")?;
        // THREAT[TM-TOOL-041]: hints, labels and body identity cannot grant
        // access. The dispatcher verifies session ownership, records this
        // signed invocation, then rederives personal capability policy in CP.
        let turn = self
            .actor
            .as_ref()
            .and_then(|actor| actor.turn.as_deref())
            .or(self.turn.as_deref());
        Ok(json!({
            "session_id": self.session.to_string(),
            "acting_user": self.actor.as_ref().map(|actor| &actor.sub),
            "input_message_id": turn,
            "turn_mcp_context": context,
        }))
    }
}

#[async_trait]
impl Tool for Discover {
    fn name(&self) -> &str {
        TURN_MCP_TOOL
    }
    fn description(&self) -> &str {
        "Resolve the current turn's MCP servers from its signed session context."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {"context": {"type": "object"}}, "required": ["context"]})
    }
    async fn execute(&self, arguments: Value) -> ToolExecutionResult {
        let params = match self.params(arguments) {
            Ok(params) => params,
            Err(message) => return ToolExecutionResult::tool_error(message),
        };
        match self.calls.answer(self.org, USER_MCP_SERVERS, params).await {
            Ok(Answer::Value(reply)) => {
                ToolExecutionResult::success(Value::String(reply.to_string()))
            }
            Ok(Answer::Error { .. }) | Err(_) => {
                ToolExecutionResult::tool_error("Turn MCP discovery is unavailable.")
            }
        }
    }
}

pub(super) struct Service {
    definition: InjectedCapabilityDefinition,
    calls: Calls,
}

pub(super) fn service(base_url: &str, calls: Calls) -> Service {
    Service {
        definition: InjectedCapabilityDefinition {
            capability: DeclarativeCapabilityDefinition {
                name: NAME.into(),
                display_name: Some("Turn MCP discovery".into()),
                description: "Per-turn MCP discovery from signed session context.".into(),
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
impl InjectedCapabilityService for Service {
    fn definition(&self) -> &InjectedCapabilityDefinition {
        &self.definition
    }
    async fn tools(&self, session: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
        Ok(vec![Box::new(Discover {
            calls: self.calls.clone(),
            org: HostedService::org(session)?,
            session: SessionId::from_uuid(session.session_id),
            actor: session.claims.act.clone(),
            turn: session.claims.turn.clone(),
        })])
    }
    async fn tool_context(&self, session: &VerifiedSession) -> Result<ToolContext> {
        Ok(ToolContext::new(SessionId::from_uuid(session.session_id))
            .with_org_id(HostedService::org(session)?))
    }
}
