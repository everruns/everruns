//! Runtime credential and pushed-policy adapters for one activation.
//!
//! The operator selects the credential server. A closed credential protocol
//! carries no target URL or arbitrary command, and signed session context binds
//! its group, input, and principal. Refusal never falls back to another service.
//! Knowledge and session spend are separately declared runtime query services;
//! this adapter contains no product command dispatcher or model tool catalog.
//! Typed approval, egress, helper-model and web-search policy is read as a
//! controller-owned RuntimePolicy, independently of credential records.

use std::sync::{Arc, Once, Weak};

use crate::credential_resolver::{McpConnections, call_secret};
use async_trait::async_trait;
use everruns_contracts::dataplane::web_search_key_secret;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::runtime::capabilities::injected::{
    CREDENTIAL_TOOL, CredentialCall, CredentialError,
};
use everruns_contracts::runtime::credential_services::{
    CapturePlan, CapturePreparation, CapturedCredential, CredentialInfo, CredentialInvocation,
    CredentialService, ResolvedCredential,
};
use everruns_contracts::runtime::organization::org_public_id_from_internal;
use everruns_contracts::runtime::resource_access::CredentialUsage;
use everruns_contracts::runtime::web_search::WebSearchOrgSettings;
use everruns_contracts::runtime::{OrgEgressAllowlist, OrgEgressGrant};
use everruns_contracts::session_sandbox::SessionSandboxCredential;
use everruns_contracts::tool_approval_policy::{PersonalToolApproval, SessionToolApprovalPolicy};
use everruns_contracts::typed_id::{MessageId, OrgId, SessionId};
use everruns_core::connection_services::{
    DecisionModelBinding, DecisionModelExecutorExt, GitHubAccess, ImageModelBinding,
    McpResolvedCredential, ProviderCredentialStore, ProviderCredentials, ServiceApiKeyConnection,
    SystemDecisionModel, UserConnectionResolver,
};
use everruns_core::host::HostBackends;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::mcp::{Acting, ControllerServer};
use crate::providers::OrgMaterial;

/// The `input_message_id` of a lookup for the turn the session has open.
pub const OPEN_TURN: &str = "open";

/// One org's pushed settings and its declared credential capability.
#[derive(Clone)]
pub struct OrgLookups {
    material: Weak<dyn OrgMaterial>,
    org: String,
    /// A credential adapter belongs to one activation; org-only policy reads have none.
    session: Option<SessionId>,
}

impl OrgLookups {
    /// Calls only a typed credential operation. The signing authority and
    /// target are host material, never caller-supplied arguments.
    pub(crate) async fn credential(
        &self,
        call: CredentialCall,
        params: Value,
    ) -> Result<std::result::Result<Value, CredentialError>> {
        let material = self
            .material
            .upgrade()
            .ok_or_else(|| AgentLoopError::store("the executor is stopping"))?;
        let session = params["session_id"]
            .as_str()
            .and_then(|id| SessionId::parse(id).ok());
        if session != self.session
            || session.is_none()
            || session.and_then(|id| material.tenant(id)).as_deref() != Some(self.org.as_str())
        {
            return Ok(Err(CredentialError::bad_request(
                "a credential lookup needs a session in its own group",
            )));
        }
        match credentials_server(&self.material, &material, &params) {
            Some(Ok(server)) => credential_once_recorded(&server, call, params).await,
            Some(Err(refused)) => Ok(Err(refused)),
            // A standalone host without a credential capability has no grants.
            None => Ok(Ok(Value::Null)),
        }
    }
}

/// The control plane's credentials server for the session a credential
/// lookup names, acting as the person who sent the message it names
/// ([`OPEN_TURN`]: the open turn's, none: no one); `None` when the
/// session's create brought no such server.
fn credentials_server(
    weak: &Weak<dyn OrgMaterial>,
    material: &Arc<dyn OrgMaterial>,
    params: &Value,
) -> Option<std::result::Result<ControllerServer, CredentialError>> {
    let session = params["session_id"]
        .as_str()
        .and_then(|id| SessionId::parse(id).ok())?;
    let hook = material.credential_mcp_hook()?;
    let (name, url) = (hook.name().to_owned(), hook.url().to_owned());
    let bad = |message: &str| CredentialError::bad_request(message);
    let acting = match params["input_message_id"]
        .as_str()
        .filter(|id| !id.is_empty())
    {
        None => Acting::NoOne,
        Some(OPEN_TURN) => Acting::Open,
        Some(id) => match MessageId::parse(id)
            .ok()
            .or_else(|| Uuid::parse_str(id).ok().map(MessageId::from_uuid))
        {
            Some(message) => Acting::Message(message),
            None => return Some(Err(bad("a credential lookup needs a valid input message"))),
        },
    };
    Some(
        ControllerServer::acting(Some(weak), session, acting, &name, &url)
            .ok_or_else(|| bad("this node holds no session tokens for the credential lookup")),
    )
}

/// Waits between asking again for a session the control plane has no
/// record of yet ([`credential_once_recorded`]): about 7.5 s in all.
const UNRECORDED_RETRIES_MS: [u64; 5] = [250, 500, 1_000, 2_000, 4_000];

/// [`credential`], asked again while the control plane answers that it has
/// no such session.
///
/// Decision (2026-12-04): a shard starts a subagent itself and reports it on
/// its feed, and the control plane makes the child's record from that about
/// a second later (`crates/server/src/domains/data_plane/subagents.rs`). The
/// child's first turn asks for its MCP grants at once, so its GitHub server
/// got "Session not found", no token, a 401, and no GitHub tools for that
/// turn (prod 2026-12-04 20:51Z). Waiting here covers the ship lag for every
/// credential lookup a new child makes. Only the session's own not-found
/// (`verify_session_ownership`: "Session not found") is retried; any other
/// answer, and a session that never appears, comes back as before.
async fn credential_once_recorded(
    server: &ControllerServer,
    call: CredentialCall,
    params: Value,
) -> Result<std::result::Result<Value, CredentialError>> {
    let mut waits = UNRECORDED_RETRIES_MS.iter();
    loop {
        let answer = credential(server, call, params.clone()).await?;
        match (&answer, waits.next()) {
            (Err(error), Some(wait)) if session_not_recorded(error) => {
                tracing::debug!(
                    call = call.as_str(),
                    wait_ms = wait,
                    "the session has no record yet; asking again"
                );
                tokio::time::sleep(std::time::Duration::from_millis(*wait)).await;
            }
            _ => return Ok(answer),
        }
    }
}

fn session_not_recorded(error: &CredentialError) -> bool {
    error.is_not_found() && error.message == "Session not found"
}

/// Credential lookup `call` on the control plane's credentials server.
async fn credential(
    server: &ControllerServer,
    call: CredentialCall,
    mut params: Value,
) -> Result<std::result::Result<Value, CredentialError>> {
    // The server names the session and the person from the token.
    if let Some(params) = params.as_object_mut() {
        for key in ["session_id", "input_message_id", "acting_user"] {
            params.remove(key);
        }
    }
    let text = server
        .call_tool(
            CREDENTIAL_TOOL,
            json!({ "call": call.as_str(), "params": params }),
        )
        .await
        .map_err(|error| {
            tracing::warn!(call = call.as_str(), %error, "credential lookup failed");
            AgentLoopError::store("the credential service could not be reached for this lookup")
        })?;
    let answer: Value = serde_json::from_str(&text)
        .map_err(|_| AgentLoopError::store("the credential answer did not parse"))?;
    // Refuse ambiguous/malformed envelopes without including credential data.
    let invalid = || AgentLoopError::store("the credential answer did not parse");
    let object = answer
        .as_object()
        .filter(|object| object.contains_key("ok") != object.contains_key("error"))
        .ok_or_else(invalid)?;
    if let Some(error) = object.get("error") {
        let error = serde_json::from_value(error.clone()).map_err(|_| invalid())?;
        return Ok(Err(error));
    }
    object.get("ok").cloned().map(Ok).ok_or_else(invalid)
}

impl OrgLookups {
    /// Whole controller-owned typed policy. A failed lookup remains an error.
    pub(crate) async fn policy(
        &self,
    ) -> Result<Option<everruns_contracts::runtime::runtime_policy::RuntimePolicy>> {
        let material = self
            .material
            .upgrade()
            .ok_or_else(|| AgentLoopError::store("the executor is stopping"))?;
        material.runtime_policy(&self.org).await.map_err(|error| {
            tracing::warn!(org=%self.org,%error,"runtime policy lookup failed");
            AgentLoopError::store("the runtime policy could not be read")
        })
    }

    /// The person who owns `session`, from its shard state.
    fn owner(&self, session: SessionId) -> Option<String> {
        self.material.upgrade()?.owner(session)
    }

    /// The org's sealed secret `id`, opened; `None` when the org has none
    /// or it cannot be read now.
    async fn secret(&self, id: &str) -> Option<Vec<u8>> {
        let material = self.material.upgrade()?;
        match material.open_secret(&self.org, id).await {
            Ok(opened) => opened.map(|opened| opened.plain),
            Err(error) => {
                tracing::debug!(org = %self.org, secret = id, %error, "a pushed secret was not read");
                None
            }
        }
    }

    /// The token the control plane hands out for an MCP server's per-turn
    /// grant (`server_prefix`, `provider`, `acts_as`) in the turn `session`
    /// has open, as the person who sent it. No grant, or no credentials
    /// server: none, and the server's call is unauthorized, which tells the
    /// person to connect.
    pub(crate) async fn open_turn_mcp_token(
        &self,
        session: SessionId,
        server_prefix: &str,
        provider: &str,
        acts_as: &str,
    ) -> Result<Option<String>> {
        self.mcp_token(session, server_prefix, provider, acts_as, None)
            .await
    }
    pub(crate) async fn mcp_token_for_input(
        &self,
        session: SessionId,
        server_prefix: &str,
        provider: &str,
        acts_as: &str,
        input: MessageId,
    ) -> Result<Option<String>> {
        self.mcp_token(session, server_prefix, provider, acts_as, Some(input))
            .await
    }
    async fn mcp_token(
        &self,
        session: SessionId,
        server_prefix: &str,
        provider: &str,
        acts_as: &str,
        input: Option<MessageId>,
    ) -> Result<Option<String>> {
        let params = json!({
            "session_id": session.to_string(),
            "server_prefix": server_prefix,
            "provider": provider,
            "acts_as": acts_as,
            "input_message_id": input.map(|input|input.to_string()).unwrap_or_else(||OPEN_TURN.into()),
        });
        match self
            .credential(CredentialCall::McpConnectionToken, params)
            .await?
        {
            Ok(Value::String(token)) => Ok(Some(token)),
            Ok(_) => Ok(None),
            Err(error) => {
                tracing::warn!(org = %self.org, server_prefix, message = %error.message, "no MCP grant for the turn");
                Ok(None)
            }
        }
    }
}

/// A session's scoped credentials (the `$NAME` bindings web_fetch and
/// MCP sign-ins use), over the control plane's credentials server as the
/// person whose message the invocation names, one credential operation per
/// call. Values come back
/// to the node that asked and go nowhere else.
pub(crate) struct ShardCredentials {
    pub(crate) material: Weak<dyn OrgMaterial>,
}

impl ShardCredentials {
    async fn call<R: serde::de::DeserializeOwned>(
        &self,
        invocation: CredentialInvocation,
        operation: &str,
        params: Value,
    ) -> Result<R> {
        let lookups = org_lookups(Some(&self.material), invocation.session_id)
            .ok_or_else(|| AgentLoopError::store("the session has no org on this node"))?;
        call_secret(
            &lookups,
            "Credential service",
            CredentialCall::CredentialService,
            json!({
                "session_id": invocation.session_id.to_string(),
                "input_message_id": invocation.input_message_id,
                "operation": operation,
                "params": params,
            }),
        )
        .await
    }
}

#[async_trait]
impl CredentialService for ShardCredentials {
    async fn list(
        &self,
        invocation: CredentialInvocation,
        usage: CredentialUsage,
    ) -> Result<Vec<CredentialInfo>> {
        self.call(invocation, "list", json!({ "usage": usage }))
            .await
    }
    async fn resolve(
        &self,
        invocation: CredentialInvocation,
        usage: CredentialUsage,
        names: Vec<String>,
    ) -> Result<Vec<ResolvedCredential>> {
        self.call(
            invocation,
            "resolve",
            json!({ "usage": usage, "names": names }),
        )
        .await
    }
    async fn prepare_capture(
        &self,
        invocation: CredentialInvocation,
        plan: CapturePlan,
    ) -> Result<CapturePreparation> {
        let plan = serde_json::to_value(plan)
            .map_err(|_| AgentLoopError::store("the capture plan did not serialize"))?;
        self.call(invocation, "prepare", plan).await
    }
    async fn commit_capture(
        &self,
        invocation: CredentialInvocation,
        ticket: Uuid,
        values: Vec<CapturedCredential>,
        result: Value,
    ) -> Result<()> {
        self.call(
            invocation,
            "commit",
            json!({ "ticket": ticket, "values": values, "result": result }),
        )
        .await
    }
}

/// `session`'s org lookups, when `material` knows the session's org.
pub(crate) fn org_lookups(
    material: Option<&Weak<dyn OrgMaterial>>,
    session: SessionId,
) -> Option<OrgLookups> {
    let weak = material?;
    let org = weak.upgrade()?.tenant(session)?;
    Some(OrgLookups {
        material: weak.clone(),
        org,
        session: Some(session),
    })
}

/// The connection resolver of one activation of `session`: `keys` for its
/// sandbox, and the org's settings and credentials when `material` knows
/// its org.
pub fn connections(
    keys: Arc<dyn UserConnectionResolver>,
    material: Option<&Weak<dyn OrgMaterial>>,
    session: SessionId,
) -> Arc<dyn UserConnectionResolver> {
    with_lookups(keys, org_lookups(material, session))
}

fn with_lookups(
    keys: Arc<dyn UserConnectionResolver>,
    lookups: Option<OrgLookups>,
) -> Arc<dyn UserConnectionResolver> {
    match lookups {
        Some(lookups) => Arc::new(ShardConnections {
            keys,
            credentials: Arc::new(McpConnections::new(lookups.clone())),
            pushed: lookups,
        }),
        None => keys,
    }
}

/// `backends` for one activation of `session`: its connection resolver
/// ([`connections`]) and, when the session's create brought the control
/// plane's platform commands server, its spend for `get_session_info`.
/// Knowledge, Poppy, Slack actions, Memory and the MCP store are the
/// control plane's injected servers, sent with the create.
pub fn attach(
    mut backends: HostBackends,
    keys: Arc<dyn UserConnectionResolver>,
    material: Option<&Weak<dyn OrgMaterial>>,
    session: SessionId,
) -> HostBackends {
    let lookups = org_lookups(material, session);
    if backends.extensions.stores.provider_credentials.is_none()
        && let Some(lookups) = &lookups
    {
        backends.extensions.stores.provider_credentials = Some(Arc::new(
            ShardProviderCredentials::new(lookups.clone(), session),
        ));
        // The org's decision default answers guardrail checks on the Jev
        // tool's budget, egress and usage path, as on a v1 worker.
        let embedder = backends.tool_context_extensions_factory.take();
        backends.tool_context_extensions_factory = Some(Arc::new(move |org, session| {
            let mut extensions = embedder
                .as_ref()
                .map(|factory| factory(org, session))
                .unwrap_or_default();
            extensions.insert(Arc::new(DecisionModelExecutorExt(Arc::new(
                everruns_integrations::typesafe::BoundDecisionExecutor,
            ))));
            extensions
        }));
    }
    // Managed sandboxes are labelled with the session's real org, not the
    // cell's default one, so the control plane's orphan scan finds them.
    if let Some(lookups) = &lookups {
        let owner = Arc::new(
            everruns_contracts::runtime::sandbox_context::ResourceOwnerOrg(lookups.org.clone()),
        );
        let embedder = backends.tool_context_extensions_factory.take();
        backends.tool_context_extensions_factory = Some(Arc::new(move |org, session| {
            let mut extensions = embedder
                .as_ref()
                .map(|factory| factory(org, session))
                .unwrap_or_default();
            extensions.insert(owner.clone());
            extensions
        }));
    }
    if backends.connection_resolver.is_none() {
        backends.connection_resolver = Some(with_lookups(keys, lookups));
    }
    backends
}

/// How long one activation keeps the org's decision choice
/// ([`ShardProviderCredentials`]).
pub const DECISION_SOURCE_KEEP: std::time::Duration = std::time::Duration::from_secs(30);

/// The org's model accounts for one activation of `session`, asked of the
/// control plane's credentials server (`PROVIDER_CREDENTIALS`) for no one:
/// what a v1 worker's provider credential store asks its control plane.
/// Without a credentials server (a standalone shard) there is no account
/// and the deployment answers decisions, as a host without org settings.
pub(crate) struct ShardProviderCredentials {
    lookups: OrgLookups,
    session: SessionId,
    decisions: parking_lot::Mutex<Option<(std::time::Instant, SystemDecisionModel)>>,
}

impl ShardProviderCredentials {
    pub(crate) fn new(lookups: OrgLookups, session: SessionId) -> Self {
        Self {
            lookups,
            session,
            decisions: parking_lot::Mutex::new(None),
        }
    }

    async fn ask<R: serde::de::DeserializeOwned>(
        &self,
        what: &str,
        session: SessionId,
        mut params: Value,
    ) -> Result<R> {
        // Only this activation's session: a store is never asked for another.
        if session != self.session {
            return Err(AgentLoopError::store(format!(
                "{what} is scoped to the current session"
            )));
        }
        params["session_id"] = Value::String(session.to_string());
        call_secret(
            &self.lookups,
            what,
            CredentialCall::ProviderCredentials,
            params,
        )
        .await
    }
}

#[async_trait]
impl ProviderCredentialStore for ShardProviderCredentials {
    async fn get_decision_model(
        &self,
        model_id: Option<&str>,
        session_id: SessionId,
    ) -> Result<Option<DecisionModelBinding>> {
        self.ask(
            "Decision model",
            session_id,
            json!({ "operation": "decision_model", "model_id": model_id }),
        )
        .await
    }

    async fn get_system_decision_model(
        &self,
        session_id: SessionId,
    ) -> Result<SystemDecisionModel> {
        if let Some((at, kept)) = self.decisions.lock().as_ref()
            && at.elapsed() < DECISION_SOURCE_KEEP
        {
            return Ok(kept.clone());
        }
        let answer: Value = self
            .ask(
                "Organization decision model",
                session_id,
                json!({ "operation": "system_decision_model" }),
            )
            .await?;
        let source = match answer["source"].as_str() {
            // No credentials server answers null: the deployment decides.
            None | Some("deployment") => SystemDecisionModel::Deployment,
            Some("organization") => SystemDecisionModel::Organization(
                serde_json::from_value(answer["binding"].clone()).map_err(|_| {
                    AgentLoopError::store("Organization decision model returned unexpected shape")
                })?,
            ),
            Some(_) => {
                return Err(AgentLoopError::store(
                    "Organization decision model returned unexpected shape",
                ));
            }
        };
        *self.decisions.lock() = Some((std::time::Instant::now(), source.clone()));
        Ok(source)
    }

    async fn get_image_model(
        &self,
        model_id: Option<&str>,
        session_id: SessionId,
    ) -> Result<Option<ImageModelBinding>> {
        self.ask(
            "Image model",
            session_id,
            json!({ "operation": "image_model", "model_id": model_id }),
        )
        .await
    }

    async fn get_default_provider_credentials(
        &self,
        provider_type: &str,
    ) -> Result<Option<ProviderCredentials>> {
        let answer: Option<Value> = self
            .ask(
                "Provider credentials",
                self.session,
                json!({ "operation": "default_credentials", "provider_type": provider_type }),
            )
            .await?;
        let Some(answer) = answer else {
            return Ok(None);
        };
        let api_key = answer["api_key"].as_str().ok_or_else(|| {
            AgentLoopError::store("Provider credentials returned unexpected shape")
        })?;
        Ok(Some(ProviderCredentials {
            api_key: api_key.to_owned(),
            base_url: answer["base_url"].as_str().map(str::to_owned),
        }))
    }
}

/// Executors of this process, for [`ShardOrgEgress`].
static EXECUTORS: parking_lot::Mutex<Vec<Weak<dyn OrgMaterial>>> =
    parking_lot::Mutex::new(Vec::new());

/// Let this process's egress boundary read an org's egress grants from
/// `material`'s pushed config. The boundary keeps one resolver per process
/// (`install_runtime_org_egress_allowlist`), so it is installed once and
/// reads through the first live executor: every executor of a process
/// serves the same data plane.
pub fn serve_org_egress(material: Weak<dyn OrgMaterial>) {
    static INSTALLED: Once = Once::new();
    let mut executors = EXECUTORS.lock();
    executors.retain(|executor| executor.strong_count() > 0);
    executors.push(material);
    drop(executors);
    INSTALLED.call_once(|| {
        everruns_core::host::install_runtime_org_egress_allowlist(Arc::new(ShardOrgEgress));
    });
}

/// An org's egress grants from its pushed config (`serve_org_egress`).
struct ShardOrgEgress;

#[async_trait]
impl OrgEgressAllowlist for ShardOrgEgress {
    async fn grant(&self, org_id: &OrgId) -> std::result::Result<OrgEgressGrant, String> {
        let live = EXECUTORS
            .lock()
            .iter()
            .find(|weak| weak.strong_count() > 0)
            .cloned();
        Ok(org_grant(live, org_id).await)
    }
}

/// `org_id`'s egress grants from the org's pushed config
/// (`RuntimePolicy::egress`); nothing granted before it arrives, or
/// without a control plane (fail closed).
async fn org_grant(material: Option<Weak<dyn OrgMaterial>>, org_id: &OrgId) -> OrgEgressGrant {
    let Some(material) = material else {
        return OrgEgressGrant::default();
    };
    let org = everruns_contracts::runtime::organization::org_internal_id_from_public(*org_id);
    let lookups = OrgLookups {
        material,
        org: org_public_id_from_internal(org),
        session: None,
    };
    match lookups.policy().await {
        Ok(Some(policy)) => everruns_contracts::runtime::org_egress_grant(
            policy.egress.open,
            true,
            &policy.egress.patterns,
        ),
        // Egress never widens while policy is missing or unreadable.
        _ => OrgEgressGrant::default(),
    }
}

/// Sandbox keys from the shard, the org's settings and search keys from its
/// pushed config (`org_settings.rs` on the control plane), credentials from
/// the control plane's credentials server.
struct ShardConnections {
    keys: Arc<dyn UserConnectionResolver>,
    credentials: Arc<dyn UserConnectionResolver>,
    pushed: OrgLookups,
}

#[async_trait]
impl UserConnectionResolver for ShardConnections {
    fn for_execution(&self, input_message_id: Uuid) -> Option<Arc<dyn UserConnectionResolver>> {
        let credentials = self.credentials.for_execution(input_message_id)?;
        Some(Arc::new(Self {
            keys: self.keys.clone(),
            credentials,
            pushed: self.pushed.clone(),
        }))
    }

    async fn get_connection_token(
        &self,
        session_id: SessionId,
        provider: &str,
    ) -> Result<Option<String>> {
        // MCP grants are the org's MCP secrets on the data plane (`mcp.rs`);
        // the control plane refuses them here too.
        if provider.starts_with("mcp_oauth_") {
            return Ok(None);
        }
        self.credentials
            .get_connection_token(session_id, provider)
            .await
    }

    async fn get_service_api_key_connection(
        &self,
        session_id: SessionId,
        provider: &str,
    ) -> Result<Option<ServiceApiKeyConnection>> {
        self.credentials
            .get_service_api_key_connection(session_id, provider)
            .await
    }

    async fn get_github_token(
        &self,
        session_id: SessionId,
        access: &GitHubAccess,
    ) -> Result<Option<McpResolvedCredential>> {
        self.credentials.get_github_token(session_id, access).await
    }

    async fn get_sandbox_connection_token(
        &self,
        session_id: SessionId,
        provider: &str,
        credential: &SessionSandboxCredential,
    ) -> Result<Option<String>> {
        self.keys
            .get_sandbox_connection_token(session_id, provider, credential)
            .await
    }

    /// Cleanup lookups go to the sealed sandbox keys: the lease sweep
    /// releasing a box its session left at the provider.
    async fn get_connection_token_for_connection(
        &self,
        connection_id: Uuid,
        virtual_user_id: Uuid,
        provider: &str,
    ) -> Result<Option<String>> {
        self.keys
            .get_connection_token_for_connection(connection_id, virtual_user_id, provider)
            .await
    }

    async fn get_connection_token_for_user(
        &self,
        virtual_user_id: Uuid,
        provider: &str,
    ) -> Result<Option<String>> {
        self.keys
            .get_connection_token_for_user(virtual_user_id, provider)
            .await
    }

    async fn get_web_search_settings(
        &self,
        _session_id: SessionId,
    ) -> Result<Option<WebSearchOrgSettings>> {
        Ok(self.pushed.policy().await?.map(|policy| policy.web_search))
    }

    /// Roles live with the control plane: asked of its credentials server
    /// as the turn's person, like the person's grants.
    async fn roles(
        &self,
        session_id: SessionId,
        request: everruns_contracts::roles::RolesQuery,
    ) -> Result<Option<everruns_contracts::roles::RolesResponse>> {
        self.credentials.roles(session_id, request).await
    }

    /// The org's policy and the session owner's own settings, both from
    /// the org's pushed config. No policy pushed yet: none, and the turn
    /// runs with the agent's own config, which only asks more.
    async fn get_tool_approval_policy(
        &self,
        session_id: SessionId,
    ) -> Result<Option<SessionToolApprovalPolicy>> {
        let Some(policy) = self.pushed.policy().await? else {
            return Ok(None);
        };
        let personal = self
            .pushed
            .owner(session_id)
            .and_then(|owner| policy.personal_approval.get(&owner).cloned())
            .map(PersonalToolApproval::sanitized)
            .unwrap_or_default();
        Ok(Some(SessionToolApprovalPolicy {
            org: policy.approval,
            personal,
        }))
    }

    /// An account key the org pushed with its search settings; none for an
    /// account that is not one of the org's.
    async fn get_web_search_account_key(
        &self,
        _session_id: SessionId,
        account_id: Uuid,
    ) -> Result<Option<String>> {
        Ok(self
            .pushed
            .secret(&web_search_key_secret(account_id))
            .await
            .map(|key| String::from_utf8_lossy(&key).into_owned()))
    }
}

#[cfg(test)]
#[path = "lookups_tests.rs"]
mod tests;
