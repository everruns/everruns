//! Namespaces and their settings on an install (`install.rs`): the
//! namespace's own properties and the values its sessions read each turn.

use super::*;

// ----------------------------------------------------------- namespaces

/// `PUT /v1/namespaces/{ns}`: the namespace's properties, replaced whole.
#[derive(Debug, Clone, Deserialize)]
pub struct NamespaceBody {
    /// Closed: no new turn, schedule or task starts; running turns finish.
    #[serde(default = "yes")]
    pub open: bool,
    /// Turns the namespace runs at once, per shard.
    #[serde(default)]
    pub max_running_turns: Option<u32>,
}

impl Default for NamespaceBody {
    fn default() -> Self {
        Self {
            open: true,
            max_running_turns: None,
        }
    }
}

pub(super) fn yes() -> bool {
    true
}

pub(super) async fn put_namespace(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path(ns): Path<String>,
    Json(body): Json<NamespaceBody>,
) -> Result<Json<Value>, ApiError> {
    let install = pushing(&gateway, &caller).await?;
    let org = namespace_id(&ns)?;
    if full(&gateway, &org).await?.is_some_and(|c| c.deleted) {
        return Err((
            StatusCode::CONFLICT,
            format!("namespace {org} was dropped; use another name"),
        ));
    }
    install.ensure_group(&gateway, &org).await?;
    let directory = gateway.directory_shard()?;
    let set = Command::Group {
        org: org.clone(),
        change: GroupOp::Set {
            max_turns: body.max_running_turns,
            spend_limit_micros: None,
        },
        now_ms: crate::node::now_ms(),
    };
    let view: GroupView = value_of(gateway.propose(directory, &set).await?)?;
    let state = OrgStateCommand {
        command_id: format!("state-{}", uuid::Uuid::new_v4()),
        state: if body.open {
            OrgState::Active
        } else {
            OrgState::Suspended
        },
        reason: (!body.open).then(|| "closed".into()),
    };
    admin(&gateway, &org, AdminCommand::State(state)).await?;
    Ok(Json(namespace_json(&org, view.max_turns, body.open)))
}

pub(super) async fn get_namespace(
    State(gateway): State<Arc<Gateway>>,
    Path(ns): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let org = namespace_id(&ns)?;
    let config = existing(&gateway, &org).await?;
    Ok(Json(config_json(&org, &config)))
}

pub(super) fn config_json(org: &str, config: &OrgConfig) -> Value {
    namespace_json(
        org,
        config.group.as_ref().and_then(|g| g.max_turns),
        config.state != Some(OrgState::Suspended),
    )
}

pub(super) fn namespace_json(org: &str, max_running_turns: Option<u32>, open: bool) -> Value {
    json!({
        "namespace": org,
        "open": open,
        "max_running_turns": max_running_turns,
    })
}

pub(super) async fn list_namespaces(
    State(gateway): State<Arc<Gateway>>,
) -> Result<Json<Value>, ApiError> {
    let directory = gateway.directory_shard()?;
    let names: Vec<String> = gateway.call(directory, "/shard/orgs", None).await?;
    let mut data = Vec::new();
    for org in names {
        if let Ok(config) = existing(&gateway, &org).await {
            data.push(config_json(&org, &config));
        }
    }
    Ok(Json(json!({ "data": data })))
}

/// `DELETE /v1/namespaces/{ns}`: drop it. New sessions and config are
/// refused at once; its sessions and history go with the deletion job.
pub(super) async fn delete_namespace(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path(ns): Path<String>,
) -> Result<StatusCode, ApiError> {
    let install = pushing(&gateway, &caller).await?;
    let org = namespace_id(&ns)?;
    if org == install.id {
        return Err((
            StatusCode::BAD_REQUEST,
            "the default namespace cannot be dropped".into(),
        ));
    }
    if full(&gateway, &org).await?.is_none() {
        return Err((StatusCode::NOT_FOUND, format!("no namespace {org}")));
    }
    admin(
        &gateway,
        &org,
        AdminCommand::Delete(OrgDelete {
            command_id: format!("drop-{org}"),
        }),
    )
    .await?;
    install.enabled.lock().remove(&org);
    Ok(StatusCode::ACCEPTED)
}

// ------------------------------------------------------------- settings

pub(super) async fn put_setting(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, key)): Path<(String, String)>,
    Json(value): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    if !valid_key(&key) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("{key:?} is not a setting key"),
        ));
    }
    let org = namespace_id(&ns)?;
    let change = if key == RUNTIME_SETTING {
        let policy: everruns_contracts::runtime::runtime_policy::RuntimePolicy =
            serde_json::from_value(value.clone())
                .map_err(|e| (StatusCode::BAD_REQUEST, format!("runtime: {e}")))?;
        ConfigChange::RuntimePolicy(policy)
    } else {
        ConfigChange::Connection(Connection {
            connection_id: setting_connection(&key),
            kind: everruns_contracts::dataplane::ORG_SETTING.into(),
            settings: value.clone(),
            token_secret_id: String::new(),
            refresh_owner: Default::default(),
        })
    };
    let install = pushing(&gateway, &caller).await?;
    install
        .push(&gateway, &org, vec![change.to_value()])
        .await?;
    Ok(Json(json!({ "key": key, "value": value })))
}

pub(super) fn setting_value(config: &OrgConfig, key: &str) -> Option<Value> {
    if key == RUNTIME_SETTING {
        return config
            .runtime_policy
            .as_ref()
            .and_then(|p| serde_json::to_value(p).ok());
    }
    config
        .connections
        .get(&setting_connection(key))
        .filter(|c| c.kind == everruns_contracts::dataplane::ORG_SETTING)
        .map(|c| c.settings.clone())
}

pub(super) async fn get_setting(
    State(gateway): State<Arc<Gateway>>,
    Path((ns, key)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let org = namespace_id(&ns)?;
    let config = existing(&gateway, &org).await?;
    let value =
        setting_value(&config, &key).ok_or((StatusCode::NOT_FOUND, format!("no setting {key}")))?;
    Ok(Json(json!({ "key": key, "value": value })))
}

pub(super) async fn list_settings(
    State(gateway): State<Arc<Gateway>>,
    Path(ns): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let org = namespace_id(&ns)?;
    let config = existing(&gateway, &org).await?;
    let mut keys: Vec<String> = config
        .connections
        .values()
        .filter(|c| c.kind == everruns_contracts::dataplane::ORG_SETTING)
        .filter_map(|c| c.connection_id.strip_prefix("setting:").map(str::to_owned))
        .collect();
    if config.runtime_policy.is_some() {
        keys.push(RUNTIME_SETTING.to_owned());
    }
    keys.sort();
    Ok(Json(json!({ "data": keys })))
}

pub(super) async fn delete_setting(
    State(gateway): State<Arc<Gateway>>,
    caller: Option<axum::Extension<Caller>>,
    Path((ns, key)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let org = namespace_id(&ns)?;
    if key == RUNTIME_SETTING {
        return Err((
            StatusCode::BAD_REQUEST,
            "the runtime setting is replaced, not deleted: put a default one".into(),
        ));
    }
    let install = pushing(&gateway, &caller).await?;
    let removal = ConfigChange::Removal {
        of: "connection".into(),
        id: setting_connection(&key),
    };
    install
        .push(&gateway, &org, vec![removal.to_value()])
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
