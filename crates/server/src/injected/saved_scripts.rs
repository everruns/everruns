//! Saved scripts as a session-bound runtime service. All agent selection,
//! shell settings and management authorization stay in the canonical handlers.
use super::InjectedCapabilities;
use super::hosted::{Calls, HostedService};
use crate::domains::data_plane::calls::{AGENT_SCRIPT_SAVE, AGENT_SCRIPTS, Answer};
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::capabilities::DeclarativeCapabilityDefinition;
use everruns_contracts::runtime::capabilities::injected::{
    InjectedAttach, InjectedCapabilityDefinition, InjectedServer, InjectedToolNames,
};
use everruns_contracts::runtime::mcp_saved_scripts::{
    RuntimeServices, SavedScriptsRequest, SavedScriptsResponse,
};
use everruns_contracts::runtime::saved_scripts::SavedScript;
use everruns_contracts::typed_id::SessionId;
use everruns_core::mcp::injected_server::{InjectedCapabilityService, VerifiedSession};
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::Tool;
use serde_json::{Value, json};

pub const NAME: &str = "agent_scripts";
pub struct Service {
    definition: InjectedCapabilityDefinition,
    calls: Calls,
}

pub fn service(base_url: &str, calls: Calls) -> Service {
    Service {
        definition: InjectedCapabilityDefinition {
            capability: DeclarativeCapabilityDefinition {
                name: NAME.into(),
                description: "The session agent's saved shell scripts.".into(),
                runtime_services: RuntimeServices {
                    saved_scripts: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            server: InjectedServer {
                url: InjectedCapabilities::url_for(base_url, NAME),
                tool_timeout_ms: None,
            },
            attach: InjectedAttach::Always,
            match_labels: Default::default(),
            tools: InjectedToolNames::Native,
        },
        calls,
    }
}

fn script(value: Value) -> Result<SavedScript> {
    // Database metadata is deliberately not part of the runtime contract.
    serde_json::from_value(value)
        .map_err(|_| anyhow!("the saved-script service returned an invalid script"))
}

#[async_trait]
impl InjectedCapabilityService for Service {
    fn definition(&self) -> &InjectedCapabilityDefinition {
        &self.definition
    }
    async fn tools(&self, _session: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
        Ok(Vec::new())
    }
    async fn tool_context(&self, session: &VerifiedSession) -> Result<ToolContext> {
        Ok(ToolContext::new(SessionId::from_uuid(session.session_id)))
    }
    async fn saved_scripts(
        &self,
        session: &VerifiedSession,
        request: SavedScriptsRequest,
    ) -> Result<SavedScriptsResponse> {
        let mut params =
            json!({"session_id": SessionId::from_uuid(session.session_id).to_string()});
        let save = matches!(request, SavedScriptsRequest::Save { .. });
        let call = match request {
            SavedScriptsRequest::List {} => AGENT_SCRIPTS,
            SavedScriptsRequest::Save { script } => {
                // THREAT[TM-TOOL-067]: never accept actor/turn authority from
                // the script or a body field. The handler independently
                // re-derives management authority from the admitted turn.
                let turn = session.claims.turn.as_deref().ok_or_else(|| {
                    anyhow!("saving a script requires a management-authorized turn")
                })?;
                params["input_message_id"] = json!(turn);
                params["acting_user"] = session
                    .claims
                    .act
                    .as_ref()
                    .map(|act| json!(act.sub))
                    .unwrap_or(Value::Null);
                params["name"] = json!(script.name);
                params["description"] = json!(script.description);
                params["input_schema"] = json!(script.input_schema);
                params["body"] = json!(script.body);
                AGENT_SCRIPT_SAVE
            }
        };
        match self
            .calls
            .answer(HostedService::org(session)?, call, params)
            .await
        {
            Ok(Answer::Value(value)) if save => Ok(SavedScriptsResponse::Saved {
                script: script(value)?,
            }),
            Ok(Answer::Value(Value::Array(values))) => Ok(SavedScriptsResponse::Listed {
                scripts: values.into_iter().map(script).collect::<Result<_>>()?,
            }),
            Ok(Answer::Value(_)) => {
                Err(anyhow!("the saved-script service returned an invalid list"))
            }
            Ok(Answer::Error { message, .. }) => Err(anyhow!(message)),
            Err(error) => {
                tracing::warn!(error = %error.with_causes(), "saved-script service unavailable");
                Err(anyhow!(
                    "The saved-script service is unavailable right now."
                ))
            }
        }
    }
}
