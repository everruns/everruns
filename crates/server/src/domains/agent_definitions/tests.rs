use super::*;
use everruns_contracts::runtime::capability_types::AgentCapabilityConfig;

fn layers(agent: bool) -> PlatformLayers {
    let mut harness = HarnessDefinition::new("generic", "Base rules.");
    harness.capabilities = vec![AgentCapabilityConfig::new("current_time")];
    PlatformLayers {
        harness,
        agent: agent.then(|| {
            let mut agent = AgentDefinition::new(AgentId::new(), "support", "Help customers.");
            agent.capabilities = vec![AgentCapabilityConfig::new("web_fetch")];
            agent
        }),
        sandbox_policy: None,
        model: Some(everruns_contracts::ModelSpec::on("OpenRouter", "muse-1.3-contributor").into()),
        session: None,
    }
}

/// The harness chain merges under the agent, the model is a name, and no
/// stored id survives.
#[test]
fn an_agent_compiles_with_its_harness_and_without_ids() {
    let layers = layers(true);
    let declaration = compile(&layers).unwrap();
    let package = declaration.package().unwrap();
    let manifest = package.manifest();
    assert_eq!(manifest.name, "support");
    assert_eq!(manifest.instructions, "Base rules.\n\nHelp customers.");
    let capabilities: Vec<_> = manifest.capabilities.iter().map(|c| c.id()).collect();
    assert_eq!(capabilities, ["current_time", "web_fetch"]);
    let model = manifest.model.as_ref().unwrap();
    assert_eq!(model.spec.provider.as_str(), "openrouter");
    assert_eq!(model.spec.model, "muse-1.3-contributor");
    let text = serde_json::to_string(&declaration).unwrap();
    let agent_id = layers.agent.as_ref().unwrap().id.to_string();
    assert!(!text.contains(&agent_id), "{text}");
}

/// A harness-only session compiles under the harness's name.
#[test]
fn a_harness_only_session_compiles() {
    let declaration = compile(&layers(false)).unwrap();
    let package = declaration.package().unwrap();
    assert_eq!(package.manifest().name, "generic");
    assert_eq!(package.manifest().instructions, "Base rules.");
}

/// A session with no agent on a harness with no prompt compiles with no
/// instructions, and runs as it does on the platform's workers: a v2 org
/// refused it ("instructions: required") and so refused the session.
#[test]
fn a_harness_only_session_without_a_prompt_compiles() {
    let mut layers = layers(false);
    layers.harness.system_prompt = None;
    let declaration = compile(&layers).unwrap();
    let package = declaration.package().unwrap();
    assert_eq!(package.manifest().name, "generic");
    assert_eq!(package.manifest().instructions, "");
}

/// An imported or uploaded package still needs instructions: only the
/// platform's own compiled declarations may go without.
#[test]
fn an_imported_package_without_instructions_is_still_refused() {
    let error = everruns_core::agent_package::AgentPackage::parse(
        r#"{"schema_version":1,"name":"empty","instructions":""}"#,
        everruns_core::agent_package::Format::Json,
    )
    .and_then(|package| package.files())
    .unwrap_err();
    assert!(error.to_string().contains("instructions"), "{error}");
}

/// Equal layers compile to equal declarations, and any edit changes it:
/// what the publisher hashes to skip no-ops.
#[test]
fn compilation_is_deterministic() {
    let first = compile(&layers(true)).unwrap();
    assert_eq!(first, compile(&layers(true)).unwrap());
    let mut edited = layers(true);
    edited.harness.system_prompt = Some("Other rules.".into());
    assert_ne!(first, compile(&edited).unwrap());
}

/// Files stored with another encoding name compile as text, as the platform
/// always wrote them; base64 stays base64. Prod held `utf-8` on an agent,
/// and its sessions could not move to a data plane.
#[test]
fn files_with_another_encoding_name_compile_as_text() {
    use everruns_core::InitialFile;
    let file = |path: &str, content: &str, encoding: &str| InitialFile {
        path: path.into(),
        content: content.into(),
        encoding: encoding.into(),
        is_readonly: false,
    };
    let mut layers = layers(true);
    layers.agent.as_mut().unwrap().initial_files = vec![
        file("/notes.md", "hello", "utf-8"),
        file("/blob.bin", "aGk=", "base64"),
    ];
    let declaration = compile(&layers).unwrap();
    let package = declaration.package().unwrap();
    let files = &package.manifest().initial_files;
    let encodings: Vec<_> = files
        .iter()
        .map(|file| match file {
            everruns_core::agent_package::File::Inline(file) => {
                (file.path.as_str(), file.encoding.as_str())
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(encodings, [("notes.md", "text"), ("blob.bin", "base64")]);
}

/// Free-text platform names become package names; the original is shown.
#[test]
fn platform_names_become_package_names() {
    assert_eq!(package_name("Support Bot (EU)"), "support-bot-eu");
    assert_eq!(package_name("  --  "), "agent");
    assert_eq!(package_name("Ünïcode Agent 2"), "n-code-agent-2");
    assert_eq!(package_name(&"a".repeat(300)).len(), 255);
    let mut named = layers(true);
    named.agent.as_mut().unwrap().name = "Support Bot".into();
    let manifest = compile(&named)
        .unwrap()
        .package()
        .unwrap()
        .manifest()
        .clone();
    assert_eq!(manifest.name, "support-bot");
    assert_eq!(manifest.display_name.as_deref(), Some("Support Bot"));
}

/// A session's own settings fold over its agent as one more layer, with a
/// platform turn's rules: its prompt follows the agent's, its tools and
/// capabilities add to the agent's, its iteration controls win, and its
/// network access narrows the agent's (data plane v2 parity gap 4).
#[test]
fn a_session_layer_folds_over_its_agent() {
    use everruns_contracts::tool_types::{ClientSideTool, ToolDefinition};
    let mut agent = layers(true);
    agent.agent.as_mut().unwrap().network_access =
        Some(everruns_core::network_access::NetworkAccessList::allow_only(["*.example.com"]));
    let shared = compile(&agent).unwrap();
    let mut session = agent;
    session.session = Some(AgentConfigOverlay {
        system_prompt: Some("Answer in French.".into()),
        capabilities: vec![AgentCapabilityConfig::new("session_sql_database")],
        tools: vec![ToolDefinition::ClientSide(ClientSideTool::new(
            "pick_date",
            "Ask the person for a date.",
            serde_json::json!({ "type": "object" }),
        ))],
        network_access: Some(
            everruns_core::network_access::NetworkAccessList::allow_only([
                "api.example.com",
                "outside.net",
            ]),
        ),
        max_iterations: Some(3),
        parallel_tool_calls: Some(false),
        ..Default::default()
    });
    let declaration = compile(&session).unwrap();
    assert_ne!(declaration, shared);
    let package = declaration.package().unwrap();
    let manifest = package.manifest();
    assert_eq!(
        manifest.instructions,
        "Base rules.\n\nHelp customers.\n\nAnswer in French."
    );
    let capabilities: Vec<_> = manifest.capabilities.iter().map(|c| c.id()).collect();
    assert_eq!(
        capabilities,
        ["current_time", "web_fetch", "session_sql_database"]
    );
    assert_eq!(manifest.tools.len(), 1);
    assert_eq!(manifest.max_iterations, Some(3));
    assert_eq!(manifest.parallel_tool_calls, Some(false));
    let access = manifest.network_access.as_ref().unwrap();
    assert!(access.is_url_allowed("https://api.example.com"));
    assert!(!access.is_url_allowed("https://outside.net"));
}

#[test]
fn reasoning_defaults_survive_compilation_and_change_the_definition_revision() {
    use everruns_contracts::{ModelRequestDefaults, ReasoningEffort};
    let mut selected = layers(true);
    let original = compile(&selected).unwrap();
    selected.model.as_mut().unwrap().request_defaults =
        ModelRequestDefaults::default().with_reasoning_effort(ReasoningEffort::Low);
    let tuned = compile(&selected).unwrap();
    assert_ne!(original, tuned);
    assert_eq!(
        tuned
            .package()
            .unwrap()
            .manifest()
            .model
            .as_ref()
            .unwrap()
            .request_defaults
            .reasoning_effort,
        Some(ReasoningEffort::Low)
    );
}

/// An org MCP server the agent picked by id compiles as its catalog preset,
/// so the agent reaches the data plane; an id the org no longer has is left
/// out (org 3's coding agent never compiled on v2, 2026-12-03).
#[tokio::test]
async fn an_installed_mcp_server_compiles_as_its_catalog_preset() {
    let db = StorageBackend::test_database();
    let org = everruns_core::DEFAULT_ORG_ID;
    let github = db
        .create_mcp_server(
            org,
            crate::storage::CreateMcpServerRow {
                name: "github".into(),
                description: None,
                url: "https://api.githubcopilot.com/mcp/".into(),
                transport_type: "http".into(),
                api_key_encrypted: None,
                headers: None,
                settings: None,
            },
        )
        .await
        .unwrap();
    let mut layers = layers(true);
    let agent = layers.agent.as_mut().unwrap();
    agent.capabilities.push(AgentCapabilityConfig::new(
        everruns_core::mcp::mcp_capability_id(github.id.uuid()),
    ));
    agent.capabilities.push(AgentCapabilityConfig::new(
        everruns_core::mcp::mcp_capability_id(uuid::Uuid::now_v7()),
    ));
    // The installed ids are what the package refuses.
    assert!(compile(&layers).is_err());

    installed_mcp_as_presets(&db, org, layers.agent.as_mut().unwrap())
        .await
        .unwrap();
    let agent = layers.agent.as_ref().unwrap();
    let ids: Vec<_> = agent
        .capabilities
        .iter()
        .map(|c| c.capability_id().to_owned())
        .collect();
    assert_eq!(ids, vec!["web_fetch".to_owned()]);
    assert_eq!(agent.mcp_servers.len(), 1);
    assert_eq!(
        agent.mcp_servers["github"]
            .preset
            .as_ref()
            .map(ToString::to_string),
        Some("catalog:github".to_owned())
    );
    compile(&layers).unwrap();
}

/// A plugin goes along with its definition, its MCP servers as the agent's
/// own. A bare ref (the install is gone), one the conversation turned off and
/// one that needs what the agent lacks stay behind, servers included.
#[test]
fn a_plugin_compiles_with_its_definition() {
    let mut layers = layers(true);
    let definition = |server: &str, needs: &str| {
        json!({
            "name": "pages",
            "description": "Publish pages.",
            "system_prompt": "Publish long answers.",
            "environment": needs,
            "mcp_servers": { server: {
                "type": "http",
                "url": format!("https://{server}.example/mcp"),
                "actsAs": "user",
                "auth_mode": "oauth",
                "oauth_provider_id": "mcp_oauth_pages",
                "headers": { "Authorization": "Bearer pages-key" },
            } },
        })
    };
    let agent = layers.agent.as_mut().unwrap();
    for (id, config) in [
        ("plugin:plugin_a", definition("pages", "conversation")),
        ("plugin:plugin_off", definition("off", "conversation")),
        ("plugin:plugin_big", definition("big", "sandbox")),
        ("plugin:plugin_gone", json!({})),
    ] {
        agent
            .capabilities
            .push(AgentCapabilityConfig::with_config(id, config));
    }
    layers.session = Some(AgentConfigOverlay {
        capabilities: vec![AgentCapabilityConfig::with_config(
            "plugin:plugin_off",
            json!({ "enabled": false }),
        )],
        ..Default::default()
    });
    let declaration = compile(&layers).unwrap();
    let package = declaration.package().unwrap();
    let manifest = package.manifest();
    let plugins: Vec<_> = manifest
        .capabilities
        .iter()
        .filter(|c| c.id().starts_with("plugin:"))
        .collect();
    assert_eq!(plugins.len(), 1, "{plugins:?}");
    assert_eq!(plugins[0].id(), "plugin:plugin_a");
    let config = plugins[0].config_value();
    assert_eq!(config["system_prompt"], "Publish long answers.");
    assert!(config["mcp_servers"].is_null(), "{config}");
    let servers: Vec<_> = manifest.mcp_servers.keys().collect();
    assert_eq!(servers, ["pages"]);
    // Its sign-in stays with the layers, where the data plane's copy finds it.
    assert_eq!(manifest.mcp_servers["pages"].oauth_provider_id, None);
    let written = mcp_servers(&layers);
    assert_eq!(
        written["pages"].oauth_provider_id.as_deref(),
        Some("mcp_oauth_pages")
    );
    let text = serde_json::to_string(&declaration).unwrap();
    assert!(!text.contains("pages-key"), "{text}");
}
