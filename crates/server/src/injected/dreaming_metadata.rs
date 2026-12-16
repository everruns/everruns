//! A declaration-only marker replaces the old execution-host capability. The
//! original effective configuration remains in CP; its stream consumer owns
//! maintenance. This service exposes no tools, hooks, model calls or state.
use super::*;
use everruns_contracts::runtime::capabilities::{
    DeclarativeCapabilityDefinition,
    injected::{InjectedAttach, InjectedServer, InjectedToolNames},
};
use everruns_contracts::typed_id::SessionId;
use everruns_core::{
    builtins::dreaming::DreamingCapability, capabilities::Capability, tool_context::ToolContext,
    tools::Tool,
};
pub const NAME: &str = "dreaming_metadata";
pub struct Service {
    definition: InjectedCapabilityDefinition,
}
pub fn service(base_url: &str) -> Service {
    Service {
        definition: InjectedCapabilityDefinition {
            capability: DeclarativeCapabilityDefinition {
                name: NAME.into(),
                description: "External memory maintenance.".into(),
                // The controller owns maintenance. Foreground turns still
                // need the original capability's workspace dependencies.
                dependencies: DreamingCapability
                    .dependencies()
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                ..Default::default()
            },
            server: InjectedServer {
                url: InjectedCapabilities::url_for(base_url, NAME),
                tool_timeout_ms: None,
            },
            attach: InjectedAttach::OnRequest,
            match_labels: Default::default(),
            tools: InjectedToolNames::Native,
        },
    }
}
#[async_trait::async_trait]
impl InjectedCapabilityService for Service {
    fn definition(&self) -> &InjectedCapabilityDefinition {
        &self.definition
    }
    async fn tools(&self, _session: &VerifiedSession) -> anyhow::Result<Vec<Box<dyn Tool>>> {
        Ok(Vec::new())
    }
    async fn tool_context(&self, session: &VerifiedSession) -> anyhow::Result<ToolContext> {
        Ok(ToolContext::new(SessionId::from_uuid(session.session_id)))
    }
}
