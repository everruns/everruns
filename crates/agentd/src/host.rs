//! What a node brings to the agents its clients define.
//!
//! A session carries its agent's definition: an Everruns agent package
//! manifest (instructions, model, capabilities, tools, MCP servers), sent
//! by the client when it creates the session. The runtime knows no agents.
//! A node binary supplies only what a definition cannot carry: model
//! providers with their credentials, and the code behind the tools a
//! definition names. Every turn rebuilds the agent from the definition, so
//! any node of any shard can run any session.

use std::collections::BTreeMap;
use std::sync::Arc;

use everruns::hosting::services::{DriverRegistry, HostProviders, HostServices};
use everruns::{Agent, AgentPackage, FunctionTool, Model};
use serde_json::Value;

/// What a node or executor serves for orgs on the data plane: their model
/// providers (`providers.rs`) and MCP credentials (`mcp.rs`).
#[derive(Clone)]
pub struct OrgServices {
    pub providers: HostProviders,
    pub mcp: Arc<crate::mcp::OrgMcp>,
    /// The operator-configured controller root used by legacy transports.
    /// Capability URLs themselves come from declarations or named services.
    pub controller: Option<String>,
    /// Operator-named service roots for MCP URLs such as
    /// `${services.catalog}/mcp`.
    pub services: BTreeMap<String, String>,
}

/// Hydrate the declared agent after operator-owned catalog composition and
/// named service expansion. No capability prefix implies an authority URL.
pub fn hydrate(
    host: &dyn Host,
    definition: &Value,
    orgs: Option<&OrgServices>,
) -> Result<Agent, String> {
    let projected = host
        .capability_catalog()
        .map(|catalog| catalog.project(definition))
        .transpose()?;
    let definition = projected.as_ref().unwrap_or(definition);
    let expanded = orgs
        .map(|orgs| expand_service_urls(definition, &orgs.services))
        .transpose()?
        .flatten();
    host.agent_with(expanded.as_ref().unwrap_or(definition), orgs)
}

/// Resolve operator-named service roots in capability and MCP server URLs.
/// Unknown or malformed templates reject the definition at hydration time.
pub fn expand_service_urls(
    definition: &Value,
    services: &BTreeMap<String, String>,
) -> Result<Option<Value>, String> {
    fn has_template(value: &Value, in_scope: bool) -> bool {
        match value {
            Value::Object(fields) => {
                (in_scope
                    && fields
                        .get("url")
                        .and_then(Value::as_str)
                        .is_some_and(|url| url.contains("${services.")))
                    || fields.iter().any(|(name, child)| {
                        has_template(
                            child,
                            in_scope
                                || name == "capabilities"
                                || name == "mcp_servers"
                                || name == "mcpServers",
                        )
                    })
            }
            Value::Array(items) => items.iter().any(|item| has_template(item, in_scope)),
            _ => false,
        }
    }

    if !has_template(definition, false) {
        return Ok(None);
    }

    fn rewrite(url: &mut String, services: &BTreeMap<String, String>) -> Result<bool, String> {
        let Some(rest) = url.strip_prefix("${services.") else {
            if url.contains("${services.") {
                return Err("service URL template must start the URL".into());
            }
            return Ok(false);
        };
        let (service, suffix) = rest
            .split_once('}')
            .ok_or_else(|| format!("invalid service URL template: {url}"))?;
        if !suffix.is_empty() && !suffix.starts_with('/') {
            return Err(format!("invalid service URL template: {url}"));
        }
        let base = services
            .get(service)
            .ok_or_else(|| format!("unknown service in URL: {service}"))?;
        *url = format!("{}{suffix}", base.trim_end_matches('/'));
        Ok(true)
    }

    fn visit(
        value: &mut Value,
        services: &BTreeMap<String, String>,
        in_scope: bool,
    ) -> Result<bool, String> {
        let mut changed = false;
        match value {
            Value::Object(fields) => {
                if in_scope && let Some(Value::String(url)) = fields.get_mut("url") {
                    changed |= rewrite(url, services)?;
                }
                for (name, child) in fields.iter_mut() {
                    let child_scope = in_scope
                        || name == "capabilities"
                        || name == "mcp_servers"
                        || name == "mcpServers";
                    changed |= visit(child, services, child_scope)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    changed |= visit(item, services, in_scope)?;
                }
            }
            _ => {}
        }
        Ok(changed)
    }

    let mut expanded = definition.clone();
    visit(&mut expanded, services, false).map(|changed| changed.then_some(expanded))
}

/// Provider cleanup supplied by the embedding application. The runtime owns
/// claim/finish/retry authority; the implementation receives only that claim's
/// existing session-scoped resolver and storage ports.
pub trait LeasedResourceCleanup: Send + Sync {
    fn cleanup<'a>(
        &'a self,
        resource: &'a everruns_contracts::runtime::LeasedResource,
        resolver: &'a dyn everruns_core::UserConnectionResolver,
        storage: &'a dyn everruns_core::session_services::SessionStorageStore,
    ) -> futures::future::BoxFuture<'a, anyhow::Result<String>>;
}

/// Releases a leased sandbox or browser session at its provider, with the
/// session's own connection (`everruns_capabilities::leased_cleanup`): the
/// default for [`StandardHost`], so a plain node does not leak what its
/// sessions left running.
struct ProviderLeaseCleanup;

impl LeasedResourceCleanup for ProviderLeaseCleanup {
    fn cleanup<'a>(
        &'a self,
        resource: &'a everruns_contracts::runtime::LeasedResource,
        resolver: &'a dyn everruns_core::UserConnectionResolver,
        storage: &'a dyn everruns_core::session_services::SessionStorageStore,
    ) -> futures::future::BoxFuture<'a, anyhow::Result<String>> {
        Box::pin(everruns_capabilities::leased_cleanup::cleanup_resource(
            resource, resolver, storage,
        ))
    }
}

pub trait Host: Send + Sync + 'static {
    /// Native capabilities explicitly composed by the embedding application.
    /// The generic binary supplies only the portable Framework catalog.
    fn capability_registry(&self) -> Arc<everruns_core::capabilities::CapabilityRegistry> {
        portable_registry()
    }

    /// Operator-owned composition data; never selected by a session/tool.
    fn capability_catalog(
        &self,
    ) -> Option<Arc<everruns_contracts::runtime::capability_catalog::CapabilityCatalog>> {
        None
    }

    /// Provider-specific release code. Missing support remains a retryable
    /// cleanup failure; a generic host never pretends a lease was released.
    fn lease_cleanup(&self) -> Option<Arc<dyn LeasedResourceCleanup>> {
        None
    }

    /// Optional executor for organization-selected decision models. Without
    /// one, the neutral decision service reports unavailable and never falls
    /// back to deployment credentials for an organization-selected model.
    fn decision_model_executor(
        &self,
    ) -> Option<Arc<dyn everruns_contracts::runtime::connection_services::DecisionModelExecutor>>
    {
        None
    }

    /// Build the agent `definition` describes, or say why this node cannot.
    fn agent(&self, definition: &Value) -> Result<Agent, String>;

    /// [`agent`](Self::agent), where `orgs` serves what orgs on the data
    /// plane bring: the model providers this host does not serve itself,
    /// and the credentials of their MCP servers.
    fn agent_with(&self, definition: &Value, orgs: Option<&OrgServices>) -> Result<Agent, String> {
        let _ = orgs;
        self.agent(definition)
    }

    /// The tools this node offers, as a definition's `tools` entries.
    fn tools(&self) -> Vec<Value> {
        Vec::new()
    }

    /// Add the model drivers this build brings beyond the open-source set,
    /// for org providers whose type names one (`providers::drivers`).
    fn register_drivers(&self, drivers: &mut DriverRegistry) {
        let _ = drivers;
    }
}

type ToolFactory = Arc<dyn Fn() -> FunctionTool + Send + Sync>;
type ModelFactory = Arc<dyn Fn(&str) -> Option<Model> + Send + Sync>;
type DriverFactory = Arc<dyn Fn(&mut DriverRegistry) + Send + Sync>;
/// Catalog ids a host serves with its own implementation.
type CapabilityOverrides = BTreeMap<&'static str, Arc<dyn everruns_core::capabilities::Capability>>;

/// A host built from named tools and model providers.
///
/// A definition's `tools` are bound by name from the tools registered here;
/// its `capabilities` are the Framework's, the platform ones this crate
/// implements, or the registry supplied by the deployment;
/// its `model.provider` must be registered here.
#[derive(Default, Clone)]
pub struct StandardHost {
    tools: BTreeMap<String, ToolFactory>,
    capabilities: Option<Arc<everruns_core::capabilities::CapabilityRegistry>>,
    providers: BTreeMap<String, ModelFactory>,
    lease_cleanup: Option<Arc<dyn LeasedResourceCleanup>>,
    decision_executor:
        Option<Arc<dyn everruns_contracts::runtime::connection_services::DecisionModelExecutor>>,
    /// The agents' outbound boundary, when not the Framework's own.
    egress: Option<Arc<dyn everruns_core::EgressService>>,
    /// Model drivers beyond the open-source set.
    drivers: Vec<DriverFactory>,
    /// The deployment's own web search, offered to every agent whose
    /// definition reaches `web_search` ([`Self::hosted_web_search`]).
    web_search: Option<Arc<dyn everruns_core::capabilities::Capability>>,
}

impl StandardHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// Compose application capabilities without coupling the runtime crate to
    /// an application's integration catalog or embedded documentation.
    pub fn with_capability_registry(
        mut self,
        registry: Arc<everruns_core::capabilities::CapabilityRegistry>,
    ) -> Self {
        self.capabilities = Some(registry);
        self
    }

    pub fn with_lease_cleanup(mut self, cleanup: Arc<dyn LeasedResourceCleanup>) -> Self {
        self.lease_cleanup = Some(cleanup);
        self
    }

    pub fn with_decision_model_executor(
        mut self,
        executor: Arc<dyn everruns_contracts::runtime::connection_services::DecisionModelExecutor>,
    ) -> Self {
        self.decision_executor = Some(executor);
        self
    }

    /// Offer a tool to every definition that names it.
    pub fn tool(mut self, factory: impl Fn() -> FunctionTool + Send + Sync + 'static) -> Self {
        let name = everruns_core::tools::Tool::name(&factory()).to_string();
        self.tools.insert(name, Arc::new(factory));
        self
    }

    /// Serve the models of provider `key` (a definition's `model.provider`):
    /// `factory` gets the model id and returns the model with its provider,
    /// or `None` for a model it does not serve. Credentials stay on the node.
    pub fn provider(
        mut self,
        key: &str,
        factory: impl Fn(&str) -> Option<Model> + Send + Sync + 'static,
    ) -> Self {
        // Provider names match as the Engine matches them (`ProviderKey`:
        // trimmed, any case): the control plane names a provider by its
        // display name, such as "LlmSim".
        self.providers.insert(
            everruns_contracts::runtime_provider::ProviderKey::new(key)
                .as_str()
                .to_owned(),
            Arc::new(factory),
        );
        self
    }

    /// Serve org providers of the types `register` adds to the registry, as
    /// a distribution's own binary does for its managed models.
    ///
    /// ```
    /// use everruns_agentd::StandardHost;
    ///
    /// let host = StandardHost::new().drivers(|registry| {
    ///     everruns_llmsim::register_driver(registry);
    /// });
    /// # let _ = host;
    /// ```
    pub fn drivers(
        mut self,
        register: impl Fn(&mut DriverRegistry) + Send + Sync + 'static,
    ) -> Self {
        self.drivers.push(Arc::new(register));
        self
    }

    /// Offer the deployment's own web search to every agent that uses
    /// `web_search`: Automatic tries it after the organization's accounts and
    /// before free search, as the control plane's Web search page shows it.
    ///
    /// Decision: a distribution's search (SaaS: Everruns search, billed per
    /// call through its permit gate) runs where the turn runs. With the v1
    /// worker retired, the executor is the only place that can call it, so
    /// the host brings it as it brings model drivers; the open-source build
    /// registers none.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use everruns_agentd::StandardHost;
    /// use everruns_integrations::web_search::{BraveSearchDriver, HostedWebSearch};
    ///
    /// let search = HostedWebSearch::new(
    ///     "Deployment search",
    ///     "Search included with this deployment",
    ///     Arc::new(BraveSearchDriver::new("platform-key".to_string())),
    /// );
    /// let host = StandardHost::new().hosted_web_search(search);
    /// # let _ = host;
    /// ```
    pub fn hosted_web_search(
        mut self,
        hosted: everruns_integrations::web_search::HostedWebSearch,
    ) -> Self {
        self.web_search = Some(Arc::new(
            everruns_integrations::web_search::WebSearchCapability::default().and_hosted(hosted),
        ));
        self
    }

    /// Send the agents' outbound calls (MCP servers, web tools) through
    /// `egress`: a test node answers its stub servers in process with it.
    pub fn egress(mut self, egress: Arc<dyn everruns_core::EgressService>) -> Self {
        self.egress = Some(egress);
        self
    }

    /// Catalog capabilities this host serves with its own implementation.
    fn overrides(&self) -> CapabilityOverrides {
        let mut overrides = CapabilityOverrides::new();
        if let Some(search) = &self.web_search {
            overrides.insert(
                everruns_integrations::web_search::WEB_SEARCH_CAPABILITY_ID,
                search.clone(),
            );
        }
        overrides
    }

    /// The tool schemas this host offers, for clients writing definitions.
    pub fn tool_definitions(&self) -> Vec<Value> {
        self.tools
            .values()
            .filter_map(|factory| {
                use everruns_core::tools::Tool as _;
                let tool = factory();
                // A tool definition is plain data with string keys, so it
                // always serializes; one that did not would be left out.
                serde_json::to_value(everruns_contracts::tool_types::ToolDefinition::function(
                    tool.name(),
                    tool.description(),
                    tool.parameters_schema(),
                ))
                .ok()
            })
            .collect()
    }
}

/// Parse and validate a definition as an Everruns agent package.
pub fn package(definition: &Value) -> Result<AgentPackage, String> {
    package_with_bindings(definition).map(|(package, _)| package)
}

/// [`package`], its MCP header placeholders taken out to be filled per call
/// (`mcp.rs`).
pub fn package_with_bindings(
    definition: &Value,
) -> Result<(AgentPackage, crate::mcp::Bindings), String> {
    let mut manifest: everruns::AgentManifest =
        serde_json::from_value(definition.clone()).map_err(|e| e.to_string())?;
    let bindings = crate::mcp::take_bindings(&mut manifest.mcp_servers);
    // Retired delegation ids (`subagents`, `agent_handoff`, `coordination`,
    // `run_conversation`) become the current ones before anything reads them.
    manifest.capabilities =
        everruns_contracts::capability::delegation::canonicalize_delegation_capabilities(
            &manifest.capabilities,
        );
    // Decision: a definition's bundled agents are members this agent hands
    // work to. In a shard a member is its own durable session, created by a
    // hand-off tool from the member's definition, not an in-process member
    // of this turn; so they do not reach the Everruns builder.
    manifest.agents.clear();
    manifest.members = Some(Vec::new());
    // A definition is the control plane's compiled declaration: it may carry
    // no instructions (a harness with no prompt and no agent).
    let package = AgentPackage::compiled(manifest).map_err(|e| e.to_string())?;
    Ok((package, bindings))
}

impl Host for StandardHost {
    fn lease_cleanup(&self) -> Option<Arc<dyn LeasedResourceCleanup>> {
        Some(
            self.lease_cleanup
                .clone()
                .unwrap_or_else(|| Arc::new(ProviderLeaseCleanup)),
        )
    }
    fn decision_model_executor(
        &self,
    ) -> Option<Arc<dyn everruns_contracts::runtime::connection_services::DecisionModelExecutor>>
    {
        Some(
            self.decision_executor.clone().unwrap_or_else(|| {
                Arc::new(everruns_integrations::typesafe::BoundDecisionExecutor)
            }),
        )
    }

    fn capability_registry(&self) -> Arc<everruns_core::capabilities::CapabilityRegistry> {
        self.capabilities.clone().unwrap_or_else(portable_registry)
    }
    fn agent(&self, definition: &Value) -> Result<Agent, String> {
        self.agent_with(definition, None)
    }

    fn agent_with(&self, definition: &Value, orgs: Option<&OrgServices>) -> Result<Agent, String> {
        let (package, bindings) = package_with_bindings(definition)?;
        let manifest = package.manifest();
        let mut builder = Agent::builder();
        for tool in &manifest.tools {
            if let Some(factory) = self.tools.get(tool.name()) {
                builder = builder.tool(factory());
                continue;
            }
            // Decision: a declared tool this node has no code for is run by
            // the client (the console's page tools, a session's own client
            // tools); its calls park until the client answers. A package
            // declares both kinds alike, so the node's registry decides.
            let everruns_contracts::tool_types::ToolDefinition::ClientSide(client) = tool else {
                return Err(format!("this node has no tool {}", tool.name()));
            };
            builder = builder.client_tool(
                client.name.clone(),
                client.description.clone(),
                client.parameters.clone(),
            );
        }
        // Decision: the `tool_approval` capability an agent names is served
        // here, its decisions kept in the session's storage
        // (`DurableToolApprover`), so a risky call parks the turn as a
        // tool marked for approval does. Registered, not activated, and only
        // for an agent that names it: a registered one would stand in for
        // the gate of tools marked for approval (`durable_approvals`) and
        // let them run unasked.
        let mut services = HostServices::new();
        if let Some(egress) = &self.egress {
            services = services.egress(egress.clone());
        }
        if manifest
            .capabilities
            .iter()
            .any(|c| c.id() == everruns_core::builtins::TOOL_APPROVAL_CAPABILITY_ID)
        {
            services = services.register(
                everruns_core::builtins::ToolApprovalCapability::new(Arc::new(
                    everruns_core::builtins::DurableToolApprover,
                ))
                .with_reviewer(Arc::new(everruns_core::builtins::ModelToolReviewer)),
            );
        }
        // A managed sandbox the control plane pinned for the session
        // (`sandbox.rs`): its provider key and the workspace sync come from
        // the activation, so the capability is the platform's own.
        if manifest.capabilities.iter().any(|c| {
            c.id() == everruns_capabilities::session_sandbox::SESSION_SANDBOX_CAPABILITY_ID
        }) {
            services =
                services.register(everruns_capabilities::capabilities::SessionSandboxCapability);
        }
        // Schedules live in the session's shard state (`platform.rs`); the
        // activation's schedule store reaches them.
        if manifest.capabilities.iter().any(|c| {
            c.id() == everruns_capabilities::capabilities::session_schedule::SESSION_SCHEDULE_CAPABILITY_ID
        }) {
            services =
                services.register(everruns_capabilities::capabilities::SessionScheduleCapability);
        }
        // Spawned agents run as sessions of their own through the
        // activation's platform store (`subagents.rs`). A Framework built with
        // `local` already carries the capability (feature unification), and
        // registering it twice refuses the agent as a duplicate.
        let spawn_id = everruns_capabilities::capabilities::SPAWN_AGENTS_CAPABILITY_ID;
        if manifest.capabilities.iter().any(|c| c.id() == spawn_id)
            && !everruns::hosting::services::is_framework_capability(spawn_id)
        {
            services =
                services.register(everruns_capabilities::capabilities::SpawnAgentsCapability);
        }
        services = registered_capabilities(
            services,
            &manifest.capabilities,
            &self.capability_registry(),
            &self.overrides(),
        );
        let model = match (manifest.model.as_ref(), orgs) {
            (Some(spec), orgs) => {
                // A direct host provider takes precedence over the org's provider.
                let local = self
                    .providers
                    .get(spec.spec.provider.as_str())
                    .and_then(|factory| factory(&spec.spec.model));
                match (local, orgs) {
                    (Some(model), _) => model,
                    (None, Some(orgs)) => {
                        services = services.providers(orgs.providers.clone());
                        Model::on(spec.spec.provider.as_str(), spec.spec.model.as_str())
                    }
                    (None, None) => {
                        return Err(format!(
                            "this node does not serve {} on {}",
                            spec.spec.model, spec.spec.provider
                        ));
                    }
                }
            }
            (None, Some(orgs)) => {
                // An empty organization can open a chat during provider setup.
                // The empty provider identity never resolves credentials.
                services = services.providers(orgs.providers.clone());
                Model::on("", "unconfigured")
            }
            (None, None) => return Err("the definition names no model".into()),
        };
        // An org's MCP servers get their credentials per call, from the
        // calling session's org (`mcp.rs`).
        // Operator-discovered per-turn servers too, and declared
        // capabilities' servers a session token.
        if let Some(orgs) = orgs
            && (!manifest.mcp_servers.is_empty()
                || orgs.mcp.has_turn_discovery()
                || manifest.capabilities.iter().any(|c| {
                    everruns_contracts::runtime::capabilities::injected::is_injected_capability(
                        c.id(),
                    )
                }))
        {
            services = services.shared_mcp_auth(orgs.mcp.provider_for_agent(bindings));
        }
        // Decision: a session's workspace is its own durable one in the
        // shard, so its file tools may write it, as the platform's workers
        // allow (hidden and sensitive paths stay denied by the policy).
        builder
            .host_services(services)
            // A compiled declaration may carry no instructions (`package`).
            .allow_blank_instructions()
            .model(model)
            .package(&package)
            .map_err(|e| e.to_string())?
            .workspace_policy(everruns::WorkspacePolicy::read_write())
            // A tool that needs approval parks the turn until a person
            // answers through `POST /v1/sessions/{id}/tool-approvals`: a
            // shard never holds a turn open on a callback.
            .durable_approvals()
            .build()
            .map_err(|e| e.to_string())
    }

    fn register_drivers(&self, drivers: &mut DriverRegistry) {
        for register in &self.drivers {
            register(drivers);
        }
    }

    fn tools(&self) -> Vec<Value> {
        self.tool_definitions()
    }
}

/// The generic binary's portable catalog. Product composition is an embedder's
/// responsibility and is passed through `Host::capability_registry`.
pub(crate) fn portable_registry() -> Arc<everruns_core::capabilities::CapabilityRegistry> {
    static REGISTRY: std::sync::OnceLock<Arc<everruns_core::capabilities::CapabilityRegistry>> =
        std::sync::OnceLock::new();
    REGISTRY
        .get_or_init(|| {
            let mut registry = everruns_capabilities::capabilities::portable_capability_registry();
            // Everything that runs on a node alone; capabilities that read
            // control-plane data are left to the control plane.
            everruns_capabilities::capabilities::register_node_capabilities(
                &mut registry,
                everruns_core::DeploymentGrade::from_env(),
            );
            register_preset_natives(&mut registry);
            Arc::new(registry)
        })
        .clone()
}

/// The native capabilities the Worker and Coding presets name beyond the
/// portable builtins, so every preset runs on the generic binary without the
/// hosted composition. Each one works on a node alone: Bashkit is in-process,
/// fetch and search use the node's own egress and keys, task records live in
/// the session's store, the code tools run in the session's sandbox, and the
/// GitHub tools fall back to a `GITHUB_TOKEN` session secret when no control
/// plane lends a connection.
fn register_preset_natives(registry: &mut everruns_core::capabilities::CapabilityRegistry) {
    use everruns_contracts::runtime::capabilities::IntegrationPlugin;
    registry.register(everruns_integrations::bashkit::BashkitShellCapability);
    registry.register(everruns_integrations::web_fetch::WebFetchCapability::new());
    registry.register(everruns_integrations::web_search::WebSearchCapability::default());
    registry.register(everruns_integrations::image_generation::ImageGenerationCapability::new());
    registry.register(everruns_capabilities::capabilities::session_tasks::SessionTasksCapability);
    registry.register(everruns_capabilities::capabilities::SpawnAgentsCapability);
    let plugins: Vec<&IntegrationPlugin> = everruns_integrations::github::CAPABILITY_PLUGINS
        .iter()
        .chain(everruns_coding::CAPABILITY_PLUGINS)
        .collect();
    registry.register_plugins(plugins, |plugin| plugin.feature_flag.is_none());
    register_node_integrations(registry, everruns_core::DeploymentGrade::from_env());
}

/// The integrations that run on a node with the session's own keys:
/// sandbox providers, browsers, search providers, video and the Bashkit
/// code mode. Each stays behind its feature flag, decided for `grade` as the
/// hosted catalog decides it.
fn register_node_integrations(
    registry: &mut everruns_core::capabilities::CapabilityRegistry,
    grade: everruns_core::DeploymentGrade,
) {
    use everruns_integrations as i;
    let flags: Vec<_> = [
        i::boxd::FEATURE_FLAGS,
        i::daytona::FEATURE_FLAGS,
        i::e2b::FEATURE_FLAGS,
    ]
    .into_iter()
    .flatten()
    .collect();
    let plugins = [
        i::bashkit::shell_code_mode::CAPABILITY_PLUGINS,
        i::boxd::CAPABILITY_PLUGINS,
        i::browserless::CAPABILITY_PLUGINS,
        i::cursor::CAPABILITY_PLUGINS,
        i::daytona::CAPABILITY_PLUGINS,
        i::duckduckgo::CAPABILITY_PLUGINS,
        i::e2b::CAPABILITY_PLUGINS,
        i::modal::CAPABILITY_PLUGINS,
        i::parallel::CAPABILITY_PLUGINS,
        i::video_generation::CAPABILITY_PLUGINS,
    ];
    // Brave's catalog plugin also brings the control plane's key connector;
    // the capability alone reads the session's key.
    registry.register(i::brave_search::BraveSearchCapability);
    // Third-party services an agent reaches with its own connection: TypeSafe
    // judgments (`jev`), ARD registries (`resource_discovery`) and AgentID
    // sign-in through the agent's AgentMail inbox (`agentid`).
    registry.register(i::typesafe::JevCapability);
    registry.register(everruns_ard::ResourceDiscoveryCapability);
    registry.register(everruns_integrations_experimental::agentid::AgentIdCapability);
    registry.register_plugins(plugins.into_iter().flatten(), |plugin| {
        plugin.feature_flag.is_none_or(|flag| {
            everruns_core::feature_flag_available(flag, flags.iter().copied(), grade)
        })
    });
}

/// Register on `services` the hosted capabilities `named` reaches (with the
/// ones they depend on) that neither the Framework nor this host already
/// serves.
///
/// The registry is portable by default. A distribution can provide its own
/// catalog. Only what the agent names is registered: a registered
/// capability can change a turn even unnamed (as `tool_approval` would).
/// What a capability's tools need at call time (an org's keys, the control
/// plane's stores) is checked per capability by the matrix in
/// `shard-testkit/tests/capabilities.rs`.
///
/// A capability in `overrides` (the host's own, such as its web search) is
/// registered in place of the catalog's, dependencies followed the same way.
fn registered_capabilities(
    mut services: HostServices,
    named: &[everruns::CapabilityRef],
    registry: &everruns_core::capabilities::CapabilityRegistry,
    overrides: &CapabilityOverrides,
) -> HostServices {
    let served: std::collections::BTreeSet<String> =
        services.capability_ids().into_iter().collect();
    let mut seen = std::collections::BTreeSet::new();
    let mut queue: Vec<String> = named.iter().map(|c| c.id().to_owned()).collect();
    while let Some(id) = queue.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let Some(capability) = overrides
            .get(id.as_str())
            .cloned()
            .or_else(|| registry.get(&id).cloned())
        else {
            continue;
        };
        // Decision: a capability the Framework or this host already serves
        // is not registered again, but what it depends on is still followed:
        // the Framework's `spawn_agents` needs `session_tasks` for its task
        // tools, which nothing else registers.
        queue.extend(capability.dependencies().into_iter().map(str::to_owned));
        if !served.contains(&id) && !everruns::hosting::services::is_framework_capability(&id) {
            services = services.register_shared(capability.clone());
        }
    }
    services
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every built-in harness preset runs on the generic agentd binary: each
    /// capability it names is in the portable catalog, served by the
    /// Framework, or a host override. The hosted composition is not needed.
    #[test]
    fn every_harness_preset_builds_on_the_generic_registry() {
        let registry = portable_registry();
        let overrides = StandardHost::new().overrides();
        for preset in everruns_contracts::capability::BuiltInHarnessPreset::ALL {
            let missing: Vec<String> = preset
                .effective_capabilities()
                .iter()
                .map(|capability| capability.capability_id().to_string())
                .filter(|id| {
                    !registry.has(id)
                        && !everruns::hosting::services::is_framework_capability(id)
                        && !overrides.contains_key(id.as_str())
                })
                .collect();
            assert!(
                missing.is_empty(),
                "{} names capabilities generic agentd cannot serve: {missing:?}",
                preset.name()
            );
            assert!(everruns::Harness::by_name(preset.name()).is_some());
        }
    }

    #[test]
    fn named_service_templates_resolve_only_mcp_urls() {
        let definition = serde_json::json!({
            "mcpServers": { "one": { "url": "${services.catalog}/mcp" } },
            "capabilities": [
                { "ref": "mcp_tools", "config": {
                    "mcp_servers": { "two": { "url": "${services.catalog}/nested/mcp" } }
                }},
                { "ref": "custom", "config": { "url": "${services.catalog}/capability" } }
            ],
            "other": "${services.catalog}/leave-alone"
        });
        let roots = BTreeMap::from([("catalog".into(), "https://catalog.example/api".into())]);
        let expanded = expand_service_urls(&definition, &roots).unwrap().unwrap();
        assert_eq!(
            expanded["mcpServers"]["one"]["url"],
            "https://catalog.example/api/mcp"
        );
        assert_eq!(
            expanded["capabilities"][0]["config"]["mcp_servers"]["two"]["url"],
            "https://catalog.example/api/nested/mcp"
        );
        assert_eq!(
            expanded["capabilities"][1]["config"]["url"],
            "https://catalog.example/api/capability"
        );
        assert_eq!(expanded["other"], definition["other"]);
        assert!(expand_service_urls(&expanded, &roots).unwrap().is_none());
    }

    #[test]
    fn unknown_or_embedded_service_templates_are_refused() {
        let roots = BTreeMap::new();
        for url in [
            "${services.missing}/mcp",
            "https://example/${services.missing}/mcp",
        ] {
            let definition = serde_json::json!({
                "mcpServers": { "one": { "url": url } }
            });
            assert!(expand_service_urls(&definition, &roots).is_err());
        }
    }

    #[test]
    fn hosted_session_can_be_created_before_a_model_is_selected() {
        let host = StandardHost::new();
        let definition = serde_json::json!({
            "schema_version": 1,
            "name": "first-chat",
            "instructions": "Help the user."
        });
        let orgs = OrgServices {
            providers: Arc::new(crate::providers::OrgProviders::default()).host_providers(&host),
            mcp: Arc::new(crate::mcp::OrgMcp::from_env()),
            controller: None,
            services: BTreeMap::new(),
        };

        assert!(host.agent_with(&definition, Some(&orgs)).is_ok());
        assert!(host.agent(&definition).is_err());
    }

    /// A session with no agent on a harness with no prompt: the control
    /// plane's declaration carries no instructions, and the executor still
    /// builds its agent, as the platform's workers run it.
    #[test]
    fn a_definition_without_instructions_builds_an_agent() {
        let host = StandardHost::new();
        let definition = serde_json::json!({
            "schema_version": 1,
            "name": "generic",
            "instructions": ""
        });
        let orgs = OrgServices {
            providers: Arc::new(crate::providers::OrgProviders::default()).host_providers(&host),
            mcp: Arc::new(crate::mcp::OrgMcp::from_env()),
            controller: None,
            services: BTreeMap::new(),
        };
        if let Err(error) = host.agent_with(&definition, Some(&orgs)) {
            panic!("no agent built: {error}");
        }
    }

    /// Every capability plain agentd registers builds into an agent on a
    /// node with no control plane: no controller, no injected services, only
    /// the node's own providers and MCP.
    #[test]
    fn every_registered_capability_builds_without_a_control_plane() {
        let host = StandardHost::new();
        let orgs = OrgServices {
            providers: Arc::new(crate::providers::OrgProviders::default()).host_providers(&host),
            mcp: Arc::new(crate::mcp::OrgMcp::from_env()),
            controller: None,
            services: BTreeMap::new(),
        };
        let mut failed = Vec::new();
        for capability in host.capability_registry().list() {
            let id = capability.id();
            let definition = serde_json::json!({
                "schema_version": 1,
                "name": "node-only",
                "instructions": "Help.",
                "capabilities": [{ "ref": id }],
            });
            // A capability that needs its own settings (dreaming's
            // destinations, a desktop's provider) refuses an empty config;
            // that is the agent author's to give, not a missing service.
            if let Err(error) = host.agent_with(&definition, Some(&orgs))
                && !error.to_string().contains("missing field")
            {
                failed.push(format!("{id}: {error}"));
            }
        }
        assert!(failed.is_empty(), "{failed:#?}");
    }

    /// The capabilities only the hosted composition serves read
    /// control-plane data; anything else belongs in plain agentd.
    #[test]
    fn plain_agentd_leaves_only_control_plane_capabilities_out() {
        let plain = portable_registry();
        for id in [
            "session_schedule",
            "session_sql_database",
            "tool_approval",
            "threads",
            "coordinator",
            "session_sandbox",
            "daytona",
            "browserless",
            "brave_search",
            "duckduckgo",
            "shell_code_mode",
            "slack_model_view",
            "jev",
            "resource_discovery",
            "agentid",
            "citation_retrieval",
            "citation_web",
            "citation_verification",
            "published_views",
            // Retired shells: resolve everywhere, contribute nothing.
            "data_knowledge",
            "platform_management",
        ] {
            assert!(plain.has(id), "{id} runs on a node alone");
        }
        for id in [
            "slack",
            "knowledge",
            "platform",
            "user_mcp",
            "plugins",
            "model_scout",
            "openrouter_workspace",
        ] {
            assert!(!plain.has(id), "{id} reads control-plane data");
        }
    }

    /// A stand-in for a distribution's search backend.
    struct DeploymentSearch;

    #[async_trait::async_trait]
    impl everruns_contracts::runtime::web_search::SearchDriver for DeploymentSearch {
        fn id(&self) -> &str {
            "deployment"
        }
        fn label(&self) -> &str {
            "Deployment search"
        }
        fn capabilities(
            &self,
        ) -> everruns_contracts::runtime::web_search::SearchDriverCapabilities {
            Default::default()
        }
        fn egress_hosts(&self) -> &'static [&'static str] {
            &[]
        }
        async fn search(
            &self,
            _: &everruns_contracts::runtime::web_search::SearchRequest,
            _: &everruns_contracts::runtime::web_search::SearchContext,
        ) -> Result<
            everruns_contracts::runtime::web_search::SearchResponse,
            everruns_contracts::runtime::web_search::SearchFailure,
        > {
            Ok(everruns_contracts::runtime::web_search::SearchResponse {
                hits: vec![everruns_contracts::runtime::web_search::SearchHit::new(
                    "Tokio",
                    "https://tokio.rs/",
                )],
                answer: None,
                notes: Vec::new(),
                exchanges: Vec::new(),
            })
        }
    }

    fn with_deployment_search() -> StandardHost {
        StandardHost::new().hosted_web_search(
            everruns_integrations::web_search::HostedWebSearch::new(
                "Deployment search",
                "Search included with this deployment",
                Arc::new(DeploymentSearch),
            ),
        )
    }

    fn web_search_ref() -> Vec<everruns::CapabilityRef> {
        vec![everruns::CapabilityRef::new("web_search")]
    }

    /// The executor runs the deployment's own search: Automatic tries it
    /// before free search, as on the control plane's Web search page.
    #[tokio::test]
    async fn an_agent_naming_web_search_gets_the_deployment_search() {
        let host = with_deployment_search();
        let overrides = host.overrides();
        let search = overrides
            .get(everruns_integrations::web_search::WEB_SEARCH_CAPABILITY_ID)
            .expect("the host serves web_search");
        let tool = search.tools().pop().expect("web_search tool");
        let result = tool
            .execute(serde_json::json!({"query": "tokio"}))
            .await
            .into_tool_result("call_1", "web_search");
        let details = result.details.expect("details");
        assert_eq!(details["plan"], serde_json::json!(["hosted", "free"]));
        assert_eq!(details["provider"], "hosted");
        assert_eq!(details["provider_label"], "Deployment search");

        let services = registered_capabilities(
            HostServices::new(),
            &web_search_ref(),
            &host.capability_registry(),
            &overrides,
        );
        assert_eq!(
            services
                .capability_ids()
                .iter()
                .filter(|id| id.as_str() == "web_search")
                .count(),
            1,
            "registered once, in place of the catalog's"
        );
    }

    /// Without a deployment search the catalog's serves the agent, and a
    /// host's search never reaches an agent that does not name it.
    #[test]
    fn the_catalog_search_serves_when_the_host_brings_none() {
        assert!(StandardHost::new().overrides().is_empty());
        let mut catalog = everruns_capabilities::capabilities::portable_capability_registry();
        catalog.register(everruns_integrations::web_search::WebSearchCapability::default());
        let services = registered_capabilities(
            HostServices::new(),
            &web_search_ref(),
            &catalog,
            &CapabilityOverrides::new(),
        );
        assert!(
            services
                .capability_ids()
                .contains(&"web_search".to_string())
        );

        let unnamed = registered_capabilities(
            HostServices::new(),
            &[],
            &portable_registry(),
            &with_deployment_search().overrides(),
        );
        assert!(unnamed.capability_ids().is_empty());
    }

    #[test]
    fn an_agent_with_the_deployment_search_builds() {
        let host = with_deployment_search();
        let definition = serde_json::json!({
            "schema_version": 1,
            "name": "researcher",
            "instructions": "Look things up.",
            "capabilities": ["web_search"]
        });
        let orgs = OrgServices {
            providers: Arc::new(crate::providers::OrgProviders::default()).host_providers(&host),
            mcp: Arc::new(crate::mcp::OrgMcp::from_env()),
            controller: None,
            services: BTreeMap::new(),
        };
        if let Err(error) = host.agent_with(&definition, Some(&orgs)) {
            panic!("no agent built: {error}");
        }
    }
}

/// Layer the selected service over existing activation extensions, preserving
/// an explicitly supplied per-turn executor and every other embedder service.
pub(crate) fn attach_decision_executor(
    mut backends: everruns_core::host::HostBackends,
    executor: Option<
        &Arc<dyn everruns_contracts::runtime::connection_services::DecisionModelExecutor>,
    >,
) -> everruns_core::host::HostBackends {
    use everruns_contracts::runtime::connection_services::DecisionModelExecutorExt;
    let Some(executor) = executor.cloned() else {
        return backends;
    };
    let embedder = backends.tool_context_extensions_factory.take();
    backends.tool_context_extensions_factory = Some(Arc::new(move |org, session| {
        let mut extensions = embedder
            .as_ref()
            .map(|factory| factory(org, session))
            .unwrap_or_default();
        if extensions.get::<DecisionModelExecutorExt>().is_none() {
            extensions.insert(Arc::new(DecisionModelExecutorExt(executor.clone())));
        }
        extensions
    }));
    backends
}

#[cfg(test)]
#[path = "host_services_tests.rs"]
mod service_tests;
