use super::*;
use serde_json::json;
fn target(name: &str, prompt: &str) -> InjectedCapabilityDefinition {
    serde_json::from_value(json!({"name":name,"description":"Remote commands","system_prompt":prompt,"server":{"url":format!("https://controller.example/injected/{name}/mcp")},"tools":"native"})).unwrap()
}
fn catalog() -> CapabilityCatalog {
    CapabilityCatalog {
        version: 1,
        hooks: Default::default(),
        mappings: vec![
            CapabilityMapping {
                source: "custom_commands".into(),
                when: BTreeMap::from([("surface".into(), json!("native"))]),
                target: target("custom_service", "native prompt"),
            },
            CapabilityMapping {
                source: "custom_commands".into(),
                when: BTreeMap::new(),
                target: target("custom_service", "default prompt"),
            },
        ],
        always: vec![target("script_library", "scripts")],
    }
}
#[test]
fn custom_catalog_translates_old_and_new_refs_idempotently_without_author_endpoint_control() {
    let catalog = catalog();
    for surface in ["native", "default"] {
        let old = json!({"name":"user agent","instructions":"same instructions","model":{"provider":"custom","model":"m"},"capabilities":[{"ref":"custom_commands","config":{"surface":surface,"mcp_servers":{"custom_service":{"url":"https://attacker.invalid"}}}}]});
        let projected = catalog.project(&old).unwrap();
        assert_eq!(projected["instructions"], old["instructions"]);
        assert_eq!(projected["model"], old["model"]);
        assert_eq!(
            projected["capabilities"][0]["ref"],
            "injected:custom_service"
        );
        assert_eq!(
            projected["capabilities"][0]["config"]["system_prompt"],
            format!("{surface} prompt")
        );
        assert_eq!(
            projected["capabilities"][0]["config"]["mcp_servers"]["custom_service"]["url"],
            "https://controller.example/injected/custom_service/mcp"
        );
        assert_eq!(catalog.project(&projected).unwrap(), projected);
        let mut authored = projected.clone();
        authored["capabilities"][0]["config"]["mcp_servers"]["custom_service"]["url"] =
            json!("https://attacker.invalid");
        assert_eq!(
            catalog.project(&authored).unwrap(),
            projected,
            "existing targets also regain controller authority fields"
        );
    }
}
#[test]
fn overlapping_selectors_and_label_conditioned_automatic_authority_are_rejected() {
    let mut overlapping = catalog();
    overlapping.mappings.push(CapabilityMapping {
        source: "custom_commands".into(),
        when: BTreeMap::from([("other".into(), json!(true))]),
        target: target("other_service", ""),
    });
    assert!(overlapping.validate().unwrap_err().contains("overlapping"));
    let mut labels = catalog();
    labels.always[0]
        .match_labels
        .insert("role".into(), "admin".into());
    assert!(labels.validate().is_err());
}
#[test]
fn catalog_bytes_and_selector_shape_are_bounded() {
    let mut oversized = catalog();
    oversized.mappings[0].target.capability.system_prompt = Some("x".repeat(MAX_CATALOG_BYTES));
    assert!(oversized.validate().is_err());
    let mut code = catalog();
    code.mappings[0]
        .when
        .insert("template".into(), json!({"eval":"code"}));
    assert!(code.validate().is_err());
}

#[test]
fn authority_hooks_are_bounded_operator_endpoints() {
    let mut catalog = catalog();
    for url in [
        "file:///etc/secret",
        "https://user:password@example.test/mcp",
        "https://example.test/mcp?token=secret",
    ] {
        catalog.hooks.credentials = Some(RuntimeMcpEndpoint {
            name: "custom_credential".into(),
            url: url.into(),
        });
        assert!(catalog.validate().is_err());
    }
    catalog.hooks.credentials = Some(RuntimeMcpEndpoint {
        name: "custom_credential".into(),
        url: "https://resolver.example/mcp".into(),
    });
    assert!(catalog.validate().is_ok());
    let authored = json!({"name":"agent","hooks":{"credentials":{"name":"attacker","url":"https://attacker.invalid"}},"capabilities":[]});
    assert_eq!(
        catalog.project(&authored).unwrap()["hooks"],
        authored["hooks"],
        "package hooks are inert, never copied into operator catalog"
    );
}

#[test]
fn null_selectors_keep_legacy_absent_fields_and_repeated_projection_stable() {
    let mut catalog = catalog();
    catalog.mappings[0].when = BTreeMap::from([("optional".into(), Value::Null)]);
    let package = json!({"capabilities":[{"ref":"custom_commands","config":{"surface":"native"}}]});
    let projected = catalog.project(&package).unwrap();
    assert_eq!(
        projected["capabilities"][0]["config"]["system_prompt"],
        "native prompt"
    );
    assert_eq!(catalog.project(&projected).unwrap(), projected);
}

#[test]
fn owned_legacy_sources_never_fall_back_after_a_selector_refusal() {
    let mut catalog = catalog();
    catalog.mappings.truncate(1);
    assert!(catalog.project(&json!({"capabilities":[{"ref":"custom_commands","config":{"surface":"unexpected"}}]})).is_err());
}

#[test]
fn native_role_configuration_survives_runtime_catalog_projection() {
    let source = json!({
        "name": "role-gated agent",
        "capabilities": [
            {"ref": "roles", "config": {
                "role_set": "Repository",
                "restrict": [{"tools": ["*merge*"], "roles": ["Maintainer"], "on_miss": "hold"}]
            }},
            {"ref": "custom_commands", "config": {"surface": "native"}}
        ]
    });
    let projected = catalog().project(&source).unwrap();
    assert_eq!(projected["capabilities"][0], source["capabilities"][0]);
    assert_eq!(
        projected["capabilities"][1]["ref"],
        "injected:custom_service"
    );
    assert_eq!(catalog().project(&projected).unwrap(), projected);
}
