use super::*;
use crate::kernel_imports::{
    AgentLoopError, Caller, DEFAULT_ORG_ID, DEFAULT_ORG_PUBLIC_ID, DefaultPermissionResolver,
    LlmResponse, LlmResponseStream, OrgRole, Result as CoreResult, UtilityLlmRequest,
    UtilityLlmService,
};
use crate::records::FeatureFlags;
use crate::services::CapabilityService;
use crate::storage::StorageBackend;
use crate::storage::{CreateActorConnectionRow, CreateHarnessRow};
use async_trait::async_trait;
use std::sync::Arc;
use uuid::Uuid;

async fn ctx_with_role_and_flags(
    db: Arc<StorageBackend>,
    role: OrgRole,
    feature_flags: FeatureFlags,
) -> Ctx {
    crate::setup::org_init::initialize_org_harnesses(&db, DEFAULT_ORG_ID)
        .await
        .expect("initialize built-in harnesses for agent command tests");
    let capability_service = Arc::new(CapabilityService::new(db.clone(), None));
    Ctx::new(
        Caller {
            org_id: DEFAULT_ORG_ID,
            org_public_id: DEFAULT_ORG_PUBLIC_ID.to_string(),
            user_id: Some(Uuid::nil()),
            role,
            is_platform_user: false,
            is_internal: false,
            read_only: false,
        },
        db,
        capability_service,
        None,
        Arc::new(DefaultPermissionResolver),
    )
    .with_feature_flags(feature_flags)
}

async fn ctx_with_role(db: Arc<StorageBackend>, role: OrgRole) -> Ctx {
    ctx_with_role_and_flags(
        db,
        role,
        FeatureFlags {
            ..FeatureFlags::default()
        },
    )
    .await
}

struct ExhaustedUtilityLlm;

#[async_trait]
impl UtilityLlmService for ExhaustedUtilityLlm {
    fn is_configured(&self) -> bool {
        true
    }

    async fn chat_completion(&self, _request: UtilityLlmRequest) -> CoreResult<LlmResponse> {
        Err(AgentLoopError::llm(
            "credit_balance_exhausted: credits depleted; api_key=secret",
        ))
    }

    async fn chat_completion_stream(
        &self,
        _request: UtilityLlmRequest,
    ) -> CoreResult<LlmResponseStream> {
        unreachable!("agent analysis does not stream")
    }
}

#[tokio::test]
async fn analyze_maps_provider_quota_failure_to_safe_actionable_error() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db, OrgRole::Owner)
        .await
        .with_utility_llm_service(Arc::new(ExhaustedUtilityLlm));

    let error = AnalyzeAgent {
        harness_id: None,
        harness: None,
        initial_files: vec![],
        system_prompt: Some("Be helpful.".to_string()),
        capabilities: Vec::new(),
        tools: Vec::new(),
        mcp_servers: Default::default(),
        agent_id: None,
    }
    .execute(&ctx)
    .await
    .expect_err("exhausted provider must fail analysis");

    let (status, axum::Json(body)): (
        axum::http::StatusCode,
        axum::Json<crate::common_dto::ErrorResponse>,
    ) = error.into();
    assert_eq!(status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body.code.as_deref(), Some("provider_quota_exhausted"));
    let detail = body.detail.expect("safe actionable detail");
    assert!(detail.contains("out of credits or quota"));
    assert!(!detail.contains("api_key"));
    assert!(!detail.contains("secret"));
}

fn basic_agent_request(name: &str) -> CreateAgentRequest {
    CreateAgentRequest {
        model_role: None,
        model_preset: None,
        owner_agent_id: None,
        completion_check: Default::default(),
        localizations: Default::default(),
        service_actor_id: None,

        id: None,
        name: name.to_string(),
        display_name: None,
        description: None,
        intro_markdown: None,
        short_description: None,
        starters: Vec::new(),
        system_prompt: "initial prompt".to_string(),
        default_model_id: None,
        harness_id: None,
        harness_name: None,
        tags: Vec::new(),
        capabilities: Vec::new(),
        sandbox_policy: None,
        initial_files: Vec::new(),
        tools: Vec::new(),
        mcp_servers: Default::default(),
        network_access: None,
        max_iterations: None,
        parallel_tool_calls: None,
        max_output_tokens: None,
        communication: Default::default(),
    }
}

fn update_prompt_request(system_prompt: &str) -> UpdateAgentRequest {
    UpdateAgentRequest {
        model_role: None,
        model_preset: None,
        completion_check: Default::default(),
        localizations: Default::default(),
        service_actor_id: crate::storage::UpdateField::Unchanged,

        name: None,
        display_name: None,
        description: None,
        intro_markdown: None,
        short_description: None,
        starters: None,
        system_prompt: Some(system_prompt.to_string()),
        default_model_id: None,
        harness_id: None,
        harness_name: None,
        tags: None,
        capabilities: None,
        sandbox_policy: crate::storage::UpdateField::Unchanged,
        initial_files: None,
        status: None,
        tools: None,
        mcp_servers: None,
        network_access: None,
        max_iterations: None,
        parallel_tool_calls: None,
        max_output_tokens: Default::default(),
        communication: None,
    }
}

async fn create_test_harness(db: &StorageBackend, name: &str) -> HarnessId {
    db.create_harness(
        DEFAULT_ORG_ID,
        CreateHarnessRow {
            localizations: Default::default(),
            name: name.to_string(),
            display_name: Some(name.to_string()),
            icon: None,
            description: None,
            intro_markdown: None,
            short_description: None,
            starters: serde_json::json!([]),
            system_prompt: Some("test harness".to_string()),
            parent_harness_id: None,
            default_model_id: None,
            tags: Vec::new(),
            initial_files: serde_json::json!([]),
            mcp_servers: serde_json::json!({}),
            network_access: None,
            embedder_metadata: serde_json::json!({}),
            is_built_in: false,
        },
    )
    .await
    .expect("create test harness")
    .id
}

#[tokio::test]
async fn create_agent_defaults_to_base_harness() {
    // No org default harness: an agent that names none runs on Base.
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    crate::setup::org_init::initialize_org_harnesses(&db, DEFAULT_ORG_ID)
        .await
        .unwrap();
    let base_id = db
        .get_harness_by_name(DEFAULT_ORG_ID, "base")
        .await
        .unwrap()
        .unwrap()
        .id;

    let created = CreateAgent(basic_agent_request("default-harness-agent"))
        .run(&ctx)
        .await
        .expect("agent is created");

    assert_eq!(created.harness_id, base_id);
}

#[tokio::test]
async fn create_and_update_agent_resolve_harness_presets_by_name() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    crate::setup::org_init::initialize_org_harnesses(&db, DEFAULT_ORG_ID)
        .await
        .unwrap();
    let preset = |name: &'static str| {
        let db = db.clone();
        async move {
            db.get_harness_by_name(DEFAULT_ORG_ID, name)
                .await
                .unwrap()
                .unwrap()
                .id
        }
    };
    let first_harness_id = preset("worker").await;
    let second_harness_id = preset("conversation").await;

    let mut req = basic_agent_request("named-harness-agent");
    req.harness_name = Some("worker".to_string());
    let created = CreateAgent(req).run(&ctx).await.expect("agent is created");
    assert_eq!(created.harness_id, first_harness_id);

    let renamed = UpdateAgentCmd {
        id: created.public_id.to_string(),
        req: UpdateAgentRequest {
            model_role: None,
            model_preset: None,
            completion_check: Default::default(),
            localizations: Default::default(),
            service_actor_id: crate::storage::UpdateField::Unchanged,

            name: None,
            display_name: Some("renamed".to_string()),
            description: None,
            intro_markdown: None,
            short_description: None,
            starters: None,
            system_prompt: None,
            default_model_id: None,
            harness_id: None,
            harness_name: None,
            tags: None,
            capabilities: None,
            sandbox_policy: crate::storage::UpdateField::Unchanged,
            initial_files: None,
            status: None,
            tools: None,
            mcp_servers: None,
            network_access: None,
            max_iterations: None,
            parallel_tool_calls: None,
            max_output_tokens: Default::default(),
            communication: None,
        },
    }
    .run(&ctx)
    .await
    .expect("agent is updated without harness change");
    assert_eq!(renamed.harness_id, first_harness_id);

    let changed = UpdateAgentCmd {
        id: created.public_id.to_string(),
        req: UpdateAgentRequest {
            service_actor_id: crate::storage::UpdateField::Unchanged,

            harness_name: Some("conversation".to_string()),
            ..update_prompt_request("changed harness")
        },
    }
    .run(&ctx)
    .await
    .expect("agent harness changes by name");
    assert_eq!(changed.harness_id, second_harness_id);
}

#[tokio::test]
async fn create_agent_rejects_unknown_archived_or_ambiguous_harness() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;

    let mut unknown = basic_agent_request("unknown-harness-agent");
    unknown.harness_id = Some(HarnessId::new());
    let err = CreateAgent(unknown)
        .run(&ctx)
        .await
        .expect_err("unknown harness is rejected");
    assert_eq!(err.status(), axum::http::StatusCode::NOT_FOUND);

    let archived_id = create_test_harness(&db, "archived-agent-harness").await;
    db.delete_harness(DEFAULT_ORG_ID, archived_id)
        .await
        .expect("archive harness");
    let mut archived = basic_agent_request("archived-harness-agent");
    archived.harness_id = Some(archived_id);
    let err = CreateAgent(archived)
        .run(&ctx)
        .await
        .expect_err("archived harness is rejected");
    assert_eq!(err.status(), axum::http::StatusCode::BAD_REQUEST);

    let mut ambiguous = basic_agent_request("ambiguous-harness-agent");
    ambiguous.harness_id = Some(archived_id);
    ambiguous.harness_name = Some("generic".to_string());
    let err = CreateAgent(ambiguous)
        .run(&ctx)
        .await
        .expect_err("ambiguous harness selection is rejected");
    assert_eq!(err.status(), axum::http::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn update_agent_updates_parallel_tool_calls() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db, OrgRole::Owner).await;
    let agent = CreateAgent(basic_agent_request("parallel-tool-calls-agent"))
        .run(&ctx)
        .await
        .expect("agent is created");

    let mut req = update_prompt_request("enable parallel tool calls");
    req.parallel_tool_calls = Some(true);
    let updated = UpdateAgentCmd {
        id: agent.public_id.to_string(),
        req,
    }
    .run(&ctx)
    .await
    .expect("agent enables parallel tool calls");
    assert_eq!(updated.parallel_tool_calls, Some(true));

    let mut req = update_prompt_request("disable parallel tool calls");
    req.parallel_tool_calls = Some(false);
    let updated = UpdateAgentCmd {
        id: agent.public_id.to_string(),
        req,
    }
    .run(&ctx)
    .await
    .expect("agent disables parallel tool calls");
    assert_eq!(updated.parallel_tool_calls, Some(false));
}

#[tokio::test]
async fn max_output_tokens_is_validated_stored_and_cleared() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db, OrgRole::Owner).await;

    let mut zero = basic_agent_request("max-output-zero");
    zero.max_output_tokens = Some(0);
    let err = CreateAgent(zero)
        .run(&ctx)
        .await
        .expect_err("zero is rejected");
    assert!(err.to_string().contains("max_output_tokens"), "{err}");

    let mut req = basic_agent_request("max-output-agent");
    req.max_output_tokens = Some(4096);
    let agent = CreateAgent(req).run(&ctx).await.expect("agent is created");
    assert_eq!(agent.max_output_tokens, Some(4096));
    assert_eq!(agent.definition().max_output_tokens, Some(4096));

    let update = |tokens| {
        let mut req = update_prompt_request("prompt");
        req.max_output_tokens = tokens;
        UpdateAgentCmd {
            id: agent.public_id.to_string(),
            req,
        }
    };
    let err = update(crate::storage::UpdateField::Set(0))
        .run(&ctx)
        .await
        .expect_err("zero update is rejected");
    assert!(err.to_string().contains("max_output_tokens"), "{err}");
    let unchanged = update(crate::storage::UpdateField::Unchanged)
        .run(&ctx)
        .await
        .unwrap();
    assert_eq!(unchanged.max_output_tokens, Some(4096));
    let lowered = update(crate::storage::UpdateField::Set(512))
        .run(&ctx)
        .await
        .unwrap();
    assert_eq!(lowered.max_output_tokens, Some(512));
    let cleared = update(crate::storage::UpdateField::Clear)
        .run(&ctx)
        .await
        .unwrap();
    assert_eq!(cleared.max_output_tokens, None);
}

async fn set_monthly_agent_limit(db: &StorageBackend, ctx: &Ctx, limit: i32) {
    db.patch_organization_settings(
        ctx.org_id(),
        crate::storage::UpdateOrganizationSettings {
            monthly_agent_limit: Some(limit),
            ..Default::default()
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn agent_creation_rejected_at_monthly_limit_and_allowed_below() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    set_monthly_agent_limit(&db, &ctx, 2).await;

    CreateAgent(basic_agent_request("a1"))
        .execute(&ctx)
        .await
        .expect("first agent below limit");
    CreateAgent(basic_agent_request("a2"))
        .execute(&ctx)
        .await
        .expect("second agent at limit boundary");

    let err = CreateAgent(basic_agent_request("a3"))
        .execute(&ctx)
        .await
        .expect_err("third agent exceeds the monthly limit");
    assert_eq!(err.status().as_u16(), 409);
    assert!(err.message().contains("Monthly agent limit reached"));
}

#[tokio::test]
async fn deleted_agents_still_count_for_their_month() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    set_monthly_agent_limit(&db, &ctx, 1).await;

    let a1 = CreateAgent(basic_agent_request("a1"))
        .execute(&ctx)
        .await
        .expect("first agent below limit");
    DeleteAgent {
        id: a1.public_id.to_string(),
    }
    .execute(&ctx)
    .await
    .expect("archive a1");
    DestroyAgent {
        id: a1.public_id.to_string(),
    }
    .execute(&ctx)
    .await
    .expect("mark a1 deleted");

    let err = CreateAgent(basic_agent_request("a2"))
        .execute(&ctx)
        .await
        .expect_err("deleting cannot restore the month's quota");
    assert_eq!(err.status().as_u16(), 409);
}

#[tokio::test]
async fn archiving_agent_revokes_all_identity_connections() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    let agent = CreateAgent(basic_agent_request("grant-owner"))
        .execute(&ctx)
        .await
        .unwrap();
    let row = db
        .get_agent_by_public_id(DEFAULT_ORG_ID, &agent.public_id.to_string())
        .await
        .unwrap()
        .unwrap();
    let (identity_id, _) =
        crate::domains::actors::lifecycle::ensure_identity_for_agent(&db, DEFAULT_ORG_ID, &row)
            .await
            .unwrap();
    for provider in ["mcp_oauth_one", "mcp_oauth_two"] {
        db.upsert_actor_connection(CreateActorConnectionRow {
            actor_id: identity_id,
            provider: provider.to_string(),
            connection_type: "oauth".to_string(),
            provider_user_id: None,
            provider_username: None,
            access_token_encrypted: Some(vec![1, 2, 3]),
            refresh_token_encrypted: Some(vec![4, 5, 6]),
            scopes: None,
            expires_at: None,
            installation_id: None,
            provider_metadata: None,
        })
        .await
        .unwrap();
    }

    DeleteAgent {
        id: agent.public_id.to_string(),
    }
    .execute(&ctx)
    .await
    .unwrap();

    assert!(
        db.list_actor_connections(identity_id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn patch_archiving_agent_revokes_all_identity_connections() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    let agent = CreateAgent(basic_agent_request("patch-grant-owner"))
        .execute(&ctx)
        .await
        .unwrap();
    let row = db
        .get_agent_by_public_id(DEFAULT_ORG_ID, &agent.public_id.to_string())
        .await
        .unwrap()
        .unwrap();
    let (identity_id, _) =
        crate::domains::actors::lifecycle::ensure_identity_for_agent(&db, DEFAULT_ORG_ID, &row)
            .await
            .unwrap();
    db.upsert_actor_connection(CreateActorConnectionRow {
        actor_id: identity_id,
        provider: "mcp_oauth_patch".to_string(),
        connection_type: "oauth".to_string(),
        provider_user_id: None,
        provider_username: None,
        access_token_encrypted: Some(vec![1, 2, 3]),
        refresh_token_encrypted: Some(vec![4, 5, 6]),
        scopes: None,
        expires_at: None,
        installation_id: None,
        provider_metadata: None,
    })
    .await
    .unwrap();

    UpdateAgentCmd {
        id: agent.public_id.to_string(),
        req: UpdateAgentRequest {
            service_actor_id: crate::storage::UpdateField::Unchanged,

            status: Some(AgentStatus::Archived),
            ..Default::default()
        },
    }
    .execute(&ctx)
    .await
    .unwrap();

    assert!(
        db.list_actor_connections(identity_id)
            .await
            .unwrap()
            .is_empty()
    );
}

// ========================================================================
// Built-in agent protection (EVE-865)
// ========================================================================

/// Create an agent and flip it to built-in, as org bootstrap does.
async fn seed_built_in_agent(db: &StorageBackend, ctx: &Ctx, name: &str) -> Agent {
    let agent = CreateAgent(basic_agent_request(name))
        .execute(ctx)
        .await
        .expect("seed agent");
    db.mark_agent_built_in(DEFAULT_ORG_ID, AgentId::from_uuid(agent.internal_id))
        .await
        .expect("mark built-in");
    agent
}

/// Every guard must answer 400 with the copy-first hint, not 404 or 500.
fn assert_built_in_rejection(err: &CommandError) {
    assert_eq!(err.status().as_u16(), 400, "message: {}", err.message());
    assert!(
        err.message().contains("built-in agent"),
        "expected a built-in rejection, got: {}",
        err.message()
    );
    assert!(
        err.message().contains("Copy it first"),
        "rejection must point at the escape hatch, got: {}",
        err.message()
    );
}

/// The UI hides edit, archive and delete from `is_built_in`, so the read
/// model must carry it for built-in agents and leave it false otherwise.
#[tokio::test]
async fn built_in_flag_is_exposed_on_reads() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    let built_in = seed_built_in_agent(&db, &ctx, "chat").await;
    let regular = CreateAgent(basic_agent_request("regular"))
        .execute(&ctx)
        .await
        .expect("create");
    assert!(!regular.is_built_in);

    let after = GetAgent {
        id: built_in.public_id.to_string(),
    }
    .execute(&ctx)
    .await
    .expect("get");
    assert!(after.is_built_in);
    let json = serde_json::to_value(&after).expect("serialize");
    assert_eq!(json["is_built_in"], serde_json::json!(true));
}

#[tokio::test]
async fn built_in_agent_rejects_update() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    let agent = seed_built_in_agent(&db, &ctx, "chat").await;

    let err = UpdateAgentCmd {
        id: agent.public_id.to_string(),
        req: UpdateAgentRequest {
            service_actor_id: crate::storage::UpdateField::Unchanged,

            system_prompt: Some("hijacked".to_string()),
            ..Default::default()
        },
    }
    .execute(&ctx)
    .await
    .expect_err("built-in definition is immutable");
    assert_built_in_rejection(&err);

    // The prompt must actually be unchanged, not merely reported as such.
    let after = q::get_by_public_id(&db, DEFAULT_ORG_ID, &agent.public_id.to_string())
        .await
        .expect("reload")
        .expect("agent still present");
    assert_eq!(after.system_prompt, "initial prompt");
}

#[tokio::test]
async fn built_in_agent_rejects_archive() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    let agent = seed_built_in_agent(&db, &ctx, "chat").await;

    // Archive travels through UpdateAgentCmd as a status change.
    let err = UpdateAgentCmd {
        id: agent.public_id.to_string(),
        req: UpdateAgentRequest {
            service_actor_id: crate::storage::UpdateField::Unchanged,

            status: Some(AgentStatus::Archived),
            ..Default::default()
        },
    }
    .execute(&ctx)
    .await
    .expect_err("built-in agent cannot be archived");
    assert_built_in_rejection(&err);
}

#[tokio::test]
async fn built_in_agent_rejects_delete_and_destroy() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    let agent = seed_built_in_agent(&db, &ctx, "chat").await;

    let err = DeleteAgent {
        id: agent.public_id.to_string(),
    }
    .execute(&ctx)
    .await
    .expect_err("built-in agent cannot be archived away");
    assert_built_in_rejection(&err);

    let err = DestroyAgent {
        id: agent.public_id.to_string(),
    }
    .execute(&ctx)
    .await
    .expect_err("built-in agent cannot be destroyed");
    assert_built_in_rejection(&err);

    assert!(
        q::get_by_public_id(&db, DEFAULT_ORG_ID, &agent.public_id.to_string())
            .await
            .expect("reload")
            .is_some(),
        "built-in agent must survive both delete verbs"
    );
}

#[tokio::test]
async fn built_in_agent_rejects_upsert() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    let agent = seed_built_in_agent(&db, &ctx, "chat").await;

    let err = UpsertAgent {
        replace_capabilities: false,
        id: agent.public_id.to_string(),
        req: basic_agent_request("chat"),
    }
    .execute(&ctx)
    .await
    .expect_err("upsert must not overwrite a built-in");
    assert_built_in_rejection(&err);
}

#[tokio::test]
async fn built_in_agent_can_be_copied() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    let mut request = basic_agent_request("chat");
    request.intro_markdown = Some("Welcome to the platform".into());
    request.short_description = Some("Platform assistant".into());
    request.starters = serde_json::from_value(serde_json::json!([
        {"text": "List agents", "icon": "bot"}
    ]))
    .unwrap();
    let agent = CreateAgent(request).execute(&ctx).await.unwrap();
    db.mark_agent_built_in(DEFAULT_ORG_ID, AgentId::from_uuid(agent.internal_id))
        .await
        .unwrap();

    let copy = CopyAgent {
        id: agent.public_id.to_string(),
    }
    .execute(&ctx)
    .await
    .expect("copy is the escape hatch and must stay open");

    assert_ne!(copy.public_id, agent.public_id);
    assert_eq!(copy.intro_markdown, agent.intro_markdown);
    assert_eq!(copy.short_description, agent.short_description);
    assert_eq!(copy.starters, agent.starters);

    // The copy must be editable, or the escape hatch leads nowhere.
    UpdateAgentCmd {
        id: copy.public_id.to_string(),
        req: UpdateAgentRequest {
            service_actor_id: crate::storage::UpdateField::Unchanged,

            system_prompt: Some("edited".to_string()),
            ..Default::default()
        },
    }
    .execute(&ctx)
    .await
    .expect("the copy is an ordinary editable agent");
}

#[tokio::test]
async fn built_in_agents_do_not_count_toward_limit() {
    let db = Arc::new(StorageBackend::test_database());
    let ctx = ctx_with_role(db.clone(), OrgRole::Owner).await;
    set_monthly_agent_limit(&db, &ctx, 1).await;

    // Inserted as built-in directly (as the platform does), never as a user agent.
    let harness = create_test_harness(&db, "built-in-quota").await;
    db.ensure_platform_chat_agent_id(DEFAULT_ORG_ID, harness)
        .await
        .expect("insert built-in agent");

    // The built-in must not consume the cap, so a user agent still fits.
    CreateAgent(basic_agent_request("mine"))
        .execute(&ctx)
        .await
        .expect("built-in agent must not consume the org quota");
    let err = CreateAgent(basic_agent_request("second"))
        .execute(&ctx)
        .await
        .expect_err("the user agent used the month's only slot");
    assert_eq!(err.status().as_u16(), 409);
}

mod branding_slack_tests;

mod lifecycle_slack_tests;
