//! Runtime services declared by controller-owned injected capabilities.
//! No hosted server name, URL or command catalog is compiled into this adapter.
use crate::mcp::{Acting, ControllerServer};
use crate::providers::OrgMaterial;
use async_trait::async_trait;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::runtime::capabilities::DeclarativeCapabilityDefinition;
use everruns_contracts::runtime::capabilities::injected::parse_injected_capability_id;
use everruns_contracts::runtime::mcp_saved_scripts::{SavedScriptsRequest, SavedScriptsResponse};
use everruns_contracts::runtime::saved_scripts::SavedScripts;
use everruns_contracts::typed_id::{MessageId, SessionId};
use everruns_core::host::HostBackends;
use everruns_core::mcp::saved_scripts::{McpSavedScripts, SavedScriptsTransport};
use everruns_core::tool_context::{ExecutionServices, ExecutionServicesExt, ToolContext};
use serde_json::Value;
use std::sync::{Arc, Weak};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Binding {
    pub(super) name: String,
    pub(super) url: String,
}

/// Serialized declarations, including unknown/malformed ones, must never
/// reach an old executor that would silently ignore a required adapter.
pub(crate) fn required(definition: &Value) -> bool {
    definition
        .get("capabilities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("config"))
        .any(|config| {
            config.get("runtime_services").is_some_and(|services| {
                services.as_object().is_none_or(|fields| !fields.is_empty())
            })
        })
}

pub(crate) fn required_at_claim(state: &crate::state::SessionState) -> bool {
    required(&state.definition) || state.next_definition.as_ref().is_some_and(required)
}

/// A service always targets its own controller-owned session-token server.
fn declared_services(
    definition: &Value,
) -> std::result::Result<
    Vec<(
        Binding,
        everruns_contracts::runtime::mcp_saved_scripts::RuntimeServices,
    )>,
    String,
> {
    let mut services = Vec::new();
    let mut roots = std::collections::BTreeSet::new();
    let mut cli = std::collections::BTreeSet::new();
    let mut conversation = false;
    let mut scripts = false;
    let mut knowledge = false;
    let mut spend = false;
    for entry in definition
        .get("capabilities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(name) = entry
            .get("ref")
            .and_then(Value::as_str)
            .and_then(parse_injected_capability_id)
        else {
            continue;
        };
        let Some(config) = entry.get("config") else {
            continue;
        };
        let config: DeclarativeCapabilityDefinition = serde_json::from_value(config.clone())
            .map_err(|_| "invalid injected runtime-service definition".to_owned())?;
        if config.runtime_services.is_empty() {
            continue;
        }
        config.runtime_services.validate()?;
        if config.name != name {
            return Err("runtime service must use its own injected capability identity".into());
        }
        let server = config
            .mcp_servers
            .as_ref()
            .and_then(|servers| servers.get(name))
            .ok_or("runtime service must name its own MCP server")?;
        if server.auth_mode != everruns_core::McpServerAuthMode::SessionToken {
            return Err("runtime service requires session-token authentication".into());
        }
        if config.runtime_services.conversation_sender && std::mem::replace(&mut conversation, true)
        {
            return Err("more than one conversation sender is attached".into());
        }
        if config.runtime_services.saved_scripts && std::mem::replace(&mut scripts, true) {
            return Err(
                "more than one saved-script runtime service is attached; configure exactly one"
                    .into(),
            );
        }
        if config.runtime_services.knowledge && std::mem::replace(&mut knowledge, true) {
            return Err("more than one knowledge query service".into());
        }
        if config.runtime_services.session_spend && std::mem::replace(&mut spend, true) {
            return Err("more than one spend query service".into());
        }
        for root in &config.runtime_services.read_only_files {
            if roots.iter().any(|other: &String| {
                root == other
                    || root.starts_with(&format!("{other}/"))
                    || other.starts_with(&format!("{root}/"))
            }) {
                return Err("conflicting readonly runtime mount roots".into());
            }
            roots.insert(root.clone());
        }
        for command in &config.runtime_services.cli {
            if !cli.insert(command.root.clone()) {
                return Err("conflicting runtime CLI roots".into());
            }
        }
        services.push((
            Binding {
                name: name.into(),
                url: server.url.clone(),
            },
            config.runtime_services,
        ));
    }
    Ok(services)
}
#[cfg(test)]
fn saved_binding(definition: &Value) -> std::result::Result<Option<Binding>, String> {
    Ok(declared_services(definition)?
        .into_iter()
        .find_map(|(binding, services)| services.saved_scripts.then_some(binding)))
}

struct Transport {
    material: Weak<dyn OrgMaterial>,
    session: SessionId,
    binding: Binding,
}
#[async_trait]
impl SavedScriptsTransport for Transport {
    async fn request(
        &self,
        input: Option<uuid::Uuid>,
        request: SavedScriptsRequest,
    ) -> std::result::Result<SavedScriptsResponse, String> {
        let acting = input
            .map(|input| Acting::Message(MessageId::from_uuid(input)))
            .unwrap_or(Acting::NoOne);
        let server = ControllerServer::acting(
            Some(&self.material),
            self.session,
            acting,
            &self.binding.name,
            &self.binding.url,
        )
        .ok_or("saved scripts require a configured MCP session-token signer")?;
        // Egress and token credentials are the same services used for every
        // injected MCP call. A declared URL grants no private-network bypass.
        server
            .client
            .saved_scripts(&server.connection, &request)
            .await
            .map_err(|error| error.to_string())
    }
}

struct BindScripts {
    scripts: SavedScripts,
    previous: Option<Arc<ExecutionServicesExt>>,
}
impl ExecutionServices for BindScripts {
    fn bind(&self, context: &mut ToolContext, input: uuid::Uuid) {
        if let Some(previous) = &self.previous {
            previous.0.bind(context, input);
        }
        if let Some(store) = self.scripts.store.for_execution(input) {
            context.extensions.insert(Arc::new(SavedScripts {
                store,
                can_save: self.scripts.can_save,
            }));
        }
    }
}

pub(crate) fn attach(
    mut backends: HostBackends,
    definition: &Value,
    material: Option<&Weak<dyn OrgMaterial>>,
    session: SessionId,
) -> Result<HostBackends> {
    let roots = material
        .and_then(Weak::upgrade)
        .map(|material| material.service_roots())
        .unwrap_or_default();
    let expanded =
        crate::host::expand_service_urls(definition, &roots).map_err(AgentLoopError::tool)?;
    let declared =
        declared_services(expanded.as_ref().unwrap_or(definition)).map_err(AgentLoopError::tool)?;
    if declared.is_empty() {
        return Ok(backends);
    }
    let material = material.cloned().ok_or_else(|| {
        AgentLoopError::tool(
            "declared runtime services require a configured MCP session-token signer",
        )
    })?;
    let mut conversation = None;
    let mut scripts = None;
    let mut knowledge = None;
    let mut spend = None;
    let mut commands = Vec::new();
    for (binding, services) in declared {
        if services.conversation_sender {
            conversation = Some(binding.clone());
        }
        if services.knowledge {
            knowledge = Some(binding.clone());
        }
        if services.session_spend {
            spend = Some(binding.clone());
        }
        if services.saved_scripts {
            scripts = Some(SavedScripts {
                store: Arc::new(McpSavedScripts::new(Arc::new(Transport {
                    material: material.clone(),
                    session,
                    binding: binding.clone(),
                }))),
                can_save: true,
            });
        }
        for root in services.read_only_files {
            let server = ControllerServer::acting(
                Some(&material),
                session,
                Acting::NoOne,
                &binding.name,
                &binding.url,
            )
            .ok_or_else(|| {
                AgentLoopError::tool(
                    "readonly runtime files require a configured MCP session-token signer",
                )
            })?;
            let files: Arc<dyn everruns_core::session_files::SessionFileSystem> = Arc::new(
                crate::mcp_files::McpFiles::new(server, session, root.clone(), true).with_grep(),
            );
            backends
                .file_mounts
                .push((format!("/workspace{root}"), files.clone(), "/".into()));
            backends.file_mounts.push((root, files, "/".into()));
        }
        for command in services.cli {
            commands.push(Arc::new(cli::CliTool::new(
                material.clone(),
                session,
                binding.clone(),
                command,
            )) as Arc<dyn everruns_core::tools::Tool>);
        }
    }
    let mut backends =
        crate::runtime_queries::attach(backends, material.clone(), session, knowledge, spend);
    let mut backends =
        crate::runtime_conversation::attach(backends, material.clone(), session, conversation);
    let inner = backends.tool_context_extensions_factory.take();
    backends.tool_context_extensions_factory = Some(Arc::new(move |org, session| {
        let mut extensions = inner
            .as_ref()
            .map(|factory| factory(org, session))
            .unwrap_or_default();
        if let Some(scripts) = &scripts {
            let previous = extensions.get::<ExecutionServicesExt>();
            extensions.insert(Arc::new(ExecutionServicesExt(Arc::new(BindScripts {
                scripts: scripts.clone(),
                previous,
            }))));
            extensions.insert(Arc::new(scripts.clone()));
        }
        if !commands.is_empty() {
            let mut declared = extensions
                .get::<everruns_contracts::runtime::tools::RuntimeCliTools>()
                .map(|tools| tools.0.clone())
                .unwrap_or_default();
            declared.extend(commands.iter().cloned());
            extensions.insert(Arc::new(
                everruns_contracts::runtime::tools::RuntimeCliTools(declared),
            ));
        }
        extensions
    }));
    Ok(backends)
}

#[path = "runtime_cli.rs"]
mod cli;

#[cfg(test)]
#[path = "runtime_services_tests.rs"]
mod tests;
