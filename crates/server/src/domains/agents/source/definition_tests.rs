//! Triggers, every channel and requirements travel with the Agent's source.
use super::{test_support::*, *};
use base64::{Engine, engine::general_purpose::STANDARD};
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

const HOOK: &str = "[triggers.intake]\ntype='webhook'\nenabled=false\n[triggers.intake.config]\nmessage='New request: {{body}}'\n";

async fn triggers(ctx: &Ctx, id: &str) -> Vec<Value> {
    run(ctx, "list_agent_triggers", json!({"agent_id":id}))
        .await
        .unwrap()
        .as_array()
        .cloned()
        .unwrap_or_default()
}

async fn connect_mode(ctx: &Ctx, id: &str, mode: SourceMode) {
    let preview = PreviewAgentSource {
        agent_id: id.into(),
        req: location(),
        github_account: None,
    }
    .run(ctx)
    .await
    .unwrap();
    assert_eq!(preview["valid"], true, "{preview}");
    ConnectAgentSource {
        agent_id: id.into(),
        req: ConnectSourceRequest {
            mode,
            location: location(),
            github_account: None,
            commit: preview["commit"].as_str().unwrap().into(),
            agent_digest: preview["agent_digest"].as_str().unwrap().into(),
            expected_generation: None,
        },
    }
    .run(ctx)
    .await
    .unwrap();
}

async fn tick(ctx: &Ctx, id: &str) {
    SyncAgentSource {
        agent_id: id.into(),
    }
    .run(ctx)
    .await
    .unwrap();
    assert!(reconcile_one(ctx).await.unwrap());
}

async fn writes(remote: &wiremock::MockServer) {
    for (endpoint, sha) in [("git/blobs", 'd'), ("git/trees", 'e'), ("git/commits", 'f')] {
        Mock::given(method("POST"))
            .and(path(format!("/repos/acme/agents/{endpoint}")))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(json!({"sha":sha.to_string().repeat(40)})),
            )
            .mount(remote)
            .await;
    }
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/agents/git/refs/heads/main"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"object":{"sha":"f".repeat(40)}})),
        )
        .mount(remote)
        .await;
}

/// The manifest text the last write sent to GitHub.
async fn written_manifest(remote: &wiremock::MockServer) -> String {
    remote
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/git/blobs"))
        .map(|r| {
            let body = r.body_json::<Value>().unwrap();
            String::from_utf8(STANDARD.decode(body["content"].as_str().unwrap()).unwrap()).unwrap()
        })
        .find(|text| text.contains("schema_version"))
        .expect("a manifest blob")
}

#[tokio::test]
async fn pull_source_creates_named_triggers_and_archives_removed_ones() {
    let (ctx, remote, id) = setup().await;
    package_toml(&remote, 'a', "Good", HOOK).await;
    connect_mode(&ctx, &id, SourceMode::Pull).await;
    let list = triggers(&ctx, &id).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["name"], "intake");
    assert_eq!(list[0]["trigger_type"], "webhook");
    assert_eq!(list[0]["enabled"], false);
    assert_eq!(list[0]["config"]["message"], "New request: {{body}}");
    // A source-owned trigger is read-only under a pull source.
    let error = run(
        &ctx,
        "update_agent_trigger",
        json!({"agent_id":id,"trigger_id":list[0]["id"],"message":"Local"}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.status(), axum::http::StatusCode::CONFLICT);
    // The repository drops the trigger: Everruns archives it.
    remote.reset().await;
    package_toml(&remote, 'c', "Good", "").await;
    tick(&ctx, &id).await;
    assert!(triggers(&ctx, &id).await.is_empty());
}

#[tokio::test]
async fn trigger_names_are_unique_and_addressable() {
    let (ctx, _remote, id) = setup().await;
    let create = |name: &str| json!({"agent_id":id,"name":name,"trigger_type":"webhook","token":"tok-123456789012345678901234","message":"m","session_mode":"shared_session","enabled":false});
    run(&ctx, "create_agent_trigger", create("intake"))
        .await
        .unwrap();
    let error = run(&ctx, "create_agent_trigger", create("intake"))
        .await
        .unwrap_err();
    assert_eq!(error.status(), axum::http::StatusCode::CONFLICT);
    let error = run(&ctx, "create_agent_trigger", create("Not Valid"))
        .await
        .unwrap_err();
    assert_eq!(error.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(triggers(&ctx, &id).await.len(), 1);
}

#[tokio::test]
async fn two_way_source_writes_local_triggers_and_adopts_them_by_derived_name() {
    let (ctx, remote, id) = setup().await;
    package_toml(&remote, 'a', "From GitHub", "").await;
    connect_mode(&ctx, &id, SourceMode::TwoWay).await;
    // An unnamed trigger created in Everruns joins the package as `webhook`.
    run(
        &ctx,
        "create_agent_trigger",
        json!({"agent_id":id,"trigger_type":"webhook","token":"tok-123456789012345678901234","message":"From Everruns","session_mode":"shared_session","enabled":false}),
    )
    .await
    .unwrap();
    assert!(binding(&ctx, &id).await.unwrap().local_dirty);
    writes(&remote).await;
    let row = binding(&ctx, &id).await.unwrap();
    ctx.db
        .request_agent_source_sync(ctx.org_id(), row.agent_id)
        .await
        .unwrap();
    let leased = ctx.db.claim_agent_source_sync().await.unwrap().unwrap();
    write::sync(&ctx, &leased, &id).await.unwrap();
    let manifest = written_manifest(&remote).await;
    assert!(manifest.contains("[triggers.webhook]"), "{manifest}");
    assert!(manifest.contains("From Everruns"), "{manifest}");
    assert!(
        !manifest.contains("tok-"),
        "webhook tokens never leave: {manifest}"
    );
    // GitHub edits that trigger: the same trigger changes, no duplicate.
    remote.reset().await;
    package_toml(
        &remote,
        'c',
        "From GitHub",
        "[triggers.webhook]\ntype='webhook'\nenabled=false\n[triggers.webhook.config]\nmessage='Edited in GitHub'\n",
    )
    .await;
    tick(&ctx, &id).await;
    let row = binding(&ctx, &id).await.unwrap();
    assert_eq!(row.status, "synced", "{:?}", row.error);
    let list = triggers(&ctx, &id).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["name"], "webhook", "{list:?}");
    assert_eq!(list[0]["config"]["message"], "Edited in GitHub");
}

#[tokio::test]
async fn validation_reports_requirements_without_refusing_the_package() {
    let (ctx, _remote, id) = setup().await;
    let content = "schema_version=1\nname='needs'\nharness='base'\ninstructions='Hi'\n[channels.team]\ntype='ag_ui'\n[requires]\nchannels=['team']\nsecrets=['TRACKER_TOKEN']\n[[requires.connections]]\nprovider='daytona'\nname='Missing account'\n";
    let result = run(
        &ctx,
        "validate_agent_package",
        json!({"content":content,"format":"toml"}),
    )
    .await
    .unwrap();
    assert_eq!(result["valid"], true, "{result}");
    let requirements = result["requirements"].as_array().unwrap();
    let status = |kind: &str| {
        requirements
            .iter()
            .find(|r| r["kind"] == kind)
            .map(|r| r["status"].clone())
    };
    assert_eq!(status("connection"), Some(json!("missing")));
    assert_eq!(status("channel"), Some(json!("missing")));
    assert_eq!(status("secret"), Some(json!("unchecked")));
    let _ = id;
}

#[tokio::test]
async fn github_template_adoption_keeps_provenance_without_binding_sync() {
    let (ctx, remote, id) = setup().await;
    package_toml(&remote, 'a', "Use the configured owner", "[setup]\nversion=1\n[setup.inputs]\ntype='object'\nrequired=['owner']\n[setup.inputs.properties.owner]\ntype='string'\n").await;
    let preview = PreviewAgentSource {
        agent_id: id.clone(),
        req: location(),
        github_account: None,
    }
    .run(&ctx)
    .await
    .unwrap();
    assert_eq!(preview["valid"], true, "{preview}");
    let request = || ConnectSourceRequest {
        mode: SourceMode::Pull,
        location: location(),
        github_account: None,
        commit: preview["commit"].as_str().unwrap().into(),
        agent_digest: preview["agent_digest"].as_str().unwrap().into(),
        expected_generation: None,
    };
    let mut stale = request();
    stale.commit = "0".repeat(40);
    assert!(
        AdoptAgentSource {
            agent_id: id.clone(),
            req: stale
        }
        .run(&ctx)
        .await
        .is_err()
    );
    let adopted = AdoptAgentSource {
        agent_id: id,
        req: request(),
    }
    .run(&ctx)
    .await
    .unwrap();
    assert!(adopted.exposures_suspended);
    assert!(
        ctx.db
            .get_agent_source(ctx.org_id(), adopted.internal_id)
            .await
            .unwrap()
            .is_none()
    );
    let state = ctx
        .db
        .get_agent_package_setup(ctx.org_id(), adopted.internal_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(state["provenance"]["commit"], preview["commit"]);
    assert!(
        remote
            .received_requests()
            .await
            .unwrap()
            .iter()
            .all(|request| { matches!(request.method.as_str(), "GET" | "HEAD") }),
        "snapshot adoption must not write to GitHub"
    );
    let outside = Ctx::minimal_for_test(
        Caller::internal(everruns_core::DEFAULT_ORG_ID + 1),
        ctx.db.clone(),
        None,
    );
    let error = super::super::package_setup::GetAgentSetup {
        agent_id: adopted.public_id.to_string(),
    }
    .run(&outside)
    .await
    .unwrap_err();
    assert_eq!(error.status(), axum::http::StatusCode::NOT_FOUND);
    let readonly = Ctx::minimal_for_test(
        Caller {
            read_only: true,
            is_internal: false,
            ..ctx.caller.clone()
        },
        ctx.db.clone(),
        None,
    );
    let error = super::super::package_setup::SaveAgentSetup {
        agent_id: adopted.public_id.to_string(),
        req: super::super::package_setup::SetupAnswers {
            revision: 1,
            answers: json!({"owner":"operator"}),
            finish: false,
        },
    }
    .run(&readonly)
    .await
    .unwrap_err();
    assert_eq!(error.status(), axum::http::StatusCode::FORBIDDEN);
}

async fn scripts(ctx: &Ctx, id: &str) -> Vec<Value> {
    run(ctx, "list_agent_scripts", json!({"agent_id":id}))
        .await
        .unwrap()
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[tokio::test]
async fn pull_source_owns_its_scripts_and_leaves_the_agents_own_alone() {
    const SCRIPT: &str =
        "[scripts.scan]\ndescription='Scan a log.'\nbody='grep -i inject || true'\n";
    let (ctx, remote, id) = setup().await;
    // A script the agent saved for itself before the source connected.
    run(
        &ctx,
        "create_agent_script",
        json!({"agent_id":id,"name":"mine","description":"Mine.","body":"echo mine"}),
    )
    .await
    .unwrap();
    package_toml(&remote, 'a', "Good", SCRIPT).await;
    connect_mode(&ctx, &id, SourceMode::Pull).await;
    let list = scripts(&ctx, &id).await;
    let scan = list.iter().find(|s| s["name"] == "scan").expect("scan");
    assert_eq!(scan["body"], "grep -i inject || true");
    let mine = list.iter().find(|s| s["name"] == "mine").expect("mine");
    // The repository's script is read-only; the agent's own stays editable.
    let error = run(
        &ctx,
        "update_agent_script",
        json!({"agent_id":id,"script_id":scan["id"],"body":"echo pwned"}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.status(), axum::http::StatusCode::CONFLICT);
    run(
        &ctx,
        "update_agent_script",
        json!({"agent_id":id,"script_id":mine["id"],"body":"echo still mine"}),
    )
    .await
    .unwrap();
    // The pull source's package carries only the script it owns.
    let local = write::local_package(&ctx, &id).await.unwrap();
    assert_eq!(
        local.manifest.scripts.keys().collect::<Vec<_>>(),
        vec!["scan"]
    );
    // The repository drops it: Everruns archives it and keeps the agent's own.
    remote.reset().await;
    package_toml(&remote, 'c', "Good", "").await;
    tick(&ctx, &id).await;
    let names: Vec<_> = scripts(&ctx, &id)
        .await
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, vec!["mine"]);
}
