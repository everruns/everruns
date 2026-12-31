// Validate capability references on write paths.
//
// Ensures that capability refs persisted on agents, harnesses, and sessions
// actually resolve: built-in IDs must exist in the registry, `mcp:{uuid}`
// refs must point to an MCP server in the caller's org, and `skill:{uuid}`
// refs must point to a skill in the caller's org. Server-managed plugin refs
// resolve by stable installation public ID.
//
// See EVE-154 for context.

use crate::errors::{BadRequestError, ResourceNotFoundError};
use crate::storage::StorageBackend;
use anyhow::Result;
use everruns_contracts::CapabilityRef as AgentCapabilityConfig;
use everruns_contracts::{is_plugin_capability, parse_plugin_capability_id};
use everruns_core::capabilities::{
    CapabilityRegistry, declarative_capability_id, is_declarative_capability, is_skill_capability,
    parse_declarative_capability_id, parse_skill_capability_id,
};
use everruns_core::mcp::{is_mcp_capability, parse_mcp_capability_id};

use crate::domains::common::CommandError;

/// Keep hydrated capability payloads comfortably below the 16 MiB worker gRPC limit.
/// The remaining budget accommodates the enclosing agent or harness protobuf fields.
// THREAT[TM-DOS-037]: Bound expanded configs before they can reach durable transport.
const MAX_HYDRATED_CAPABILITY_BYTES: usize = 8 * 1024 * 1024;

pub fn validate_hydrated_capability_size(
    capabilities: &[AgentCapabilityConfig],
) -> Result<(), CommandError> {
    let mut total = 0usize;
    for capability in capabilities {
        let size = serde_json::to_vec(capability)
            .map_err(|error| {
                CommandError::bad_request(format!("Invalid capability config: {error}"))
            })?
            .len();
        total = total
            .checked_add(size)
            .ok_or_else(|| CommandError::bad_request("Capability configs exceed allowed limits"))?;
        if total > MAX_HYDRATED_CAPABILITY_BYTES {
            return Err(CommandError::bad_request(
                "Capability configs exceed allowed limits",
            ));
        }
    }
    Ok(())
}

pub async fn validate_hydrated_capability_size_for_org(
    db: &StorageBackend,
    org_id: i64,
    capabilities: &[AgentCapabilityConfig],
) -> Result<(), CommandError> {
    let hydrated = crate::domains::capabilities::queries::hydrate_declarative_capability_configs(
        db,
        org_id,
        capabilities.to_vec(),
    )
    .await
    .map_err(|error| CommandError::bad_request(format!("Invalid capability config: {error}")))?;
    validate_hydrated_capability_size(&hydrated)
}

pub fn validate_feature_gated_capability_refs(
    feature_flags: &crate::records::FeatureFlags,
    capabilities: &[AgentCapabilityConfig],
) -> Result<(), CommandError> {
    if let Some(flag) = capabilities.iter().find_map(|capability| {
        crate::records::FeatureFlags::required_for_capability(capability.capability_id())
            .filter(|flag| !feature_flags.is_enabled(flag))
    }) {
        return Err(CommandError::feature_not_enabled(flag));
    }
    Ok(())
}

/// Validate that all capability references in `capabilities` resolve.
///
/// - Built-in IDs are checked against a static `crate::platform::oss_capability_registry()`.
/// - `mcp:{uuid}` refs are resolved against the org's MCP servers.
/// - `skill:{uuid}` refs are resolved against the org's skills.
/// - `plugin:{install_id}` refs resolve only to that active org installation.
///
/// Returns `Ok(())` on success, or a typed error identifying the first invalid ref.
pub async fn validate_capability_refs(
    db: &StorageBackend,
    org_id: i64,
    capabilities: &[AgentCapabilityConfig],
) -> Result<()> {
    validate_caller_sandbox_capabilities(capabilities)?;
    validate_resolved_capability_refs(db, org_id, capabilities).await
}

/// Raw capabilities cannot mint the resolved bindings carried by Sandbox
/// Templates. Apply this boundary to every agent, harness and session write.
// THREAT[TM-DAYTONA-013]: caller-authored configs cannot redirect provider keys.
pub(crate) fn validate_caller_sandbox_capabilities(
    capabilities: &[AgentCapabilityConfig],
) -> Result<()> {
    for cap in capabilities {
        if cap.capability_id() != "session_sandbox" {
            continue;
        }
        let config = cap.config_value();
        if let Some(credential) = config.get("credential") {
            let credential: everruns_contracts::session_sandbox::SessionSandboxCredential =
                serde_json::from_value(credential.clone()).map_err(|error| {
                    BadRequestError::new(format!("Invalid sandbox credential: {error}"))
                })?;
            if credential != Default::default() {
                return Err(BadRequestError::new(
                    "Sandbox credentials must be selected through a Sandbox Template",
                )
                .into());
            }
        }
        if let Some(options) = config
            .get("provider_config")
            .and_then(serde_json::Value::as_object)
            && ["api_base", "toolbox_base"]
                .iter()
                .any(|key| options.contains_key(*key))
        {
            return Err(BadRequestError::new(
                "Sandbox provider endpoints are not caller-configurable",
            )
            .into());
        }
    }
    Ok(())
}

/// Validate runtime refs after trusted Sandbox Template resolution. Callers
/// must validate their raw inputs before generating resolved bindings.
pub(crate) async fn validate_resolved_capability_refs(
    db: &StorageBackend,
    org_id: i64,
    capabilities: &[AgentCapabilityConfig],
) -> Result<()> {
    // Lazily build registry only when needed (when there are non-virtual refs)
    let mut registry: Option<CapabilityRegistry> = None;

    for cap in capabilities {
        let cap_id = cap.capability_id();

        // Neutral contract checks first (EVE-873): the same open-ID grammar
        // and JSON-object config boundary the Framework enforces at agent
        // build time, so invalid IDs and non-object configs fail identically
        // on product write paths.
        if let Err(error) = everruns_contracts::validate_capability_id(cap_id) {
            return Err(BadRequestError::new(format!(
                "Invalid capability reference '{cap_id}': {}",
                error.reason()
            ))
            .into());
        }
        if let Err(error) =
            everruns_contracts::validate_capability_config(cap_id, cap.config_value())
        {
            return Err(BadRequestError::new(format!(
                "Invalid capability config for '{cap_id}': {}",
                error.reason()
            ))
            .into());
        }

        if cap_id == "jev"
            && let Some(id) = cap.config_value().get("decision_model_id")
        {
            let id = id
                .as_str()
                .ok_or_else(|| BadRequestError::new("Decision model ID must be a string"))?
                .parse::<everruns_contracts::typed_id::ModelId>()
                .map_err(|_| BadRequestError::new("Invalid decision model ID"))?;
            let model = db
                .get_model(org_id, id.uuid())
                .await?
                .ok_or_else(|| ResourceNotFoundError::new("Decision model"))?;
            if !model.enabled
                || crate::domains::models::catalog::service(model.provider_metadata.as_ref())
                    != everruns_contracts::ServiceKind::Decisions
                || crate::domains::models::catalog::profile(model.provider_metadata.as_ref())
                    .and_then(|p| p.decisions)
                    .is_none_or(|p| {
                        !p.calibrated
                            || ["noul", "choice", "score"]
                                .iter()
                                .any(|required| !p.primitives.iter().any(|p| p == required))
                    })
            {
                return Err(
                    BadRequestError::new("Enabled calibrated Jev decision model required").into(),
                );
            }
            let provider = db
                .get_provider(org_id, model.provider_id.uuid())
                .await?
                .ok_or_else(|| ResourceNotFoundError::new("Provider"))?;
            if provider.status != "active" || provider.api_key_encrypted.is_none() {
                return Err(BadRequestError::new(
                    "Decision provider must be active and configured",
                )
                .into());
            }
        }
        if is_mcp_capability(cap_id) {
            let uuid = parse_mcp_capability_id(cap_id).ok_or_else(|| {
                anyhow::Error::from(crate::errors::BadRequestError::new(format!(
                    "Invalid MCP capability reference: {cap_id}"
                )))
            })?;
            db.get_mcp_server(org_id, uuid)
                .await?
                .ok_or_else(|| ResourceNotFoundError::new("MCP server"))?;
        } else if is_skill_capability(cap_id) {
            let uuid = parse_skill_capability_id(cap_id).ok_or_else(|| {
                anyhow::Error::from(crate::errors::BadRequestError::new(format!(
                    "Invalid skill capability reference: {cap_id}"
                )))
            })?;
            db.get_skill(org_id, uuid)
                .await?
                .ok_or_else(|| ResourceNotFoundError::new("Skill"))?;
        } else if is_declarative_capability(cap_id) {
            let name = parse_declarative_capability_id(cap_id).ok_or_else(|| {
                anyhow::Error::from(crate::errors::BadRequestError::new(format!(
                    "Invalid declarative capability reference: {cap_id}"
                )))
            })?;
            let row = db
                .get_declarative_capability_by_name(org_id, name)
                .await?
                .ok_or_else(|| ResourceNotFoundError::new("Declarative capability"))?;
            if !matches!(row.status.as_str(), "active" | "disabled") {
                return Err(ResourceNotFoundError::new("Declarative capability").into());
            }
        } else if everruns_contracts::is_all_approved_plugins(cap_id) {
            // Expanded at build time to the approved plugins that fit; nothing
            // to check here.
        } else if is_plugin_capability(cap_id) {
            let public_id = parse_plugin_capability_id(cap_id).ok_or_else(|| {
                BadRequestError::new(format!("Invalid plugin capability reference: {cap_id}"))
            })?;
            let row = db
                .get_plugin_install_by_public_id(org_id, public_id)
                .await?;
            if row.as_ref().is_none_or(|row| row.status != "active") {
                return Err(BadRequestError::new(format!(
                    "Plugin capability '{cap_id}' is unavailable. Remove it or reinstall the plugin and select the new capability."
                ))
                .into());
            }
            let unresolved = super::queries::legacy_mcp_servers_requiring_identity(
                &row.expect("active plugin row was checked").definition,
            );
            if !unresolved.is_empty() {
                return Err(BadRequestError::new(format!(
                    "Plugin capability '{cap_id}' needs an acting identity for MCP server(s): {}",
                    unresolved.join(", ")
                ))
                .into());
            }
        } else {
            // Built-in capability — check registry
            let reg = registry.get_or_insert_with(crate::platform::oss_capability_registry);
            let Some(capability) = reg.get(cap_id) else {
                return Err(ResourceNotFoundError::new("Capability").into());
            };
            // `{"enabled": false}` switches a harness capability off for this
            // layer; it is not the capability's own config. Locked system
            // capabilities (tool-call repair, error disclosure) refuse it.
            if everruns_contracts::capability::is_turned_off(cap.config_value()) {
                if everruns_contracts::capability::is_locked_capability(capability.id()) {
                    return Err(BadRequestError::new(format!(
                        "Capability '{cap_id}' is locked and cannot be switched off"
                    ))
                    .into());
                }
                continue;
            }
            capability
                .validate_config(cap.config_value())
                .map_err(|message| {
                    BadRequestError::new(format!("Invalid capability config: {message}"))
                })?;
        }
    }

    // One way to start other agents per agent (knowledge/runtime-resources/
    // threads.md): one-off calls or followed threads, never both.
    if let Some(conflict) = delegation_conflict(capabilities) {
        return Err(conflict.into());
    }

    // Capabilities that provide the same tool (the computer-use backends) are
    // rejected together instead of one silently replacing the other.
    if let Some(reg) = registry.as_ref()
        && let Some(conflict) = exclusive_capability_conflict(capabilities, reg)
    {
        return Err(conflict.into());
    }

    Ok(())
}

/// Spawn agents and Threads set on one agent (after retired ids are
/// rewritten). A harness default of Spawn agents is fine: Threads supersedes
/// it at runtime.
pub fn delegation_conflict(capabilities: &[AgentCapabilityConfig]) -> Option<BadRequestError> {
    use everruns_contracts::capability::delegation::{
        SPAWN_AGENTS_CAPABILITY_ID, THREADS_CAPABILITY_ID, canonicalize_delegation_capabilities,
    };
    let canonical = canonicalize_delegation_capabilities(capabilities);
    let has = |id: &str| canonical.iter().any(|cap| cap.capability_id() == id);
    (has(SPAWN_AGENTS_CAPABILITY_ID) && has(THREADS_CAPABILITY_ID)).then(|| {
        BadRequestError::new(
            "An agent starts other agents one way: Spawn agents (one-off calls) or Threads (followed work), not both. Remove one; list the agents on the one you keep.",
        )
    })
}

/// A `BadRequestError` naming the capabilities in `capabilities` that share an
/// exclusive group, if any.
pub fn exclusive_capability_conflict(
    capabilities: &[AgentCapabilityConfig],
    registry: &CapabilityRegistry,
) -> Option<BadRequestError> {
    let ids: Vec<&str> = capabilities
        .iter()
        .map(|capability| capability.capability_id())
        .collect();
    everruns_core::capabilities::find_exclusive_conflict(&ids, registry)
        .map(|conflict| BadRequestError::new(conflict.to_string()))
}

/// Normalize user-entered capability refs before persistence.
///
/// Built-ins, MCP, skill, and already-prefixed declarative refs are left as-is.
/// If a plain ref is not a built-in but matches an active/disabled declarative
/// capability name in the caller's org, it is stored canonically as
/// `declarative:<name>`.
pub async fn normalize_capability_refs(
    db: &StorageBackend,
    org_id: i64,
    capabilities: Vec<AgentCapabilityConfig>,
) -> Result<Vec<AgentCapabilityConfig>> {
    use everruns_contracts::capability::delegation::{
        SPAWN_AGENTS_CAPABILITY_ID, THREADS_CAPABILITY_ID, canonicalize_delegation_capabilities,
    };
    let registry = crate::platform::oss_capability_registry();
    // Retired delegation ids are stored under the current ones.
    let capabilities = canonicalize_delegation_capabilities(&capabilities);
    let mut normalized = Vec::with_capacity(capabilities.len());

    for cap in capabilities {
        let cap_id = cap.capability_id();
        if cap_id == SPAWN_AGENTS_CAPABILITY_ID || cap_id == THREADS_CAPABILITY_ID {
            normalized.push(AgentCapabilityConfig::with_config(
                cap_id.to_string(),
                canonical_members(db, org_id, cap.config_value()).await?,
            ));
            continue;
        }
        if is_mcp_capability(cap_id)
            || is_skill_capability(cap_id)
            || is_declarative_capability(cap_id)
            || is_plugin_capability(cap_id)
            || registry.get(cap_id).is_some()
        {
            normalized.push(cap);
            continue;
        }

        if let Some(row) = db
            .get_declarative_capability_by_name(org_id, cap_id)
            .await?
            && matches!(row.status.as_str(), "active" | "disabled")
        {
            normalized.push(AgentCapabilityConfig::with_config(
                declarative_capability_id(&row.name),
                cap.config_value().clone(),
            ));
            continue;
        }

        normalized.push(cap);
    }

    Ok(normalized)
}

/// The `agents` of Spawn agents and Threads are stored by agent and named by it: the
/// name the model addresses, the label and the description come from the
/// agent itself, so renaming or re-describing an agent updates every list it
/// is on at the next save. A member that is not an active agent of this
/// organization is rejected.
async fn canonical_members(
    db: &StorageBackend,
    org_id: i64,
    config: &serde_json::Value,
) -> Result<serde_json::Value> {
    let Some(object) = config.as_object() else {
        return Ok(config.clone());
    };
    let Some(entries) = object.get("agents").and_then(serde_json::Value::as_array) else {
        return Ok(config.clone());
    };
    let mut targets = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(agent_id) = entry
            .get("agent_id")
            .and_then(serde_json::Value::as_str)
            .and_then(|id| id.parse::<everruns_contracts::typed_id::AgentId>().ok())
        else {
            // Shape errors are reported by the capability's own validation.
            targets.push(entry.clone());
            continue;
        };
        let agent = db
            .get_agent(org_id, agent_id)
            .await?
            .filter(|agent| agent.status == "active")
            .ok_or_else(|| {
                BadRequestError::new(format!("agents: agent {agent_id} is not an active agent"))
            })?;
        let mut target = entry.clone();
        let object = target.as_object_mut().expect("member entries are objects");
        object.insert("id".into(), agent.name.clone().into());
        object.insert(
            "name".into(),
            agent.display_name.clone().unwrap_or(agent.name).into(),
        );
        match agent.description.filter(|d| !d.trim().is_empty()) {
            Some(description) => object.insert("description".into(), description.into()),
            None => object.remove("description"),
        };
        targets.push(target);
    }
    let mut config = object.clone();
    config.insert("agents".into(), targets.into());
    Ok(config.into())
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn raw_sandbox_capabilities_reject_resolved_owners_and_endpoints() {
        let db = StorageBackend::test_database();
        for config in [
            serde_json::json!({"provider": "daytona", "credential": {
                "source": "session_user", "actor_id": uuid::Uuid::new_v4()
            }}),
            serde_json::json!({"provider": "daytona", "credential": {
                "source": "organization", "connection_id": uuid::Uuid::new_v4()
            }}),
            serde_json::json!({"provider": "daytona", "provider_config": {
                "api_base": "https://attacker.invalid", "toolbox_base": "https://attacker.invalid"
            }}),
        ] {
            assert!(
                validate_capability_refs(
                    &db,
                    DEFAULT_ORG_ID,
                    &[AgentCapabilityConfig::with_config(
                        "session_sandbox",
                        config.clone()
                    )]
                )
                .await
                .is_err(),
                "accepted caller-authored sandbox binding: {config}"
            );
        }
    }

    use super::*;
    use crate::storage::CreateMcpServerRow;
    use crate::storage::{CreateDeclarativeCapabilityRow, CreatePluginInstallRow, CreateSkillRow};
    use everruns_contracts::plugin_capability_id;
    use everruns_contracts::typed_id::PluginInstallId;
    use everruns_core::DEFAULT_ORG_ID;
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn hydrated_capabilities_have_an_aggregate_size_limit() {
        let below_limit = AgentCapabilityConfig::with_config(
            "test",
            serde_json::json!({"payload": "x".repeat(MAX_HYDRATED_CAPABILITY_BYTES - 1024)}),
        );
        assert!(validate_hydrated_capability_size(&[below_limit]).is_ok());

        let oversized = AgentCapabilityConfig::with_config(
            "test",
            serde_json::json!({"payload": "x".repeat(MAX_HYDRATED_CAPABILITY_BYTES)}),
        );
        let error = validate_hydrated_capability_size(&[oversized]).unwrap_err();
        assert_eq!(error.message(), "Capability configs exceed allowed limits");
    }

    #[test]
    fn computer_use_backends_cannot_be_enabled_together() {
        let mut registry = CapabilityRegistry::new();
        registry.register_plugins(
            everruns_capabilities::integrations_catalog::capability_plugins(),
            |_| true,
        );
        registry.register(everruns_capabilities::capabilities::SandboxDesktopCapability);
        let both = vec![
            AgentCapabilityConfig::new("computer_use"),
            AgentCapabilityConfig::new("current_time"),
            AgentCapabilityConfig::new("sandbox_desktop"),
        ];
        let error = exclusive_capability_conflict(&both, &registry).expect("conflict");
        assert_eq!(
            error.message(),
            "Capabilities 'computer_use' and 'sandbox_desktop' cannot be enabled together: \
             each provides the computer tool; keep one"
        );
        assert!(exclusive_capability_conflict(&both[..2], &registry).is_none());
        assert!(exclusive_capability_conflict(&both[1..], &registry).is_none());
    }

    #[test]
    fn feature_gated_capability_requires_effective_flag() {
        let capabilities = vec![AgentCapabilityConfig::new("skills")];
        let error = validate_feature_gated_capability_refs(
            &crate::records::FeatureFlags::default(),
            &capabilities,
        )
        .unwrap_err();
        assert_eq!(error.message(), "Feature 'skills' is not enabled");

        let enabled = crate::records::FeatureFlags {
            skills: true,
            ..crate::records::FeatureFlags::default()
        };
        validate_feature_gated_capability_refs(&enabled, &capabilities).unwrap();
    }

    #[test]
    fn delegation_needs_no_feature_flag() {
        // Adding the capability to an agent is the opt-in.
        let capabilities = vec![
            AgentCapabilityConfig::new("spawn_agents"),
            AgentCapabilityConfig::new("threads"),
            AgentCapabilityConfig::new("coordinator"),
            AgentCapabilityConfig::new("a2a_agent_delegation"),
        ];
        validate_feature_gated_capability_refs(
            &crate::records::FeatureFlags::default(),
            &capabilities,
        )
        .unwrap();
    }

    #[test]
    fn an_agent_never_has_spawn_agents_and_threads() {
        let both = vec![
            AgentCapabilityConfig::new("spawn_agents"),
            AgentCapabilityConfig::new("threads"),
        ];
        assert!(delegation_conflict(&both).is_some());
        assert!(delegation_conflict(&both[..1]).is_none());
        assert!(delegation_conflict(&both[1..]).is_none());
        // Retired ids count after the rewrite: coordination absorbs hand-off.
        let legacy = vec![
            AgentCapabilityConfig::new("subagents"),
            AgentCapabilityConfig::new("coordination"),
        ];
        assert!(delegation_conflict(&legacy).is_none());
        // A retired spawn id beside Threads is dropped by the rewrite.
        let mixed = vec![
            AgentCapabilityConfig::new("subagents"),
            AgentCapabilityConfig::new("threads"),
        ];
        assert!(delegation_conflict(&mixed).is_none());
    }

    #[tokio::test]
    async fn invalid_capability_ids_fail_like_the_framework() {
        // One rule set (EVE-873): every ID the Framework's AgentBuilder
        // rejects must be rejected by the server write path with the same
        // neutral reason.
        let db = Arc::new(StorageBackend::test_database());
        for id in [
            "",
            "2fast",
            "has space",
            "vendor/custom",
            "__everruns_private",
        ] {
            let framework_reason = everruns_contracts::validate_capability_id(id)
                .unwrap_err()
                .reason();
            let err =
                validate_capability_refs(&db, DEFAULT_ORG_ID, &[AgentCapabilityConfig::new(id)])
                    .await
                    .unwrap_err();
            assert!(err.downcast_ref::<BadRequestError>().is_some(), "{id:?}");
            assert!(
                err.to_string().contains(&framework_reason),
                "{id:?}: server error {err} should carry framework reason {framework_reason:?}"
            );
        }
    }

    #[tokio::test]
    async fn non_object_capability_config_fails_like_the_framework() {
        let db = Arc::new(StorageBackend::test_database());
        for config in [
            serde_json::json!("string"),
            serde_json::json!(42),
            serde_json::json!([1, 2]),
        ] {
            let err = validate_capability_refs(
                &db,
                DEFAULT_ORG_ID,
                &[AgentCapabilityConfig::with_config("current_time", config)],
            )
            .await
            .unwrap_err();
            assert!(err.downcast_ref::<BadRequestError>().is_some());
            assert!(
                err.to_string()
                    .contains("capability config must be a JSON object"),
                "unexpected error: {err}"
            );
        }
    }

    #[tokio::test]
    async fn valid_builtin_capability_passes() {
        let db = Arc::new(StorageBackend::test_database());
        let caps = vec![AgentCapabilityConfig::new("current_time")];

        validate_capability_refs(&db, DEFAULT_ORG_ID, &caps)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn plain_declarative_name_normalizes_to_canonical_ref() {
        let db = Arc::new(StorageBackend::test_database());
        db.create_declarative_capability(
            DEFAULT_ORG_ID,
            CreateDeclarativeCapabilityRow {
                public_id: everruns_contracts::typed_id::DeclarativeCapabilityId::new().to_string(),
                name: "research_pack".to_string(),
                display_name: Some("Research Pack".to_string()),
                description: "Research defaults".to_string(),
                definition: serde_json::json!({
                    "name": "research_pack",
                    "display_name": "Research Pack",
                    "description": "Research defaults"
                }),
            },
        )
        .await
        .unwrap();

        let caps = normalize_capability_refs(
            &db,
            DEFAULT_ORG_ID,
            vec![AgentCapabilityConfig::new("research_pack")],
        )
        .await
        .unwrap();

        assert_eq!(caps[0].capability_id(), "declarative:research_pack");
        validate_capability_refs(&db, DEFAULT_ORG_ID, &caps)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn unknown_builtin_capability_rejected() {
        let db = Arc::new(StorageBackend::test_database());
        let caps = vec![AgentCapabilityConfig::new("nonexistent_capability")];

        let err = validate_capability_refs(&db, DEFAULT_ORG_ID, &caps)
            .await
            .unwrap_err();

        assert_eq!(err.to_string(), "Capability not found");
    }

    #[tokio::test]
    async fn invalid_builtin_capability_config_is_bad_request() {
        let db = Arc::new(StorageBackend::test_database());
        let caps = vec![AgentCapabilityConfig::with_config(
            "image_generation",
            serde_json::json!({ "partial_images": 4 }),
        )];

        let err = validate_capability_refs(&db, DEFAULT_ORG_ID, &caps)
            .await
            .unwrap_err();

        assert!(err.downcast_ref::<BadRequestError>().is_some());
        assert!(err.to_string().contains("Invalid capability config"));
    }

    async fn create_plugin(db: &StorageBackend, name: &str) -> String {
        let public_id = PluginInstallId::new().to_string();
        db.create_plugin_install(
            DEFAULT_ORG_ID,
            CreatePluginInstallRow {
                public_id: public_id.clone(),
                name: name.to_string(),
                marketplace_id: None,
                source: serde_json::json!({}),
                version: Some("1.0.0".to_string()),
                pinned_sha: None,
                manifest: serde_json::json!({"name": name}),
                definition: serde_json::json!({
                    "name": name,
                    "description": "Test plugin"
                }),
                warnings: serde_json::json!([]),
            },
        )
        .await
        .unwrap();
        plugin_capability_id(&public_id)
    }

    #[tokio::test]
    async fn active_plugin_install_ref_passes() {
        let db = Arc::new(StorageBackend::test_database());
        let capability_ref = create_plugin(&db, "resend").await;

        validate_capability_refs(
            &db,
            DEFAULT_ORG_ID,
            &[AgentCapabilityConfig::new(capability_ref)],
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn plugin_with_unresolved_authenticated_mcp_identity_is_rejected() {
        let db = Arc::new(StorageBackend::test_database());
        let capability_ref = create_plugin(&db, "legacy-oauth").await;
        let public_id = parse_plugin_capability_id(&capability_ref).unwrap();
        let plugin = db
            .get_plugin_install_by_public_id(DEFAULT_ORG_ID, public_id)
            .await
            .unwrap()
            .unwrap();
        let definition = serde_json::json!({
            "name": "legacy-oauth",
            "description": "Legacy OAuth plugin",
            "mcp_servers": {
                "remote": {
                    "url": "https://example.com/mcp",
                    "auth_mode": "oauth"
                }
            }
        });
        db.update_plugin_install(
            DEFAULT_ORG_ID,
            plugin.id,
            crate::storage::UpdatePluginInstall {
                definition: Some(definition.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let error = validate_capability_refs(
            &db,
            DEFAULT_ORG_ID,
            &[AgentCapabilityConfig::new(capability_ref.as_str())],
        )
        .await
        .unwrap_err();

        assert!(error.to_string().contains("needs an acting identity"));
        assert!(error.to_string().contains("remote"));
        assert_eq!(
            db.get_plugin_install(DEFAULT_ORG_ID, plugin.id)
                .await
                .unwrap()
                .unwrap()
                .definition,
            definition
        );
    }

    #[tokio::test]
    async fn plugin_name_is_not_a_capability_identity() {
        let db = Arc::new(StorageBackend::test_database());
        create_plugin(&db, "resend").await;

        let err = validate_capability_refs(
            &db,
            DEFAULT_ORG_ID,
            &[AgentCapabilityConfig::new("plugin:resend")],
        )
        .await
        .unwrap_err();

        assert!(err.to_string().contains("unavailable"));
    }

    #[tokio::test]
    async fn disabled_or_uninstalled_plugin_ref_is_actionable() {
        let db = Arc::new(StorageBackend::test_database());
        let capability_ref = create_plugin(&db, "resend").await;
        let public_id = parse_plugin_capability_id(&capability_ref).unwrap();
        let plugin = db
            .get_plugin_install_by_public_id(DEFAULT_ORG_ID, public_id)
            .await
            .unwrap()
            .unwrap();
        db.delete_plugin_install(DEFAULT_ORG_ID, plugin.id)
            .await
            .unwrap();

        let err = validate_capability_refs(
            &db,
            DEFAULT_ORG_ID,
            &[AgentCapabilityConfig::new(capability_ref.as_str())],
        )
        .await
        .unwrap_err();

        assert!(err.to_string().contains(&capability_ref));
        assert!(err.to_string().contains("reinstall"));
    }

    #[tokio::test]
    async fn valid_mcp_ref_passes() {
        let db = Arc::new(StorageBackend::test_database());
        let server = db
            .create_mcp_server(
                DEFAULT_ORG_ID,
                CreateMcpServerRow {
                    name: "test-server".to_string(),
                    description: None,
                    url: "http://localhost:3000".to_string(),
                    transport_type: "http".to_string(),
                    api_key_encrypted: None,
                    headers: None,
                    settings: None,
                },
            )
            .await
            .unwrap();
        let cap_id = format!("mcp:{}", server.id.uuid());
        let caps = vec![AgentCapabilityConfig::new(cap_id)];

        validate_capability_refs(&db, DEFAULT_ORG_ID, &caps)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn nonexistent_mcp_ref_rejected() {
        let db = Arc::new(StorageBackend::test_database());
        let cap_id = format!("mcp:{}", Uuid::new_v4());
        let caps = vec![AgentCapabilityConfig::new(cap_id)];

        let err = validate_capability_refs(&db, DEFAULT_ORG_ID, &caps)
            .await
            .unwrap_err();

        assert_eq!(err.to_string(), "MCP server not found");
    }

    #[tokio::test]
    async fn invalid_mcp_uuid_rejected() {
        let db = Arc::new(StorageBackend::test_database());
        let caps = vec![AgentCapabilityConfig::new("mcp:not-a-uuid")];

        let err = validate_capability_refs(&db, DEFAULT_ORG_ID, &caps)
            .await
            .unwrap_err();

        assert!(
            err.to_string().contains("Invalid MCP capability reference"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn valid_skill_ref_passes() {
        let db = Arc::new(StorageBackend::test_database());
        let skill = db
            .create_skill(
                DEFAULT_ORG_ID,
                CreateSkillRow {
                    public_id: format!("skill_{}", Uuid::new_v4().simple()),
                    name: "test-skill".to_string(),
                    description: "A test skill".to_string(),
                    license: None,
                    compatibility: None,
                    metadata: serde_json::json!({}),
                    allowed_tools: None,
                    instructions: "Test instructions".to_string(),
                    source_type: "markdown".to_string(),
                    archive_data: None,
                    version: "1.0.0".to_string(),
                },
            )
            .await
            .unwrap();
        let cap_id = format!("skill:{}", skill.id.uuid());
        let caps = vec![AgentCapabilityConfig::new(cap_id)];

        validate_capability_refs(&db, DEFAULT_ORG_ID, &caps)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn nonexistent_skill_ref_rejected() {
        let db = Arc::new(StorageBackend::test_database());
        let cap_id = format!("skill:{}", Uuid::new_v4());
        let caps = vec![AgentCapabilityConfig::new(cap_id)];

        let err = validate_capability_refs(&db, DEFAULT_ORG_ID, &caps)
            .await
            .unwrap_err();

        assert_eq!(err.to_string(), "Skill not found");
    }

    #[tokio::test]
    async fn invalid_skill_uuid_rejected() {
        let db = Arc::new(StorageBackend::test_database());
        let caps = vec![AgentCapabilityConfig::new("skill:not-a-uuid")];

        let err = validate_capability_refs(&db, DEFAULT_ORG_ID, &caps)
            .await
            .unwrap_err();

        assert!(
            err.to_string()
                .contains("Invalid skill capability reference"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn mcp_ref_from_other_org_rejected() {
        let db = Arc::new(StorageBackend::test_database());
        let other_org_id = db
            .create_organization(crate::storage::CreateOrganizationRow {
                public_id: format!("org_{}", uuid::Uuid::now_v7().simple()),
                name: "Org 2".to_string(),
                created_by: None,
            })
            .await
            .unwrap()
            .org_id;

        let server = db
            .create_mcp_server(
                other_org_id,
                CreateMcpServerRow {
                    name: "other-server".to_string(),
                    description: None,
                    url: "http://localhost:3000".to_string(),
                    transport_type: "http".to_string(),
                    api_key_encrypted: None,
                    headers: None,
                    settings: None,
                },
            )
            .await
            .unwrap();

        let cap_id = format!("mcp:{}", server.id.uuid());
        let caps = vec![AgentCapabilityConfig::new(cap_id)];

        let err = validate_capability_refs(&db, DEFAULT_ORG_ID, &caps)
            .await
            .unwrap_err();

        assert_eq!(err.to_string(), "MCP server not found");
    }
}
