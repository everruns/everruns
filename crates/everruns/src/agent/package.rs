//! Portable agent authoring adapters.
use super::*;

impl Agent {
    /// Export authored configuration and assets. Function tools export their
    /// schemas; importing them requires host handlers. Code-defined capabilities
    /// and hooks require a host binding and cannot be serialized as behavior.
    pub fn to_package(&self) -> Result<crate::AgentPackage, crate::PackageError> {
        use crate::package::failure;
        use everruns_core::tools::Tool as _;
        if !self.lifecycle_hooks.is_empty() {
            return Err(failure(
                "bindings",
                "lifecycle hooks require host code; export the original package instead",
            ));
        }
        let mut m = self.package_manifest.clone().unwrap_or_else(|| {
            serde_json::from_value(
                serde_json::json!({"name":self.name,"instructions":self.instructions}),
            )
            .expect("manifest defaults")
        });
        m.name = self.name.clone();
        m.instructions = self.instructions.clone();
        m.model = Some(
            everruns_contracts::ModelBinding::from(self.model.clone())
                .with_request_defaults(self.request_defaults),
        );
        m.initial_files = self
            .initial_files
            .iter()
            .cloned()
            .map(everruns_core::agent_package::File::Inline)
            .collect();
        m.capabilities = self
            .capabilities
            .iter()
            .filter(|c| {
                !self.capability_implementations.iter().any(
                    |i| matches!(i, CapabilityImplementation::Function(t) if t.name() == c.id()),
                )
            })
            .cloned()
            .collect();
        m.description = self.description.clone().or(m.description);
        // Every member exports as a bundled agent: the Framework keeps no
        // catalog to resolve a linked name against on import.
        m.members = None;
        m.agents = self
            .members
            .iter()
            .map(|member| {
                member
                    .to_package()
                    .map(|package| package.manifest().clone())
            })
            .collect::<Result<_, _>>()?;
        // Added agents export as bundled agents; their derived ids are not
        // portable, so the capability keeps its settings without them.
        if !self.members.is_empty() {
            for capability in m
                .capabilities
                .iter_mut()
                .filter(|c| super::members::carries_agents(c.id()))
            {
                if let Some(config) = capability.config_mut().as_object_mut() {
                    config.remove("agents");
                }
            }
        }
        m.max_iterations = self.max_iterations;
        m.parallel_tool_calls = self.parallel_tool_calls;
        m.communication = self
            .communication
            .is_explicit()
            .then_some(self.communication);
        m.network_access = self.network_access.clone();
        m.mcp_servers = everruns_core::agent_package::redact_mcp(&self.mcp_servers);
        m.tools.clear();
        for implementation in &self.capability_implementations {
            match implementation {
                CapabilityImplementation::Function(tool) if tool.approval().is_none() => m
                    .tools
                    .push(everruns_contracts::tool_types::ToolDefinition::function(
                        tool.name(),
                        tool.description(),
                        tool.schema().clone(),
                    )),
                _ => {
                    return Err(failure(
                        "bindings",
                        "code-defined capabilities, approval gates and interactive handlers require host code; export the original package instead",
                    ));
                }
            }
        }
        // A client-side tool needs no host code: the client runs it.
        m.tools.extend(
            self.client_tools
                .iter()
                .cloned()
                .map(everruns_contracts::tool_types::ToolDefinition::ClientSide),
        );
        crate::AgentPackage::new(m)
    }
}

impl AgentBuilder {
    /// Apply a portable file definition after binding any required custom tools.
    /// Provider credentials and channel transports remain host-owned.
    pub fn package(mut self, package: &crate::AgentPackage) -> Result<Self, crate::PackageError> {
        use crate::package::failure;
        let m = package.manifest();
        if m.setup.is_some() {
            return Err(failure(
                "setup",
                "resolve template setup before building an agent",
            ));
        }
        let files = package.0.files()?;
        if m.sandbox_policy.is_some() {
            return Err(failure(
                "sandbox_policy",
                "bind the hosted Sandbox policy explicitly",
            ));
        }
        // Bundled agents are built with this agent's providers in `build`;
        // linked agents (by name) must be added with `AgentBuilder::spawns` or
        // `AgentBuilder::threads_with`.
        for bundled in &m.agents {
            let bundled = crate::AgentPackage::new(bundled.clone())
                .map_err(|error| failure(&format!("agents.{}", bundled.name), error.to_string()))?;
            self.bundled_members.push(bundled);
        }
        self.linked_members = m.members.clone().unwrap_or_default();
        let registry = framework_capability_registry(false);
        for reference in &m.capabilities {
            if let Some(bound) = self
                .capabilities
                .iter()
                .find(|c| c.capability_ref().id() == reference.id())
            {
                if bound.capability_ref().config_value() != reference.config_value() {
                    return Err(failure(
                        "capabilities",
                        format!("bound config differs for {}", reference.id()),
                    ));
                }
                continue;
            }
            // A host capability (registered on the host services) is
            // resolved by name like a Framework one: that is how a host
            // supplies capabilities only it has, without ids.
            let host_resolves = self
                .host_services
                .as_ref()
                .is_some_and(|services| services.resolves(reference.id()).is_some());
            if !registry.has(reference.id())
                && !everruns_core::is_declarative_capability(reference.id())
                && !everruns_contracts::runtime::capabilities::injected::is_injected_capability(
                    reference.id(),
                )
                && !host_resolves
            {
                return Err(failure(
                    "capabilities",
                    format!(
                        "{} requires a host implementation or a Cargo feature",
                        reference.id()
                    ),
                ));
            }
            self = self.capability(reference.clone());
        }
        for required in &m.tools {
            // A package declares host-bound and client-run tools alike, so
            // the host says which: one it declared with
            // `AgentBuilder::client_tool` is run by the client and takes the
            // package's full definition; any other must be bound here.
            if let everruns_contracts::tool_types::ToolDefinition::ClientSide(tool) = required
                && let Some(declared) = self.client_tools.iter_mut().find(|t| t.name == tool.name)
            {
                *declared = tool.clone();
                continue;
            }
            let bound = self
                .tools
                .iter()
                .find(|tool| tool.name() == required.name())
                .ok_or_else(|| {
                    failure(
                        "tools",
                        format!(
                            "bind {} with AgentBuilder::tool before applying the package",
                            required.name()
                        ),
                    )
                })?;
            if bound.clone().into_function().schema() != required.parameters() {
                return Err(failure(
                    "tools",
                    format!("schema differs for {}", required.name()),
                ));
            }
        }
        // A placeholder is never sent literally as a credential to a server.
        let servers = match &package.1 {
            Some(servers) => servers.clone(),
            None => package.0.bind_mcp(|_| None)?,
        };
        // Without the `mcp` feature, any declared server is an error. Checked
        // outside the loop: a loop that always returns trips clippy's never_loop.
        #[cfg(not(feature = "mcp"))]
        if !servers.is_empty() {
            return Err(failure("mcpServers", "enable the mcp Cargo feature"));
        }
        #[cfg(feature = "mcp")]
        for (name, server) in servers {
            if let Some(preset) = &server.preset {
                if self.mcp_servers.iter().any(|bound| bound.name == name) {
                    continue;
                }
                return Err(failure(
                    "mcpServers",
                    format!(
                        "{preset}: bind {name} with AgentBuilder::mcp_server before applying the package"
                    ),
                ));
            }
            #[cfg(not(feature = "mcp-stdio"))]
            if server.transport_type == everruns_core::McpServerTransportType::Stdio {
                return Err(failure("mcpServers", "enable the mcp-stdio Cargo feature"));
            }
            self = self.mcp_server(crate::McpServer {
                name,
                inner: server,
            });
        }
        self.name = Some(m.name.clone());
        self.instructions = Some(m.instructions.clone());
        if self.model.is_none()
            && let Some(model) = &m.model
        {
            // Keep the manifest's provider key so a mismatched Agent provider
            // fails and host provider services can resolve it.
            self.model = Some(Model::on(
                model.spec.provider.to_string(),
                model.spec.model.clone(),
            ));
        }
        if let Some(model) = &m.model
            && self
                .providers
                .iter()
                .any(|p| p.id() != &model.spec.provider)
        {
            return Err(failure(
                "model",
                "bound provider does not match manifest provider",
            ));
        }
        self.initial_files.extend(files);
        self.max_iterations = m.max_iterations;
        self.parallel_tool_calls = m.parallel_tool_calls;
        self.communication = m.communication.unwrap_or_default();
        self.network_access = m.network_access.clone();
        if self.description.is_none() {
            self.description = m.description.clone();
        }
        self.package_manifest = Some(m.clone());
        Ok(self)
    }
}
