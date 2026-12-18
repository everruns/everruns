//! agentd as a backend you push to (agentd design, "Namespaces"): a
//! controller creates namespaces, pushes agents, secrets and settings into
//! them, creates sessions with labels, and reads one stream out
//! (`install_stream.rs`). agentd knows no orgs, people or billing.
//!
//! Decisions:
//! - A namespace is the one boundary, like a Postgres database: it owns
//!   its agents, secrets, settings and sessions, and names are unique only
//!   inside it. A session uses and calls only its own namespace's agents
//!   and secrets; nothing is shared across namespaces.
//! - A namespace maps onto what the data plane already has, so nothing
//!   below the gateway learns a second vocabulary: it is one org in the
//!   directory shard, and a session's tenant is its namespace. Its data
//!   key, its open/closed state (an org's suspension) and its cap on
//!   running turns (the org's group) are the org's, so a hosted org moves
//!   to a namespace of the same id without touching its sessions or keys.
//! - Namespace properties are generic only: open, `max_running_turns`, its
//!   own key, drop. No money: spend is the controller's, which reads usage
//!   from the stream and closes a namespace when it decides to.
//! - Settings are a namespace's key/value config that capabilities read
//!   while they run (Postgres's per-database `SET`). agentd stores them
//!   and does not interpret them, except `runtime`, the typed runtime
//!   policy (approval, egress, helper models, web search).
//! - A push is one config update in the directory shard's Raft, built from
//!   the namespace's applied version, so concurrent pushes through different
//!   gateways serialize there and a lost race simply builds again.
//! - Secrets are sealed with their namespace's data key by the gateway that
//!   takes them; only executors open them (`providers.rs`, `mcp.rs`). A
//!   secret's value may also come from the executor's environment or a
//!   resolver (`secret_sources.rs`); its record holds where, not what.
//! - One controller per install: the first push records its caller id;
//!   another caller's push is refused (`group.rs`).
//! - The `default` namespace serves the short paths (`/v1/agents`,
//!   `/v1/secrets`, `POST /v1/sessions` without a namespace), so a small
//!   install never names one.
//! - A session created with labels keeps them for life; they ride every
//!   stream record about it, beside its namespace. agentd sets one label
//!   itself: `agentd.agent`, the pushed agent a session was created from
//!   (`agentd.` names are agentd's own).
//! - Model keys can be scoped narrower than a namespace: to one agent
//!   (`.../agents/{agent}/secrets/{name}`) or one session
//!   (`/v1/sessions/{session}/secrets/{name}`), so callers need not share
//!   one key. A turn looks for its provider's binding in the session's
//!   scope, then the agent's, then the namespace's (`providers.rs`). A
//!   scoped secret is stored as `name@scope` with its binding
//!   `llm:provider@scope`, so it seals and moves like any other.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use everruns_contracts::dataplane_seal as seal;
use futures::StreamExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::control::{AdminCommand, OrgConfig};
use crate::dp::{
    ConfigAck, ConfigChange, ConfigPosition, ConfigUpdate, Connection, OrgDelete, OrgEnable,
    OrgState, OrgStateCommand, TenantPolicy,
};
use crate::gateway::Gateway;
use crate::group::{GroupOp, GroupView};
use crate::state::{Command, Response};

#[path = "install_namespaces.rs"]
mod namespaces;
use namespaces::*;

type ApiError = (StatusCode, String);

/// The default namespace: the short paths' namespace, and the one that
/// records the install's controller.
pub const INSTALL: &str = "default";

/// The setting that holds the typed runtime policy.
pub const RUNTIME_SETTING: &str = "runtime";

/// The caller of an install a node serves (`node --install`): whoever
/// holds the fleet token, which is the fleet's controller.
pub const FLEET_CALLER: &str = "fleet";

/// The label agentd sets on a session created from a pushed agent.
pub const AGENT_LABEL: &str = "agentd.agent";

/// A secret's or binding's scope: one agent's sessions.
pub fn agent_scope(agent: &str) -> String {
    format!("agent.{agent}")
}

/// A secret's or binding's scope: one session.
pub fn session_scope(session: &str) -> String {
    format!("session.{session}")
}

/// `id` stored under `scope`.
pub fn scoped(id: &str, scope: &str) -> String {
    format!("{id}@{scope}")
}

/// A namespace setting's connection id.
fn setting_connection(key: &str) -> String {
    format!("setting:{key}")
}

pub struct Install {
    /// The default namespace's org id.
    pub id: String,
    /// The data plane's key: it wraps every namespace's data key.
    dp_key: seal::Key,
    /// Namespaces known enabled, so a create does not read the directory.
    enabled: Mutex<std::collections::HashSet<String>>,
    /// The fleet's object store, which holds the stream's archive.
    pub store: Option<crate::store::Store>,
    /// Who may call the API (`install_auth.rs`).
    pub auth: crate::install_auth::Auth,
}

impl Install {
    pub fn new(
        id: &str,
        dp_key: seal::Key,
        store: Option<crate::store::Store>,
        auth: crate::install_auth::Auth,
    ) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_owned(),
            dp_key,
            enabled: Mutex::default(),
            store,
            auth,
        })
    }

    /// Enable `org` in the directory shard once: a data key of its own,
    /// wrapped with the data plane's key, and a policy that copies every
    /// session event onto the stream.
    pub async fn ensure_group(&self, gateway: &Gateway, org: &str) -> Result<(), ApiError> {
        self.ensure_group_with(gateway, org, None, None).await
    }

    /// [`Self::ensure_group`], a new namespace taking `key` as its data key
    /// and tapping `events` (every one when unset).
    pub async fn ensure_group_with(
        &self,
        gateway: &Gateway,
        org: &str,
        key: Option<seal::Key>,
        events: Option<Vec<String>>,
    ) -> Result<(), ApiError> {
        if self.enabled.lock().contains(org) {
            return Ok(());
        }
        // The full config read redacts its data key. Ask for the wrapped key
        // directly so a restarted gateway never enables an existing namespace anew.
        let directory = gateway.directory_shard()?;
        let wrapped: Option<crate::control::WrappedKey> = gateway
            .call(directory, &format!("/shard/orgs/{org}/data-key"), None)
            .await?;
        if wrapped.is_some() {
            self.enabled.lock().insert(org.to_owned());
            return Ok(());
        }
        let data_key = key.unwrap_or_else(seal::random_key);
        let data_key_id = format!("dk-{org}-1");
        let wrapped = seal::wrap_data_key(
            &self.dp_key,
            org,
            &data_key_id,
            &data_key,
            seal::random_nonce(),
        )
        .map_err(internal)?;
        // Decision: one command id per namespace, so two gateways enabling it
        // at once apply one key; the loser's is dropped as a repeat.
        let command = AdminCommand::Enable(OrgEnable {
            command_id: format!("enable-{org}"),
            wrapped_data_key: wrapped,
            data_key_id,
            policy: match events {
                Some(events) => TenantPolicy {
                    events,
                    ..TenantPolicy::default()
                },
                None => install_policy(),
            },
        });
        admin(gateway, org, command).await?;
        // A new namespace's first sessions tap every event from their first
        // turn, not from each shard's next tenants poll (`tenants.rs`
        // POLL): hand every shard the directory's taps now. Repeating what
        // the poll would propose, it is harmless when the poll wins.
        let tenants: crate::tenants::Tenants =
            gateway.call(directory, "/shard/tenants", None).await?;
        for shard in gateway.topology()?.shards.keys().copied() {
            gateway
                .propose(
                    shard,
                    &Command::Taps {
                        taps: tenants.taps.clone(),
                    },
                )
                .await?;
        }
        self.enabled.lock().insert(org.to_owned());
        Ok(())
    }

    /// `org`'s data key, unwrapped in memory, with its id.
    async fn data_key(
        &self,
        gateway: &Gateway,
        org: &str,
    ) -> Result<(seal::Key, String), ApiError> {
        self.ensure_group(gateway, org).await?;
        self.existing_data_key(gateway, org).await
    }

    /// Read an established namespace's key without creating or enabling one.
    pub(crate) async fn existing_data_key(
        &self,
        gateway: &Gateway,
        org: &str,
    ) -> Result<(seal::Key, String), ApiError> {
        let directory = gateway.directory_shard()?;
        let wrapped: Option<crate::control::WrappedKey> = gateway
            .call(directory, &format!("/shard/orgs/{org}/data-key"), None)
            .await?;
        let wrapped =
            wrapped.ok_or_else(|| internal(format!("namespace {org} has no data key")))?;
        let key = seal::unwrap_data_key(&self.dp_key, org, &wrapped.data_key_id, &wrapped.wrapped)
            .map_err(internal)?;
        Ok((key, wrapped.data_key_id))
    }

    /// Apply `changes` to `org`'s config as one update on top of what is
    /// applied there, building again when another push got in first.
    pub async fn push(
        &self,
        gateway: &Gateway,
        org: &str,
        changes: Vec<Value>,
    ) -> Result<u64, ApiError> {
        self.ensure_group(gateway, org).await?;
        let directory = gateway.directory_shard()?;
        for _ in 0..8 {
            let position: ConfigPosition = gateway
                .call(directory, &format!("/shard/orgs/{org}/config"), None)
                .await?;
            let mut changes = changes.clone();
            // Base 0 is a full snapshot, which resets the namespace's policy
            // (`Orgs::apply`). Without the install's policy in it the
            // namespace would stop tapping session events after its first
            // push, and `/v1/stream` would carry only conversation messages.
            if position.applied_version == 0 && !changes.iter().any(is_policy) {
                let mut policy = serde_json::to_value(install_policy()).map_err(internal)?;
                policy["kind"] = "Policy".into();
                changes.push(policy);
            }
            let update = ConfigUpdate {
                epoch: position.epoch.max(1),
                version: position.applied_version + 1,
                base_version: position.applied_version,
                changes,
            };
            let command = Command::Config {
                org: org.to_owned(),
                update,
                now_ms: crate::node::now_ms(),
            };
            let ack: ConfigAck = value_of(gateway.propose(directory, &command).await?)?;
            match ack {
                ConfigAck::Ok { applied_version } => return Ok(applied_version),
                // Another push applied this version first: build again.
                ConfigAck::AlreadyApplied { .. } | ConfigAck::NeedFullSnapshot { .. } => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                ConfigAck::StaleEpoch { epoch } => {
                    return Err((
                        StatusCode::CONFLICT,
                        format!("the namespace's config is at epoch {epoch}"),
                    ));
                }
            }
        }
        Err((
            StatusCode::CONFLICT,
            "too many pushes at once; push again".into(),
        ))
    }

    /// Refuse a push from anyone but the install's controller.
    pub async fn claim(&self, gateway: &Gateway, caller: &str) -> Result<(), ApiError> {
        let directory = gateway.directory_shard()?;
        let command = Command::Group {
            org: self.id.clone(),
            change: GroupOp::Claim {
                controller: caller.to_owned(),
            },
            now_ms: crate::node::now_ms(),
        };
        match gateway.propose(directory, &command).await? {
            Response::Ok | Response::Duplicate => Ok(()),
            Response::Rejected { reason } => Err((StatusCode::FORBIDDEN, reason)),
            other => Err(internal(format!("{other:?}"))),
        }
    }
}

/// A namespace's id: the name, when it is a safe id.
pub fn namespace_id(value: &str) -> Result<String, ApiError> {
    if valid_name(value) {
        Ok(value.to_owned())
    } else {
        Err((
            StatusCode::BAD_REQUEST,
            format!("{value:?} is not a namespace: letters, digits, `-`, `_`, `.`, at most 128"),
        ))
    }
}

/// Names of namespaces, agents and labels.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Names of secrets and settings: any text without control characters,
/// `/` or `\\` (a path segment) or `@` (which separates a scoped secret's
/// name from its scope), so a controller can use its own ids
/// (`web-search-key:{id}`, `MCP_{agent}_{server}_{header}`, `llm:{provider
/// name}` with the spaces a person typed); percent-encode them in the path.
pub fn valid_key(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && name.trim() == name
        && name
            .chars()
            .all(|c| !c.is_control() && !matches!(c, '/' | '@' | '\\'))
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

fn value_of<T: serde::de::DeserializeOwned>(response: Response) -> Result<T, ApiError> {
    match response {
        Response::Value { value } => serde_json::from_value(value).map_err(internal),
        Response::Rejected { reason } => Err((StatusCode::CONFLICT, reason)),
        other => Err(internal(format!("{other:?}"))),
    }
}

async fn full(gateway: &Gateway, org: &str) -> Result<Option<OrgConfig>, ApiError> {
    let directory = gateway.directory_shard()?;
    gateway
        .call(directory, &format!("/shard/orgs/{org}/full"), None)
        .await
}

/// `org`'s config, or 404 when the namespace does not exist (or was dropped).
async fn existing(gateway: &Gateway, org: &str) -> Result<OrgConfig, ApiError> {
    let missing = || (StatusCode::NOT_FOUND, format!("no namespace {org}"));
    let config = full(gateway, org)
        .await?
        .filter(|config| !config.deleted)
        .ok_or_else(missing)?;
    // The full read redacts the data key: ask for it on its own.
    let directory = gateway.directory_shard()?;
    let wrapped: Option<crate::control::WrappedKey> = gateway
        .call(directory, &format!("/shard/orgs/{org}/data-key"), None)
        .await?;
    wrapped.map(|_| config).ok_or_else(missing)
}

async fn admin(gateway: &Gateway, org: &str, command: AdminCommand) -> Result<(), ApiError> {
    let directory = gateway.directory_shard()?;
    let command = Command::Admin {
        org: org.to_owned(),
        command,
        now_ms: crate::node::now_ms(),
    };
    match gateway.propose(directory, &command).await? {
        Response::Value { .. } | Response::Ok | Response::Duplicate => Ok(()),
        other => Err(internal(format!("{other:?}"))),
    }
}

/// Who is calling, as the auth layer found (`install_auth.rs`); `dev` with
/// `serve --dev`.
#[derive(Debug, Clone)]
pub struct Caller(pub String);

fn installed(gateway: &Gateway) -> Result<Arc<Install>, ApiError> {
    gateway
        .install()
        .ok_or((StatusCode::NOT_FOUND, "this gateway runs no install".into()))
}

/// Before every push: the caller must be the install's controller.
async fn pushing(
    gateway: &Gateway,
    caller: &Option<axum::Extension<Caller>>,
) -> Result<Arc<Install>, ApiError> {
    let install = installed(gateway)?;
    let caller = caller
        .as_ref()
        .map_or("anonymous", |axum::Extension(c)| c.0.as_str());
    install.claim(gateway, caller).await?;
    Ok(install)
}

/// The push API, mounted on a gateway that runs an install.
pub fn routes() -> Router<Arc<Gateway>> {
    Router::new()
        .merge(crate::inspect::routes())
        .merge(crate::controller::routes())
        .merge(crate::namespace_sessions::routes())
        // What this install runs (injected runtime services, feed features),
        // for a controller deciding what to send.
        .route("/v1/capabilities", get(crate::gateway_dp::capabilities))
        .route("/v1/namespaces", get(list_namespaces))
        .route(
            "/v1/namespaces/{ns}",
            put(put_namespace)
                .get(get_namespace)
                .delete(delete_namespace),
        )
        .route("/v1/namespaces/{ns}/agents", get(list_agents))
        .route(
            "/v1/namespaces/{ns}/agents/{agent}",
            put(put_agent).get(get_agent).delete(delete_agent),
        )
        .route(
            "/v1/namespaces/{ns}/agents/{agent}/secrets/{name}",
            put(put_agent_secret).delete(delete_agent_secret),
        )
        .route("/v1/namespaces/{ns}/secrets", get(list_secrets))
        .route(
            "/v1/namespaces/{ns}/secrets/{name}",
            put(put_secret).delete(delete_secret),
        )
        .route("/v1/namespaces/{ns}/settings", get(list_settings))
        .route(
            "/v1/namespaces/{ns}/settings/{key}",
            put(put_setting).get(get_setting).delete(delete_setting),
        )
        .route("/v1/namespaces/{ns}/sessions", post(create_in).get(list_in))
        // The default namespace's short paths.
        .route("/v1/agents", get(default_list_agents))
        .route(
            "/v1/agents/{agent}",
            put(default_put_agent)
                .get(default_get_agent)
                .delete(default_delete_agent),
        )
        .route(
            "/v1/agents/{agent}/secrets/{name}",
            put(default_put_agent_secret).delete(default_delete_agent_secret),
        )
        .route("/v1/secrets", get(default_list_secrets))
        .route(
            "/v1/secrets/{name}",
            put(default_put_secret).delete(default_delete_secret),
        )
        .route(
            "/v1/sessions/{session}/secrets/{name}",
            put(put_session_secret).delete(delete_session_secret),
        )
}

// --------------------------------------------------------------- agents

#[derive(Serialize, Deserialize)]
pub struct AgentEntry {
    pub id: String,
    pub revision: u64,
    pub name: String,
}

/// A pushed agent: its package, and optionally how the namespace's other
/// agents find it by the controller's own ids (`catalog`: a card, see
/// `everruns_contracts::dataplane::AgentCard`). A body without
/// `definition` is the package itself.
fn agent_body(body: Value) -> Result<(Value, Option<Value>), ApiError> {
    match body {
        Value::Object(mut map) if map.contains_key("definition") => {
            let definition = map.remove("definition").unwrap_or_default();
            let catalog = map.remove("catalog").filter(|c| !c.is_null());
            Ok((definition, catalog))
        }
        package => Ok((package, None)),
    }
}

async fn push_agent(
    gateway: &Gateway,
    caller: &Option<axum::Extension<Caller>>,
    ns: &str,
    agent: &str,
    body: Value,
) -> Result<Json<Value>, ApiError> {
    if !valid_name(agent) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("{agent:?} is not an agent id"),
        ));
    }
    let org = namespace_id(ns)?;
    let (package, catalog) = agent_body(body)?;
    // A malformed definition is refused at push, not at its first turn.
    crate::host::package(&package).map_err(|e| (StatusCode::BAD_REQUEST, format!("agent: {e}")))?;
    let card: Option<crate::dp::AgentCard> = catalog
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("catalog: {e}")))?;
    let install = pushing(gateway, caller).await?;
    let current = gateway.agent_revision(&org, agent).await.ok();
    if current
        .as_ref()
        .is_some_and(|c| c.package == package && c.card == card)
    {
        let revision = current.map_or(0, |c| c.revision);
        return Ok(Json(
            json!({ "id": agent, "revision": revision, "changed": false }),
        ));
    }
    let revision = current.map_or(0, |c| c.revision) + 1;
    let change = ConfigChange::Agent(crate::dp::AgentDefinition {
        agent_id: agent.to_owned(),
        revision,
        format: 1,
        package,
        card,
    });
    install.push(gateway, &org, vec![change.to_value()]).await?;
    Ok(Json(
        json!({ "id": agent, "revision": revision, "changed": true }),
    ))
}

async fn read_agent(gateway: &Gateway, ns: &str, agent: &str) -> Result<Json<Value>, ApiError> {
    let org = namespace_id(ns)?;
    let found = gateway.agent_revision(&org, agent).await?;
    Ok(Json(json!({
        "id": found.agent_id,
        "revision": found.revision,
        "definition": found.package,
        "catalog": found.card,
    })))
}

async fn agents_of(gateway: &Gateway, ns: &str) -> Result<Json<Value>, ApiError> {
    let org = namespace_id(ns)?;
    let agents: Vec<AgentEntry> = full(gateway, &org)
        .await?
        .map(|c| {
            c.agents
                .into_values()
                .map(|a| AgentEntry {
                    name: a.package["name"].as_str().unwrap_or_default().to_owned(),
                    id: a.agent_id,
                    revision: a.revision,
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Json(json!({ "data": agents })))
}

async fn remove_agent(
    gateway: &Gateway,
    caller: &Option<axum::Extension<Caller>>,
    ns: &str,
    agent: &str,
) -> Result<StatusCode, ApiError> {
    let org = namespace_id(ns)?;
    let install = pushing(gateway, caller).await?;
    // Sessions already running it keep the revision they copied.
    let removal = ConfigChange::Removal {
        of: "agent".into(),
        id: agent.to_owned(),
    };
    install
        .push(gateway, &org, vec![removal.to_value()])
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn put_agent(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, agent)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    push_agent(&gateway, &caller, &ns, &agent, body).await
}

async fn get_agent(
    State(gateway): State<Arc<Gateway>>,
    Path((ns, agent)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    read_agent(&gateway, &ns, &agent).await
}

async fn list_agents(
    State(gateway): State<Arc<Gateway>>,
    Path(ns): Path<String>,
) -> Result<Json<Value>, ApiError> {
    agents_of(&gateway, &ns).await
}

async fn delete_agent(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, agent)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    remove_agent(&gateway, &caller, &ns, &agent).await
}

async fn default_put_agent(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path(agent): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    push_agent(&gateway, &caller, INSTALL, &agent, body).await
}

async fn default_get_agent(
    State(gateway): State<Arc<Gateway>>,
    Path(agent): Path<String>,
) -> Result<Json<Value>, ApiError> {
    read_agent(&gateway, INSTALL, &agent).await
}

async fn default_list_agents(State(gateway): State<Arc<Gateway>>) -> Result<Json<Value>, ApiError> {
    agents_of(&gateway, INSTALL).await
}

async fn default_delete_agent(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path(agent): Path<String>,
) -> Result<StatusCode, ApiError> {
    remove_agent(&gateway, &caller, INSTALL, &agent).await
}

// -------------------------------------------------------------- secrets

/// `PUT .../secrets/{name}`: one secret, its source and its binding.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SecretBody {
    /// The value itself (source `stored`).
    #[serde(default)]
    pub value: Option<String>,
    /// Or the name of an environment variable the executor reads (source
    /// `env`; only where the install allows it, `--env-secrets`).
    #[serde(default)]
    pub env: Option<String>,
    /// Or a resolver the executor asks for the value (source `resolve`).
    #[serde(default)]
    pub resolve: Option<crate::secret_sources::Resolve>,
    /// What the secret is for.
    #[serde(default)]
    pub bind: Option<Bind>,
    /// Or a connection of the controller's that uses the secret as its
    /// token (an OAuth grant, a model provider), by the controller's own
    /// id and kind. Capabilities that know the kind read its settings.
    #[serde(default)]
    pub connection: Option<ConnectionBody>,
}

/// A connection whose token is a secret ([`SecretBody::connection`]).
#[derive(Debug, Clone, Deserialize)]
pub struct ConnectionBody {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub settings: Value,
    /// Who refreshes the token: `controller` (the default; it pushes the
    /// secret again) or `agentd`, which refreshes it as it runs and puts
    /// the new value, sealed with the namespace's key, on the stream
    /// (`SecretRefreshed`).
    #[serde(default)]
    pub refresh: Refresh,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Refresh {
    #[default]
    Controller,
    Agentd,
}

/// Where a secret may be used.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Bind {
    /// A model provider's key: sessions whose agents name provider `model`
    /// call it with this secret.
    #[serde(default)]
    pub model: Option<String>,
    /// The provider's driver (`openai`, `anthropic`, `openrouter`, ...);
    /// the provider's name when unset.
    #[serde(default)]
    pub provider_type: Option<String>,
    /// The provider's API, when not the driver's default.
    #[serde(default)]
    pub base_url: Option<String>,
    /// The chat API, when the provider selects one.
    #[serde(default)]
    pub api: Option<String>,
    /// Extra options every request to the provider carries.
    #[serde(default)]
    pub request_options: Option<Value>,
}

impl Install {
    /// Seal `body` as `org`'s secret `name`, with its binding, and push it.
    pub async fn put_secret(
        &self,
        gateway: &Gateway,
        org: &str,
        name: &str,
        body: SecretBody,
    ) -> Result<Value, ApiError> {
        self.put_scoped_secret(gateway, org, name, None, body).await
    }

    /// Store `name` in `org`, under `scope` when given (`scoped`).
    pub async fn put_scoped_secret(
        &self,
        gateway: &Gateway,
        org: &str,
        name: &str,
        scope: Option<&str>,
        body: SecretBody,
    ) -> Result<Value, ApiError> {
        if !valid_key(name) {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("{name:?} is not a secret name"),
            ));
        }
        let shown = name;
        let stored = scope.map(|scope| scoped(name, scope));
        let name = stored.as_deref().unwrap_or(name);
        let (plain, source) =
            crate::secret_sources::record(&body).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        let (data_key, data_key_id) = self.data_key(gateway, org).await?;
        let config = full(gateway, org).await?.unwrap_or_default();
        let revision = config.secrets.get(name).map_or(0, |s| s.revision) + 1;
        let sealed = seal::seal_with_source(
            &data_key,
            &data_key_id,
            org,
            name,
            revision,
            seal::SecretPlaintext {
                bytes: &plain,
                source,
            },
            seal::random_nonce(),
        )
        .map_err(internal)?;
        let mut changes = vec![ConfigChange::Secret(sealed).to_value()];
        if body.bind.is_some() && body.connection.is_some() {
            return Err((
                StatusCode::BAD_REQUEST,
                "give `bind` or `connection`, not both".into(),
            ));
        }
        if let Some(connection) = body.connection {
            if !valid_key(&connection.id) || connection.kind.is_empty() {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "connection: an id (a secret name) and a kind".into(),
                ));
            }
            let id = scope.map_or_else(
                || connection.id.clone(),
                |scope| scoped(&connection.id, scope),
            );
            changes.push(
                ConfigChange::Connection(Connection {
                    connection_id: id,
                    kind: connection.kind,
                    settings: connection.settings,
                    token_secret_id: name.to_owned(),
                    refresh_owner: match connection.refresh {
                        Refresh::Controller => crate::dp::RefreshOwner::ControlPlane,
                        Refresh::Agentd => crate::dp::RefreshOwner::DataPlane,
                    },
                })
                .to_value(),
            );
        }
        if let Some(Bind {
            model: Some(provider),
            provider_type,
            base_url,
            api,
            request_options,
        }) = body.bind
        {
            let key = everruns_contracts::runtime_provider::ProviderKey::new(&provider);
            let settings = crate::providers::Settings {
                provider_key: key.as_str().to_owned(),
                provider_type: provider_type.unwrap_or_else(|| key.as_str().to_owned()),
                base_url,
                api,
                request_options: request_options
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("request_options: {e}")))?
                    .unwrap_or_default(),
            };
            let base = crate::providers::connection_id(&provider);
            let connection = scope.map_or_else(|| base.clone(), |scope| scoped(&base, scope));
            changes.push(
                ConfigChange::Connection(Connection {
                    connection_id: connection,
                    kind: crate::providers::KIND.into(),
                    settings: serde_json::to_value(&settings).map_err(internal)?,
                    token_secret_id: name.to_owned(),
                    refresh_owner: Default::default(),
                })
                .to_value(),
            );
        }
        self.push(gateway, org, changes).await?;
        Ok(json!({ "name": shown, "scope": scope, "revision": revision }))
    }

    async fn delete_secret(
        &self,
        gateway: &Gateway,
        org: &str,
        name: &str,
    ) -> Result<(), ApiError> {
        let config = full(gateway, org).await?.unwrap_or_default();
        let mut changes = vec![
            ConfigChange::Removal {
                of: "secret".into(),
                id: name.to_owned(),
            }
            .to_value(),
        ];
        // A model binding goes with its secret.
        for connection in config
            .connections
            .values()
            .filter(|c| c.token_secret_id == name)
        {
            changes.push(
                ConfigChange::Removal {
                    of: "connection".into(),
                    id: connection.connection_id.clone(),
                }
                .to_value(),
            );
        }
        self.push(gateway, org, changes).await.map(|_| ())
    }
}

async fn put_secret(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, name)): Path<(String, String)>,
    Json(body): Json<SecretBody>,
) -> Result<Json<Value>, ApiError> {
    let install = pushing(&gateway, &caller).await?;
    let org = namespace_id(&ns)?;
    install
        .put_secret(&gateway, &org, &name, body)
        .await
        .map(Json)
}

async fn delete_secret(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let install = pushing(&gateway, &caller).await?;
    let org = namespace_id(&ns)?;
    install.delete_secret(&gateway, &org, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn default_put_secret(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path(name): Path<String>,
    Json(body): Json<SecretBody>,
) -> Result<Json<Value>, ApiError> {
    let install = pushing(&gateway, &caller).await?;
    install
        .put_secret(&gateway, INSTALL, &name, body)
        .await
        .map(Json)
}

async fn default_delete_secret(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path(name): Path<String>,
) -> Result<StatusCode, ApiError> {
    let install = pushing(&gateway, &caller).await?;
    install.delete_secret(&gateway, INSTALL, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn scoped_agent_secret(
    gateway: &Gateway,
    caller: &Option<axum::Extension<Caller>>,
    ns: &str,
    agent: &str,
    name: &str,
    body: Option<SecretBody>,
) -> Result<Option<Value>, ApiError> {
    let install = pushing(gateway, caller).await?;
    if !valid_name(agent) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("{agent:?} is not an agent id"),
        ));
    }
    let org = namespace_id(ns)?;
    let scope = agent_scope(agent);
    match body {
        Some(body) => install
            .put_scoped_secret(gateway, &org, name, Some(&scope), body)
            .await
            .map(Some),
        None => install
            .delete_secret(gateway, &org, &scoped(name, &scope))
            .await
            .map(|()| None),
    }
}

async fn put_agent_secret(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, agent, name)): Path<(String, String, String)>,
    Json(body): Json<SecretBody>,
) -> Result<Json<Value>, ApiError> {
    let answer = scoped_agent_secret(&gateway, &caller, &ns, &agent, &name, Some(body)).await?;
    Ok(Json(answer.unwrap_or_default()))
}

async fn delete_agent_secret(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, agent, name)): Path<(String, String, String)>,
) -> Result<StatusCode, ApiError> {
    scoped_agent_secret(&gateway, &caller, &ns, &agent, &name, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn default_put_agent_secret(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((agent, name)): Path<(String, String)>,
    Json(body): Json<SecretBody>,
) -> Result<Json<Value>, ApiError> {
    let answer = scoped_agent_secret(&gateway, &caller, INSTALL, &agent, &name, Some(body)).await?;
    Ok(Json(answer.unwrap_or_default()))
}

async fn default_delete_agent_secret(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((agent, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    scoped_agent_secret(&gateway, &caller, INSTALL, &agent, &name, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A session's namespace, which keeps its session-scoped secrets.
async fn session_namespace(
    gateway: &Gateway,
    session: &str,
) -> Result<(String, everruns_contracts::typed_id::SessionId), ApiError> {
    let id: everruns_contracts::typed_id::SessionId = session.parse().map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            format!("{session:?} is not a session id"),
        )
    })?;
    let tenant = gateway
        .session_tenant(id)
        .await?
        .ok_or_else(|| (StatusCode::NOT_FOUND, format!("no session {session}")))?;
    Ok((tenant, id))
}

async fn put_session_secret(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((session, name)): Path<(String, String)>,
    Json(body): Json<SecretBody>,
) -> Result<Json<Value>, ApiError> {
    let install = pushing(&gateway, &caller).await?;
    let (org, id) = session_namespace(&gateway, &session).await?;
    let scope = session_scope(&id.to_string());
    install
        .put_scoped_secret(&gateway, &org, &name, Some(&scope), body)
        .await
        .map(Json)
}

async fn delete_session_secret(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((session, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let install = pushing(&gateway, &caller).await?;
    let (org, id) = session_namespace(&gateway, &session).await?;
    install
        .delete_secret(
            &gateway,
            &org,
            &scoped(&name, &session_scope(&id.to_string())),
        )
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A namespace's secrets by name and revision; values never leave.
async fn secrets_of(gateway: &Gateway, ns: &str) -> Result<Json<Value>, ApiError> {
    let org = namespace_id(ns)?;
    let config = full(gateway, &org).await?.unwrap_or_default();
    let data: Vec<Value> = config
        .secrets
        .values()
        .map(|s| {
            let bound: Vec<&str> = config
                .connections
                .values()
                .filter(|c| c.token_secret_id == s.secret_id)
                .map(|c| c.connection_id.as_str())
                .collect();
            json!({ "name": s.secret_id, "revision": s.revision, "bound": bound })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

async fn list_secrets(
    State(gateway): State<Arc<Gateway>>,
    Path(ns): Path<String>,
) -> Result<Json<Value>, ApiError> {
    secrets_of(&gateway, &ns).await
}

async fn default_list_secrets(
    State(gateway): State<Arc<Gateway>>,
) -> Result<Json<Value>, ApiError> {
    secrets_of(&gateway, INSTALL).await
}

// ------------------------------------------------------------- sessions

/// `POST /v1/namespaces/{ns}/sessions` (or `POST /v1/sessions` on an
/// install, in the default namespace unless the body names one).
#[derive(Debug, Default, Deserialize)]
pub struct CreateBody {
    /// The namespace's pushed agent, at its current revision.
    #[serde(default)]
    pub agent_id: Option<String>,
    /// Or an agent definition of its own; beside `agent_id`, the session's
    /// own declaration of that agent (its own settings on top).
    #[serde(default)]
    pub agent: Option<Value>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// The controller's id for it; creating again is a no-op.
    #[serde(default)]
    pub id: Option<everruns_contracts::typed_id::SessionId>,
    /// The session's namespace, on the short path.
    #[serde(default)]
    pub namespace: Option<String>,
    /// Starter files, written where absent.
    #[serde(default)]
    pub initial_files: Vec<everruns_core::session_file::InitialFile>,
    /// A sandbox pinned for the session, as a `session_sandbox` capability
    /// entry (`sandbox.rs`); it replaces the agent's other compute.
    #[serde(default)]
    pub sandbox: Option<Value>,
    /// Remote file mounts the session has (`memory.rs`).
    #[serde(default)]
    pub memory: Vec<String>,
    /// Closed to messages until a controller activates it (an import).
    #[serde(default)]
    pub importing: bool,
    /// The controller's servers the session calls with a session token,
    /// by name (remote capabilities).
    #[serde(default)]
    pub servers: crate::platform::Servers,
    /// The controller's id for the person who owns the session: whose own
    /// settings its turns take (`tool_approval_personal:{owner}`).
    #[serde(default)]
    pub owner: Option<String>,
}

impl Install {
    pub async fn create(&self, gateway: &Gateway, body: CreateBody) -> Result<Value, ApiError> {
        let namespace = body.namespace.clone();
        let namespace = namespace.as_deref().unwrap_or(&self.id);
        self.create_in(gateway, namespace, body, false).await
    }

    /// Create `body` in `namespace`; with `dry_run`, only check that the
    /// create would be taken, changing nothing.
    pub async fn create_in(
        &self,
        gateway: &Gateway,
        namespace: &str,
        body: CreateBody,
        dry_run: bool,
    ) -> Result<Value, ApiError> {
        for (key, value) in &body.labels {
            if key.starts_with("agentd.") {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("label {key:?}: `agentd.` labels are set by agentd"),
                ));
            }
            if !valid_name(key) || value.len() > 256 {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!(
                        "label {key:?}: names are letters, digits, `-`, `_`, `.`; values at most 256 bytes"
                    ),
                ));
            }
        }
        let org = namespace_id(namespace)?;
        if org != self.id {
            // Only the default namespace comes into being by use; others
            // are made with `PUT /v1/namespaces/{ns}`.
            existing(gateway, &org).await?;
        }
        let (package, initial_files) =
            crate::namespace_sessions::prepared(gateway, &org, &body).await?;
        if dry_run {
            return Ok(json!({ "ok": true }));
        }
        self.ensure_group(gateway, &org).await?;
        let mut labels = body.labels;
        if let Some(agent) = &body.agent_id {
            labels.insert(AGENT_LABEL.to_owned(), agent.clone());
        }
        let created = gateway
            .create_running(
                package,
                None,
                body.id,
                Some(org),
                body.agent_id.clone(),
                crate::gateway::Joining {
                    labels,
                    memory: body.memory,
                    servers: body.servers,
                    importing: body.importing,
                    owner: body.owner,
                    ..Default::default()
                },
            )
            .await?;
        if !initial_files.is_empty() {
            let id = created["id"]
                .as_str()
                .and_then(|id| id.parse().ok())
                .or(body.id)
                .ok_or_else(|| internal("created session has no id"))?;
            let seed = crate::api_files::FsOp::Seed {
                files: initial_files,
            };
            let seed = serde_json::to_value(seed).map_err(internal)?;
            let reply = gateway.session_command(id, "fs", &seed).await?;
            if let Ok(crate::api_files::FsResult::Failed { status, message }) =
                serde_json::from_value(reply)
            {
                return Err((
                    StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST),
                    message,
                ));
            }
        }
        Ok(created)
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct CreateQuery {
    /// Check the create, changing nothing.
    #[serde(default)]
    pub dry_run: bool,
}

async fn create_in(
    State(gateway): State<Arc<Gateway>>,
    Path(ns): Path<String>,
    Query(query): Query<CreateQuery>,
    Json(body): Json<CreateBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let install = installed(&gateway)?;
    let created = install
        .create_in(&gateway, &ns, body, query.dry_run)
        .await?;
    let status = if query.dry_run {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(created)))
}

async fn list_in(
    state: State<Arc<Gateway>>,
    Path(ns): Path<String>,
    Query(mut query): Query<Vec<(String, String)>>,
) -> Result<Json<Value>, ApiError> {
    query.retain(|(k, _)| k != "namespace");
    query.push(("namespace".into(), namespace_id(&ns)?));
    list_sessions(state, Query(query)).await
}

/// `GET /v1/sessions?label=k=v&limit=n`: sessions across every shard whose
/// labels hold every `label` given.
#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub label: Vec<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub cursor: Option<String>,
}

/// One session in a list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Listed {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub id: String,
    pub agent: String,
    /// The session's namespace (none: a tenantless session).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub labels: BTreeMap<String, String>,
    pub created_ms: i64,
    pub running: bool,
}

/// Stable descending order for a session list, including equal timestamps.
fn list_key(session: &Listed) -> (i64, &str) {
    (session.created_ms, &session.id)
}

fn parse_list_cursor(value: &str) -> Result<(i64, String), ApiError> {
    let (created, id) = value.split_once(':').ok_or((
        StatusCode::BAD_REQUEST,
        "cursor must be created_ms:session_id".into(),
    ))?;
    let created = created.parse::<i64>().map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "cursor has an invalid timestamp".into(),
        )
    })?;
    everruns_contracts::typed_id::SessionId::parse(id).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "cursor has an invalid session id".into(),
        )
    })?;
    Ok((created, id.to_owned()))
}

/// Keep only the highest `limit + 1` keys while scanning a shard (or
/// combining replies from old shard nodes that do not understand paging).
fn select_list_page(
    sessions: impl IntoIterator<Item = Listed>,
    cursor: Option<&(i64, String)>,
    limit: usize,
) -> (Vec<Listed>, bool) {
    let mut top = BTreeMap::new();
    for session in sessions {
        if cursor.is_some_and(|(created, id)| list_key(&session) >= (*created, id.as_str())) {
            continue;
        }
        top.insert((session.created_ms, session.id.clone()), session);
        if top.len() > limit.saturating_add(1) {
            top.pop_first();
        }
    }
    let more = top.len() > limit;
    let mut page: Vec<_> = top.into_values().rev().collect();
    page.truncate(limit);
    (page, more)
}

pub async fn list_sessions(
    State(gateway): State<Arc<Gateway>>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Json<Value>, ApiError> {
    let labels = label_filter(&query)?;
    let limit = query
        .iter()
        .find(|(k, _)| k == "limit")
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(100)
        .min(1000);
    let cursor = query
        .iter()
        .find(|(k, _)| k == "cursor")
        .map(|(_, value)| parse_list_cursor(value))
        .transpose()?;
    if limit == 0 {
        return Ok(Json(json!({ "data": [], "next_cursor": null })));
    }
    let filter = serde_json::to_value(&labels).map_err(internal)?;
    let shards: Vec<_> = gateway.topology()?.shards.keys().copied().collect();
    let namespace = query
        .iter()
        .find(|(k, _)| k == "namespace")
        .map(|(_, v)| namespace_id(v))
        .transpose()?
        .map(|ns| format!("&tenant={ns}"))
        .unwrap_or_default();
    let path = match &cursor {
        Some((created, id)) => format!(
            "/shard/sessions/labelled?limit={}&cursor={created}:{id}{namespace}",
            limit + 1
        ),
        None => format!("/shard/sessions/labelled?limit={}{namespace}", limit + 1),
    };
    let mut pages = futures::stream::iter(
        shards
            .into_iter()
            .map(|shard| gateway.call::<Vec<Listed>>(shard, &path, Some(&filter))),
    )
    .buffer_unordered(8);
    let mut found = Vec::new();
    while let Some(page) = pages.next().await {
        found.extend(page?);
        // Older nodes ignore page query parameters; bound each reply before
        // fetching the next wave of shards.
        found = select_list_page(found, cursor.as_ref(), limit + 1).0;
    }
    let (found, more) = select_list_page(found, cursor.as_ref(), limit);
    let next = if more {
        found
            .last()
            .map(|last| format!("{}:{}", last.created_ms, last.id))
    } else {
        None
    };
    Ok(Json(json!({ "data": found, "next_cursor": next })))
}

/// `label=k=v` pairs from a query.
pub fn label_filter(query: &[(String, String)]) -> Result<BTreeMap<String, String>, ApiError> {
    query
        .iter()
        .filter(|(k, _)| k == "label")
        .map(|(_, v)| {
            v.split_once(['=', ':'])
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .ok_or((
                    StatusCode::BAD_REQUEST,
                    format!("label {v:?}: give name=value"),
                ))
        })
        .collect()
}

/// The shard side: this shard's sessions whose labels hold `filter`.
pub async fn shard_labelled(
    State(node): State<Arc<crate::node::Node>>,
    Query(query): Query<ShardListQuery>,
    Json(filter): Json<BTreeMap<String, String>>,
) -> Result<Json<Vec<Listed>>, ApiError> {
    if !node.is_leader() {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "not the leader".into()));
    }
    let now = crate::node::now_ms();
    let cursor = query.cursor.as_deref().map(parse_list_cursor).transpose()?;
    let state = node.shared.state.read();
    let entries = state
        .sessions
        .iter()
        .filter(|(_, s)| s.placement == crate::state::Placement::Live)
        .filter(|(_, s)| filter.iter().all(|(k, v)| s.labels.get(k) == Some(v)))
        .filter(|(_, s)| {
            query
                .tenant
                .as_deref()
                .is_none_or(|t| s.tenant.as_deref() == Some(t))
        })
        .map(|(id, s)| Listed {
            id: id.to_string(),
            agent: s.agent.clone(),
            namespace: s.tenant.clone(),
            title: s.record.title.clone(),
            labels: s.labels.clone(),
            created_ms: s.created_ms,
            running: s.authority.executing(now),
        });
    let Some(limit) = query.limit else {
        // Old gateways send no query parameters during a rolling upgrade.
        return Ok(Json(entries.collect()));
    };
    let (page, _) = select_list_page(entries, cursor.as_ref(), limit.min(1001));
    Ok(Json(page))
}

#[derive(Default, Deserialize)]
pub struct ShardListQuery {
    limit: Option<usize>,
    cursor: Option<String>,
    /// Only this namespace's sessions.
    tenant: Option<String>,
}

/// The policy an install group runs under: every session event is tapped
/// onto the feed, so `/v1/stream` carries the whole turn.
fn install_policy() -> TenantPolicy {
    TenantPolicy {
        events: vec!["*".into()],
        ..TenantPolicy::default()
    }
}

fn is_policy(change: &Value) -> bool {
    change.get("kind").and_then(Value::as_str) == Some("Policy")
}

#[cfg(test)]
mod list_tests {
    use super::*;

    #[test]
    fn a_controller_names_secrets_with_its_own_ids() {
        // The hosted control plane names a provider's key after the name a
        // person typed (2026-12-18: "llm:notebook llmsim 82bf6cd5" was
        // refused, so the org's whole config never arrived).
        for ok in [
            "llm:notebook llmsim 82bf6cd5",
            "web-search-key:42",
            "llm:Café",
            "MCP_a_b_X",
        ] {
            assert!(valid_key(ok), "{ok}");
        }
        for bad in ["", " lead", "trail ", "a/b", "a@scope", "a\\b", "tab\there"] {
            assert!(!valid_key(bad), "{bad:?}");
        }
    }

    #[test]
    fn pages_do_not_skip_sessions_with_equal_timestamps() {
        let sessions: Vec<Listed> = [20, 20, 20, 19, 18]
            .into_iter()
            .map(|created_ms| Listed {
                id: everruns_contracts::typed_id::SessionId::new().to_string(),
                agent: "test".into(),
                namespace: None,
                title: None,
                labels: BTreeMap::new(),
                created_ms,
                running: false,
            })
            .collect();
        let (full, _) = select_list_page(sessions.clone(), None, sessions.len());
        let (first, more) = select_list_page(sessions.clone(), None, 2);
        assert!(more);
        let last = first.last().unwrap();
        let cursor = parse_list_cursor(&format!("{}:{}", last.created_ms, last.id)).unwrap();
        let (second, more) = select_list_page(sessions.clone(), Some(&cursor), 2);
        assert!(more);
        let last = second.last().unwrap();
        let cursor = parse_list_cursor(&format!("{}:{}", last.created_ms, last.id)).unwrap();
        let (third, more) = select_list_page(sessions, Some(&cursor), 2);
        assert!(!more);
        let ids: Vec<_> = first
            .into_iter()
            .chain(second)
            .chain(third)
            .map(|session| session.id)
            .collect();
        assert_eq!(
            ids,
            full.into_iter()
                .map(|session| session.id)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn malformed_session_list_cursor_is_refused() {
        assert!(parse_list_cursor("not-a-cursor").is_err());
        assert!(parse_list_cursor("1:not-a-session").is_err());
    }
}
