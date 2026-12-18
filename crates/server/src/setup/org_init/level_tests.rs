use super::*;
use crate::storage::UpdateField;
use crate::storage::{
    CreateAgentRow, CreateOrganizationRow, UpdateAgent, UpdateOrganizationSettings,
};
use everruns_contracts::typed_id::AgentId;
use everruns_core::{DEFAULT_ORG_ID, DEFAULT_ORG_PUBLIC_ID};
use serde_json::json;

#[tokio::test]
async fn new_built_in_names_preserve_colliding_custom_harnesses() {
    let db = StorageBackend::test_database();
    db.create_organization_with_id(
        DEFAULT_ORG_ID,
        CreateOrganizationRow {
            public_id: DEFAULT_ORG_PUBLIC_ID.to_string(),
            name: "Custom collision".into(),
            created_by: None,
        },
    )
    .await
    .unwrap();
    let custom_input = |name: &str, parent_harness_id| CreateHarnessRow {
        localizations: Default::default(),
        name: name.into(),
        display_name: None,
        icon: None,
        description: Some("Keep this worker".into()),
        intro_markdown: None,
        short_description: None,
        starters: json!([]),
        system_prompt: Some("Custom instructions".into()),
        parent_harness_id,
        default_model_id: None,
        tags: vec!["custom".into()],
        initial_files: json!([]),
        mcp_servers: json!({}),
        is_built_in: false,
        network_access: None,
        embedder_metadata: json!({}),
    };
    let custom = db
        .create_harness(DEFAULT_ORG_ID, custom_input("worker", None))
        .await
        .unwrap();
    let child = db
        .create_harness(DEFAULT_ORG_ID, custom_input("child", Some(custom.id)))
        .await
        .unwrap();
    db.create_harness(DEFAULT_ORG_ID, custom_input("worker-custom", None))
        .await
        .unwrap();
    db.set_harness_capabilities(
        custom.id.uuid(),
        vec![("current_time".into(), 0, json!({}))],
    )
    .await
    .unwrap();
    db.patch_organization_settings(
        DEFAULT_ORG_ID,
        UpdateOrganizationSettings {
            default_harness_id: UpdateField::Set(custom.id),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    initialize_org_harnesses(&db, DEFAULT_ORG_ID).await.unwrap();
    initialize_org_harnesses(&db, DEFAULT_ORG_ID).await.unwrap();
    let preserved = db
        .get_harness(DEFAULT_ORG_ID, custom.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(preserved.name, "worker-custom-2");
    assert_eq!(preserved.display_name.as_deref(), Some("worker"));
    assert_eq!(preserved.system_prompt, custom.system_prompt);
    assert_eq!(preserved.tags, custom.tags);
    assert!(!preserved.is_built_in);
    assert_eq!(
        db.get_harness_capabilities(custom.id.uuid()).await.unwrap()[0].capability_id,
        "current_time"
    );
    assert_eq!(
        db.get_harness(DEFAULT_ORG_ID, child.id)
            .await
            .unwrap()
            .unwrap()
            .parent_harness_id,
        Some(custom.id)
    );
    assert_eq!(
        db.get_organization_settings(DEFAULT_ORG_ID)
            .await
            .unwrap()
            .unwrap()
            .default_harness_id,
        Some(custom.id)
    );
    let built_in = db
        .get_harness_by_name(DEFAULT_ORG_ID, "worker")
        .await
        .unwrap()
        .unwrap();
    assert!(built_in.is_built_in);
    assert_ne!(built_in.id, custom.id);
}

#[tokio::test]
async fn worker_assignment_checks_inherited_high_risk_capabilities() {
    use crate::domains::agents::commands::check_harness_assignment;
    use crate::domains::common::Ctx;
    use everruns_core::{Caller, OrgRole};
    use std::sync::Arc;
    let db = Arc::new(StorageBackend::test_database());
    db.create_organization_with_id(
        DEFAULT_ORG_ID,
        CreateOrganizationRow {
            public_id: DEFAULT_ORG_PUBLIC_ID.to_string(),
            name: "Permissions".into(),
            created_by: None,
        },
    )
    .await
    .unwrap();
    initialize_org_harnesses(&db, DEFAULT_ORG_ID).await.unwrap();
    let worker = db
        .get_harness_by_name(DEFAULT_ORG_ID, "worker")
        .await
        .unwrap()
        .unwrap();
    let base = db
        .get_harness_by_name(DEFAULT_ORG_ID, "conversation")
        .await
        .unwrap()
        .unwrap();
    let mut caller = Caller::internal(DEFAULT_ORG_ID);
    caller.role = OrgRole::Member;
    caller.is_internal = false;
    caller.user_id = Some(Uuid::now_v7());
    let ctx = Ctx::minimal_for_test(caller, db.clone(), None);
    assert!(check_harness_assignment(&ctx, base.id).await.is_ok());
    // Worker brings the Bashkit shell, so a member cannot assign it; an
    // admin can.
    let shell_error = check_harness_assignment(&ctx, worker.id).await.unwrap_err();
    assert!(shell_error.to_string().contains("bashkit_shell"));
    let ctx = Ctx::minimal_for_test(Caller::internal(DEFAULT_ORG_ID), db, None);
    assert!(check_harness_assignment(&ctx, worker.id).await.is_ok());
}

#[tokio::test]
async fn startup_prepares_harness_upgrade_before_background_seed() {
    let db = std::sync::Arc::new(StorageBackend::test_database());
    db.create_organization_with_id(
        DEFAULT_ORG_ID,
        CreateOrganizationRow {
            public_id: DEFAULT_ORG_PUBLIC_ID.to_string(),
            name: "Startup upgrade".into(),
            created_by: None,
        },
    )
    .await
    .unwrap();
    let mut legacy = crate::harnesses::built_in_harnesses();
    legacy.retain(|h| h.name == "base");
    legacy.push(legacy_generic().with_roles([BuiltInHarnessRole::Default]));
    initialize_org_harnesses_with_definitions(&db, DEFAULT_ORG_ID, &legacy)
        .await
        .unwrap();
    let task = crate::setup::seed::prepare_seed_task(
        db.clone(),
        &crate::auth::config::AuthConfig::default(),
        crate::platform::oss_host_composition_for_grade(everruns_core::DeploymentGrade::Dev),
        crate::harnesses::built_in_harnesses(),
        None,
    )
    .await
    .unwrap();
    task.abort();
    let conversation = db
        .get_harness_by_name(DEFAULT_ORG_ID, "conversation")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        db.get_organization_settings(DEFAULT_ORG_ID)
            .await
            .unwrap()
            .unwrap()
            .default_harness_id,
        Some(conversation.id)
    );
}

fn legacy_generic() -> BuiltInHarnessDefinition {
    BuiltInHarnessDefinition::new("generic", "Generic", "Legacy bundle", "")
        .with_tags(["generic", "built-in"])
        .with_capabilities([
            BuiltInCapabilityDefinition::new("human_intent"),
            BuiltInCapabilityDefinition::new("session_file_system"),
            BuiltInCapabilityDefinition::with_config(
                "web_fetch",
                json!({"enable_file_download": true}),
            ),
            BuiltInCapabilityDefinition::with_config(
                "error_disclosure",
                json!({"mode": "detailed"}),
            ),
        ])
}

fn new_agent(name: &str, harness_id: HarnessId) -> CreateAgentRow {
    CreateAgentRow {
        completion_check: Default::default(),
        localizations: Default::default(),
        public_id: AgentId::new().to_string(),
        name: name.into(),
        display_name: None,
        description: None,
        intro_markdown: None,
        short_description: None,
        starters: json!([]),
        system_prompt: "Test".into(),
        default_model_id: None,
        harness_id,
        tags: vec![],
        initial_files: json!([]),
        tools: json!([]),
        mcp_servers: json!({}),
        network_access: None,
        max_iterations: None,
        parallel_tool_calls: None,
        max_output_tokens: None,
        communication: Default::default(),
        environments: None,
        is_built_in: false,
    }
}

/// Bashkit Worker, Sandbox Worker and Generic retire onto Worker. Agents keep
/// what they had: a capability Worker lacks or configures differently is
/// written into the agent, and the retired rows stay, archived.
#[tokio::test]
async fn retired_built_ins_move_onto_worker_and_carry_the_difference() {
    let db = StorageBackend::test_database();
    db.create_organization_with_id(
        DEFAULT_ORG_ID,
        CreateOrganizationRow {
            public_id: DEFAULT_ORG_PUBLIC_ID.to_string(),
            name: "Retire".into(),
            created_by: None,
        },
    )
    .await
    .unwrap();
    // Reproduce an old org: today's presets plus the retired rows.
    let mut legacy = crate::harnesses::built_in_harnesses();
    legacy.push(
        BuiltInHarnessDefinition::new("bashkit-worker", "Bashkit Worker", "", "")
            .with_parent_name("worker")
            .with_capabilities([BuiltInCapabilityDefinition::new("bashkit_shell")]),
    );
    legacy.push(
        BuiltInHarnessDefinition::new("sandbox-worker", "Sandbox Worker", "", "")
            .with_parent_name("worker"),
    );
    legacy.push(legacy_generic());
    initialize_org_harnesses_with_definitions(&db, DEFAULT_ORG_ID, &legacy)
        .await
        .unwrap();
    let id_of = |name: &'static str| {
        let db = &db;
        async move {
            db.get_harness_by_name(DEFAULT_ORG_ID, name)
                .await
                .unwrap()
                .unwrap()
                .id
        }
    };
    let (bashkit, sandbox, generic) = (
        id_of("bashkit-worker").await,
        id_of("sandbox-worker").await,
        id_of("generic").await,
    );
    db.patch_organization_settings(
        DEFAULT_ORG_ID,
        UpdateOrganizationSettings {
            default_harness_id: UpdateField::Set(generic),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let on_bashkit = db
        .create_agent(DEFAULT_ORG_ID, new_agent("shell", bashkit))
        .await
        .unwrap();
    let on_generic = db
        .create_agent(DEFAULT_ORG_ID, new_agent("generic", generic))
        .await
        .unwrap();
    // Its own web_fetch config wins over the carried one.
    db.set_agent_capabilities(
        on_generic.id.uuid(),
        vec![(
            "web_fetch".into(),
            0,
            json!({"enable_file_download": false}),
        )],
    )
    .await
    .unwrap();
    let following_default = db
        .create_agent(DEFAULT_ORG_ID, new_agent("follower", generic))
        .await
        .unwrap();
    db.update_agent(
        DEFAULT_ORG_ID,
        following_default.id,
        UpdateAgent {
            harness_source: Some("organization_default".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let child = db
        .create_harness(
            DEFAULT_ORG_ID,
            CreateHarnessRow {
                localizations: Default::default(),
                name: "my-coding".into(),
                display_name: None,
                icon: None,
                description: None,
                intro_markdown: None,
                short_description: None,
                starters: json!([]),
                system_prompt: None,
                parent_harness_id: Some(sandbox),
                default_model_id: None,
                tags: vec![],
                initial_files: json!([]),
                mcp_servers: json!({}),
                is_built_in: false,
                network_access: None,
                embedder_metadata: json!({}),
            },
        )
        .await
        .unwrap();

    initialize_org_harnesses(&db, DEFAULT_ORG_ID).await.unwrap();
    let again = initialize_org_harnesses(&db, DEFAULT_ORG_ID).await.unwrap();
    assert!(!again.has_changes(), "retirement runs once: {again:?}");

    let worker = id_of("worker").await;
    let agent = |id| {
        let db = &db;
        async move { db.get_agent(DEFAULT_ORG_ID, id).await.unwrap().unwrap() }
    };
    let caps = |id: AgentId| {
        let db = &db;
        async move {
            db.get_agent_capabilities(id.uuid())
                .await
                .unwrap()
                .into_iter()
                .map(|c| (c.capability_id, c.config))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(agent(on_bashkit.id).await.harness_id, worker);
    assert!(
        caps(on_bashkit.id).await.is_empty(),
        "Worker already carries everything Bashkit Worker had"
    );
    assert_eq!(agent(on_generic.id).await.harness_id, worker);
    assert_eq!(
        caps(on_generic.id).await,
        vec![
            ("web_fetch".into(), json!({"enable_file_download": false})),
            ("human_intent".into(), json!({})),
            ("error_disclosure".into(), json!({"mode": "detailed"})),
        ]
    );
    let follower = agent(following_default.id).await;
    assert_eq!(follower.harness_id, worker);
    assert_eq!(follower.harness_source, "explicit");
    assert!(
        caps(following_default.id)
            .await
            .iter()
            .any(|(id, _)| id == "human_intent")
    );
    assert_eq!(
        db.get_organization_settings(DEFAULT_ORG_ID)
            .await
            .unwrap()
            .unwrap()
            .default_harness_id,
        Some(id_of("conversation").await)
    );
    assert_eq!(
        db.get_harness(DEFAULT_ORG_ID, child.id)
            .await
            .unwrap()
            .unwrap()
            .parent_harness_id,
        Some(worker)
    );
    for retired in [bashkit, sandbox, generic] {
        let row = db
            .get_harness(DEFAULT_ORG_ID, retired)
            .await
            .unwrap()
            .expect("retired rows are kept");
        assert_eq!(row.status, "archived");
        assert!(row.tags.iter().any(|tag| tag == "deprecated"));
    }
}
