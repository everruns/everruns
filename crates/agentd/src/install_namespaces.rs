//! Namespaces and their settings on an install (`install.rs`): the
//! namespace's own properties and the values its sessions read each turn.

use super::*;

// ----------------------------------------------------------- namespaces

/// `PUT /v1/namespaces/{ns}`: create the namespace, or change the
/// properties the body names; a property left out keeps its value (a new
/// namespace's: open, no cap, every session event on the stream).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NamespaceBody {
    /// Closed: no new turn, schedule or task starts; running turns finish.
    #[serde(default)]
    pub open: Option<bool>,
    /// Turns the namespace runs at once, per shard.
    #[serde(default)]
    pub max_running_turns: Option<u32>,
    /// The namespace's own key (32 bytes, base64url), which seals its
    /// secrets: only when the namespace is created, for a controller that
    /// opens what agentd seals for it (a token agentd refreshed, on the
    /// stream). Unset, agentd makes one. Another key later is a conflict.
    #[serde(default)]
    pub key: Option<String>,
    /// The session event types copied onto the stream (`*`: every one;
    /// empty: none). Unset on a new namespace: every one.
    #[serde(default)]
    pub stream_events: Option<Vec<String>>,
}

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
    /// The shard to place it on (an operator spreading load, a test
    /// covering each shard); unset, the gateway picks one.
    #[serde(default)]
    pub shard: Option<crate::state::ShardId>,
}

/// A namespace key as the body gives it.
fn parse_key(text: &str) -> Result<seal::Key, ApiError> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text.trim_end_matches('='))
        .ok()
        .and_then(|bytes| seal::Key::try_from(bytes.as_slice()).ok())
        .ok_or((
            StatusCode::BAD_REQUEST,
            "key: 32 bytes, base64url".to_owned(),
        ))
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
    let key = body.key.as_deref().map(parse_key).transpose()?;
    let events = body.stream_events.clone();
    install
        .ensure_group_with(&gateway, &org, key, events.clone())
        .await?;
    if let Some(key) = key {
        let (held, _) = install.existing_data_key(&gateway, &org).await?;
        if held != key {
            return Err((
                StatusCode::CONFLICT,
                format!("namespace {org} has another key"),
            ));
        }
    }
    let directory = gateway.directory_shard()?;
    if body.max_running_turns.is_some() {
        let set = Command::Group {
            org: org.clone(),
            change: GroupOp::Set {
                max_turns: body.max_running_turns,
                spend_limit_micros: None,
            },
            now_ms: crate::node::now_ms(),
        };
        let _: GroupView = value_of(gateway.propose(directory, &set).await?)?;
    }
    if let Some(open) = body.open {
        let state = OrgStateCommand {
            command_id: format!("state-{}", uuid::Uuid::new_v4()),
            state: if open {
                OrgState::Active
            } else {
                OrgState::Suspended
            },
            reason: (!open).then(|| "closed".into()),
        };
        admin(&gateway, &org, AdminCommand::State(state)).await?;
    }
    if let Some(events) = events {
        let policy = TenantPolicy {
            events,
            ..TenantPolicy::default()
        };
        let mut change = serde_json::to_value(policy).map_err(internal)?;
        change["kind"] = "Policy".into();
        // `events` is left out of an empty policy: say "none" explicitly.
        change["events"] = change.get("events").cloned().unwrap_or(json!([]));
        install.push(&gateway, &org, vec![change]).await?;
    }
    let config = existing(&gateway, &org).await?;
    Ok(Json(config_json(&org, &config)))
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

/// `POST /v1/namespaces/{ns}/config/unknown`: what the namespace holds that
/// the caller (a controller restored from a backup) does not know, given
/// the agents, secrets and connections it does
/// (`control::OrgConfig::diff`). Changes nothing.
pub(super) async fn config_unknown(
    State(gateway): State<Arc<Gateway>>,
    Path(ns): Path<String>,
    Json(known): Json<crate::dp::ConfigKnown>,
) -> Result<Json<crate::dp::ConfigDiff>, ApiError> {
    installed(&gateway)?;
    let org = namespace_id(&ns)?;
    let directory = gateway.directory_shard()?;
    let body = serde_json::to_value(&known).map_err(internal)?;
    Ok(Json(
        gateway
            .call(directory, &format!("/shard/orgs/{org}/diff"), Some(&body))
            .await?,
    ))
}

#[cfg(test)]
mod tests {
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
}
