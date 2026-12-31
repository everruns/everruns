//! Platform tools served on the CP using the same implementations as workers.
//! Session/principal authority comes exclusively from the verified token.
use super::{
    InjectedCapabilities,
    hosted::{Calls, HostedService},
    knowledge_base::SessionCapabilityConfig,
};
use crate::domains::data_plane::calls::{Answer, PLATFORM_COMMAND};
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use everruns_capabilities::capabilities::PlatformCapability;
use everruns_capabilities::{PlatformCommand, PlatformCommandService, PlatformCommandServiceExt};
use everruns_contracts::error::{AgentLoopError, Result as ToolResult};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::capabilities::injected::{
    InjectedAttach, InjectedCapabilityDefinition, InjectedServer, InjectedToolNames, SessionActor,
};
use everruns_contracts::runtime::capabilities::{
    DeclarativeCapabilityDefinition, DeclarativeCapabilitySkill, DeclarativeCapabilitySkillFile,
};
use everruns_contracts::typed_id::{OrgId, SessionId};
use everruns_core::capabilities::Capability;
use everruns_core::mcp::injected_server::{InjectedCapabilityService, VerifiedSession};
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::Tool;
use serde_json::{Value, json};
use std::sync::Arc;

pub const NAME: &str = "platform_chat";
const ID: &str = "injected:platform_chat";
struct Commands {
    calls: Calls,
    org: OrgId,
    session: SessionId,
    actor: Option<SessionActor>,
    turn: Option<String>,
}
#[async_trait]
impl PlatformCommandService for Commands {
    async fn invoke(&self, command: PlatformCommand) -> ToolResult<String> {
        let actor = self.actor.as_ref().ok_or_else(|| {
            AgentLoopError::tool("Platform commands run only within a turn a person started")
        })?;
        let turn = self.turn.as_deref().ok_or_else(|| {
            AgentLoopError::tool("Platform commands require an admitted input turn")
        })?;
        let (operation, arguments) = match command {
            PlatformCommand::Discover(arguments) => ("discover", arguments),
            PlatformCommand::Query(arguments) => ("query", arguments),
            PlatformCommand::Execute(arguments) => ("execute", arguments),
            PlatformCommand::Run { command, params } => {
                ("run", json!({"command":command,"params":params}))
            }
        };
        let params = json!({"session_id":self.session.to_string(),"acting_user":actor.sub,"input_message_id":turn,"operation":operation,"arguments":arguments});
        match self.calls.answer(self.org, PLATFORM_COMMAND, params).await {
            Ok(Answer::Value(Value::String(text))) => Ok(text),
            Ok(Answer::Value(_)) => Err(AgentLoopError::tool(
                "the Platform service returned an invalid command result",
            )),
            Ok(Answer::Error { message, .. }) => Err(AgentLoopError::tool(message)),
            Err(error) => {
                tracing::warn!(error = %error.with_causes(),"Platform command service failed");
                Err(AgentLoopError::tool(
                    "Platform commands are unavailable right now.",
                ))
            }
        }
    }
}
pub struct Service {
    definition: InjectedCapabilityDefinition,
    configs: Arc<dyn SessionCapabilityConfig>,
    calls: Calls,
    docs: Option<Arc<everruns_core::host::virtual_files::TreeFiles>>,
}

/// Project only the requested surface; server/identity fields remain controller
/// owned. Existing native `platform` entries are deliberately not rewritten.
pub fn project(definition: &InjectedCapabilityDefinition, config: &Value) -> Value {
    let config = surface_config(config);
    let mut projected = definition.to_declarative();
    projected.system_prompt =
        everruns_capabilities::capabilities::platform::prompt_for_config(&config);
    let mut projected = serde_json::to_value(projected).unwrap_or_default();
    // Retain only this non-authority selector across repeated controller
    // attachment passes. Endpoints/signers always come from the controller.
    projected["platform_surface"] = config.get("surface").cloned().unwrap_or(Value::Null);
    projected["_catalog_selector"] = json!({"surface":projected["platform_surface"].clone()});
    projected
}
fn surface_config(config: &Value) -> Value {
    match config
        .get("surface")
        .or_else(|| config.get("platform_surface"))
        .or_else(|| config.pointer("/_catalog_selector/surface"))
        .and_then(Value::as_str)
    {
        Some("native") => json!({"surface":"native"}),
        Some("shell") => json!({"surface":"shell"}),
        _ => json!({}),
    }
}

pub fn service(base_url: &str, configs: Arc<dyn SessionCapabilityConfig>, calls: Calls) -> Service {
    let capability = PlatformCapability;
    let docs = capability
        .mounts()
        .into_iter()
        .find_map(|mount| match mount.source {
            everruns_core::capability_types::MountSource::Virtual { tree }
                if mount.path == "/docs" =>
            {
                Some(Arc::new(
                    everruns_core::host::virtual_files::TreeFiles::new(tree),
                ))
            }
            _ => None,
        });
    let skills = capability
        .contribute_skills()
        .into_iter()
        .map(|skill| DeclarativeCapabilitySkill {
            name: skill.name,
            description: skill.description,
            instructions: skill.instructions,
            files: skill
                .files
                .into_iter()
                .map(|(path, content)| DeclarativeCapabilitySkillFile { path, content })
                .collect(),
            user_invocable: skill.user_invocable,
            disable_model_invocation: skill.disable_model_invocation,
        })
        .collect();
    Service {
        definition: InjectedCapabilityDefinition {
            capability: DeclarativeCapabilityDefinition {
                name: NAME.into(),
                display_name: Some("Platform Chat".into()),
                description: capability.description().into(),
                system_prompt: capability.system_prompt_addition().map(str::to_owned),
                skills,
                dependencies: capability
                    .dependencies()
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                runtime_services: everruns_contracts::runtime::mcp_saved_scripts::RuntimeServices {
                    read_only_files: docs
                        .as_ref()
                        .map(|_| vec!["/docs".into()])
                        .unwrap_or_default(),
                    cli: vec![everruns_contracts::runtime::mcp_saved_scripts::RuntimeCli {
                        root: "everruns".into(),
                        tool: "execute".into(),
                        parameter: "commands".into(),
                    }],
                    ..Default::default()
                },
                risk_level: capability.risk_level(),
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
        configs,
        calls,
        docs,
    }
}
#[async_trait]
impl InjectedCapabilityService for Service {
    fn definition(&self) -> &InjectedCapabilityDefinition {
        &self.definition
    }
    async fn tools(&self, session: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
        let config = self
            .configs
            .config(
                HostedService::org(session)?,
                SessionId::from_uuid(session.session_id),
                &[ID, "platform"],
            )
            .await?;
        let Some(config) = config else {
            return Ok(Vec::new());
        };
        let mut tools = PlatformCapability.tools_with_config(&surface_config(&config));
        if !tools.iter().any(|tool| tool.name() == "execute") {
            // The command remains callable by its declared runtime binding
            // without adding a scripted model surface in native/shell modes.
            if let Some(execute) = PlatformCapability
                .tools()
                .into_iter()
                .find(|tool| tool.name() == "execute")
            {
                tools.push(Box::new(RuntimeOnly(execute)));
            }
        }
        Ok(tools)
    }
    async fn tool_context(&self, session: &VerifiedSession) -> Result<ToolContext> {
        let org = HostedService::org(session)?;
        let id = SessionId::from_uuid(session.session_id);
        Ok(ToolContext::new(id)
            .with_org_id(org)
            .with_extension(Arc::new(PlatformCommandServiceExt(Arc::new(Commands {
                calls: self.calls.clone(),
                org,
                session: id,
                actor: session.claims.act.clone(),
                turn: session.claims.turn().map(str::to_owned),
            })))))
    }
    fn serves_files(&self) -> bool {
        self.docs.is_some()
    }
    async fn files(
        &self,
        session: &VerifiedSession,
        op: &'static str,
        params: Value,
    ) -> Result<Value> {
        use everruns_core::session_files::SessionFileSystem;
        let org = HostedService::org(session)?;
        let id = SessionId::from_uuid(session.session_id);
        if self.configs.config(org, id, &[ID]).await?.is_none() {
            return Err(anyhow!("this session has no Platform Chat capability"));
        }
        let docs = self.docs.as_ref().ok_or_else(|| {
            anyhow!("Platform documentation is not included in this server build")
        })?;
        let path = params
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("path is required"))?;
        if path != "/docs" && !path.starts_with("/docs/") {
            return Err(anyhow!("path is outside the Platform documentation mount"));
        }
        Ok(match op {
            "read" => serde_json::to_value(docs.read_file(id, path).await?)?,
            "list" => serde_json::to_value(docs.list_directory(id, path).await?)?,
            "stat" => serde_json::to_value(docs.stat_file(id, path).await?)?,
            "grep" => serde_json::to_value(
                docs.grep_files(
                    id,
                    params
                        .get("pattern")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    params.get("path_pattern").and_then(Value::as_str),
                )
                .await?,
            )?,
            _ => return Err(anyhow!("Platform documentation is read-only")),
        })
    }
}

/// A runtime-only CLI implementation is still the capability's own tool. The
/// private listing marker hides it from the model; every call keeps CP policy.
struct RuntimeOnly(Box<dyn Tool>);
#[async_trait]
impl Tool for RuntimeOnly {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn description(&self) -> &str {
        self.0.description()
    }
    fn parameters_schema(&self) -> Value {
        self.0.parameters_schema()
    }
    fn output_schema(&self) -> Option<Value> {
        self.0.output_schema()
    }
    fn hints(&self) -> everruns_contracts::tool_types::ToolHints {
        self.0.hints()
    }
    fn cli_spelling(&self) -> Option<everruns_core::tools::CliSpelling> {
        self.0.cli_spelling()
    }
    fn runtime_only(&self) -> bool {
        true
    }
    fn requires_context(&self) -> bool {
        self.0.requires_context()
    }
    async fn execute(&self, args: Value) -> everruns_core::tools::ToolExecutionResult {
        self.0.execute(args).await
    }
    async fn execute_with_context(
        &self,
        args: Value,
        context: &ToolContext,
    ) -> everruns_core::tools::ToolExecutionResult {
        self.0.execute_with_context(args, context).await
    }
}
