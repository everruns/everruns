//! Platform agents compiled to Engine declarations (data plane v2 step 4).
//!
//! The control plane is the platform's front end to the Engine: it compiles
//! what a turn runs on, a stored agent (or none, for a harness-only session)
//! with its harness chain and the organization's defaults, into one
//! [`RuntimeAgent`], the id-free declaration every Engine agent hydrates
//! from.
//!
//! Decisions:
//! - The declaration names things and carries no stored id. The model is a
//!   provider and model name, MCP credentials are `${BINDING}` placeholders,
//!   and capabilities are names. The host maps a session back to the
//!   platform's records when it needs them (budgets, connections, events).
//! - The harness chain and the organization's defaults are resolved here,
//!   once per revision, with the same rules a turn applied when it read its
//!   configuration (`handle_get_turn_context`): feature flags filter
//!   capabilities, the platform chat agent gets its page tools, and the
//!   model follows the agent, its model role, the harness, then the org.
//! - What depends on the turn rather than the agent (the author's own MCP
//!   servers, the session's live overlay, history) is not in the
//!   declaration: the host and the Engine's live controls supply it per turn.
//! - A session created with its own settings (a prompt, client tools, MCP
//!   servers, network access, iteration controls, capabilities) runs a
//!   session-scoped declaration: its agent's layers with the session's
//!   settings folded on top as one more layer ([`PlatformLayers::session`]),
//!   with the merge rules a platform turn applies
//!   (`ResolvedExecutionSnapshot::project`). Data plane v2 parity gap 4.

use everruns::hosting::RuntimeAgent;
use everruns_contracts::ModelBinding;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::agent_definition::AgentDefinition;
use everruns_contracts::runtime::config_layer::AgentConfigOverlay;
use everruns_contracts::runtime::harness_definition::HarnessDefinition;
use everruns_contracts::typed_id::{AgentId, HarnessId};
use serde_json::{Map, Value, json};

use crate::storage::StorageBackend;

mod plugins;
pub mod sessions;

/// The layers a platform turn runs on, already filtered by the
/// organization's feature flags.
pub struct PlatformLayers {
    /// The harness, its chain merged.
    pub harness: HarnessDefinition,
    /// The agent layer; `None` for a harness-only session.
    pub agent: Option<AgentDefinition>,
    /// Extra agent fields the turn reads that the execution definition does
    /// not carry (sandbox policy).
    pub sandbox_policy: Option<Value>,
    /// The resolved model, by provider and model name.
    pub model: Option<ModelBinding>,
    /// The session's own settings, folded over the agent; `None` for an
    /// agent's shared declaration.
    pub session: Option<AgentConfigOverlay>,
}

impl PlatformLayers {
    /// The layers folded in order: harness, agent, session, their plugins
    /// as a declaration carries them.
    fn merged(&self) -> AgentConfigOverlay {
        let mut overlays = vec![AgentConfigOverlay::from(&self.harness)];
        if let Some(agent) = &self.agent {
            overlays.push(AgentConfigOverlay::from(agent));
        }
        if let Some(session) = &self.session {
            overlays.push(session.clone());
        }
        let mut merged = AgentConfigOverlay::fold(overlays);
        plugins::place(&mut merged);
        merged
    }
}

/// Compile `layers` into a declaration. Pure: equal layers give equal
/// declarations.
pub fn compile(layers: &PlatformLayers) -> anyhow::Result<RuntimeAgent> {
    let merged = layers.merged();
    let mut manifest = Map::new();
    manifest.insert("schema_version".into(), json!(1));
    match &layers.agent {
        Some(agent) => {
            manifest.insert("name".into(), json!(package_name(&agent.name)));
            let display_name = agent.display_name.as_deref().unwrap_or(&agent.name);
            manifest.insert("display_name".into(), json!(display_name));
            if let Some(description) = &agent.description {
                manifest.insert("description".into(), json!(description));
            }
            if agent.completion_check != Default::default() {
                manifest.insert(
                    "completion_check".into(),
                    serde_json::to_value(agent.completion_check)?,
                );
            }
        }
        None => {
            manifest.insert("name".into(), json!(package_name(&layers.harness.name)));
            manifest.insert("display_name".into(), json!(layers.harness.name));
        }
    }
    manifest.insert(
        "instructions".into(),
        json!(merged.system_prompt.unwrap_or_default()),
    );
    if let Some(model) = &layers.model {
        manifest.insert("model".into(), serde_json::to_value(model)?);
    }
    if !merged.capabilities.is_empty() {
        manifest.insert(
            "capabilities".into(),
            serde_json::to_value(&merged.capabilities)?,
        );
    }
    if !merged.initial_files.is_empty() {
        // The package takes `text` or `base64`. Stored files may say
        // otherwise (prod held `utf-8`), and the platform has always written
        // anything but `base64` as text, so that is what they compile to;
        // refusing them kept their sessions off the data plane.
        let files: Vec<_> = merged
            .initial_files
            .iter()
            .cloned()
            .map(|mut file| {
                if file.encoding != "base64" {
                    file.encoding = "text".into();
                }
                file
            })
            .collect();
        manifest.insert("initial_files".into(), serde_json::to_value(&files)?);
    }
    if !merged.tools.is_empty() {
        manifest.insert("tools".into(), serde_json::to_value(&merged.tools)?);
    }
    if !merged.mcp_servers.is_empty() {
        let mut servers = everruns_core::agent_package::redact_mcp(&merged.mcp_servers);
        // A package names no sign-in by its id. A plugin's server carries the
        // one its install made; `data_plane::mcp` puts it back from the layers.
        for server in servers.values_mut() {
            if server
                .oauth_provider_id
                .as_deref()
                .is_some_and(|id| id.starts_with("mcp_"))
            {
                server.oauth_provider_id = None;
            }
        }
        manifest.insert("mcp_servers".into(), serde_json::to_value(servers)?);
    }
    if let Some(network_access) = &merged.network_access {
        manifest.insert(
            "network_access".into(),
            serde_json::to_value(network_access)?,
        );
    }
    if let Some(max_iterations) = merged.max_iterations {
        manifest.insert("max_iterations".into(), json!(max_iterations));
    }
    if let Some(parallel) = merged.parallel_tool_calls {
        manifest.insert("parallel_tool_calls".into(), json!(parallel));
    }
    if let Some(max_output_tokens) = merged.max_output_tokens {
        manifest.insert("max_output_tokens".into(), json!(max_output_tokens));
    }
    if let Some(communication) = merged.communication
        && communication != Default::default()
    {
        manifest.insert("communication".into(), serde_json::to_value(communication)?);
    }
    if let Some(policy) = &layers.sandbox_policy {
        manifest.insert("sandbox_policy".into(), policy.clone());
    }
    // Through the package codec once more, so the stored form is canonical:
    // equal agents compile to equal bytes however their layers were written.
    let compiled = RuntimeAgent::new(Value::Object(manifest))
        .package()
        .and_then(|package| RuntimeAgent::from_package(&package))
        .map_err(|error| anyhow::anyhow!("platform agent does not compile: {error}"))?;
    Ok(compiled)
}

/// The MCP servers `layers` attach, merged, credentials as written: what
/// the data plane's copy is made from (`data_plane::mcp`).
pub fn mcp_servers(layers: &PlatformLayers) -> everruns_core::ScopedMcpServers {
    layers.merged().mcp_servers
}

/// Resolve the layers of a turn on `harness_id` answered by `agent_id`, with
/// the rules the per-turn configuration read applies.
pub async fn resolve(
    db: &StorageBackend,
    org_id: i64,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
) -> anyhow::Result<PlatformLayers> {
    resolve_with_model(db, org_id, harness_id, agent_id, None).await
}

/// [`resolve`] for one session that chose its own model (`session_model`,
/// the session record's `model_id`): that model wins over the agent's, the
/// harness's and the org's, as a v1 turn picks it
/// (`research_model::turn_model_selection`).
pub async fn resolve_with_model(
    db: &StorageBackend,
    org_id: i64,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
    session_model: Option<everruns_contracts::typed_id::ModelId>,
) -> anyhow::Result<PlatformLayers> {
    let mut agent = match agent_id {
        Some(agent_id) => Some(
            crate::domains::agents::queries::get_for_execution(db, org_id, &agent_id.to_string())
                .await?
                .ok_or_else(|| anyhow::anyhow!("agent {agent_id} not found"))?,
        ),
        None => None,
    };
    let mut harness = crate::domains::harnesses::queries::resolve_effective(db, org_id, harness_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("harness {harness_id} not found"))?;
    let flags = crate::services::org_feature_flags::resolve_org_feature_flags(
        db,
        org_id,
        &crate::records::FeatureFlagPolicy::current(),
    )
    .await?;
    if let Some(agent) = agent.as_mut() {
        crate::platform_chat_agent::add_page_tools(agent);
        agent
            .capabilities
            .retain(|capability| flags.is_capability_enabled(capability.capability_id()));
    }
    harness
        .capabilities
        .retain(|capability| flags.is_capability_enabled(capability.capability_id()));
    let harness_definition = harness.definition();
    let selection = crate::domains::organizations::research_model::turn_model_selection(
        db,
        org_id,
        session_model,
        agent.as_ref(),
        Some(harness_definition.name.as_str()),
        harness_definition.default_model_id,
    )
    .await?;
    let bound = selection.binding(db, org_id).await?;
    let model_row = match bound.as_ref() {
        Some((id, _)) => db.get_model_with_provider(org_id, id.uuid()).await?,
        None => None,
    };
    // The declaration names its provider by name, so the name must pick one
    // provider (the runtime resolves it the same way).
    if let Some(row) = &model_row {
        let key = everruns_contracts::runtime_provider::ProviderKey::new(&row.provider_name);
        let named = db
            .list_providers(org_id)
            .await?
            .iter()
            .filter(|provider| {
                everruns_contracts::runtime_provider::ProviderKey::new(&provider.name) == key
            })
            .count();
        anyhow::ensure!(
            named == 1,
            "provider name {} names {named} providers",
            row.provider_name
        );
    }
    let mut definition = agent.as_ref().map(|agent| agent.definition());
    if let Some(definition) = definition.as_mut() {
        installed_mcp_as_presets(db, org_id, definition).await?;
    }
    Ok(PlatformLayers {
        harness: harness_definition,
        sandbox_policy: agent
            .as_ref()
            .and_then(|agent| agent.sandbox_policy.as_ref())
            .map(serde_json::to_value)
            .transpose()?,
        agent: definition,
        model: bound.map(|(_, binding)| binding),
        session: None,
    })
}

/// An org MCP server the agent attaches by id (`mcp:<uuid>`, the console's
/// MCP picker) as the declaration names it: the catalog preset of that
/// server, by name, as a package export writes it (`agents::packages`).
/// A v1 turn resolves the id itself; a declaration carries no ids, so the
/// package refused it and the agent never reached the data plane (org 3's
/// coding agent with the github server, 2026-12-03). An id the org no
/// longer has is left out, as a v1 turn skips it. A server the agent
/// already declares by that name keeps its own settings.
async fn installed_mcp_as_presets(
    db: &StorageBackend,
    org_id: i64,
    definition: &mut AgentDefinition,
) -> anyhow::Result<()> {
    let mut kept = Vec::with_capacity(definition.capabilities.len());
    for capability in std::mem::take(&mut definition.capabilities) {
        let Some(id) = everruns_core::mcp::parse_mcp_capability_id(capability.capability_id())
        else {
            kept.push(capability);
            continue;
        };
        let Some(server) = db
            .get_mcp_server(org_id, id)
            .await?
            .filter(|server| server.status != "deleted")
        else {
            tracing::warn!(org_id, server = %id, "an agent's MCP server is gone; left out");
            continue;
        };
        let preset = format!("catalog:{}", server.name)
            .parse::<everruns_core::McpServerPresetRef>()
            .map_err(|error| anyhow::anyhow!("MCP server {}: {error}", server.name))?;
        definition
            .mcp_servers
            .entry(server.name)
            .or_insert_with(|| everruns_core::ScopedMcpServer {
                preset: Some(preset),
                ..Default::default()
            });
    }
    definition.capabilities = kept;
    Ok(())
}

/// A platform name as a package name: lowercase letters, digits and single
/// hyphens, at most 255 characters. Platform names are free text ("Support
/// Bot"); the original stays the display name.
pub fn package_name(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 255 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "agent".to_string()
    } else {
        slug.to_string()
    }
}

/// The digest the publisher compares to skip no-ops: sha256 of the
/// declaration's canonical JSON (`serde_json::Value` keeps keys sorted).
pub fn digest(declaration: &RuntimeAgent) -> anyhow::Result<String> {
    use sha2::{Digest, Sha256};
    let canonical = serde_json::to_vec(&serde_json::to_value(declaration)?)?;
    Ok(hex::encode(Sha256::digest(&canonical)))
}

/// Compile `key` from the platform's records and publish it as the key's
/// next revision when it changed. Returns the current revision.
pub async fn publish(
    db: &StorageBackend,
    key: &crate::storage::EngineAgentKeyRow,
) -> anyhow::Result<String> {
    let layers = resolve(
        db,
        key.org_id,
        HarnessId::from_uuid(key.harness_id),
        key.agent_id.map(AgentId::from_uuid),
    )
    .await?;
    let declaration = compile(&layers)?;
    let digest = digest(&declaration)?;
    let revision = db
        .publish_engine_agent(
            &key.agent_key,
            &serde_json::to_value(&declaration)?,
            &digest,
        )
        .await?;
    // An org on a data plane gets the revision as config (step 7).
    let cp = crate::domains::data_plane::ControlPlane::from_env(std::sync::Arc::new(db.clone()));
    crate::domains::data_plane::agent_published(&cp, &key.agent_key, key.org_id, &revision).await?;
    Ok(revision)
}

/// The key and current revision for sessions on `harness_id` answered by
/// `agent_id`, publishing the first revision on first use.
pub async fn key_for(
    db: &StorageBackend,
    org_id: i64,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
) -> anyhow::Result<(String, String)> {
    let key = db
        .engine_agent_key(org_id, harness_id.uuid(), agent_id.map(|id| id.uuid()))
        .await?;
    if let Some((revision, _)) = db.engine_agent_current(&key).await? {
        return Ok((key, revision));
    }
    let target = db
        .engine_agent_key_target(&key)
        .await?
        .ok_or_else(|| anyhow::anyhow!("engine agent key {key} vanished"))?;
    let revision = publish(db, &target).await?;
    Ok((key, revision))
}

/// Drain up to `limit` queued edits: republish every key each one can
/// change. A failed key is logged and left on its previous revision; the
/// next edit or sweep republishes it.
pub async fn drain(db: &StorageBackend, limit: i64) -> anyhow::Result<usize> {
    let edits = db.take_engine_agent_publishes(limit).await?;
    let mut seen = std::collections::HashSet::new();
    let cp = crate::domains::data_plane::ControlPlane::from_env(std::sync::Arc::new(db.clone()));
    for edit in &edits {
        // A v2 org's catalog follows its agents: a new agent gets its own
        // key, a deleted one leaves (parity gap 9). An org-wide edit (a
        // harness, the sweep) checks every agent.
        let catalog = match edit.agent_id {
            Some(agent) if edit.harness_id.is_none() => {
                crate::domains::data_plane::catalog::agent_edited(
                    &cp,
                    edit.org_id,
                    AgentId::from_uuid(agent),
                )
                .await
            }
            _ => crate::domains::data_plane::catalog::sync(&cp, edit.org_id).await,
        };
        if let Err(error) = catalog {
            tracing::warn!(error = %error.with_causes(), org_id = edit.org_id, "agent catalog not updated");
        }
        // A harness edit or an org default reaches every key of the org.
        let agent = if edit.harness_id.is_some() {
            None
        } else {
            edit.agent_id
        };
        for key in db
            .engine_agent_live_keys_for_edit(edit.org_id, agent)
            .await?
        {
            if !seen.insert(key.agent_key.clone()) {
                continue;
            }
            if let Err(error) = publish(db, &key).await {
                tracing::warn!(error = %error.with_causes(), agent_key = %key.agent_key, "engine agent not republished");
            }
        }
    }
    Ok(edits.len())
}

/// How often each server drains the publish queue. Queued edits apply from
/// the next turn that starts after this.
const DRAIN_EVERY: std::time::Duration = std::time::Duration::from_secs(1);
/// Most queued edits taken per drain.
const DRAIN_BATCH: i64 = 100;

/// Drain the publish queue on this server. Every replica runs it; rows are
/// taken with `SKIP LOCKED`, so each edit is published once.
pub async fn run_publisher(db: std::sync::Arc<StorageBackend>) {
    let mut interval = tokio::time::interval(DRAIN_EVERY);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        loop {
            match drain(&db, DRAIN_BATCH).await {
                Ok(taken) if taken as i64 == DRAIN_BATCH => continue,
                Ok(_) => break,
                Err(error) => {
                    tracing::warn!(error = %error.with_causes(), "engine agent publish queue not drained");
                    break;
                }
            }
        }
    }
}

/// Durable schedule name of the publish sweep.
pub const PUBLISH_SWEEP_SCHEDULE: &str = "engine-agent-publish-sweep";
/// Activity type the publish sweep enqueues.
pub const PUBLISH_SWEEP_ACTIVITY: &str = "engine_agent_publish_sweep";

/// The backstop for edits that reach a definition without an entity change
/// (a feature flag rollout, a provider's model list): every ten minutes,
/// queue a republish of every organization that has Engine agents.
/// Unchanged keys cost a compile and a digest comparison.
pub fn sweep_job(
    db: std::sync::Arc<StorageBackend>,
) -> crate::background::cluster_jobs::ClusterJob {
    crate::background::cluster_jobs::ClusterJob::every(
        PUBLISH_SWEEP_SCHEDULE,
        PUBLISH_SWEEP_ACTIVITY,
        "Republishes Engine agent definitions whose platform configuration changed outside an edit.",
        std::time::Duration::from_secs(600),
        move || {
            let db = db.clone();
            Box::pin(async move {
                match db.engine_agent_orgs().await {
                    Ok(orgs) => {
                        for org_id in orgs {
                            if let Err(error) = db
                                .enqueue_engine_agent_publish(org_id, None, None, "sweep")
                                .await
                            {
                                tracing::warn!(error = %error.with_causes(), org_id, "engine agent sweep not queued");
                            }
                        }
                    }
                    Err(error) => {
                        tracing::warn!(error = %error.with_causes(), "engine agent sweep failed")
                    }
                }
            })
        },
    )
}

#[cfg(test)]
mod tests;
