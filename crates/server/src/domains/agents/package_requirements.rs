//! What an agent package needs from the organization it lands in.
//!
//! Decisions:
//! - Export writes `requires` from the agent's own configuration, so the
//!   repository shows what a destination must provide. Nothing in it is a
//!   credential.
//! - Validation reports each requirement as `met` or `missing`; a missing one
//!   is a setup step after import, never a reason to refuse it. Secret values
//!   are not readable here, so secrets report `unchecked`. A model the
//!   destination lacks still fails import through the model check itself.
//! - A Sandbox connection is portable by provider and name: when the
//!   package's connection ID does not exist at the destination, import uses
//!   that organization's connection of the same provider and name.

use crate::domains::common::*;
use everruns_core::agent_package::{
    AgentPackage, Manifest, RequiredConnection, RequiredGitHub, Requirements,
};
use everruns_integrations::github::{GitHubConfig, RepositoriesConfig};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Channel types whose credentials live only at the destination.
const CREDENTIALED_CHANNELS: &[&str] = &["slack"];

/// Organization connections that `value` (a sandbox policy) names by ID.
fn connection_ids(value: &Value, out: &mut BTreeSet<uuid::Uuid>) {
    match value {
        Value::Object(map) => {
            if map.get("source").and_then(Value::as_str) == Some("organization")
                && let Some(id) = map
                    .get("connection_id")
                    .and_then(Value::as_str)
                    .and_then(|id| uuid::Uuid::parse_str(id).ok())
            {
                out.insert(id);
            }
            map.values().for_each(|v| connection_ids(v, out));
        }
        Value::Array(values) => values.iter().for_each(|v| connection_ids(v, out)),
        _ => {}
    }
}

/// `${NAME}` secret bindings in MCP headers and environments.
fn secrets(manifest: &Manifest) -> Vec<String> {
    let mut names = BTreeSet::new();
    for server in manifest.mcp_servers.values() {
        for value in server.headers.values().chain(server.env.values()) {
            if let Some(name) = value
                .strip_prefix("${")
                .and_then(|rest| rest.strip_suffix('}'))
            {
                names.insert(name.to_string());
            }
        }
    }
    names.into_iter().collect()
}

/// GitHub App permissions the capabilities need, as the App manifest asks.
fn github(manifest: &Manifest) -> Option<RequiredGitHub> {
    let config = |id: &str| {
        manifest
            .capabilities
            .iter()
            .find(|c| c.capability_id() == id)
            .map(|c| c.config_value())
    };
    let github = config("github");
    let repositories = config("repositories");
    if github.is_none() && repositories.is_none() {
        return None;
    }
    let needs = crate::github_apps::AppNeeds {
        pushes_code: repositories.is_some_and(RepositoriesConfig::config_can_push),
        reruns_ci: github.is_some_and(GitHubConfig::config_allows_merge),
        ..Default::default()
    };
    let permissions = crate::github_apps::agent_permissions(needs)
        .as_object()
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    Some(RequiredGitHub { permissions })
}

/// What `manifest`, exported from this organization, needs at a destination.
pub(crate) async fn derive(ctx: &Ctx, manifest: &Manifest) -> Result<Requirements, CommandError> {
    let mut ids = BTreeSet::new();
    if let Some(policy) = &manifest.sandbox_policy {
        connection_ids(policy, &mut ids);
    }
    let mut connections = Vec::new();
    for id in ids {
        if let Some(c) = ctx.db.get_organization_connection(ctx.org_id(), id).await? {
            connections.push(RequiredConnection {
                name: c.name.unwrap_or_else(|| c.provider.clone()),
                provider: c.provider,
            });
        }
    }
    connections.sort();
    Ok(Requirements {
        providers: manifest
            .model
            .iter()
            .map(|m| m.spec.provider.to_string())
            .collect(),
        connections,
        service_connections: manifest
            .capabilities
            .iter()
            .filter(|cap| cap.capability_id() == "daytona")
            .map(|_| "daytona".to_string())
            .collect(),
        github: github(manifest),
        channels: manifest
            .channels
            .iter()
            .filter(|(_, c)| CREDENTIALED_CHANNELS.contains(&c.channel_type.as_str()))
            .map(|(name, _)| name.clone())
            .collect(),
        secrets: secrets(manifest),
    })
}

/// Point the package's Sandbox connections at this organization's
/// connections of the same provider and name, where its IDs are unknown here.
pub(crate) async fn remap_connections(
    ctx: &Ctx,
    requires: &Requirements,
    policy: &mut Value,
) -> Result<(), CommandError> {
    let mut ids = BTreeSet::new();
    connection_ids(policy, &mut ids);
    if ids.is_empty() || requires.connections.is_empty() {
        return Ok(());
    }
    let org = ctx.db.list_organization_connections(ctx.org_id()).await?;
    for id in ids {
        if org.iter().any(|c| c.id == id) {
            continue;
        }
        // The package's connection is unknown here: match by requirement.
        let candidates: Vec<_> =
            org.iter()
                .filter(|c| {
                    requires.connections.iter().any(|r| {
                        r.provider == c.provider && c.name.as_deref() == Some(r.name.as_str())
                    })
                })
                .collect();
        if let [only] = candidates.as_slice() {
            replace_id(policy, &id.to_string(), &only.id.to_string());
        }
    }
    Ok(())
}

fn replace_id(value: &mut Value, from: &str, to: &str) {
    match value {
        Value::Object(map) => {
            if map.get("connection_id").and_then(Value::as_str) == Some(from) {
                map.insert("connection_id".into(), json!(to));
            }
            map.values_mut().for_each(|v| replace_id(v, from, to));
        }
        Value::Array(values) => values.iter_mut().for_each(|v| replace_id(v, from, to)),
        _ => {}
    }
}

/// Each requirement of `package` and whether this organization meets it.
/// `agent` is the import target, when it exists.
pub(crate) async fn check(
    ctx: &Ctx,
    package: &AgentPackage,
    agent: Option<&super::record::Agent>,
) -> Result<Vec<Value>, CommandError> {
    let r = &package.manifest.requires;
    let mut out = Vec::new();
    let mut add = |kind: &str, name: String, met: bool| {
        let status = if met { "met" } else { "missing" };
        out.push(json!({"kind": kind, "name": name, "status": status}));
    };
    if !r.providers.is_empty() {
        let providers: BTreeSet<String> = ctx
            .db
            .list_all_models(ctx.org_id())
            .await?
            .into_iter()
            .filter(|m| m.enabled)
            .map(|m| m.provider_name.to_ascii_lowercase())
            .collect();
        for p in &r.providers {
            add(
                "provider",
                p.clone(),
                providers.contains(&p.to_ascii_lowercase()),
            );
        }
    }
    if !r.connections.is_empty() {
        let org = ctx.db.list_organization_connections(ctx.org_id()).await?;
        for c in &r.connections {
            let met = org
                .iter()
                .any(|o| o.provider == c.provider && o.name.as_deref() == Some(c.name.as_str()));
            add("connection", format!("{} ({})", c.name, c.provider), met);
        }
    }
    for provider in &r.service_connections {
        let met = if let Some(agent) = agent
            && let Some(row) = ctx
                .db
                .get_agent(
                    ctx.org_id(),
                    everruns_contracts::typed_id::AgentId::from_uuid(agent.internal_id),
                )
                .await?
            && let Some(identity) = row.virtual_user_id
        {
            ctx.db
                .get_virtual_user_connection(identity, provider)
                .await?
                .is_some()
        } else {
            false
        };
        add("service_connection", provider.clone(), met);
    }
    if r.github.is_some() {
        // Met once the agent acts through a GitHub App installation.
        let mut met = false;
        if let Some(agent) = agent
            && let Some(row) = ctx
                .db
                .get_agent(
                    ctx.org_id(),
                    everruns_contracts::typed_id::AgentId::from_uuid(agent.internal_id),
                )
                .await?
            && let Some(identity) = row.virtual_user_id
        {
            met = ctx
                .db
                .get_virtual_user_connection(identity, crate::github_apps::GITHUB_PROVIDER)
                .await?
                .is_some_and(|c| {
                    let app = c.connection_type == crate::github_apps::GITHUB_APP_CONNECTION_TYPE
                        || c.connection_type == crate::github_apps::EVERRUNS_APP_CONNECTION_TYPE;
                    let granted: std::collections::HashMap<_, _> = c
                        .scopes
                        .as_deref()
                        .unwrap_or_default()
                        .split(',')
                        .filter_map(|scope| scope.trim().split_once(':'))
                        .collect();
                    let rank = |level: &str| match level {
                        "admin" | "write" => 2,
                        "read" => 1,
                        _ => 0,
                    };
                    app && r.github.as_ref().is_none_or(|github| {
                        github.permissions.iter().all(|(name, wanted)| {
                            rank(granted.get(name.as_str()).copied().unwrap_or_default())
                                >= rank(wanted)
                        })
                    })
                });
        }
        add("github_app", "GitHub App".into(), met);
    }
    if !r.channels.is_empty() {
        let channels = match agent {
            Some(agent) => super::package_triggers::channels(ctx, &agent.name).await?,
            None => Vec::new(),
        };
        for name in &r.channels {
            let met = channels.iter().any(|c| {
                c.name.as_ref() == Some(name)
                    && c.channel.channel_config.as_object().is_some_and(|config| {
                        config
                            .iter()
                            .any(|(k, v)| k.ends_with("_configured") && v == &json!(true))
                    })
            });
            add("channel", name.clone(), met);
        }
    }
    // Secret values are not readable here: they stay a setup step to confirm.
    for name in &r.secrets {
        out.push(json!({"kind": "secret", "name": name, "status": "unchecked"}));
    }
    Ok(out)
}
