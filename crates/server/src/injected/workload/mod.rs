//! Administrator-approved MCP workloads. Only the control plane sees the signing
//! key, assertion and access token. Agents get prefixed tools via the existing
//! placement-verified injected capability channel.
mod admin;
mod managed;
use super::InjectedCapabilities;
use crate::storage::StorageBackend;
pub(crate) use admin::routes;
use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use axum::{Json, extract::Path, http::StatusCode};
use everruns_contracts::runtime::capabilities::{
    DeclarativeCapabilityDefinition,
    injected::{InjectedAttach, InjectedCapabilityDefinition, InjectedServer, InjectedToolNames},
};
use everruns_contracts::tools::ToolExecutionResult;
use everruns_contracts::typed_id::{ActorId, AgentId, OrgId, SessionId};
use everruns_core::egress::{EgressScope, EgressService, ScopedEgressService};
use everruns_core::mcp::{
    McpClient, McpConnection,
    injected_server::{InjectedCapabilityService, VerifiedSession},
    oauth::wag::{WorkloadAuthProvider, WorkloadBinding, WorkloadIssuer, WorkloadPolicy},
    result::map_tool_call_result,
};
use everruns_core::organization::org_internal_id_from_public;
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::Tool;
use managed::{Event, Managed};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::Arc,
};
use uuid::Uuid;

const NAME: &str = "workload";
const CONFIG: &str = "EVERRUNS_WORKLOAD_ISSUERS";

/// The operator owns this manifest. Issuer changes require a restart.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IssuerConfig {
    org: OrgId,
    issuer: String,
    kid: String,
    private_key: PathBuf,
    bindings: PathBuf,
}

pub(super) enum Tenant {
    Managed(Managed),
    File {
        issuer: Arc<WorkloadIssuer>,
        bindings: PathBuf,
    },
}

#[derive(Clone, serde::Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Rule {
    agent: AgentId,
    actor: ActorId,
    revision: i64,
    source: String,
    trigger_id: Option<Uuid>,
    resource: String,
    authorization_server: String,
    token_endpoint: String,
    target_account: Option<String>,
    scopes: Vec<String>,
    tools: BTreeSet<String>,
}

#[derive(Clone, Default)]
pub(super) struct Registry {
    files: HashMap<OrgId, Arc<Tenant>>,
    platform: Option<Platform>,
}

#[derive(Clone)]
struct Platform {
    base: String,
    pool: sqlx::PgPool,
    encryption: Arc<crate::storage::EncryptionService>,
}

impl Registry {
    // Resolution is side-effect free. Only an explicit admin request may
    // provision the first key, even when the platform serves every org.
    fn resolve(&self, org: OrgId) -> Option<Arc<Tenant>> {
        let Some(platform) = &self.platform else {
            return self.files.get(&org).cloned();
        };
        let internal = org_internal_id_from_public(org);
        if internal <= 0
            || org.to_string() != everruns_core::organization::org_public_id_from_internal(internal)
        {
            return None;
        }
        Some(Arc::new(Tenant::Managed(Managed {
            org: internal,
            issuer: format!("{}/workload-issuers/{org}", platform.base),
            pool: platform.pool.clone(),
            encryption: platform.encryption.clone(),
        })))
    }
}

async fn load(path: PathBuf) -> Result<Registry> {
    let configs: Vec<IssuerConfig> = serde_json::from_slice(&tokio::fs::read(path).await?)?;
    let mut registry = Registry::default();
    let mut issuers = BTreeSet::new();
    let mut keys = BTreeSet::new();
    for config in configs {
        let internal = org_internal_id_from_public(config.org);
        ensure!(
            internal > 0
                && config.org.to_string()
                    == everruns_core::organization::org_public_id_from_internal(internal),
            "invalid organization"
        );
        ensure!(
            issuers.insert(config.issuer.clone()),
            "duplicate workload issuer"
        );
        let key = tokio::fs::read(config.private_key).await?;
        let issuer = WorkloadIssuer::new(config.issuer, config.kid, &key)?;
        let jwk = serde_json::to_value(issuer.public_jwk())?;
        ensure!(
            keys.insert((jwk["x"].to_string(), jwk["y"].to_string())),
            "shared workload key"
        );
        let tenant = Tenant::File {
            issuer: Arc::new(issuer),
            bindings: config.bindings,
        };
        ensure!(
            registry
                .files
                .insert(config.org, Arc::new(tenant))
                .is_none(),
            "duplicate organization"
        );
    }
    Ok(registry)
}

pub(crate) async fn register(
    state: InjectedCapabilities,
    db: Arc<StorageBackend>,
    egress: Arc<dyn EgressService>,
    encryption: Option<Arc<crate::storage::EncryptionService>>,
) -> InjectedCapabilities {
    let registry = match std::env::var_os(CONFIG) {
        Some(path) => load(path.into()).await,
        None => Ok(Registry::default()),
    }
    .and_then(|mut registry| {
        if let Some(base) = std::env::var_os("EVERRUNS_WORKLOAD_PUBLIC_BASE") {
            let base = base
                .into_string()
                .map_err(|_| anyhow!("invalid workload base"))?;
            let encryption = encryption.ok_or_else(|| anyhow!("missing encryption service"))?;
            let url = url::Url::parse(&base)?;
            ensure!(
                base.starts_with("https://")
                    && url.has_host()
                    && !base.contains(['@', '?', '#', ' ', '\\'])
                    && url.as_str().trim_end_matches('/') == base.trim_end_matches('/'),
                "invalid public base"
            );
            // Separate modes avoid an operator-supplied issuer aliasing a managed tenant.
            ensure!(registry.files.is_empty(), "mixed workload modes");
            registry.platform = Some(Platform {
                base: base.trim_end_matches('/').into(),
                pool: db.pool().clone(),
                encryption,
            });
        }
        Ok(registry)
    });
    let Ok(registry) = registry else {
        tracing::error!("workload identity disabled: invalid issuer configuration");
        return state;
    };
    install(state, db, egress, registry)
}

fn install(
    mut state: InjectedCapabilities,
    db: Arc<StorageBackend>,
    egress: Arc<dyn EgressService>,
    registry: Registry,
) -> InjectedCapabilities {
    if registry.files.is_empty() && registry.platform.is_none() {
        return state;
    }
    state.workloads = registry.clone();
    let definition = InjectedCapabilityDefinition {
        capability: DeclarativeCapabilityDefinition {
            name: NAME.into(),
            description: "Approved service identity tools".into(),
            ..Default::default()
        },
        server: InjectedServer {
            url: InjectedCapabilities::url_for(state.base_url(), NAME),
            tool_timeout_ms: None,
        },
        attach: InjectedAttach::Always,
        match_labels: Default::default(),
        tools: InjectedToolNames::Prefixed,
    };
    state.register(Arc::new(Service {
        definition,
        registry,
        db,
        egress,
    }))
}

pub(super) async fn jwks(
    axum::extract::State(state): axum::extract::State<Arc<InjectedCapabilities>>,
    Path(org): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    let org: OrgId = org.parse().map_err(|_| StatusCode::NOT_FOUND)?;
    let keys = match state.workloads.resolve(org).as_deref() {
        Some(Tenant::File { issuer, .. }) => vec![json!(issuer.public_jwk())],
        Some(Tenant::Managed(m)) => m
            .keys()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
        None => return Err(StatusCode::NOT_FOUND),
    };
    if keys.is_empty() {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(Json(json!({"keys":keys})))
}

struct Service {
    definition: InjectedCapabilityDefinition,
    registry: Registry,
    db: Arc<StorageBackend>,
    egress: Arc<dyn EgressService>,
}

struct Context {
    org: OrgId,
    session: SessionId,
    tenant: Arc<Tenant>,
    db: Arc<StorageBackend>,
}

impl Context {
    // THREAT[TM-MCP-017]: always resolve from the signed session. Neither
    // MCP arguments nor unsigned agent configuration can select a principal.
    async fn approved(&self) -> Result<Option<Rule>> {
        let org = org_internal_id_from_public(self.org);
        let Some(row) = self.db.get_session(org, self.session).await? else {
            return Ok(None);
        };
        let (Some(agent_id), Some(revision)) = (row.agent_id, row.agent_revision) else {
            return Ok(None);
        };
        if row.parent_session_id.is_some()
            || row.archived_at.is_some()
            || row.status == "paused"
            || row.network_access.is_some()
            || !row.initial_files.as_array().is_some_and(Vec::is_empty)
            || row.system_prompt.is_some()
            || !row.capabilities.as_array().is_some_and(Vec::is_empty)
            || !row.tools.as_array().is_some_and(Vec::is_empty)
            || !row
                .mcp_servers
                .as_object()
                .is_some_and(serde_json::Map::is_empty)
        {
            return Ok(None);
        }
        let Some(agent) = self.db.get_agent(org, agent_id).await? else {
            return Ok(None);
        };
        let rule = match self.tenant.as_ref() {
            Tenant::File { bindings, .. } => {
                let rules: Vec<Rule> = serde_json::from_slice(&tokio::fs::read(bindings).await?)
                    .map_err(|_| anyhow!("invalid workload policy"))?;
                let mut matches = rules
                    .into_iter()
                    .filter(|r| r.agent.to_string() == agent.public_id);
                let Some(rule) = matches.next() else {
                    return Ok(None);
                };
                ensure!(matches.next().is_none(), "ambiguous workload binding");
                rule
            }
            Tenant::Managed(m) => {
                let Some(rule) = m.approved(&agent.public_id).await? else {
                    return Ok(None);
                };
                ensure!(rule.agent.to_string() == agent.public_id, "invalid policy");
                rule
            }
        };
        if rule.revision != revision
            || rule.tools.is_empty()
            || rule.source != row.source
            || rule.trigger_id != row.trigger_id
            || !matches!(rule.source.as_str(), "schedule" | "api")
        {
            return Ok(None);
        }
        if agent.status != "active"
            || agent.exposures_suspended
            || agent.actor_id != Some(rule.actor)
            || agent.archived_at.is_some()
            || agent.deleted_at.is_some()
            || row.harness_id != Some(agent.harness_id)
            || self
                .db
                .latest_entity_revision(
                    org,
                    crate::domains::change_history::EntityKind::Agent.as_str(),
                    &agent.public_id,
                )
                .await?
                != Some(revision)
            || !self
                .db
                .get_actor(org, rule.actor)
                .await?
                .is_some_and(|a| a.status == "active" && a.usage == "service")
        {
            return Ok(None);
        }
        Ok(Some(rule))
    }
}

struct Policy {
    context: Context,
    rule: Rule,
}

impl Rule {
    fn binding(&self, issuer: Arc<WorkloadIssuer>) -> WorkloadBinding {
        WorkloadBinding {
            issuer,
            subject: self.actor.to_string(),
            scopes: self.scopes.clone(),
            resource: self.resource.clone(),
            authorization_server: self.authorization_server.clone(),
            token_endpoint: self.token_endpoint.clone(),
            target_account: self.target_account.clone(),
        }
    }
}

impl Context {
    async fn record(&self, event: &str, rule: Option<&Rule>, tool: Option<&str>) -> Result<()> {
        if let Tenant::Managed(m) = self.tenant.as_ref() {
            let mut conn = m.pool.acquire().await?;
            m.log(
                &mut conn,
                event,
                Event {
                    agent: rule.map(|r| r.agent.to_string()),
                    revision: rule.map(|r| r.revision),
                    session: Some(self.session.uuid()),
                    tool,
                    ..Default::default()
                },
            )
            .await?;
        }
        Ok(())
    }
}

#[async_trait]
impl WorkloadPolicy for Policy {
    async fn grant_signed(&self) -> Result<()> {
        // Discovery may have taken long enough for an administrator to revoke access.
        ensure!(
            self.context.approved().await?.as_ref() == Some(&self.rule),
            "workload authorization changed"
        );
        self.context
            .record("grant_signed", Some(&self.rule), None)
            .await
    }
    async fn authorize(&self, session: Uuid, name: &str) -> Result<Arc<WorkloadBinding>> {
        let ctx = &self.context;
        let rule = &self.rule;
        ensure!(
            session == ctx.session.uuid()
                && name == NAME
                && ctx.approved().await?.as_ref() == Some(rule),
            "workload authorization changed"
        );
        let issuer = match ctx.tenant.as_ref() {
            Tenant::File { issuer, .. } => issuer.clone(),
            Tenant::Managed(m) => m.signer(None).await?,
        };
        Ok(Arc::new(rule.binding(issuer)))
    }
}

#[async_trait]
impl InjectedCapabilityService for Service {
    fn definition(&self) -> &InjectedCapabilityDefinition {
        &self.definition
    }
    async fn tool_context(&self, session: &VerifiedSession) -> Result<ToolContext> {
        Ok(ToolContext::new(SessionId::from_uuid(session.session_id)))
    }
    async fn tools(&self, session: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
        let Some(org) = session
            .claims
            .grp
            .as_deref()
            .and_then(|s| s.parse::<OrgId>().ok())
        else {
            return Ok(vec![]);
        };
        let Some(tenant) = self.registry.resolve(org) else {
            return Ok(vec![]);
        };
        if let Tenant::Managed(m) = tenant.as_ref()
            && !m.provisioned().await?
        {
            return Ok(vec![]);
        }
        let id = SessionId::from_uuid(session.session_id);
        let context = Context {
            org,
            session: id,
            tenant,
            db: self.db.clone(),
        };
        let Some(rule) = context.approved().await? else {
            context.record("denied", None, None).await?;
            return Ok(vec![]);
        };
        let scope = EgressScope {
            org_id: Some(org),
            session_id: Some(id),
        };
        let egress = Arc::new(ScopedEgressService::new(self.egress.clone(), scope));
        let policy = Arc::new(Policy { context, rule });
        let auth = WorkloadAuthProvider::new(egress.clone(), policy.clone());
        let client =
            Arc::new(McpClient::new(egress, Arc::new(auth)).for_session(session.session_id));
        let connection = WorkloadAuthProvider::connection(NAME, &policy.rule.resource);
        let specs = client.discover(&connection).await;
        tracing::info!(%org,session=%id,agent=%policy.rule.agent,actor=%policy.rule.actor,revision=policy.rule.revision,success=specs.is_ok(),"workload MCP discovery");
        policy
            .context
            .record(
                if specs.is_ok() {
                    "discovered"
                } else {
                    "discovery_failed"
                },
                Some(&policy.rule),
                None,
            )
            .await?;
        let specs = specs.map_err(|_| anyhow!("workload discovery unavailable"))?;
        Ok(specs
            .into_iter()
            .filter(|spec| policy.rule.tools.contains(&spec.name))
            .map(|spec| {
                Box::new(RemoteTool {
                    spec,
                    client: client.clone(),
                    connection: connection.clone(),
                    policy: policy.clone(),
                }) as Box<dyn Tool>
            })
            .collect())
    }
}

struct RemoteTool {
    spec: everruns_core::McpToolDefinition,
    client: Arc<McpClient>,
    connection: McpConnection,
    policy: Arc<Policy>,
}

#[async_trait]
impl Tool for RemoteTool {
    fn name(&self) -> &str {
        &self.spec.name
    }
    fn description(&self) -> &str {
        self.spec.description.as_deref().unwrap_or("")
    }
    fn parameters_schema(&self) -> Value {
        self.spec.input_schema.clone()
    }
    async fn execute(&self, arguments: Value) -> ToolExecutionResult {
        let result = self
            .client
            .call(&self.connection, self.name(), arguments, None)
            .await;
        let ctx = &self.policy.context;
        tracing::info!(org=%ctx.org,session=%ctx.session,agent=%self.policy.rule.agent,actor=%self.policy.rule.actor,revision=self.policy.rule.revision,tool=self.name(),success=result.as_ref().is_ok_and(|r|!r.is_error),"workload MCP call");
        if ctx
            .record(
                if result.as_ref().is_ok_and(|r| !r.is_error) {
                    "called"
                } else {
                    "call_failed"
                },
                Some(&self.policy.rule),
                Some(self.name()),
            )
            .await
            .is_err()
        {
            tracing::warn!("workload call audit failed");
        }
        match result {
            Ok(reply) if !reply.is_error => {
                ToolExecutionResult::success(map_tool_call_result(&reply).0)
            }
            Ok(_) => ToolExecutionResult::tool_error(
                "The remote service rejected the workload request. Check the arguments and granted permissions.",
            ),
            Err(_) => ToolExecutionResult::tool_error(
                "Workload access unavailable. Ask the operator to check the agent binding and remote service.",
            ),
        }
    }
}

#[cfg(test)]
mod tests;
