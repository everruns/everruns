// Agent query helpers — shared by commands, gRPC, and other domains.
//
// No policy checks, no input validation. Pure data access + mapping.

use crate::domains::agents::record::Agent;
use crate::domains::common::CommandError;
use crate::storage::{StorageBackend, row_to_agent};
use everruns_contracts::typed_id::AgentId;
use everruns_core::is_declarative_capability;
use uuid::Uuid;

use super::types::AgentRow;

// ============================================================================
// Data access helpers
// ============================================================================

pub async fn get_capabilities(
    db: &StorageBackend,
    org_id: i64,
    agent_uuid: Uuid,
) -> anyhow::Result<Vec<everruns_contracts::CapabilityRef>> {
    let rows = db.get_agent_capabilities(agent_uuid).await?;
    let capabilities = rows
        .into_iter()
        .map(|row| everruns_contracts::CapabilityRef::with_config(row.capability_id, row.config))
        .collect::<Vec<_>>();
    // The agent's own list keeps "all approved plugins" as the one ref it
    // stored: expanding it here would hand callers a fixed list that, saved
    // back, silently stops picking up newly approved plugins. Turn building
    // merges harness, agent and session first, then expands.
    let all_approved = capabilities
        .iter()
        .position(|cap| everruns_contracts::is_all_approved_plugins(cap.capability_id()));
    let (rest, all_approved) = match all_approved {
        Some(index) => {
            let mut rest = capabilities;
            let all = rest.remove(index);
            (rest, Some((index, all)))
        }
        None => (capabilities, None),
    };
    let mut hydrated =
        crate::domains::capabilities::queries::hydrate_declarative_capability_configs(
            db, org_id, rest,
        )
        .await?;
    if let Some((index, all)) = all_approved {
        hydrated.insert(index.min(hydrated.len()), all);
    }
    Ok(hydrated)
}

/// Resolve agent by public ID or name. Single lookup path for both
/// HTTP (/agents/{id_or_name}) and MCP (get_agent --id=...).
pub async fn resolve(
    db: &StorageBackend,
    org_id: i64,
    id_or_name: &str,
) -> anyhow::Result<Option<Agent>> {
    let row = if let Ok(agent_id) = id_or_name.parse::<AgentId>() {
        db.get_agent_by_public_id(org_id, &agent_id.to_string())
            .await?
    } else {
        db.get_agent_by_name(org_id, id_or_name).await?
    };
    match row {
        Some(row) if row.status != "deleted" => {
            let caps = get_capabilities(db, row.org_id, row.id.uuid()).await?;
            with_derived_exposure_one(db, Some(row_to_agent(row, caps))).await
        }
        _ => Ok(None),
    }
}

/// Fill in `Agent::exposed` for a batch of agents (EVE-1007).
///
/// ```text
/// exposed(agent) = any endpoint live
///               && agent.status == active
///               && !agent.exposures_suspended
/// ```
///
/// The same formula the ingress gate applies per request, evaluated here for
/// list badges. Derived on every read rather than stored, so it cannot drift
/// from the endpoint rows.
pub async fn with_derived_exposure(
    db: &StorageBackend,
    agents: &mut [Agent],
) -> anyhow::Result<()> {
    let candidates: Vec<uuid::Uuid> = agents
        .iter()
        .filter(|agent| {
            agent.status == crate::domains::agents::record::AgentStatus::Active
                && !agent.exposures_suspended
        })
        .map(|agent| agent.internal_id)
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let live = db.agents_with_live_channels(&candidates).await?;
    for agent in agents.iter_mut() {
        agent.exposed = live.contains(&agent.internal_id);
    }
    Ok(())
}

/// Single-agent convenience over [`with_derived_exposure`].
pub async fn with_derived_exposure_one(
    db: &StorageBackend,
    agent: Option<Agent>,
) -> anyhow::Result<Option<Agent>> {
    let Some(agent) = agent else {
        return Ok(None);
    };
    let mut one = [agent];
    with_derived_exposure(db, &mut one).await?;
    let [agent] = one;
    Ok(Some(agent))
}

/// Load agent by public ID string, with capabilities.
pub async fn get_by_public_id(
    db: &StorageBackend,
    org_id: i64,
    public_id: &str,
) -> anyhow::Result<Option<Agent>> {
    let row = db.get_agent_by_public_id(org_id, public_id).await?;
    match row {
        Some(row) if row.status != "deleted" => {
            let caps = get_capabilities(db, row.org_id, row.id.uuid()).await?;
            with_derived_exposure_one(db, Some(row_to_agent(row, caps))).await
        }
        _ => Ok(None),
    }
}

/// Load an agent to run it: configuration and capabilities, served from the
/// configuration cache while it is exact (`storage/backend/config_row_cache.rs`).
///
/// Every RPC of a turn loads the agent; this keeps them off the database.
/// `exposed` is left `false` and the usage totals are as of the cached load,
/// so anything shown to a person uses [`get_by_public_id`].
pub async fn get_for_execution(
    db: &StorageBackend,
    org_id: i64,
    public_id: &str,
) -> anyhow::Result<Option<Agent>> {
    // Public ids normally carry the internal id; a row whose public id does
    // not falls back to the lookup by public id.
    let cached = match public_id.parse::<AgentId>() {
        Ok(id) => db
            .get_agent_config(org_id, id)
            .await?
            .filter(|row| row.public_id == public_id),
        Err(_) => None,
    };
    let row = match cached {
        Some(row) => Some(row),
        None => db.get_agent_by_public_id(org_id, public_id).await?,
    };
    match row {
        Some(row) if row.status != "deleted" => {
            let caps = get_capabilities(db, row.org_id, row.id.uuid()).await?;
            let mut agent = row_to_agent(row, caps);
            if agent.capabilities.iter().any(|capability| {
                capability.capability_id()
                    == everruns_capabilities::capabilities::published_views::PUBLISHED_VIEWS_ID
            }) {
                super::views::describe_for_execution(db, org_id, &mut agent).await?;
            }
            Ok(Some(agent))
        }
        _ => Ok(None),
    }
}

/// Load agent by name, with capabilities.
pub async fn get_by_name(
    db: &StorageBackend,
    org_id: i64,
    name: &str,
) -> anyhow::Result<Option<Agent>> {
    let row = db.get_agent_by_name(org_id, name).await?;
    match row {
        Some(row) if row.status != "deleted" => {
            let caps = get_capabilities(db, row.org_id, row.id.uuid()).await?;
            with_derived_exposure_one(db, Some(row_to_agent(row, caps))).await
        }
        _ => Ok(None),
    }
}

// ============================================================================
// Built-in agent protection
// ============================================================================

/// Whether the agent is platform-supplied. Mirrors the harness equivalent.
///
/// Takes the same `id_or_name` the command received and resolves it the same
/// way [`resolve`] does. Agents use the dual-ID pattern — the API-facing
/// `public_id` is a different value from the internal primary key — so a guard
/// that looked the caller's identifier up as an internal id would find nothing
/// and wave every mutation through.
///
/// A missing agent reports `false` so callers surface their own "not found",
/// rather than a confusing "cannot modify built-in agent".
pub async fn is_built_in(
    db: &StorageBackend,
    org_id: i64,
    id_or_name: &str,
) -> anyhow::Result<bool> {
    let row = if let Ok(agent_id) = id_or_name.parse::<AgentId>() {
        db.get_agent_by_public_id(org_id, &agent_id.to_string())
            .await?
    } else {
        db.get_agent_by_name(org_id, id_or_name).await?
    };
    Ok(row.map(|r| r.is_built_in).unwrap_or(false))
}

/// Reject a mutation that would change a built-in agent's *definition*.
///
/// The line is definition vs bindings, and it is deliberate:
///
/// - **Definition is protected** — prompt, model, capabilities,
///   status. These come from the platform definition, so an org editing them
///   would silently diverge from what the next platform upgrade ships.
/// - **Bindings stay editable** — triggers, identities, credentials, check
///   rules, health checks. These live in adjacent domains and never touch the
///   agents row. A built-in agent nobody can attach a trigger to is a built-in
///   agent nobody can use.
///
/// Call this from `Command::execute`, never from an HTTP route: the MCP
/// endpoint's `execute` tier dispatches the same command descriptors, so a
/// route-level check would leave the built-in agent editable over MCP by any
/// caller holding agent-management access — including the agent itself.
///
/// `CopyAgent` is intentionally not guarded; it is the escape hatch.
pub async fn ensure_not_built_in(
    db: &StorageBackend,
    org_id: i64,
    id_or_name: &str,
    verb: &str,
) -> Result<(), CommandError> {
    if is_built_in(db, org_id, id_or_name).await? {
        return Err(CommandError::bad_request(format!(
            "Cannot {verb} built-in agent. Copy it first to create an editable version."
        )));
    }
    Ok(())
}

// ============================================================================
// Validation helpers
// ============================================================================

/// Ensure name is not taken by another agent in the org.
pub async fn ensure_name_available(
    db: &StorageBackend,
    org_id: i64,
    name: &str,
    exclude_id: Option<AgentId>,
) -> Result<(), CommandError> {
    if let Some(existing) = db.get_agent_by_name(org_id, name).await?
        && exclude_id != Some(existing.id)
    {
        return Err(CommandError::conflict(format!(
            "Agent name '{name}' is already taken"
        )));
    }
    Ok(())
}

/// Find a unique slug name, appending -2, -3, etc. if needed.
pub async fn find_unique_name(
    db: &StorageBackend,
    org_id: i64,
    base_name: &str,
) -> anyhow::Result<String> {
    if db.get_agent_by_name(org_id, base_name).await?.is_none() {
        return Ok(base_name.to_string());
    }
    for n in 2..=100 {
        let candidate = format!("{base_name}-{n}");
        if db.get_agent_by_name(org_id, &candidate).await?.is_none() {
            return Ok(candidate);
        }
    }
    Err(crate::errors::ConflictError::new(format!(
        "Could not find a unique name for '{base_name}'"
    ))
    .with_code(&everruns_contracts::error_codes::ALREADY_EXISTS)
    .into())
}

/// Validate default_model_id exists in the org.
pub async fn validate_model_id(
    db: &StorageBackend,
    org_id: i64,
    model_id: Option<everruns_contracts::typed_id::ModelId>,
) -> anyhow::Result<Option<everruns_contracts::typed_id::ModelId>> {
    let Some(model_id) = model_id else {
        return Ok(None);
    };
    let model = db
        .get_model(org_id, model_id.uuid())
        .await?
        .ok_or_else(|| crate::errors::ResourceNotFoundError::new("Model"))?;
    crate::domains::models::catalog::require_chat(model.provider_metadata.as_ref())?;
    Ok(Some(model_id))
}

/// Ensure file_system capability is present when initial_files are provided.
pub fn ensure_file_system_capability(
    mut caps: Vec<everruns_contracts::CapabilityRef>,
    has_files: bool,
) -> Vec<everruns_contracts::CapabilityRef> {
    if has_files
        && !caps
            .iter()
            .any(|c| c.capability_id() == "session_file_system")
    {
        caps.insert(
            0,
            everruns_contracts::CapabilityRef::new("session_file_system"),
        );
    }
    caps
}

/// Build capability tuples for DB storage.
pub fn cap_tuples(
    caps: &[everruns_contracts::CapabilityRef],
) -> Vec<(String, i32, serde_json::Value)> {
    caps.iter()
        .enumerate()
        .map(|(i, c)| {
            let config = if is_declarative_capability(c.capability_id()) {
                serde_json::json!({})
            } else {
                c.config_value().clone()
            };
            (c.capability_id().to_string(), i as i32, config)
        })
        .collect()
}

/// Load agents list with capabilities from DB rows.
pub async fn load_agents_list(
    db: &StorageBackend,
    rows: Vec<AgentRow>,
) -> anyhow::Result<Vec<Agent>> {
    let mut agents = Vec::with_capacity(rows.len());
    for row in rows {
        let caps = get_capabilities(db, row.org_id, row.id.uuid()).await?;
        agents.push(row_to_agent(row, caps));
    }
    with_derived_exposure(db, &mut agents).await?;
    Ok(agents)
}
