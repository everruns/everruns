//! Model providers of a namespace on an install (`install.rs`): a secret
//! holds a value, a provider uses the secret, an agent names the provider.
//!
//! Decisions:
//! - A provider is the `llm:<name>` connection a secret's `bind` has always
//!   written, so providers made either way are one list, and nothing had to
//!   be migrated.
//! - A provider made here outlives a careless secret delete: the delete is
//!   refused and names the provider. One made with `bind` still goes with
//!   its secret, as its callers expect, so the record says which it is
//!   ([`DECLARED`]).
//! - An agent's or a session's override is a record of its own
//!   (`providers::KEY_KIND`) that holds only which secret is the key. It and
//!   a scoped `bind` cannot both stand in one scope: the later write wins.
//! - Reads never show a secret's value, nor the value of an extra header,
//!   which can carry a token.
//! - Models are listed by an executor (`model_listing.rs`) and kept here for
//!   [`KEEP`], for exactly the provider record and secret revision they were
//!   listed with, so a change of either asks again on every gateway.

use everruns::hosting::services::DriverRegistry;
use everruns_contracts::driver_registry::DriverDescriptor;
use everruns_contracts::provider::{DriverId, ProviderRequestOptions};
use everruns_contracts::runtime_provider::ProviderKey;

use super::*;
use crate::model_listing::{Ask, ListedModel, Listing};
use crate::providers::{KEY_KIND, KIND, Settings, connection_id, key_connection_id};

/// Set in the settings of a provider made with its own endpoint.
const DECLARED: &str = "declared";

/// How long a listing is reused.
const KEEP: Duration = Duration::from_secs(10 * 60);

/// `PUT .../providers/{provider}`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderBody {
    /// The code that talks to the vendor (`GET /v1/drivers`).
    pub driver: String,
    /// The namespace's secret that holds the credential.
    #[serde(default)]
    pub secret: Option<String>,
    /// The endpoint, when not the driver's default.
    #[serde(default)]
    pub base_url: Option<String>,
    /// The chat API, for drivers that offer more than one.
    #[serde(default)]
    pub api: Option<String>,
    /// Headers and options every request to the provider carries.
    #[serde(default)]
    pub request_options: ProviderRequestOptions,
}

/// `PUT .../agents/{agent}/providers/{provider}` and
/// `PUT /v1/sessions/{session}/providers/{provider}`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverrideBody {
    pub secret: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct ModelsQuery {
    /// Ask the vendor again instead of using a kept listing.
    #[serde(default)]
    pub refresh: bool,
}

/// A listing with what it was listed for.
#[derive(Clone)]
struct Kept {
    of: String,
    listing: Listing,
    fetched_at: chrono::DateTime<chrono::Utc>,
}

/// Listings by namespace and provider.
pub(super) struct Models(moka::sync::Cache<(String, String), Kept>);

impl Default for Models {
    fn default() -> Self {
        Self(
            moka::sync::Cache::builder()
                .max_capacity(500)
                .time_to_live(KEEP)
                .build(),
        )
    }
}

pub(super) fn routes() -> Router<Arc<Gateway>> {
    Router::new()
        .route("/v1/drivers", get(list_drivers))
        .route("/v1/namespaces/{ns}/providers", get(list_providers))
        .route(
            "/v1/namespaces/{ns}/providers/{provider}",
            put(put_provider).get(get_provider).delete(delete_provider),
        )
        .route(
            "/v1/namespaces/{ns}/providers/{provider}/models",
            get(list_models),
        )
        .route(
            "/v1/namespaces/{ns}/agents/{agent}/providers/{provider}",
            put(put_agent_key).delete(delete_agent_key),
        )
        .route("/v1/providers", get(default_list_providers))
        .route(
            "/v1/providers/{provider}",
            put(default_put_provider)
                .get(default_get_provider)
                .delete(default_delete_provider),
        )
        .route("/v1/providers/{provider}/models", get(default_list_models))
        .route(
            "/v1/agents/{agent}/providers/{provider}",
            put(default_put_agent_key).delete(default_delete_agent_key),
        )
        .route(
            "/v1/sessions/{session}/providers/{provider}",
            put(put_session_key).delete(delete_session_key),
        )
}

fn bad(message: impl Into<String>) -> ApiError {
    (StatusCode::BAD_REQUEST, message.into())
}

fn missing(org: &str, provider: &ProviderKey) -> ApiError {
    (
        StatusCode::NOT_FOUND,
        format!("namespace {org} has no provider {provider}"),
    )
}

/// A provider's name as it is stored: trimmed and in lower case, which is
/// how an agent's `model.provider` is matched.
fn provider_key(name: &str) -> Result<ProviderKey, ApiError> {
    let key = ProviderKey::new(name);
    if valid_key(key.as_str()) {
        Ok(key)
    } else {
        Err(bad(format!("{name:?} is not a provider name")))
    }
}

// -------------------------------------------------------------- drivers

/// The credentials a driver accepts, as alternatives: the fields every one
/// of them has, with those of one group. Empty: it needs no secret.
fn credentials(driver: &DriverDescriptor) -> Vec<Value> {
    let fields = &driver.credential_schema.fields;
    if fields.is_empty() {
        return Vec::new();
    }
    let mut groups: Vec<Option<&str>> = Vec::new();
    for field in fields {
        if field.group.is_some() && !groups.contains(&field.group.as_deref()) {
            groups.push(field.group.as_deref());
        }
    }
    if groups.is_empty() {
        groups.push(None);
    }
    groups
        .into_iter()
        .map(|group| {
            let fields: Vec<_> = fields
                .iter()
                .filter(|f| f.group.is_none() || f.group.as_deref() == group)
                .collect();
            let name = group.unwrap_or(match fields.as_slice() {
                [only] if only.name == "api_key" => "API key",
                _ => "Credentials",
            });
            let fields: Vec<Value> = fields
                .iter()
                .map(|f| json!({ "name": f.name, "required": f.required }))
                .collect();
            json!({ "name": name, "fields": fields })
        })
        .collect()
}

/// Whether the driver refuses to work without a credential.
fn needs_secret(driver: &DriverDescriptor) -> bool {
    driver.credential_schema.has_groups()
        || driver.credential_schema.fields.iter().any(|f| f.required)
}

fn drivers_json(drivers: &DriverRegistry) -> Value {
    let mut ids = drivers.registered_providers();
    ids.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    let data: Vec<Value> = ids
        .iter()
        .filter_map(|id| drivers.descriptor(id))
        .map(|driver| {
            json!({
                "id": driver.id.as_str(),
                "name": driver.display_name,
                "apis": driver.apis,
                "credentials": credentials(driver),
            })
        })
        .collect();
    json!({ "data": data })
}

async fn list_drivers(State(gateway): State<Arc<Gateway>>) -> Json<Value> {
    Json(drivers_json(&gateway.driver_registry()))
}

// ------------------------------------------------------------ providers

fn valid_base_url(url: &str) -> Result<(), ApiError> {
    let parsed = url::Url::parse(url).map_err(|e| bad(format!("base_url: {e}")))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(bad("base_url: give an http or https URL"));
    }
    // Reads return the URL, so it must not carry a credential.
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(bad(
            "base_url: put the credential in a secret, not in the URL",
        ));
    }
    Ok(())
}

/// Check `body` against its driver and the namespace's secrets.
fn provider_connection(
    key: &ProviderKey,
    body: ProviderBody,
    drivers: &DriverRegistry,
    config: &OrgConfig,
) -> Result<Connection, ApiError> {
    let driver: DriverId = body.driver.parse().unwrap_or_else(|never| match never {});
    let driver = drivers.descriptor(&driver).ok_or_else(|| {
        bad(format!(
            "no driver {:?}: GET /v1/drivers lists them",
            body.driver
        ))
    })?;
    driver
        .validate_api(body.api.as_deref())
        .map_err(|e| bad(e.to_string()))?;
    if let Some(url) = &body.base_url {
        valid_base_url(url)?;
    }
    match body.secret.as_deref() {
        // A scoped name (`key@agent.a`) belongs to that agent or session.
        Some(name) if !valid_key(name) || !config.secrets.contains_key(name) => {
            return Err(bad(format!(
                "no secret {name:?} in this namespace: put the secret first"
            )));
        }
        None if needs_secret(driver) => {
            return Err(bad(format!(
                "driver {:?} needs a credential: name a secret in `secret`",
                driver.id.as_str()
            )));
        }
        _ => {}
    }
    let mut settings = serde_json::to_value(Settings {
        provider_key: key.as_str().to_owned(),
        provider_type: driver.id.as_str().to_owned(),
        base_url: body.base_url,
        api: body.api,
        request_options: body.request_options,
    })
    .map_err(internal)?;
    settings[DECLARED] = true.into();
    Ok(Connection {
        connection_id: connection_id(key.as_str()),
        kind: KIND.into(),
        settings,
        token_secret_id: body.secret.unwrap_or_default(),
        refresh_owner: Default::default(),
    })
}

/// A provider as reads show it.
fn provider_json(connection: &Connection) -> Result<Value, ApiError> {
    let settings: Settings =
        serde_json::from_value(connection.settings.clone()).map_err(internal)?;
    let headers: Vec<&str> = settings
        .request_options
        .headers
        .iter()
        .map(|h| h.name.as_str())
        .collect();
    // A `bind` takes any URL: show none that carries a credential.
    let base_url = settings
        .base_url
        .as_deref()
        .map(|url| match valid_base_url(url) {
            Ok(()) => url,
            Err(_) => "[hidden]",
        });
    let secret = Some(&connection.token_secret_id).filter(|id| !id.is_empty());
    Ok(json!({
        "name": settings.provider_key,
        "driver": settings.provider_type,
        "secret": secret,
        "base_url": base_url,
        "api": settings.api,
        "request_options": {
            "headers": headers,
            "cache_diagnostics": settings.request_options.cache_diagnostics,
        },
    }))
}

fn provider_of<'a>(config: &'a OrgConfig, key: &ProviderKey) -> Option<&'a Connection> {
    config
        .connections
        .get(&connection_id(key.as_str()))
        .filter(|c| c.kind == KIND)
}

/// The namespace's own providers; the scoped ones replace one of these for
/// an agent or a session.
fn providers_json(config: &OrgConfig) -> Result<Value, ApiError> {
    let data = config
        .connections
        .values()
        .filter(|c| c.kind == KIND && !c.connection_id.contains('@'))
        .map(provider_json)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({ "data": data }))
}

/// `org`'s config; the default namespace has one before its first push.
async fn config_of(gateway: &Gateway, org: &str) -> Result<OrgConfig, ApiError> {
    if org == INSTALL {
        return Ok(full(gateway, org).await?.unwrap_or_default());
    }
    existing(gateway, org).await
}

async fn push_provider(
    gateway: &Gateway,
    caller: &Option<axum::Extension<Caller>>,
    ns: &str,
    provider: &str,
    body: ProviderBody,
) -> Result<Json<Value>, ApiError> {
    let org = namespace_id(ns)?;
    let key = provider_key(provider)?;
    let install = pushing(gateway, caller).await?;
    let config = config_of(gateway, &org).await?;
    let connection = provider_connection(&key, body, &gateway.driver_registry(), &config)?;
    let shown = provider_json(&connection)?;
    let change = ConfigChange::Connection(connection).to_value();
    install.push(gateway, &org, vec![change]).await?;
    Ok(Json(shown))
}

async fn read_provider(
    gateway: &Gateway,
    ns: &str,
    provider: &str,
) -> Result<Json<Value>, ApiError> {
    let org = namespace_id(ns)?;
    let key = provider_key(provider)?;
    let config = config_of(gateway, &org).await?;
    let connection = provider_of(&config, &key).ok_or_else(|| missing(&org, &key))?;
    provider_json(connection).map(Json)
}

async fn remove_provider(
    gateway: &Gateway,
    caller: &Option<axum::Extension<Caller>>,
    ns: &str,
    provider: &str,
) -> Result<StatusCode, ApiError> {
    let org = namespace_id(ns)?;
    let key = provider_key(provider)?;
    let install = pushing(gateway, caller).await?;
    install
        .push(gateway, &org, vec![removal(connection_id(key.as_str()))])
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn removal(connection: String) -> Value {
    ConfigChange::Removal {
        of: "connection".into(),
        id: connection,
    }
    .to_value()
}

/// The bindings that go with secret `name`, or who still needs it.
pub(super) fn uses_of_deleted(config: &OrgConfig, name: &str) -> Result<Vec<Value>, String> {
    let (kept, bound): (Vec<_>, Vec<_>) = config
        .connections
        .values()
        .filter(|c| c.token_secret_id == name)
        .partition(|c| c.kind == KEY_KIND || (c.kind == KIND && c.settings[DECLARED] == true));
    if kept.is_empty() {
        return Ok(bound
            .into_iter()
            .map(|c| removal(c.connection_id.clone()))
            .collect());
    }
    let users: Vec<String> = kept
        .iter()
        .map(|c| {
            let id = c.connection_id.as_str();
            let id = id
                .strip_prefix("llm-key:")
                .or_else(|| id.strip_prefix("llm:"))
                .unwrap_or(id);
            match id.split_once('@') {
                Some((provider, scope)) => {
                    format!("provider {provider} of {}", scope.replacen('.', " ", 1))
                }
                None => format!("provider {id}"),
            }
        })
        .collect();
    Err(users.join(", "))
}

/// What a pushed agent should hear about the provider it names: nothing
/// stops the push, since a controller may push agents before keys.
///
/// Decision: one connection read, not the namespace's whole config, which
/// a namespace with many thousands of agents would send on every push.
pub(super) async fn agent_warnings(
    gateway: &Gateway,
    org: &str,
    package: &Value,
) -> Result<Vec<String>, ApiError> {
    let Some(name) = package["model"]["provider"].as_str() else {
        return Ok(Vec::new());
    };
    let Ok(key) = provider_key(name) else {
        return Ok(vec![format!("{name:?} is not a provider name")]);
    };
    // A driver id in a URL path: a provider's name may hold spaces.
    let id = connection_id(key.as_str());
    let mut path = url::Url::parse("http://shard/").map_err(internal)?;
    path.path_segments_mut()
        .map_err(|()| internal("no path"))?
        .extend(["shard", "orgs", org, "connections", id.as_str()]);
    let directory = gateway.directory_shard()?;
    let found: Option<Connection> = gateway.call(directory, path.path(), None).await?;
    Ok(match found {
        Some(_) => Vec::new(),
        None => vec![format!(
            "namespace {org} has no provider {key}: turns fail until it is created"
        )],
    })
}

// ------------------------------------------------------------ overrides

/// Use `body`'s secret as the key of `provider` in `scope`, or with no body
/// go back to the wider key.
async fn override_key(
    gateway: &Gateway,
    install: &Install,
    org: &str,
    scope: &str,
    provider: &str,
    body: Option<OverrideBody>,
) -> Result<Value, ApiError> {
    let key = provider_key(provider)?;
    let whole = scoped(&connection_id(key.as_str()), scope);
    let id = scoped(&key_connection_id(key.as_str()), scope);
    let Some(body) = body else {
        install
            .push(gateway, org, vec![removal(id), removal(whole)])
            .await?;
        return Ok(Value::Null);
    };
    let config = config_of(gateway, org).await?;
    if provider_of(&config, &key).is_none() {
        return Err(missing(org, &key));
    }
    let secret = override_secret(&config, scope, &body.secret)?;
    let connection = Connection {
        connection_id: id,
        kind: KEY_KIND.into(),
        settings: Value::Null,
        token_secret_id: secret,
        refresh_owner: Default::default(),
    };
    let changes = vec![
        removal(whole),
        ConfigChange::Connection(connection).to_value(),
    ];
    install.push(gateway, org, changes).await?;
    Ok(json!({ "provider": key.as_str(), "scope": scope, "secret": body.secret }))
}

/// `name` among the scope's own secrets, then the namespace's.
fn override_secret(config: &OrgConfig, scope: &str, name: &str) -> Result<String, ApiError> {
    let own = scoped(name, scope);
    if valid_key(name) {
        for id in [own.as_str(), name] {
            if config.secrets.contains_key(id) {
                return Ok(id.to_owned());
            }
        }
    }
    Err(bad(format!(
        "no secret {name:?} here or in the namespace: put the secret first"
    )))
}

async fn agent_key(
    gateway: &Gateway,
    caller: &Option<axum::Extension<Caller>>,
    ns: &str,
    agent: &str,
    provider: &str,
    body: Option<OverrideBody>,
) -> Result<Value, ApiError> {
    if !valid_name(agent) {
        return Err(bad(format!("{agent:?} is not an agent id")));
    }
    let org = namespace_id(ns)?;
    let install = pushing(gateway, caller).await?;
    override_key(gateway, &install, &org, &agent_scope(agent), provider, body).await
}

async fn session_key(
    gateway: &Gateway,
    caller: &Option<axum::Extension<Caller>>,
    session: &str,
    provider: &str,
    body: Option<OverrideBody>,
) -> Result<Value, ApiError> {
    let install = pushing(gateway, caller).await?;
    let (org, id) = session_namespace(gateway, session).await?;
    let scope = session_scope(&id.to_string());
    override_key(gateway, &install, &org, &scope, provider, body).await
}

// --------------------------------------------------------------- models

async fn models_of(
    gateway: &Gateway,
    ns: &str,
    provider: &str,
    query: &ModelsQuery,
) -> Result<Json<Value>, ApiError> {
    let install = installed(gateway)?;
    let org = namespace_id(ns)?;
    let key = provider_key(provider)?;
    let config = config_of(gateway, &org).await?;
    let connection = provider_of(&config, &key).ok_or_else(|| missing(&org, &key))?;
    let revision = config
        .secrets
        .get(&connection.token_secret_id)
        .map(|s| s.revision);
    let of = serde_json::to_string(&(connection, revision)).map_err(internal)?;
    let slot = (org.clone(), key.as_str().to_owned());
    if !query.refresh
        && let Some(kept) = install.models.0.get(&slot)
        && kept.of == of
    {
        return Ok(Json(models_json(&kept.listing, kept.fetched_at)));
    }
    let ask = serde_json::to_value(Ask {
        org,
        provider: key.as_str().to_owned(),
    })
    .map_err(internal)?;
    let directory = gateway.directory_shard()?;
    let asked = gateway.call_within::<Listing>(
        directory,
        "/shard/models/list",
        Some(&ask),
        crate::model_listing::REQUEST,
    );
    // One attempt's time over every member: a shard with no leader, or one
    // from before this route, must not hold the caller for longer.
    let listing = tokio::time::timeout(crate::model_listing::REQUEST, asked)
        .await
        .unwrap_or(Ok(Listing::Unanswered))?;
    match listing {
        Listing::Failed { reason } => Err((
            StatusCode::BAD_GATEWAY,
            format!("provider {key} did not list its models: {reason}"),
        )),
        Listing::Unanswered => Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "no executor answered".to_owned(),
        )),
        listing => {
            let fetched_at = chrono::Utc::now();
            let answer = models_json(&listing, fetched_at);
            install.models.0.insert(
                slot,
                Kept {
                    of,
                    listing,
                    fetched_at,
                },
            );
            Ok(Json(answer))
        }
    }
}

fn models_json(listing: &Listing, fetched_at: chrono::DateTime<chrono::Utc>) -> Value {
    let models: Option<&Vec<ListedModel>> = match listing {
        Listing::Listed { models } => Some(models),
        _ => None,
    };
    json!({
        "supported": models.is_some(),
        "fetched_at": fetched_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "data": models.map(Vec::as_slice).unwrap_or_default(),
    })
}

// ------------------------------------------------------------- handlers

async fn put_provider(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, provider)): Path<(String, String)>,
    Json(body): Json<ProviderBody>,
) -> Result<Json<Value>, ApiError> {
    push_provider(&gateway, &caller, &ns, &provider, body).await
}

async fn get_provider(
    State(gateway): State<Arc<Gateway>>,
    Path((ns, provider)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    read_provider(&gateway, &ns, &provider).await
}

async fn list_providers(
    State(gateway): State<Arc<Gateway>>,
    Path(ns): Path<String>,
) -> Result<Json<Value>, ApiError> {
    providers_json(&config_of(&gateway, &namespace_id(&ns)?).await?).map(Json)
}

async fn delete_provider(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, provider)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    remove_provider(&gateway, &caller, &ns, &provider).await
}

async fn list_models(
    State(gateway): State<Arc<Gateway>>,
    Path((ns, provider)): Path<(String, String)>,
    Query(query): Query<ModelsQuery>,
) -> Result<Json<Value>, ApiError> {
    models_of(&gateway, &ns, &provider, &query).await
}

async fn put_agent_key(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, agent, provider)): Path<(String, String, String)>,
    Json(body): Json<OverrideBody>,
) -> Result<Json<Value>, ApiError> {
    agent_key(&gateway, &caller, &ns, &agent, &provider, Some(body))
        .await
        .map(Json)
}

async fn delete_agent_key(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, agent, provider)): Path<(String, String, String)>,
) -> Result<StatusCode, ApiError> {
    agent_key(&gateway, &caller, &ns, &agent, &provider, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn default_put_provider(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path(provider): Path<String>,
    Json(body): Json<ProviderBody>,
) -> Result<Json<Value>, ApiError> {
    push_provider(&gateway, &caller, INSTALL, &provider, body).await
}

async fn default_get_provider(
    State(gateway): State<Arc<Gateway>>,
    Path(provider): Path<String>,
) -> Result<Json<Value>, ApiError> {
    read_provider(&gateway, INSTALL, &provider).await
}

async fn default_list_providers(
    State(gateway): State<Arc<Gateway>>,
) -> Result<Json<Value>, ApiError> {
    providers_json(&config_of(&gateway, INSTALL).await?).map(Json)
}

async fn default_delete_provider(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path(provider): Path<String>,
) -> Result<StatusCode, ApiError> {
    remove_provider(&gateway, &caller, INSTALL, &provider).await
}

async fn default_list_models(
    State(gateway): State<Arc<Gateway>>,
    Path(provider): Path<String>,
    Query(query): Query<ModelsQuery>,
) -> Result<Json<Value>, ApiError> {
    models_of(&gateway, INSTALL, &provider, &query).await
}

async fn default_put_agent_key(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((agent, provider)): Path<(String, String)>,
    Json(body): Json<OverrideBody>,
) -> Result<Json<Value>, ApiError> {
    agent_key(&gateway, &caller, INSTALL, &agent, &provider, Some(body))
        .await
        .map(Json)
}

async fn default_delete_agent_key(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((agent, provider)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    agent_key(&gateway, &caller, INSTALL, &agent, &provider, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn put_session_key(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((session, provider)): Path<(String, String)>,
    Json(body): Json<OverrideBody>,
) -> Result<Json<Value>, ApiError> {
    session_key(&gateway, &caller, &session, &provider, Some(body))
        .await
        .map(Json)
}

async fn delete_session_key(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((session, provider)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    session_key(&gateway, &caller, &session, &provider, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drivers() -> DriverRegistry {
        crate::providers::drivers(&crate::host::StandardHost::new())
    }

    fn sealed(name: &str) -> crate::dp::SealedSecret {
        seal::seal(
            &seal::random_key(),
            "dk",
            "shop",
            name,
            1,
            b"value",
            seal::random_nonce(),
        )
        .unwrap()
    }

    fn holding(secrets: &[&str]) -> OrgConfig {
        let mut config = OrgConfig::default();
        for name in secrets {
            config.secrets.insert((*name).into(), sealed(name));
        }
        config
    }

    fn body(value: Value) -> ProviderBody {
        serde_json::from_value(value).unwrap()
    }

    fn made(value: Value, secrets: &[&str]) -> Result<Connection, ApiError> {
        let key = provider_key("Main").unwrap();
        provider_connection(&key, body(value), &drivers(), &holding(secrets))
    }

    #[test]
    fn drivers_list_alternative_credentials_and_none_when_no_secret_is_needed() {
        let listed = drivers_json(&drivers());
        let driver = |id: &str| {
            listed["data"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["id"] == id)
                .unwrap_or_else(|| panic!("no {id}"))
                .clone()
        };
        let openai = driver("openai");
        assert_eq!(
            openai["credentials"],
            json!([{ "name": "API key", "fields": [{ "name": "api_key", "required": true }] }])
        );
        assert!(!openai["apis"].as_array().unwrap().is_empty());
        // Microsoft MAI takes an API key or Entra ID OAuth.
        let mai = driver("mai");
        assert_eq!(mai["credentials"].as_array().unwrap().len(), 2, "{mai}");
        assert_eq!(
            driver("bedrock")["credentials"][0]["fields"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        assert_eq!(driver("llmsim")["credentials"], json!([]));
    }

    #[test]
    fn a_provider_needs_a_known_driver_api_and_secret() {
        for (value, says) in [
            (json!({ "driver": "nope", "secret": "k" }), "no driver"),
            (
                json!({ "driver": "openai", "secret": "k", "api": "nope" }),
                "nope",
            ),
            (json!({ "driver": "openai" }), "needs a credential"),
            (json!({ "driver": "openai", "secret": "gone" }), "gone"),
            (
                json!({ "driver": "openai", "secret": "k@agent.a" }),
                "no secret",
            ),
            (
                json!({ "driver": "openai", "secret": "k", "base_url": "https://u:p@host" }),
                "base_url",
            ),
        ] {
            let (status, message) = made(value.clone(), &["k", "k@agent.a"]).unwrap_err();
            assert_eq!(status, StatusCode::BAD_REQUEST, "{value}");
            assert!(message.contains(says), "{value}: {message}");
        }
        assert!(made(json!({ "driver": "openai", "secret": "k" }), &["k"]).is_ok());
        assert!(made(json!({ "driver": "llmsim" }), &[]).is_ok());
    }

    #[test]
    fn reads_show_header_names_but_no_values() {
        let options = json!({ "headers": [{ "name": "X-Team", "value": "token-1" }] });
        let connection = made(
            json!({ "driver": "openai", "secret": "k", "request_options": options }),
            &["k"],
        )
        .unwrap();
        let shown = provider_json(&connection).unwrap();
        assert_eq!(shown["name"], "main");
        assert_eq!(shown["secret"], "k");
        assert_eq!(shown["request_options"]["headers"], json!(["X-Team"]));
        assert!(!shown.to_string().contains("token-1"));
    }

    #[test]
    fn a_used_secret_stays_and_a_bound_one_takes_its_binding_along() {
        let mut config = holding(&["k"]);
        let declared = made(json!({ "driver": "openai", "secret": "k" }), &["k"]).unwrap();
        let mut bound = declared.clone();
        bound.connection_id = "llm:bound".into();
        bound.settings.as_object_mut().unwrap().remove(DECLARED);
        config
            .connections
            .insert(bound.connection_id.clone(), bound.clone());
        assert_eq!(
            uses_of_deleted(&config, "k").unwrap(),
            vec![removal("llm:bound".into())]
        );

        config
            .connections
            .insert(declared.connection_id.clone(), declared);
        assert_eq!(uses_of_deleted(&config, "k").unwrap_err(), "provider main");

        let mut only_key = bound;
        only_key.connection_id = "llm-key:main@agent.orders".into();
        only_key.kind = KEY_KIND.into();
        config.connections = [(only_key.connection_id.clone(), only_key)].into();
        assert_eq!(
            uses_of_deleted(&config, "k").unwrap_err(),
            "provider main of agent orders"
        );
    }

    #[test]
    fn an_override_prefers_the_scopes_own_secret() {
        let config = holding(&["shared", "own", "own@agent.a"]);
        let found = |name| override_secret(&config, "agent.a", name);
        assert_eq!(found("own").unwrap(), "own@agent.a");
        assert_eq!(found("shared").unwrap(), "shared");
        assert!(found("gone").is_err());
        assert!(found("own@agent.a").is_err());
    }
}
