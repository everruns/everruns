use super::test_harness::TestServer;
use axum::http::{Method, StatusCode};
use everruns_core::agent_package::{AgentPackage, Format};
use serde_json::{Value, json};

fn definition(name: &str) -> Value {
    json!({"schema_version":1,"name":name,"localizations":{"uk":{"display_name":"Підтримка","description":"Допомога"},"de":{"display_name":"Hilfe"}},"instructions":"Read the runbook.","harness":"base","capabilities":["session_file_system"],"initial_files":[{"path":"/runbook.md","content":"The runbook"}],"channels":{"chat":{"type":"ag_ui"}}})
}

#[tokio::test]
async fn api_import_export_zip_and_diff_round_trip_without_ids() {
    let server = TestServer::in_memory().await;
    let content = definition("package-test").to_string();
    let body = json!({"content":content,"format":"json"});
    let validation = server
        .post("/v1/platform/agents/validate", &body)
        .await
        .assert_success()
        .json_value();
    assert_eq!(validation["valid"], true, "{validation}");
    assert_eq!(validation["preview"]["instructions"], "Read the runbook.");
    assert_eq!(validation["preview"]["files"]["runbook.md"]["bytes"], 11);
    assert_eq!(
        validation["preview"]["files"]["runbook.md"]["is_readonly"],
        false
    );
    assert!(
        validation["preview"]["files"]["runbook.md"]
            .get("content")
            .is_none()
    );
    assert!(validation["preview"].get("id").is_none());
    let agent = server
        .post("/v1/platform/agents/import", &body)
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    let exported = server
        .get("/v1/platform/agents/package-test/export?format=json")
        .await
        .assert_success()
        .json_value();
    assert!(exported.get("id").is_none());
    assert!(exported.get("harness_id").is_none());
    assert_eq!(exported["instructions"], "Read the runbook.");
    assert_eq!(exported["localizations"]["uk"]["display_name"], "Підтримка");
    assert_eq!(exported["localizations"]["de"]["display_name"], "Hilfe");
    assert_eq!(exported["files"][0]["content"], "The runbook");
    assert_eq!(exported["channels"]["chat"]["enabled"], false);
    let mut proposed = exported.clone();
    proposed["instructions"] = json!("Changed instructions");
    let diff = server
        .post(
            "/v1/platform/agents/diff",
            json!({"content":proposed.to_string(),"format":"json","target":"package-test"}),
        )
        .await
        .assert_success()
        .json_value();
    assert_eq!(diff["changes"].as_array().unwrap().len(), 1, "{diff}");
    assert_eq!(diff["changes"][0]["path"], "/instructions");
    let package = AgentPackage::parse(&proposed.to_string(), Format::Json).unwrap();
    let imported = server
        .request_raw(
            Method::POST,
            "/v1/platform/agents/import?target=package-test&format=zip",
            vec![("Content-Type", "application/zip")],
            package.to_zip().unwrap(),
        )
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(imported["id"], agent["id"]);
    assert_eq!(imported["localizations"], exported["localizations"]);
    let diff = server
        .post(
            "/v1/platform/agents/diff",
            json!({"content":proposed.to_string(),"format":"json","target":"package-test"}),
        )
        .await
        .assert_success()
        .json_value();
    assert_eq!(diff["changed"], false, "{diff}");
}

#[tokio::test]
async fn validation_and_dependency_failure_never_create_an_agent() {
    let server = TestServer::in_memory().await;
    let mut value = definition("invalid-package");
    value["capabilities"] = json!(["missing-capability"]);
    let body = json!({"content":value.to_string(),"format":"json"});
    let validation = server
        .post("/v1/platform/agents/validate", &body)
        .await
        .assert_success()
        .json_value();
    assert_eq!(validation["valid"], false);
    assert_eq!(validation["preview"]["name"], "invalid-package");
    assert_eq!(validation["preview"]["instructions"], "Read the runbook.");
    server
        .post("/v1/platform/agents/import", &body)
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .get("/v1/platform/agents/invalid-package")
        .await
        .assert_status(StatusCode::NOT_FOUND);
    value = definition("invalid-package");
    value["channels"]["chat"]["type"] = json!("webhook");
    server
        .post(
            "/v1/platform/agents/import",
            json!({"content":value.to_string()}),
        )
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    server
        .get("/v1/platform/agents/invalid-package")
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn legacy_markdown_is_accepted_and_versioned_ids_are_rejected() {
    let server = TestServer::in_memory().await;
    server
        .request_raw(
            Method::POST,
            "/v1/platform/agents/import",
            vec![("Content-Type", "text/markdown")],
            b"---\nname: Simple Agent\n---\nBe helpful.".to_vec(),
        )
        .await
        .assert_status(StatusCode::CREATED);
    let exported = server
        .get("/v1/platform/agents/simple-agent/export")
        .await
        .assert_success()
        .text();
    assert!(exported.contains("Be helpful."));
    assert!(!exported.contains("harness_id"));
    let mut bad = definition("versioned-id");
    bad["id"] = json!("agent_01933b5a000070008000000000000001");
    server
        .post(
            "/v1/platform/agents/import",
            json!({"content":bad.to_string()}),
        )
        .await
        .assert_status(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn mcp_import_and_export_use_the_shared_codec() {
    let server = TestServer::in_memory().await;
    for command in [
        format!(
            "everruns agents import --content '{}' --format json",
            definition("mcp-package")
        ),
        "everruns agents export mcp-package --format toml".to_string(),
    ] {
        let response = server
            .post(
                "/mcp",
                json!({
                    "jsonrpc":"2.0", "id":1, "method":"tools/call",
                    "params":{"name":"execute", "arguments":{"commands":command}}
                }),
            )
            .await
            .assert_success()
            .json_value();
        assert_ne!(response["result"]["isError"], true, "{response}");
        assert!(
            response["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("mcp-package"),
            "{response}"
        );
    }
    server
        .get("/v1/platform/agents/mcp-package")
        .await
        .assert_success();
}

#[tokio::test]
async fn platform_chat_cli_resolves_workspace_folders_and_exports_zip_artifacts() {
    use everruns_core::{Caller, DEFAULT_ORG_ID, DEFAULT_ORG_PUBLIC_ID, OrgRole};
    use everruns_server::domains::common::{Command, Ctx};
    use everruns_server::domains::session_files::{CreateWorkspaceFile, types::CreateFileRequest};
    use everruns_server::worker_link::platform_command_surface::{
        CatalogContext, Operation, invoke,
    };
    let server = TestServer::in_memory().await;
    let session = server
        .post(
            "/v1/platform/sessions",
            json!({"harness_id":server.seed_base_harness_id}),
        )
        .await
        .assert_success()
        .json_value();
    let id = session["id"].as_str().unwrap();
    let ctx = Ctx::minimal(
        Caller {
            org_id: DEFAULT_ORG_ID,
            org_public_id: DEFAULT_ORG_PUBLIC_ID.to_string(),
            user_id: Some(uuid::Uuid::nil()),
            role: OrgRole::Owner,
            is_platform_user: false,
            is_internal: false,
            read_only: false,
        },
        server.db.clone(),
        server.encryption.clone(),
        std::sync::Arc::new(everruns_core::DefaultPermissionResolver),
    )
    .with_feature_flags(everruns_server::records::FeatureFlags {
        skills: true,
        ..Default::default()
    })
    .acting_for_session(id.parse().unwrap());
    for (path, content) in [
        (
            "/agent/agent.toml",
            "schema_version = 1\nname = 'chat-package'\nharness = 'base'\ninstructions = 'Read the runbook.'\nfiles = ['runbook.md']",
        ),
        ("/agent/instructions.md", "Read the runbook."),
        ("/agent/runbook.md", "Workspace runbook"),
        ("/agent/unselected.txt", "Do not package this project file"),
        (
            "/agent/.agents/skills/check/SKILL.md",
            "---\nname: check\ndescription: Check the runbook\n---\nUse the script.",
        ),
        (
            "/agent/.agents/skills/check/scripts/check.py",
            "print('check')",
        ),
    ] {
        CreateWorkspaceFile {
            session_id: id.into(),
            path: path.into(),
            req: CreateFileRequest {
                content: Some(content.into()),
                encoding: Some("text".into()),
                is_readonly: Some(false),
                is_directory: Some(false),
            },
        }
        .run(&ctx)
        .await
        .unwrap();
    }
    let context = CatalogContext {
        domain_ctx: ctx,
        link_builder: everruns_server::api::common::UrlBuilder::new(
            "http://localhost",
            "http://localhost",
        ),
    };
    let missing_reason = invoke(
        Operation::Execute,
        &json!({"commands":"everruns agents import /agent/agent.toml"}),
        context.clone(),
    )
    .await
    .unwrap_err();
    assert!(missing_reason.contains("Changes made by agents need a reason"));
    for (operation, commands) in [
        (Operation::Query, "everruns agents validate /agent"),
        (
            Operation::Query,
            "everruns agents validate /agent/agent.toml",
        ),
        (
            Operation::Execute,
            "everruns agents import /agent/agent.toml --reason 'Import the requested workspace package'",
        ),
        (
            Operation::Execute,
            "everruns agents export chat-package --format zip --out /exports/chat.zip",
        ),
    ] {
        let result = invoke(operation, &json!({"commands":commands}), context.clone())
            .await
            .unwrap();
        assert!(!result.contains("\"valid\":false"), "{result}");
    }
    let response = server
        .get(&format!("/v1/platform/sessions/{id}/fs/exports/chat.zip"))
        .await
        .assert_success()
        .json_value();
    let bytes = everruns_core::SessionFile::decode_content(
        response["content"].as_str().unwrap(),
        response["encoding"].as_str().unwrap(),
    )
    .unwrap();
    let package = AgentPackage::from_zip(&bytes).unwrap();
    assert_eq!(package.files().unwrap().len(), 3);
    assert!(
        package
            .files()
            .unwrap()
            .iter()
            .any(|f| f.path.ends_with("scripts/check.py"))
    );
    assert!(
        invoke(
            Operation::Query,
            &json!({"commands":"everruns agents export chat-package --out /blocked.json"}),
            context
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn full_replacement_removes_old_capabilities_and_reports_field_diagnostics() {
    let server = TestServer::in_memory().await;
    let mut definition = definition("replace-package");
    server
        .post(
            "/v1/platform/agents/import",
            json!({"content":definition.to_string()}),
        )
        .await
        .assert_success();
    definition["capabilities"] = json!([]);
    definition["initial_files"] = json!([]);
    server
        .post(
            "/v1/platform/agents/import?target=replace-package",
            json!({"content":definition.to_string()}),
        )
        .await
        .assert_success();
    let exported = server
        .get("/v1/platform/agents/replace-package/export?format=json")
        .await
        .assert_success()
        .json_value();
    assert!(exported.get("capabilities").is_none(), "{exported}");
    definition["name"] = json!("Bad Name");
    definition["max_iterations"] = json!(0);
    let validation = server
        .post(
            "/v1/platform/agents/validate",
            json!({"content":definition.to_string()}),
        )
        .await
        .assert_success()
        .json_value();
    let paths: Vec<_> = validation["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert!(
        paths.contains(&"name") && paths.contains(&"max_iterations"),
        "{validation}"
    );
}

#[tokio::test]
async fn importing_configuration_preserves_existing_channel_activation() {
    let server = TestServer::in_memory().await;
    let definition = definition("channel-package");
    let body = json!({"content":definition.to_string()});
    server
        .post("/v1/platform/agents/import", &body)
        .await
        .assert_success();
    let channels = server
        .get("/v1/platform/agents/channel-package/channels")
        .await
        .assert_success()
        .json_value();
    let id = channels[0]["id"].as_str().unwrap();
    server
        .patch(
            &format!("/v1/platform/agents/channel-package/channels/{id}"),
            json!({"enabled":true}),
        )
        .await
        .assert_success();
    server
        .post("/v1/platform/agents/import?target=channel-package", &body)
        .await
        .assert_success();
    let channels = server
        .get("/v1/platform/agents/channel-package/channels")
        .await
        .assert_success()
        .json_value();
    assert_eq!(channels[0]["enabled"], true);
}

#[tokio::test]
async fn channel_enablement_is_opt_in_and_requires_publication() {
    let server = TestServer::in_memory().await;
    let mut definition = definition("enabled-package");
    definition["channels"]["chat"]["enabled"] = json!(true);
    server
        .post(
            "/v1/platform/agents/import",
            json!({"content":definition.to_string()}),
        )
        .await
        .assert_success();
    let channels = server
        .get("/v1/platform/agents/enabled-package/channels")
        .await
        .assert_success()
        .json_value();
    assert_eq!(channels[0]["enabled"], true);
    assert_eq!(channels[0]["status"], "draft");
}

#[tokio::test]
async fn denied_live_channel_update_does_not_partially_import_agent() {
    use everruns_core::{Caller, DEFAULT_ORG_ID, DEFAULT_ORG_PUBLIC_ID, OrgRole};
    use everruns_server::domains::agents::packages::{ImportAgent, PackageInput};
    use everruns_server::domains::common::{Command, Ctx};
    let server = TestServer::in_memory().await;
    let mut manifest = definition("live-package");
    manifest["channels"]["chat"]["enabled"] = json!(true);
    server
        .post(
            "/v1/platform/agents/import",
            json!({"content":manifest.to_string()}),
        )
        .await
        .assert_success();
    let channels = server
        .get("/v1/platform/agents/live-package/channels")
        .await
        .assert_success()
        .json_value();
    let id = channels[0]["id"].as_str().unwrap();
    server
        .post(
            &format!("/v1/platform/agents/live-package/channels/{id}/publish"),
            json!({}),
        )
        .await
        .assert_success();
    let member = Ctx::minimal(
        Caller {
            org_id: DEFAULT_ORG_ID,
            org_public_id: DEFAULT_ORG_PUBLIC_ID.to_string(),
            user_id: Some(uuid::Uuid::nil()),
            role: OrgRole::Member,
            is_platform_user: false,
            is_internal: false,
            read_only: false,
        },
        server.db.clone(),
        server.encryption.clone(),
        std::sync::Arc::new(everruns_core::DefaultPermissionResolver),
    );
    manifest["instructions"] = json!("This must not be saved");
    manifest["channels"]["chat"]["config"] = json!({"rate_limit_per_minute":42});
    let error = ImportAgent::Package(PackageInput {
        content: manifest.to_string(),
        file: None,
        format: Some("json".into()),
        target: Some("live-package".into()),
    })
    .run(&member)
    .await
    .expect_err("live change requires publication permission");
    assert_eq!(error.status(), StatusCode::FORBIDDEN);
    let unchanged = server
        .get("/v1/platform/agents/live-package")
        .await
        .assert_success()
        .json_value();
    assert_eq!(unchanged["system_prompt"], "Read the runbook.");
}

#[tokio::test]
async fn bundled_agents_import_as_created_here_and_linked_agents_by_name() {
    let server = TestServer::in_memory().await;
    // A linked agent must already exist at the destination.
    let review = json!({"schema_version":1,"name":"review","instructions":"Review.","description":"Reviews changes."});
    server
        .post(
            "/v1/platform/agents/import",
            &json!({"content":review.to_string(),"format":"json"}),
        )
        .await
        .assert_status(StatusCode::CREATED);
    let factory = json!({
        "schema_version":1,"name":"factory","instructions":"Route work.",
        "members":["review"],
        "agents":[{"schema_version":1,"name":"implement","instructions":"Implement it.","description":"Implements changes."}]
    });
    let body = json!({"content":factory.to_string(),"format":"json"});
    let lead = server
        .post("/v1/platform/agents/import", &body)
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    let implement = server
        .get("/v1/platform/agents/implement")
        .await
        .assert_success()
        .json_value();
    assert_eq!(implement["owner_agent_id"], lead["id"], "{implement}");
    let cap = lead["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["ref"] == "spawn_agents")
        .expect("Spawn agents capability")
        .clone();
    let ids: Vec<_> = cap["config"]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, ["implement", "review"], "{cap}");
    assert_eq!(
        cap["config"]["agents"][0]["description"],
        "Implements changes."
    );

    // Export bundles the created-here agent and links the other by name.
    let exported = server
        .get("/v1/platform/agents/factory/export?format=json")
        .await
        .assert_success()
        .json_value();
    assert_eq!(exported["members"], json!(["review"]), "{exported}");
    assert_eq!(exported["agents"][0]["name"], "implement");
    let archive = server
        .get("/v1/platform/agents/factory/export?format=zip")
        .await
        .assert_success()
        .bytes()
        .to_vec();
    let restored = AgentPackage::from_zip(&archive).unwrap();
    assert_eq!(
        restored
            .manifest
            .agents
            .iter()
            .map(|agent| agent.name.as_str())
            .collect::<Vec<_>>(),
        ["implement", "review"]
    );
    assert_eq!(restored.manifest.members, None);
    assert!(
        restored
            .folder_entries()
            .unwrap()
            .contains_key("team/implement/agent.toml")
    );
    let destination = TestServer::in_memory().await;
    let imported = destination
        .request_raw(
            Method::POST,
            "/v1/platform/agents/import?format=zip",
            vec![("Content-Type", "application/zip")],
            archive,
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    for name in ["implement", "review"] {
        let member = destination
            .get(&format!("/v1/platform/agents/{name}"))
            .await
            .assert_success()
            .json_value();
        assert_eq!(member["owner_agent_id"], imported["id"]);
    }
    assert!(
        exported["capabilities"]
            .as_array()
            .is_none_or(|caps| caps.iter().all(|c| c
                .get("config")
                .and_then(|config| config.get("agents"))
                .is_none())),
        "{exported}"
    );

    // Re-importing updates the agent created here rather than conflicting.
    server
        .post(
            "/v1/platform/agents/import",
            &json!({"content":exported.to_string(),"format":"json","target":"factory"}),
        )
        .await
        .assert_success();

    // A bundled name taken by an unrelated agent is a conflict, and an
    // unknown linked agent is reported, both before anything is written.
    let clash = json!({
        "schema_version":1,"name":"other","instructions":"X.",
        "agents":[{"schema_version":1,"name":"review","instructions":"Y."}]
    });
    let validation = server
        .post(
            "/v1/platform/agents/validate",
            &json!({"content":clash.to_string(),"format":"json"}),
        )
        .await
        .assert_success()
        .json_value();
    assert_eq!(validation["valid"], false, "{validation}");
    let missing =
        json!({"schema_version":1,"name":"other","instructions":"X.","members":["nobody"]});
    server
        .post(
            "/v1/platform/agents/import",
            &json!({"content":missing.to_string(),"format":"json"}),
        )
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    server
        .get("/v1/platform/agents/other")
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn zip_export_rejects_incomplete_or_nested_teams() {
    let server = TestServer::in_memory().await;
    for definition in [
        json!({"schema_version":1,"name":"leaf","instructions":"Review."}),
        json!({"schema_version":1,"name":"coordinator","instructions":"Route.","members":["leaf"]}),
        json!({"schema_version":1,"name":"lead","instructions":"Route.","members":["coordinator"]}),
    ] {
        server
            .post(
                "/v1/platform/agents/import",
                &json!({"content":definition.to_string(),"format":"json"}),
            )
            .await
            .assert_status(StatusCode::CREATED);
    }
    // The one-level package contract must fail explicitly, never strip a
    // linked agent's own team to make its snapshot fit.
    let nested = server
        .get("/v1/platform/agents/lead/export?format=zip")
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    assert!(
        nested
            .text()
            .contains("a bundled agent cannot have agents of its own")
    );
    let coordinator = server
        .get("/v1/platform/agents/coordinator")
        .await
        .assert_success()
        .json_value();
    server
        .delete(&format!(
            "/v1/platform/agents/{}",
            coordinator["id"].as_str().unwrap()
        ))
        .await
        .assert_success();
    let incomplete = server
        .get("/v1/platform/agents/lead/export?format=zip")
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    assert!(incomplete.text().contains("agent is not active"));
}

#[tokio::test]
async fn agent_portraits_round_trip_root_and_bundled_team_and_legacy_imports_preserve_them() {
    use everruns_core::agent_package::{Avatar, AvatarImage};
    let server = TestServer::in_memory().await;
    let mut image = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(64, 64)
        .write_to(&mut image, image::ImageFormat::Png)
        .unwrap();
    let avatar = Avatar::Image(AvatarImage::new("image/png", image.get_ref()).unwrap());
    let mut child = definition("portrait-child");
    child["avatar"] = serde_json::to_value(&avatar).unwrap();
    let mut parent = definition("portrait-lead");
    parent["avatar"] = serde_json::to_value(&avatar).unwrap();
    parent["agents"] = json!([child]);
    let root = server
        .post(
            "/v1/platform/agents/import",
            json!({"content":parent.to_string(),"format":"json"}),
        )
        .await
        .assert_success()
        .json_value();
    assert!(root["avatar"]["id"].is_string(), "{root}");
    let response = server
        .get("/v1/platform/agents/portrait-lead/export?format=zip")
        .await
        .assert_success();
    let package = AgentPackage::from_zip(response.bytes()).unwrap();
    assert!(package.manifest.avatar.is_some());
    assert!(package.manifest.agents[0].avatar.is_some());
    assert!(
        package.canonical().unwrap()["avatar"]
            .get("image_base64")
            .is_none()
    );
    let mut imported = package.clone();
    imported.manifest.name = "portrait-copy".into();
    imported.manifest.agents[0].name = "portrait-child-copy".into();
    let copied = server
        .post(
            "/v1/platform/agents/import",
            json!({"content":imported.to_string(Format::Json).unwrap(),"format":"json"}),
        )
        .await
        .assert_success()
        .json_value();
    assert_ne!(copied["avatar"]["id"], root["avatar"]["id"]);
    let roundtrip = server
        .get("/v1/platform/agents/portrait-copy/export?format=json")
        .await
        .assert_success()
        .json_value();
    assert_eq!(
        roundtrip["avatar"],
        serde_json::to_value(&package.manifest.avatar).unwrap()
    );
    assert_eq!(
        roundtrip["agents"][0]["avatar"],
        serde_json::to_value(&package.manifest.agents[0].avatar).unwrap()
    );
    let legacy = definition("portrait-lead");
    let preserved = server
        .post(
            "/v1/platform/agents/import",
            json!({"content":legacy.to_string(),"format":"json","target":"portrait-lead"}),
        )
        .await
        .assert_success()
        .json_value();
    assert_eq!(preserved["avatar"]["id"], root["avatar"]["id"]);
    let mut invalid = definition("invalid-portrait");
    invalid["avatar"] = json!({"content_type":"image/png","image_base64":"bm90LWFuLWltYWdl"});
    server
        .post(
            "/v1/platform/agents/import",
            json!({"content":invalid.to_string(),"format":"json"}),
        )
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    server
        .get("/v1/platform/agents/invalid-portrait")
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn template_adoption_is_resumable_revision_guarded_and_keeps_triggers_off() {
    let server = TestServer::in_memory().await;
    let package = json!({
        "name":"adoption-test", "instructions":"Use adoption configuration.", "harness":"base",
        "channels":{"optional-slack":{"type":"slack","enabled":false}},
        "setup":{"version":1,"inputs":{"type":"object","required":["owner"],"properties":{"owner":{"type":"string","minLength":1},"targets":{"type":"array","minItems":1,"items":{"type":"string"}},"settings":{"type":"object","properties":{"first":{"type":"string","minLength":1},"second":{"type":"string"}},"required":["first","second"]}}}},
        "triggers":{"maintenance":{"type":"schedule","enabled":true,"config":{"cron_expression":"0 0 9 * * * *","timezone":"UTC","message":"Maintain repositories"}}}
    });
    let body = json!({"content":package.to_string(),"format":"json"});
    let validation = server
        .post("/v1/platform/agents/validate", &body)
        .await
        .assert_success()
        .json_value();
    assert_eq!(validation["setup_required"], true);
    let agent = server
        .post("/v1/platform/agents/import", &body)
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    assert_eq!(agent["exposures_suspended"], true);
    let id = agent["id"].as_str().unwrap();
    let resumed = server
        .post("/v1/platform/agents/import", &body)
        .await
        .assert_success()
        .json_value();
    assert_eq!(resumed["id"], agent["id"]);
    let route = format!("/v1/platform/agents/{id}/setup");
    let draft = server.get(&route).await.assert_success().json_value();
    assert_eq!(draft["revision"], 1);
    assert_eq!(draft["completed"], false);
    server
        .put(&route, json!({"revision":1,"answers":{},"finish":true}))
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let saved = server
        .put(
            &route,
            json!({"revision":1,"answers":{"owner":"U123","targets":[],"settings":{"first":""}}}),
        )
        .await
        .assert_success()
        .json_value();
    assert_eq!(saved["revision"], 2);
    assert_eq!(
        server.get(&route).await.assert_success().json_value()["answers"]["owner"],
        "U123"
    );
    server
        .put(&route, json!({"revision":1,"answers":{"owner":"stale"}}))
        .await
        .assert_status(StatusCode::CONFLICT);
    let exported = server
        .get(&format!("/v1/platform/agents/{id}/export?format=json"))
        .await
        .assert_success()
        .json_value();
    assert!(exported["setup"].is_object());
    server
        .put(
            &route,
            json!({"revision":2,"answers":{"owner":"U123"},"finish":true}),
        )
        .await
        .assert_success();
    let configured = server
        .get(&format!("/v1/platform/agents/{id}"))
        .await
        .assert_success()
        .json_value();
    assert_eq!(configured["exposures_suspended"], true);
    assert!(
        configured["system_prompt"]
            .as_str()
            .unwrap()
            .contains("U123")
    );
    let triggers = server
        .get(&format!("/v1/platform/agents/{id}/triggers"))
        .await
        .assert_success()
        .json_value();
    assert_eq!(triggers[0]["enabled"], false);
    server
        .post(&format!("{route}/start"), json!({"revision":3}))
        .await
        .assert_success();
    let active = server
        .get(&format!("/v1/platform/agents/{id}/triggers"))
        .await
        .assert_success()
        .json_value();
    assert_eq!(active[0]["enabled"], true);
    // Configured exports take the ordinary package path, which also needs the
    // fully wired durable context when it recreates schedule triggers.
    let mut configured_package = server
        .get(&format!("/v1/platform/agents/{id}/export?format=json"))
        .await
        .assert_success()
        .json_value();
    assert!(configured_package.get("setup").is_none());
    configured_package.as_object_mut().unwrap().remove("id");
    configured_package["name"] = json!("adoption-configured-copy");
    let copy = server
        .post(
            "/v1/platform/agents/import",
            json!({"content":configured_package.to_string(),"format":"json"}),
        )
        .await
        .assert_success()
        .json_value();
    let copied_triggers = server
        .get(&format!(
            "/v1/platform/agents/{}/triggers",
            copy["id"].as_str().unwrap()
        ))
        .await
        .assert_success()
        .json_value();
    assert_eq!(copied_triggers[0]["enabled"], true);
    let channels = server
        .get(&format!("/v1/platform/agents/{id}/channels"))
        .await
        .assert_success()
        .json_value();
    assert_eq!(channels[0]["enabled"], false);
    server
        .post(&format!("{route}/start"), json!({"revision":3}))
        .await
        .assert_status(StatusCode::CONFLICT);
    server
        .put(
            &route,
            json!({"revision":3,"answers":{"owner":"replay"},"finish":true}),
        )
        .await
        .assert_status(StatusCode::CONFLICT);
}

#[tokio::test]
async fn template_adoption_cannot_start_with_an_unconfigured_shared_worker() {
    let server = TestServer::in_memory().await;
    let import = |package: Value| json!({"content":package.to_string(),"format":"json"});
    server.post("/v1/platform/agents/import", import(json!({
        "name":"unfinished-worker", "instructions":"Use setup values.", "harness":"base",
        "setup":{"version":1,"inputs":{"type":"object","properties":{"owner":{"type":"string"}},"required":["owner"]}}
    }))).await.assert_success();
    let agent = server.post("/v1/platform/agents/import", import(json!({
        "name":"coordinator", "instructions":"Delegate work.", "harness":"base",
        "setup":{"version":1,"inputs":{"type":"object","properties":{"worker":{"type":"array","items":{"type":"string"}}},"required":["worker"]},"bindings":[{"input":"worker","path":"/members"}]}
    }))).await.assert_success().json_value();
    let route = format!(
        "/v1/platform/agents/{}/setup",
        agent["id"].as_str().unwrap()
    );
    let configured = server
        .put(
            &route,
            json!({"revision":1,"answers":{"worker":["unfinished-worker"]},"finish":true}),
        )
        .await
        .assert_success()
        .json_value();
    assert!(
        configured["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["kind"] == "agent_setup" && check["status"] == "missing")
    );
    server
        .post(&format!("{route}/start"), json!({"revision":2}))
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    assert_eq!(
        server.get(&route).await.assert_success().json_value()["started"],
        false
    );
}
