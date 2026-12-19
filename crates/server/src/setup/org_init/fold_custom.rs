// Fold custom harnesses into the agents that use them.
//
// Decision (2026-12-18 harness redesign, PR4): harnesses are code-only
// presets addressed by name (Base, Conversation, Worker, Coding). A custom
// harness row is no longer something a user can create or pick; what it
// added on top of its built-in ancestor (prompt, capabilities, starter files,
// network list, MCP servers, default model) is written into each agent bound
// to it, and the agent then names the built-in ancestor. Sessions, triggers,
// apps and organization settings that named the custom row move to the same
// ancestor. The row is archived, never deleted (data rule: no purge).
//
// Decision: there is no organization default harness any more. Agents that
// followed the organization default are pinned to the harness that default
// resolved to at the time of the fold, so nothing an agent runs on changes.
//
// Runs on every startup reconciliation; a rerun finds nothing left to fold.

use crate::domains::harnesses::queries::load_raw_harness;
use crate::domains::harnesses::record::{Harness, merge_harness_chain};
use crate::kernel_imports::AgentCapabilityConfig;
use crate::kernel_imports::contracts::typed_id::HarnessId;
use crate::storage::{StorageBackend, UpdateAgent};
use anyhow::Result;
use everruns_core::AgentConfigOverlay;

use super::InitResult;

/// Fold every active custom harness of an organization into its agents, then
/// pin the agents that followed the organization default.
pub(super) async fn fold_custom_harnesses(
    db: &StorageBackend,
    org_id: i64,
    result: &mut InitResult,
) -> Result<()> {
    pin_organization_default_agents(db, org_id).await?;
    let custom: Vec<_> = db
        .list_harnesses(org_id, None, true)
        .await?
        .into_iter()
        .filter(|row| !row.is_built_in && row.archived_at.is_none())
        .collect();
    for row in custom {
        let Some((target, chain)) = custom_chain(db, org_id, row.id).await? else {
            continue;
        };
        let Some(layer) = merge_harness_chain(&chain) else {
            continue;
        };
        let agents = db.list_agent_ids_on_harness(org_id, row.id).await?;
        for agent_id in &agents {
            fold_into_agent(db, org_id, *agent_id, &layer, target).await?;
        }
        db.move_off_custom_harness(org_id, row.id, target).await?;
        tracing::info!(
            org_id,
            harness = %row.id,
            name = row.name,
            target = %target,
            agents = agents.len(),
            "Folded custom harness into its agents"
        );
        result.updated += 1;
    }
    Ok(())
}

/// The custom layers of a harness, root first, and the built-in harness they
/// sit on. `None` when the row is gone or no built-in ancestor exists and
/// `base` is not provisioned.
async fn custom_chain(
    db: &StorageBackend,
    org_id: i64,
    id: HarnessId,
) -> Result<Option<(HarnessId, Vec<Harness>)>> {
    let mut chain = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut cursor = Some(id);
    let mut target = None;
    while let Some(current) = cursor {
        if !seen.insert(current) {
            break;
        }
        let Some(harness) = load_raw_harness(db, org_id, current).await? else {
            break;
        };
        if harness.is_built_in {
            target = Some(harness.id);
            break;
        }
        cursor = harness.parent_harness_id;
        chain.push(harness);
    }
    if chain.is_empty() {
        return Ok(None);
    }
    chain.reverse();
    let target = match target {
        Some(target) => target,
        None => match super::base_harness_id(db, org_id).await {
            Ok(base) => base,
            Err(_) => return Ok(None),
        },
    };
    Ok(Some((target, chain)))
}

/// Write the custom layer beneath an agent's own configuration (the agent's
/// own values win) and point the agent at `target`.
async fn fold_into_agent(
    db: &StorageBackend,
    org_id: i64,
    agent_id: crate::kernel_imports::contracts::typed_id::AgentId,
    layer: &Harness,
    target: HarnessId,
) -> Result<()> {
    let Some(agent) = db.get_agent(org_id, agent_id).await? else {
        return Ok(());
    };
    let agent_caps: Vec<AgentCapabilityConfig> = db
        .get_agent_capabilities(agent.id.uuid())
        .await?
        .into_iter()
        .map(|row| AgentCapabilityConfig::with_config(row.capability_id, row.config))
        .collect();
    let own = AgentConfigOverlay {
        system_prompt: Some(agent.system_prompt.clone()),
        capabilities: agent_caps,
        initial_files: serde_json::from_value(agent.initial_files.clone()).unwrap_or_default(),
        network_access: agent
            .network_access
            .clone()
            .and_then(|v| serde_json::from_value(v).ok()),
        default_model_id: agent.default_model_id,
        mcp_servers: serde_json::from_value(agent.mcp_servers.clone()).unwrap_or_default(),
        ..Default::default()
    };
    let merged = AgentConfigOverlay::from(layer).merge(own);
    // A model role follows an organization model; it excludes a pinned id.
    let default_model_id = if agent.model_role.is_some() {
        None
    } else {
        merged.default_model_id
    };
    db.update_agent(
        org_id,
        agent_id,
        UpdateAgent {
            system_prompt: Some(merged.system_prompt.unwrap_or_default()),
            default_model_id,
            harness_id: Some(target),
            harness_source: Some("explicit".to_string()),
            initial_files: Some(serde_json::to_value(&merged.initial_files)?),
            mcp_servers: Some(serde_json::to_value(&merged.mcp_servers)?),
            network_access: Some(
                merged
                    .network_access
                    .as_ref()
                    .map(serde_json::to_value)
                    .transpose()?,
            ),
            intro_markdown: agent
                .intro_markdown
                .is_none()
                .then(|| layer.intro_markdown.clone()),
            short_description: agent
                .short_description
                .is_none()
                .then(|| layer.short_description.clone()),
            ..Default::default()
        },
    )
    .await?;
    db.set_agent_capabilities(
        agent.id.uuid(),
        crate::domains::harnesses::queries::cap_tuples(&merged.capabilities),
    )
    .await?;
    Ok(())
}

/// Pin agents that followed the organization default to the harness that
/// default resolves to now.
async fn pin_organization_default_agents(db: &StorageBackend, org_id: i64) -> Result<()> {
    let settings = db.get_organization_settings(org_id).await?;
    let default = match settings.and_then(|s| s.default_harness_id) {
        Some(id) => id,
        None => {
            // No explicit default: agents followed the Default-role preset.
            let definitions = super::default_harness_definitions();
            let Some(name) = crate::domains::harnesses::record::harness_for_role(
                &definitions,
                crate::domains::harnesses::record::BuiltInHarnessRole::Default,
            )
            .map(|h| h.name.clone()) else {
                return Ok(());
            };
            match db.get_harness_by_name(org_id, &name).await? {
                Some(row) if row.is_built_in => row.id,
                _ => return Ok(()),
            }
        }
    };
    db.pin_organization_default_agents(org_id, default).await
}
