//! Channels and triggers in agent packages: their names, and triggers' export
//! and import. Scripts follow the same source ownership
//! (`package_scripts`).
//!
//! Decisions:
//! - Packages match channels and triggers by name. One that was never named
//!   takes a name from its type (`slack`, then `slack-2`) in creation order.
//!   Two-way source sync stores that name (adoption) before it applies a
//!   package from GitHub, so the next change finds the same resource.
//! - A channel the repository removed keeps running: its credentials are
//!   local. Two-way sync detaches it (`package_name: null`), so it is never
//!   adopted again. A trigger the package removed is archived.
//! - Webhook tokens, auth and the conversation a trigger posts to are
//!   destination bindings, like channel credentials. A trigger created from a
//!   package with a channel but no conversation yet starts disabled, and a
//!   webhook trigger gets a fresh random token.

use super::record::Agent;
use crate::domains::agent_channels::record::AgentChannel;
use crate::domains::agent_triggers::{
    CreateAgentTrigger, DeleteAgentTrigger, UpdateAgentTriggerCmd,
    record::AgentTriggerType,
    types::{CreateAgentTriggerRequest, UpdateAgentTriggerRequest},
};
use crate::domains::common::*;
use crate::storage::AgentTriggerRow;
use everruns_contracts::typed_id::AgentId;
use everruns_core::agent_package::{AgentPackage, Trigger, sensitive_key};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// A resource's standing in its agent's package.
#[derive(Debug, Clone, PartialEq)]
enum Named {
    /// Never named: takes a name from its type.
    Absent,
    /// Removed from a two-way source: stays out of the package.
    Detached,
    Name(String),
}

fn named(value: Option<&Value>) -> Named {
    match value {
        None => Named::Absent,
        Some(Value::String(name)) => Named::Name(name.clone()),
        Some(_) => Named::Detached,
    }
}

/// Package names for `items` (kind, standing), in order. Explicit names are
/// reserved first, so a derived name never takes one.
fn assign(items: &[(String, Named)]) -> Vec<Option<String>> {
    let mut taken: BTreeSet<String> = items
        .iter()
        .filter_map(|(_, n)| match n {
            Named::Name(name) => Some(name.clone()),
            _ => None,
        })
        .collect();
    items
        .iter()
        .map(|(kind, n)| match n {
            Named::Name(name) => Some(name.clone()),
            Named::Detached => None,
            Named::Absent => {
                let base = kind.replace('_', "-");
                let mut name = base.clone();
                let mut n = 2;
                while taken.contains(&name) {
                    name = format!("{base}-{n}");
                    n += 1;
                }
                taken.insert(name.clone());
                Some(name)
            }
        })
        .collect()
}

/// A named channel and whether its name is stored yet.
pub(crate) struct NamedChannel {
    pub channel: AgentChannel,
    pub name: Option<String>,
    pub stored: bool,
}

pub(crate) async fn channels(ctx: &Ctx, agent: &str) -> Result<Vec<NamedChannel>, CommandError> {
    let channels = crate::domains::agent_channels::ListAgentChannels {
        agent_id: agent.into(),
    }
    .run(ctx)
    .await?;
    let items: Vec<_> = channels
        .iter()
        .map(|c| {
            (
                c.channel_type.to_string(),
                named(c.channel_config.get("package_name")),
            )
        })
        .collect();
    Ok(assign(&items)
        .into_iter()
        .zip(items)
        .zip(channels)
        .map(|((name, (_, n)), channel)| NamedChannel {
            channel,
            name,
            stored: n != Named::Absent,
        })
        .collect())
}

struct NamedTrigger {
    row: AgentTriggerRow,
    name: String,
}

async fn triggers(ctx: &Ctx, agent: AgentId) -> Result<Vec<NamedTrigger>, CommandError> {
    let mut rows = ctx
        .db
        .list_agent_triggers(ctx.org_id(), Some(agent), false)
        .await?;
    rows.reverse(); // listed newest first; names follow creation order
    let items: Vec<_> = rows
        .iter()
        .map(|r| {
            (
                r.trigger_type.clone(),
                r.package_name.clone().map_or(Named::Absent, Named::Name),
            )
        })
        .collect();
    Ok(assign(&items)
        .into_iter()
        .zip(rows)
        .map(|(name, row)| NamedTrigger {
            name: name.expect("triggers are never detached"),
            row,
        })
        .collect())
}

/// Store derived names, so a package from GitHub finds the same resources.
pub(crate) async fn adopt(ctx: &Ctx, agent: &Agent) -> Result<(), CommandError> {
    for c in channels(ctx, &agent.name).await? {
        if let (false, Some(name)) = (c.stored, &c.name) {
            crate::domains::agent_channels::commands::set_package_name(
                ctx,
                agent.internal_id,
                &c.channel.public_id.to_string(),
                Some(name),
            )
            .await?;
        }
    }
    for t in triggers(ctx, AgentId::from_uuid(agent.internal_id)).await? {
        if t.row.package_name.is_none() {
            ctx.db
                .set_agent_trigger_package_name(ctx.org_id(), t.row.id, Some(&t.name))
                .await?;
        }
    }
    super::package_scripts::adopt(ctx, agent).await
}

/// After a source applied `package`: archive triggers it no longer names, and
/// on a two-way source detach channels it no longer names.
pub(crate) async fn release_removed(
    ctx: &Ctx,
    agent: &Agent,
    package: &AgentPackage,
    two_way: bool,
) -> Result<(), CommandError> {
    let m = &package.manifest;
    // Triggers first: an archived script would fail a trigger still naming it.
    for t in triggers(ctx, AgentId::from_uuid(agent.internal_id)).await? {
        if t.row.package_name.is_some() && !m.triggers.contains_key(&t.name) {
            DeleteAgentTrigger {
                agent_id: agent.public_id.to_string(),
                trigger_id: t.row.id.to_string(),
            }
            .run(ctx)
            .await?;
        }
    }
    if two_way {
        for c in channels(ctx, &agent.name).await? {
            if c.stored
                && let Some(name) = &c.name
                && !m.channels.contains_key(name)
            {
                crate::domains::agent_channels::commands::set_package_name(
                    ctx,
                    agent.internal_id,
                    &c.channel.public_id.to_string(),
                    None,
                )
                .await?;
            }
        }
    }
    super::package_scripts::release_removed(ctx, agent, package).await
}

/// Keys a stored trigger config holds that never travel in a package.
const LOCAL_KEYS: &[&str] = &["target", "token", "auth"];

/// The agent's triggers as package declarations. `named_only` keeps only
/// triggers already part of the package (pull-only sources).
pub(crate) async fn export(
    ctx: &Ctx,
    agent: &Agent,
    channels: &[NamedChannel],
    named_only: bool,
) -> Result<BTreeMap<String, Trigger>, CommandError> {
    let mut out = BTreeMap::new();
    for t in triggers(ctx, AgentId::from_uuid(agent.internal_id)).await? {
        if named_only && t.row.package_name.is_none() {
            continue;
        }
        let trigger = crate::domains::agent_triggers::queries::row_to_trigger(
            t.row,
            agent.public_id,
            ctx.encryption.as_ref(),
        );
        let mut config = trigger.config;
        let channel = config
            .pointer("/target/channel_id")
            .and_then(Value::as_str)
            .and_then(|id| {
                channels
                    .iter()
                    .find(|c| c.channel.public_id.to_string() == id)
                    .and_then(|c| c.name.clone())
            });
        if let Some(object) = config.as_object_mut() {
            for key in LOCAL_KEYS {
                object.remove(*key);
            }
        }
        scrub_channel(&mut config);
        out.insert(
            t.name,
            Trigger {
                trigger_type: trigger.trigger_type.to_string(),
                enabled: trigger.enabled,
                channel,
                config,
            },
        );
    }
    Ok(out)
}

/// Rename stored config keys to the trigger API's request fields.
fn request_fields(trigger_type: AgentTriggerType, config: &Value) -> Map<String, Value> {
    let mut fields = config.as_object().cloned().unwrap_or_default();
    let renames: &[(&str, &str)] = match trigger_type {
        AgentTriggerType::GitHub => &[("events", "github_events")],
        AgentTriggerType::McpEvent => &[
            ("server", "mcp_server"),
            ("event", "mcp_event"),
            ("arguments", "mcp_event_arguments"),
        ],
        _ => &[],
    };
    for (from, to) in renames {
        if let Some(value) = fields.remove(*from) {
            fields.insert((*to).into(), value);
        }
    }
    fields
}

/// Create or update the package's triggers on `agent`.
pub(crate) async fn apply(
    ctx: &Ctx,
    agent: &Agent,
    package: &AgentPackage,
) -> Result<(), CommandError> {
    let declared = &package.manifest.triggers;
    if declared.is_empty() {
        return Ok(());
    }
    let channels = channels(ctx, &agent.name).await?;
    let existing = triggers(ctx, AgentId::from_uuid(agent.internal_id)).await?;
    for (name, trigger) in declared {
        let trigger_type = AgentTriggerType::from(trigger.trigger_type.as_str());
        let mut fields = request_fields(trigger_type, &trigger.config);
        let channel_id = trigger.channel.as_ref().and_then(|wanted| {
            channels
                .iter()
                .find(|c| c.name.as_ref() == Some(wanted))
                .map(|c| c.channel.public_id.to_string())
        });
        let current = existing
            .iter()
            .find(|t| t.row.package_name.as_deref() == Some(name.as_str()));
        if let Some(current) = current {
            if current.row.trigger_type != trigger_type.to_string() {
                return Err(CommandError::bad_request(format!(
                    "triggers.{name}: cannot change trigger type"
                )));
            }
            let target = current
                .row
                .config
                .pointer("/target/channel_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            // A different or removed channel drops the bound conversation.
            if target.is_some() && target != channel_id {
                fields.insert("target_channel_id".into(), json!(""));
            }
            let bound = target.is_some() && target == channel_id;
            let enabled = trigger.enabled && (trigger.channel.is_none() || bound);
            fields.insert("enabled".into(), json!(enabled));
            // A question the package dropped goes; the API keeps an absent one.
            fields
                .entry("wake_if")
                .or_insert_with(|| json!({"question": ""}));
            let req: UpdateAgentTriggerRequest = serde_json::from_value(Value::Object(fields))
                .map_err(|e| CommandError::bad_request(format!("triggers.{name}: {e}")))?;
            UpdateAgentTriggerCmd {
                agent_id: agent.public_id.to_string(),
                trigger_id: current.row.id.to_string(),
                req,
            }
            .run(ctx)
            .await?;
        } else {
            fields.insert("trigger_type".into(), json!(trigger_type));
            // A package trigger without a session mode shares one session:
            // the API's per-thread default needs a subject a package lacks.
            fields
                .entry("session_mode")
                .or_insert_with(|| json!("shared_session"));
            fields.insert("name".into(), json!(name));
            // No conversation is bound yet: the trigger waits for one.
            fields.insert(
                "enabled".into(),
                json!(trigger.enabled && trigger.channel.is_none()),
            );
            if trigger_type == AgentTriggerType::Webhook {
                fields.insert(
                    "token".into(),
                    json!(format!("whk_{}", uuid::Uuid::new_v4().simple())),
                );
            }
            let req: CreateAgentTriggerRequest = serde_json::from_value(Value::Object(fields))
                .map_err(|e| CommandError::bad_request(format!("triggers.{name}: {e}")))?;
            CreateAgentTrigger {
                agent_id: agent.public_id.to_string(),
                req,
            }
            .run(ctx)
            .await?;
        }
    }
    Ok(())
}

/// Drop secrets, ids and install state from a channel config before it is exported.
pub(crate) fn scrub_channel(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|key, _| {
                !sensitive_key(key)
                    && key != "id"
                    && !key.ends_with("_id")
                    && !key.ends_with("_configured")
                    // Install and traffic state, never configuration.
                    && !key.ends_with("_provisioned")
                    && !key.ends_with("_received_at")
                    && key != "package_name"
                    && key != "api_key_prefix"
            });
            for value in map.values_mut() {
                scrub_channel(value);
            }
        }
        Value::Array(values) => {
            for value in values {
                scrub_channel(value);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_channel_drops_install_and_traffic_state() {
        let mut config = json!({
            "channel_id": "C0CLYHKSR38",
            "session_mode": "per_channel",
            "slack_app_provisioned": true,
            "first_message_received_at": "2026-12-02T00:00:00Z",
        });
        scrub_channel(&mut config);
        assert_eq!(config, json!({"session_mode": "per_channel"}));
    }

    #[test]
    fn derived_names_follow_type_and_skip_reserved_names() {
        let items = vec![
            ("slack".to_string(), Named::Absent),
            ("slack".to_string(), Named::Name("slack".into())),
            ("ag_ui".to_string(), Named::Absent),
            ("slack".to_string(), Named::Detached),
            ("slack".to_string(), Named::Absent),
        ];
        assert_eq!(
            assign(&items),
            vec![
                Some("slack-2".into()),
                Some("slack".into()),
                Some("ag-ui".into()),
                None,
                Some("slack-3".into()),
            ]
        );
    }

    #[test]
    fn stored_names_distinguish_absent_from_detached() {
        assert_eq!(named(None), Named::Absent);
        assert_eq!(named(Some(&Value::Null)), Named::Detached);
        assert_eq!(named(Some(&json!("chat"))), Named::Name("chat".into()));
    }

    #[test]
    fn event_trigger_configs_map_to_request_fields() {
        let fields = request_fields(
            AgentTriggerType::McpEvent,
            &json!({"server":"tracker","event":"issue.created","arguments":{},"message":"m"}),
        );
        assert_eq!(fields["mcp_server"], "tracker");
        assert_eq!(fields["mcp_event"], "issue.created");
        assert!(fields.contains_key("mcp_event_arguments"));
        let fields = request_fields(
            AgentTriggerType::GitHub,
            &json!({"events":["pull_request"],"message":"m"}),
        );
        assert_eq!(fields["github_events"], json!(["pull_request"]));
    }
}
