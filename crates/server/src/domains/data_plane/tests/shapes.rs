//! v2 parity S1: every session and agent shape production holds compiles
//! for data plane v2, through the path a real create takes
//! (`sessions::created`: resolve, compile, MCP layers, sandbox strip,
//! injected servers), on a real database against the stub data plane.
//!
//! Decisions:
//! - The shapes come from `verifiers/v2-parity/shapes/fixtures.json`, names
//!   only (this repository is public, production data never leaves
//!   production). Each is built here the way the console or API makes it.
//! - A shape compiles when the create is taken, the declaration packages,
//!   and what made the shape is still in it (its capability, its model, its
//!   server): a declaration that quietly lost it is the bug class S1 exists
//!   for, so it is recorded as an outcome of its own, not as compiling.
//! - A session with settings of its own carries an inline declaration; one
//!   without runs its agent as pushed in the org's config, and that pushed
//!   package is what is judged and recorded.
//! - Results, with each compiled declaration (ids replaced by `<id>`), go to
//!   `shapes/v2.json`, checked like the wiring manifests: the test fails
//!   when the file is stale (printing the expected file, for a box that
//!   cannot build the server's tests); `UPDATE_SHAPES=1` rewrites it, and
//!   the test always runs. agentd-testkit's `tests/shapes.rs` runs those
//!   declarations on agentd (S2).

use std::collections::BTreeMap;

use everruns_contracts::runtime::config_layer::AgentConfigOverlay;
use everruns_contracts::typed_id::{AgentId, HarnessId, ModelId, VirtualUserId};

use super::*;

const FIXTURES: &str = include_str!("../../../../../../verifiers/v2-parity/shapes/fixtures.json");

fn results_path() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../verifiers/v2-parity/shapes/v2.json")
}

/// The smallest valid config of a capability with required settings (as
/// the wiring manifests use).
fn config_for(id: &str) -> Value {
    match id {
        "dreaming" => json!({
            "destinations": [{ "mount": "/memory/user", "path": "/notes.md" }]
        }),
        "roles" => json!({ "role_set": "Maintainers" }),
        _ => json!({}),
    }
}

struct Built {
    harness: HarnessId,
    agent: Option<AgentId>,
    session: crate::storage::CreateSessionRow,
    layer: Option<AgentConfigOverlay>,
    /// What must still be in the declaration, and how to see it.
    expect: Expect,
}

enum Expect {
    Nothing,
    Capability(String),
    Tool(&'static str),
    Server(&'static str),
    Model(&'static str),
    Instructions(&'static str),
    Explicit,
    MaxIterations(usize),
}

async fn agent(
    cp: &ControlPlane,
    harness: HarnessId,
    name: &str,
    tools: Value,
    mcp_servers: Value,
) -> AgentId {
    let id = AgentId::new();
    cp.db
        .create_agent_with_id(
            ORG,
            id,
            crate::storage::CreateAgentRow {
                completion_check: Default::default(),
                localizations: Default::default(),
                public_id: id.to_string(),
                name: format!("shape-{name}"),
                display_name: None,
                description: None,
                intro_markdown: None,
                short_description: None,
                starters: json!([]),
                system_prompt: "Help.".into(),
                default_model_id: None,
                harness_id: harness,
                tags: vec![],
                initial_files: json!([]),
                tools,
                mcp_servers,
                network_access: None,
                max_iterations: None,
                parallel_tool_calls: None,
                max_output_tokens: None,
                communication: Default::default(),
                environments: None,
                is_built_in: false,
            },
        )
        .await
        .unwrap()
        .unwrap();
    id
}

/// A catalog server the org's agents may `use`, and the agent's own
/// identity to act as.
async fn catalog_server(cp: &ControlPlane, agent: AgentId) -> String {
    let name = "crm".to_owned();
    cp.db
        .create_mcp_server_with_id(
            ORG,
            uuid::Uuid::now_v7(),
            crate::storage::CreateMcpServerRow {
                name: name.clone(),
                description: None,
                url: "https://crm.example/mcp".into(),
                transport_type: "http".into(),
                api_key_encrypted: None,
                headers: None,
                settings: Some(json!({
                    "auth_mode": "o_auth",
                    "oauth": { "token_endpoint": "https://crm.example/token", "client_id": "c" },
                })),
            },
        )
        .await
        .unwrap();
    let identity = VirtualUserId::from_uuid(uuid::Uuid::now_v7());
    cp.db
        .create_virtual_user(crate::storage::CreateVirtualUserRow {
            org_id: ORG,
            id: identity,
            usage: "service".into(),
            name: "Agent identity".into(),
            description: None,
            avatar_url: None,
            locale: None,
            timezone: None,
        })
        .await
        .unwrap();
    cp.db
        .set_virtual_user_id(ORG, agent, identity)
        .await
        .unwrap();
    name
}

fn request(body: Value) -> Option<AgentConfigOverlay> {
    let request: crate::domains::sessions::types::CreateSessionRequest =
        serde_json::from_value(body).unwrap();
    sessions::session_layer(&request)
}

async fn build(cp: &ControlPlane, shape: &str, model: ModelId) -> Built {
    let harness = harness(&cp.db, ORG).await;
    let mut session = crate::storage::test_database::test_session_row(ORG);
    session.harness_id = Some(harness);
    let built = |agent, layer, expect| Built {
        harness,
        agent,
        session: session.clone(),
        layer,
        expect,
    };
    let (kind, name) = shape.split_once(':').unwrap_or((shape, ""));
    match (kind, name) {
        ("harness_only", _) => built(None, None, Expect::Nothing),
        ("tool", "client_side") => {
            let tools = json!([{
                "type": "client_side",
                "name": "pick_date",
                "description": "Ask the page for a date.",
                "parameters": { "type": "object" }
            }]);
            let id = agent(cp, harness, "client-tool", tools, json!({})).await;
            built(Some(id), None, Expect::Tool("pick_date"))
        }
        ("capability", capability) => {
            let id = agent(cp, harness, capability, json!([]), json!({})).await;
            cp.db
                .set_agent_capabilities(
                    id.uuid(),
                    vec![(capability.to_owned(), 0, config_for(capability))],
                )
                .await
                .unwrap();
            built(Some(id), None, Expect::Capability(capability.to_owned()))
        }
        ("mcp", "declared_inline") => {
            let servers = json!({ "docs": { "url": "https://docs.example/mcp" } });
            let id = agent(cp, harness, "inline-mcp", json!([]), servers).await;
            built(Some(id), None, Expect::Server("docs"))
        }
        ("mcp", "declared_catalog_service") => {
            // The agent first, then the catalog entry it names.
            let servers = json!({ "crm": { "use": "catalog:crm", "actsAs": "service" } });
            let id = agent(cp, harness, "catalog-mcp", json!([]), servers).await;
            catalog_server(cp, id).await;
            built(Some(id), None, Expect::Server("crm"))
        }
        ("override", "model_id") => {
            let mut b = built(
                None,
                request(json!({ "model_id": model.to_string() })),
                Expect::Model("shape-session-model"),
            );
            b.session.model_id = Some(model);
            b
        }
        ("override", "system_prompt") => built(
            None,
            request(json!({ "system_prompt": "Answer in French." })),
            Expect::Instructions("Answer in French."),
        ),
        ("override", "capabilities") => built(
            None,
            request(json!({ "capabilities": [{ "ref": "current_time" }] })),
            Expect::Capability("current_time".into()),
        ),
        ("override", "hints") => built(
            None,
            request(json!({ "hints": { "communication": "explicit" } })),
            Expect::Explicit,
        ),
        ("override", "max_iterations") => built(
            None,
            request(json!({ "max_iterations": 7 })),
            Expect::MaxIterations(7),
        ),
        other => panic!("no builder for shape {other:?}: add one here"),
    }
}

/// Every id in a declaration replaced by `<id>`: the recorded file must not
/// change from run to run.
fn without_ids(definition: &Value) -> Value {
    static IDS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|[0-9a-f]{32}",
        )
        .unwrap()
    });
    let text = definition.to_string();
    serde_json::from_str(&IDS.replace_all(&text, "<id>")).unwrap()
}

/// A session with no settings of its own runs its agent as the control plane
/// pushed it in the org's config (`agent_published`), not an inline
/// declaration.
async fn pushed_agent(cp: &ControlPlane, key: &str) -> Value {
    let body = cp
        .db
        .dp_item(ORG, "agent", key)
        .await
        .unwrap()
        .and_then(|item| item.body)
        .unwrap_or_else(|| panic!("{key}: pushed in the org's config"));
    match ConfigChange::parse(&body) {
        Some(ConfigChange::Agent(agent)) => agent.package,
        other => panic!("{key}: {other:?}"),
    }
}

/// `Err` is the outcome to record when it does not compile.
fn judge(definition: &Value, expect: &Expect) -> Result<(), String> {
    // agentd takes a catalog server's grant name out before it packages a
    // definition (agentd `mcp::take_bindings`: the data plane asks the
    // control plane for its token per use), so the package check here does
    // the same; the recorded declaration keeps it.
    let mut packaged = definition.clone();
    if let Some(servers) = packaged
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
    {
        for server in servers.values_mut() {
            if let Some(server) = server.as_object_mut() {
                server.remove("oauth_provider_id");
            }
        }
    }
    let agent = everruns::hosting::RuntimeAgent::new(packaged);
    let package = agent
        .package()
        .map_err(|e| format!("refused: package: {e}"))?;
    let manifest = package.manifest();
    let kept = match expect {
        Expect::Nothing => true,
        Expect::Capability(id) => manifest.capabilities.iter().any(|c| c.id() == id),
        Expect::Tool(name) => manifest.tools.iter().any(|t| t.name() == *name),
        Expect::Server(name) => definition["mcpServers"].get(*name).is_some(),
        Expect::Model(name) => manifest
            .model
            .as_ref()
            .is_some_and(|m| m.spec.model == *name),
        Expect::Instructions(text) => manifest.instructions.contains(text),
        Expect::Explicit => {
            manifest.communication
                == Some(everruns_contracts::runtime::conversation::Communication::Explicit)
        }
        Expect::MaxIterations(n) => manifest.max_iterations == Some(*n),
    };
    if kept {
        Ok(())
    } else {
        Err("compiles without what makes the shape".to_owned())
    }
}

#[tokio::test]
async fn every_production_shape_compiles_for_v2() {
    let fixtures: Value = serde_json::from_str(FIXTURES).unwrap();
    let (cp, seen, _) = control_plane().await;
    let model = model(&cp.db, ORG, "shape-session-model").await;
    let mut found = BTreeMap::new();
    for shape in fixtures["shapes"].as_array().unwrap() {
        let id = shape["id"].as_str().unwrap();
        if shape["stage"] == "turn" {
            continue;
        }
        let built = build(&cp, id, model).await;
        let mut row = built.session;
        row.agent_id = built.agent;
        let session = cp.db.create_session(row).await.unwrap().id;
        let before = seen.lock().sessions.len();
        let created = sessions::created(
            &cp,
            ORG,
            session,
            built.harness,
            built.agent,
            &[],
            built.layer,
        )
        .await;
        let entry = match created {
            Err(error) => {
                let error = format!("{error:#}");
                json!({ "outcome": format!("refused: {}", error.lines().next().unwrap_or("")) })
            }
            Ok(()) => {
                let body = {
                    let seen = seen.lock();
                    assert_eq!(seen.sessions.len(), before + 1, "{id}: created once");
                    seen.sessions.last().unwrap().1.clone()
                };
                let definition = match body.get("definition").filter(|d| !d.is_null()) {
                    Some(definition) => definition.clone(),
                    None => pushed_agent(&cp, body["agent_ref"].as_str().unwrap()).await,
                };
                match judge(&definition, &built.expect) {
                    Err(outcome) => json!({ "outcome": outcome }),
                    Ok(()) => json!({
                        "outcome": "compiles",
                        "definition": without_ids(&definition),
                    }),
                }
            }
        };
        found.insert(id.to_owned(), entry);
    }
    let found = json!({
        "_comment": "Generated by crates/server/src/domains/data_plane/tests/shapes.rs (UPDATE_SHAPES=1). Do not edit by hand.",
        "shapes": found,
    });
    let path = results_path();
    if std::env::var_os("UPDATE_SHAPES").is_some() {
        let mut text = serde_json::to_string_pretty(&found).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
        return;
    }
    let recorded: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|_| "{}".to_owned()))
            .unwrap();
    // The whole expected file is in the message: a box that cannot build
    // the server's tests (they need more memory than most laptops spare)
    // copies it from the CI log instead.
    assert!(
        recorded["shapes"] == found["shapes"],
        "what the production shapes compile to changed; regenerate {} with UPDATE_SHAPES=1, \
         or replace it with the file between the markers:\n----- shapes/v2.json -----\n{}\n----- end -----",
        path.display(),
        serde_json::to_string(&found).unwrap()
    );
}
