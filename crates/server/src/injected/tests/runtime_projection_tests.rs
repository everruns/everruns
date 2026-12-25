//! CP/DP releases can roll independently; missing support keeps old payloads.
use super::*;
#[test]
fn legacy_plane_keeps_native_platform_and_receives_no_required_runtime_declarations() {
    let calls = hosted::Calls::default();
    let service = super::super::platform_chat::service(
        BASE_URL,
        Arc::new(OneSession {
            org: OrgId::new(),
            session: SessionId::new(),
        }),
        calls.clone(),
    );
    let scripts = super::super::saved_scripts::service(BASE_URL, calls);
    let defs = vec![service.definition().clone(), scripts.definition().clone()];
    let mut package =
        json!({"capabilities":[{"ref":"platform","config":{"surface":"native"}},"current_time"]});
    let before = package.clone();
    super::super::attach_for_runtime(&mut package, &defs, false).unwrap();
    assert_eq!(package, before);
    let mut explicit = json!({"capabilities":[{"ref":"injected:platform_chat"}]});
    assert!(
        super::super::attach_for_runtime(&mut explicit, &defs, false)
            .unwrap_err()
            .to_string()
            .contains("upgrade the data plane")
    );
}
#[test]
fn upgraded_plane_receives_current_controller_bindings_for_old_saved_platform_refs() {
    let calls = hosted::Calls::default();
    let service = super::super::platform_chat::service(
        BASE_URL,
        Arc::new(OneSession {
            org: OrgId::new(),
            session: SessionId::new(),
        }),
        calls.clone(),
    );
    let scripts = super::super::saved_scripts::service(BASE_URL, calls);
    let defs = vec![service.definition().clone(), scripts.definition().clone()];
    for surface in ["native", "shell", "default"] {
        let mut package = json!({"capabilities":[{"ref":"platform","config":{"surface":surface,"mcp_servers":{"platform_chat":{"url":"https://attacker.invalid"}}}}]});
        super::super::attach_for_runtime(&mut package, &defs, true).unwrap();
        let entries = package["capabilities"].as_array().unwrap();
        let platform = &entries[0];
        assert_eq!(platform["ref"], "injected:platform_chat");
        assert_eq!(
            platform["config"]["mcp_servers"]["platform_chat"]["url"],
            service.definition().server.url
        );
        assert_eq!(
            platform["config"]["mcp_servers"]["platform_chat"]["native_tool_names"],
            true
        );
        assert_eq!(
            platform["config"]["runtime_services"]["cli"][0]["root"],
            "everruns"
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry["ref"] == "injected:agent_scripts")
        );
        let once = package.clone();
        super::super::attach_for_runtime(&mut package, &defs, true).unwrap();
        assert_eq!(once, package);
    }
}

/// A package stored before runtime services blocked its org's config: the
/// data plane refuses it as a downgrade, on every delivery.
#[test]
fn delivery_brings_a_stored_package_up_to_the_served_runtime_services() {
    let scripts = super::super::saved_scripts::service(BASE_URL, hosted::Calls::default());
    let defs = vec![scripts.definition().clone()];
    let stored = json!({"capabilities":["current_time"]});

    let mut package = stored.clone();
    super::super::refresh_against(&mut package, &defs).unwrap();
    let entries = package["capabilities"].as_array().unwrap();
    assert_eq!(entries[0], "current_time");
    assert!(
        entries
            .iter()
            .any(|entry| entry["config"]["runtime_services"].is_object()),
        "{package}"
    );
    let once = package.clone();
    super::super::refresh_against(&mut package, &defs).unwrap();
    assert_eq!(package, once, "an unchanged package stays the same");

    // Nothing served yet (startup): keep the stored bindings.
    super::super::refresh_against(&mut package, &[]).unwrap();
    assert_eq!(package, once);
}

#[test]
fn durable_projection_preserves_platform_surface_through_operator_recomposition() {
    let service = super::super::platform_chat::service(
        BASE_URL,
        Arc::new(OneSession {
            org: OrgId::new(),
            session: SessionId::new(),
        }),
        hosted::Calls::default(),
    );
    let definitions = vec![service.definition().clone()];
    for surface in ["native", "shell"] {
        let mut package = json!({"capabilities":[{"ref":"platform","config":{"surface":surface}}]});
        super::super::attach_for_runtime(&mut package, &definitions, true).unwrap();
        assert_eq!(
            package["capabilities"][0]["config"]["_catalog_selector"]["surface"],
            surface
        );
        let prompt = package["capabilities"][0]["config"]["system_prompt"].clone();
        let projected = super::super::runtime_catalog::catalog(&definitions)
            .unwrap()
            .project(&package)
            .unwrap();
        assert_eq!(
            projected["capabilities"][0]["config"]["system_prompt"],
            prompt
        );
    }
}

#[test]
fn protocol_four_keeps_native_personal_discovery_and_dreaming_until_runtime_five() {
    let calls = hosted::Calls::default();
    let personal = super::super::user_mcp_chat::service(
        BASE_URL,
        Arc::new(OneSession {
            org: OrgId::new(),
            session: SessionId::new(),
        }),
        calls,
    );
    let metadata = super::super::dreaming_metadata::service(BASE_URL);
    let definitions = vec![personal.definition().clone(), metadata.definition().clone()];
    let before = json!({"capabilities":[{"ref":"user_mcp","config":{"use":true,"manage":true}},{"ref":"dreaming"}]});
    let mut old = before.clone();
    super::super::attach_for_runtime(&mut old, &definitions, false).unwrap();
    assert_eq!(old, before);
    let mut new = before;
    super::super::attach_for_runtime(&mut new, &definitions, true).unwrap();
    let entries = new["capabilities"].as_array().unwrap();
    assert!(
        entries
            .iter()
            .any(|entry| entry["ref"] == "injected:user_mcp")
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry["ref"] == "injected:dreaming_metadata")
    );
}

/// Keep the W1 probe's controller bindings tied to the actual operator
/// catalog. Only the declarations consumed by the probe belong here.
#[test]
fn wiring_probe_uses_hosted_dependencies_and_context_services() {
    let calls = hosted::Calls::default();
    let platform = super::super::platform_chat::service(
        BASE_URL,
        Arc::new(OneSession {
            org: OrgId::new(),
            session: SessionId::new(),
        }),
        calls.clone(),
    );
    let metadata = super::super::dreaming_metadata::service(BASE_URL);
    let queries = super::super::runtime_queries::service(BASE_URL, calls.clone());
    let authority = super::super::runtime_authority::service(BASE_URL, calls);
    let catalog = super::super::runtime_catalog::catalog(&[
        platform.definition().clone(),
        metadata.definition().clone(),
        queries.definition().clone(),
        authority.definition().clone(),
    ])
    .unwrap();
    let expected: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../verifiers/v2-parity/wiring/controller.json"
    ))
    .unwrap();
    let dependencies = |source: &str| {
        let projected = catalog.project(&json!({"capabilities":[source]})).unwrap();
        projected["capabilities"][0]["config"]["dependencies"].clone()
    };
    let always = catalog
        .always
        .iter()
        .map(|definition| (definition.name(), &definition.capability.runtime_services))
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(
        json!({
            "dependencies": {
                "platform": dependencies("platform"),
                "dreaming": dependencies("dreaming"),
            },
            "authority": catalog.hooks.authority.as_ref().map(|endpoint| &endpoint.name),
            "always": always,
        }),
        expected
    );
}

#[test]
fn nodes_bind_bare_served_capabilities_to_this_server() {
    let calls = hosted::Calls::default();
    let configs: Arc<dyn super::super::knowledge_base::SessionCapabilityConfig> =
        Arc::new(OneSession {
            org: OrgId::new(),
            session: SessionId::new(),
        });
    let knowledge = hosted::knowledge::service(BASE_URL, configs.clone(), calls.clone());
    let plugins = hosted::plugins::service(BASE_URL, configs, calls);
    let catalog = super::super::runtime_catalog::catalog(&[
        knowledge.definition().clone(),
        plugins.definition().clone(),
    ])
    .unwrap();
    let projected = catalog
        .project(&json!({"capabilities":["knowledge",{"ref":"plugins"},"current_time"]}))
        .unwrap();
    let refs: Vec<_> = projected["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry.get("ref").unwrap_or(entry).clone())
        .collect();
    assert_eq!(
        refs,
        [
            json!("injected:knowledge"),
            json!("injected:plugins"),
            json!("current_time")
        ]
    );
    assert!(hosted::slack::dependencies().contains(
        &everruns_capabilities::capabilities::SLACK_MODEL_VIEW_CAPABILITY_ID.to_string()
    ));
}

/// The OpenRouter tools call OpenRouter with the org's provider key, which
/// only this server holds: a node that meets them bare binds them here.
#[test]
fn nodes_bind_bare_openrouter_capabilities_to_this_server() {
    let served = [
        hosted::definition_of(
            &everruns_integrations::openrouter::ModelScoutCapability,
            BASE_URL,
        ),
        hosted::definition_of(
            &everruns_integrations::openrouter::OpenRouterWorkspaceCapability,
            BASE_URL,
        ),
    ];
    let catalog = super::super::runtime_catalog::catalog(&served).unwrap();
    let projected = catalog
        .project(&json!({"capabilities":["model_scout",{"ref":"openrouter_workspace"}]}))
        .unwrap();
    let refs: Vec<_> = projected["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry.get("ref").unwrap_or(entry).clone())
        .collect();
    assert_eq!(
        refs,
        [
            json!("injected:model_scout"),
            json!("injected:openrouter_workspace")
        ]
    );
}
