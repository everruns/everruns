use super::*;
use crate::storage::{CreateModelRow, CreateProviderRow, UpdateSession};
use everruns_contracts::{ModelBinding, ModelRequestDefaults, ModelSpec, ReasoningEffort};
use serde_json::{Value, json};

async fn patch(app: &Router, body: Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(update_default_org_json_request(body.to_string()))
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn organization_model_request_defaults_are_independent_atomic_and_durable() {
    use crate::domains::organizations::model_defaults::{ModelDefaultRole as Role, ModelSelection};
    let (app, db, user) = create_org_app(None).await;
    db.add_organization_member(DEFAULT_ORG_ID, user, "owner")
        .await
        .unwrap();
    let provider = db
        .create_provider(
            DEFAULT_ORG_ID,
            CreateProviderRow {
                name: "Reasoning fixture".into(),
                provider_type: "llmsim".into(),
                base_url: None,
                api_key_encrypted: None,
                settings: None,
            },
        )
        .await
        .unwrap();
    let mut profile = everruns_contracts::ModelProfile::minimal("reasoning-fixture");
    profile.reasoning = true;
    profile.reasoning_effort = Some(serde_json::from_value(json!({
        "values": [{"value":"none","name":"Off"}, {"value":"low","name":"Low"}, {"value":"high","name":"High"}],
        "default":"low"
    })).unwrap());
    let model = db
        .create_model(
            DEFAULT_ORG_ID,
            CreateModelRow {
                provider_id: provider.id,
                model_id: "reasoning-fixture".into(),
                display_name: "Reasoning fixture".into(),
                capabilities: vec![],
                is_favorite: false,
                enabled: true,
                source: "manual".into(),
                provider_metadata: Some(json!({"discovered_profile": profile})),
            },
        )
        .await
        .unwrap()
        .id;
    let plain = db.create_model(DEFAULT_ORG_ID, CreateModelRow {
        provider_id: provider.id, model_id: "plain".into(), display_name: "Plain".into(),
        capabilities: vec![], is_favorite: false, enabled: true, source: "manual".into(),
        provider_metadata: Some(json!({"discovered_profile": everruns_contracts::ModelProfile::minimal("plain")})),
    }).await.unwrap().id;
    let (status, body) = patch(
        &app,
        json!({
            "default_model_id": model, "default_model_request_defaults": {"reasoning_effort":"low"},
            "small_model_id": model, "small_model_request_defaults": {"reasoning_effort":"none"},
            "coding_model_id": model, "coding_model_request_defaults": {"reasoning_effort":"high"},
            "research_model_id": model, "research_model_request_defaults": {}
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["small_model_request_defaults"]["reasoning_effort"],
        "none"
    );
    for (role, effort) in [
        (Role::Default, Some(ReasoningEffort::Low)),
        (Role::Small, Some(ReasoningEffort::None)),
        (Role::Coding, Some(ReasoningEffort::High)),
        (Role::Research, None),
    ] {
        let (_, binding) = ModelSelection::job(&db, DEFAULT_ORG_ID, role)
            .await
            .unwrap()
            .unwrap()
            .binding(&db, DEFAULT_ORG_ID)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(binding.request_defaults.reasoning_effort, effort);
    }
    let worker = ModelSelection::job(&db, DEFAULT_ORG_ID, Role::Default)
        .await
        .unwrap()
        .unwrap()
        .binding_for_execution(&db, DEFAULT_ORG_ID)
        .await
        .unwrap()
        .unwrap()
        .1;
    assert_eq!(
        worker.spec,
        ModelSpec::on(provider.id.to_string(), "reasoning-fixture")
    );
    assert_eq!(
        worker.request_defaults.reasoning_effort,
        Some(ReasoningEffort::Low)
    );
    // An effort-only edit must republish existing Engine definitions too.
    db.engine_agent_key(DEFAULT_ORG_ID, Uuid::new_v4(), None)
        .await
        .unwrap();
    db.take_engine_agent_publishes(1000).await.unwrap();
    let (status, _) = patch(
        &app,
        json!({"research_model_request_defaults":{"reasoning_effort":"high"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let queued = db.take_engine_agent_publishes(1000).await.unwrap();
    assert!(queued.iter().any(|edit| edit.org_id == DEFAULT_ORG_ID
        && edit.agent_id.is_none()
        && edit.harness_id.is_none()));
    let catalog = crate::domains::model_presets::helper::catalog(&db, DEFAULT_ORG_ID)
        .await
        .unwrap();
    assert_eq!(
        catalog.default_request_defaults["default"].reasoning_effort,
        Some(ReasoningEffort::Low)
    );
    assert_eq!(
        catalog.default_request_defaults["research"].reasoning_effort,
        Some(ReasoningEffort::High)
    );
    assert_eq!(catalog.defaults["default"], catalog.defaults["research"]);
    // A rejected pair cannot leave the new model or its tuning partially saved.
    let (status, _) = patch(&app, json!({"coding_model_id":plain,"coding_model_request_defaults":{"reasoning_effort":"high"}})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, body) = patch(&app, json!({"small_model_request_defaults":null})).await;
    assert_eq!(body["coding_model_id"], model.to_string());
    assert_eq!(
        body["coding_model_request_defaults"]["reasoning_effort"],
        "high"
    );
    assert_eq!(
        body["default_model_request_defaults"]["reasoning_effort"],
        "low"
    );
    assert_eq!(body["small_model_request_defaults"], json!({}));
    // A model-only API update clears the previous model's defaults.
    let (_, body) = patch(&app, json!({"coding_model_id":plain})).await;
    assert_eq!(body["coding_model_request_defaults"], json!({}));

    // A loaded job keeps its model/default pair if settings change before execution.
    let frozen = ModelSelection::job(&db, DEFAULT_ORG_ID, Role::Default)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        patch(&app, json!({"default_model_id": plain})).await.0,
        StatusCode::OK
    );
    let (frozen_id, frozen_binding) = frozen.binding(&db, DEFAULT_ORG_ID).await.unwrap().unwrap();
    assert_eq!(frozen_id, model);
    assert_eq!(
        frozen_binding.request_defaults.reasoning_effort,
        Some(ReasoningEffort::Low)
    );
    // The legacy model-selection endpoint uses the same clear-on-switch rule.
    db.upsert_organization_settings(DEFAULT_ORG_ID, Some(model.uuid()))
        .await
        .unwrap();
    patch(
        &app,
        json!({"default_model_request_defaults":{"reasoning_effort":"low"}}),
    )
    .await;
    let same = db
        .upsert_organization_settings(DEFAULT_ORG_ID, Some(model.uuid()))
        .await
        .unwrap();
    assert_eq!(
        same.default_model_request_defaults.0.reasoning_effort,
        Some(ReasoningEffort::Low)
    );
    let switched = db
        .upsert_organization_settings(DEFAULT_ORG_ID, Some(plain.uuid()))
        .await
        .unwrap();
    assert!(switched.default_model_request_defaults.0.is_empty());

    let binding = ModelBinding::from(ModelSpec::on(provider.name, "reasoning-fixture"))
        .with_request_defaults(
            ModelRequestDefaults::default().with_reasoning_effort(ReasoningEffort::High),
        );
    let session = db
        .create_session(crate::storage::CreateSessionRow {
            model_id: Some(model),
            helper_model_binding: Some(binding),
            ..crate::storage::test_database::test_session_row(DEFAULT_ORG_ID)
        })
        .await
        .unwrap();
    // An explicit input selection can recover a missing baseline. Only the
    // requested input is authoritative, even if a later message has another pin.
    let missing = ModelSelection::explicit(everruns_contracts::typed_id::ModelId::new());
    let mut inputs = Vec::new();
    for selected in [None, Some(plain), Some(model)] {
        let mut message = everruns_core::RuntimeMessage::user("Choose this turn's model");
        message.controls = selected.map(|id| everruns_core::Controls {
            model_id: Some(id),
            ..Default::default()
        });
        inputs.push(message.id);
        db.create_event(crate::storage::CreateEventRow {
            session_id: session.id,
            event_type: "input.message".into(),
            ts: chrono::Utc::now(),
            context: json!({}),
            data: serde_json::to_value(everruns_core::events::InputMessageData::new(message))
                .unwrap(),
            metadata: None,
            tags: None,
        })
        .await
        .unwrap();
    }
    let recovered = missing
        .binding_for_invocation(&db, DEFAULT_ORG_ID, session.id, Some(inputs[1]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recovered.0, plain);
    assert_eq!(recovered.1.spec.model, "plain");
    assert!(recovered.1.request_defaults.is_empty());
    assert!(matches!(
        missing
            .binding_for_invocation(&db, DEFAULT_ORG_ID, session.id, Some(inputs[0]))
            .await,
        Err(everruns_contracts::error::AgentLoopError::ModelNotConfigured)
    ));
    assert!(matches!(
        missing
            .binding_for_invocation(
                &db,
                DEFAULT_ORG_ID,
                everruns_contracts::typed_id::SessionId::new(),
                Some(inputs[1])
            )
            .await,
        Err(everruns_contracts::error::AgentLoopError::ModelNotConfigured)
    ));
    let restored = db
        .get_session(DEFAULT_ORG_ID, session.id)
        .await
        .unwrap()
        .unwrap();
    let restored = ModelSelection::explicit(model)
        .with_session(&db, DEFAULT_ORG_ID, &restored)
        .await
        .unwrap()
        .binding(&db, DEFAULT_ORG_ID)
        .await
        .unwrap()
        .unwrap()
        .1;
    assert_eq!(
        restored.request_defaults.reasoning_effort,
        Some(ReasoningEffort::High)
    );
    db.update_session(
        DEFAULT_ORG_ID,
        session.id,
        UpdateSession {
            model_id: UpdateField::Set(plain),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(
        db.get_session(DEFAULT_ORG_ID, session.id)
            .await
            .unwrap()
            .unwrap()
            .helper_model_binding
            .is_none()
    );
    // The storage write must compare the actual model, even if command
    // validation saw that same selection before an intervening update.
    use crate::storage::UpdateOrganizationSettings;
    let high = ModelRequestDefaults::default().with_reasoning_effort(ReasoningEffort::High);
    for (changed, update) in [
        (
            0,
            UpdateOrganizationSettings {
                default_model_id: UpdateField::Set(plain),
                ..Default::default()
            },
        ),
        (
            1,
            UpdateOrganizationSettings {
                small_model_id: UpdateField::Set(plain),
                ..Default::default()
            },
        ),
        (
            2,
            UpdateOrganizationSettings {
                coding_model_id: UpdateField::Set(plain),
                ..Default::default()
            },
        ),
        (
            3,
            UpdateOrganizationSettings {
                research_model_id: UpdateField::Set(plain),
                ..Default::default()
            },
        ),
    ] {
        db.patch_organization_settings(
            DEFAULT_ORG_ID,
            UpdateOrganizationSettings {
                default_model_id: UpdateField::Set(model),
                small_model_id: UpdateField::Set(model),
                coding_model_id: UpdateField::Set(model),
                research_model_id: UpdateField::Set(model),
                default_model_request_defaults: UpdateField::Set(high),
                small_model_request_defaults: UpdateField::Set(high),
                coding_model_request_defaults: UpdateField::Set(high),
                research_model_request_defaults: UpdateField::Set(high),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        // Repeating an unchanged model is a no-op for its tuning.
        let same = db
            .patch_organization_settings(
                DEFAULT_ORG_ID,
                UpdateOrganizationSettings {
                    default_model_id: UpdateField::Set(model),
                    small_model_id: UpdateField::Set(model),
                    coding_model_id: UpdateField::Set(model),
                    research_model_id: UpdateField::Set(model),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(same.default_model_request_defaults.0, high);
        assert_eq!(same.small_model_request_defaults.0, high);
        assert_eq!(same.coding_model_request_defaults.0, high);
        assert_eq!(same.research_model_request_defaults.0, high);
        let changed_row = db
            .patch_organization_settings(DEFAULT_ORG_ID, update)
            .await
            .unwrap();
        for (index, actual) in [
            changed_row.default_model_request_defaults.0,
            changed_row.small_model_request_defaults.0,
            changed_row.coding_model_request_defaults.0,
            changed_row.research_model_request_defaults.0,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                actual,
                if index == changed {
                    ModelRequestDefaults::default()
                } else {
                    high
                }
            );
        }
    }
}

#[tokio::test]
async fn an_unconfigured_platform_fallback_allows_context_but_explicit_pins_fail_closed() {
    use crate::domains::organizations::model_defaults::{ModelDefaultRole as Role, ModelSelection};
    let db = StorageBackend::test_database();
    let inherited = ModelSelection::job(&db, DEFAULT_ORG_ID, Role::Default)
        .await
        .unwrap()
        .unwrap();
    assert!(
        inherited
            .binding_for_execution(&db, DEFAULT_ORG_ID)
            .await
            .unwrap()
            .is_none()
    );
    let explicit = ModelSelection::explicit(everruns_contracts::typed_id::ModelId::new());
    let error = explicit
        .binding_for_execution(&db, DEFAULT_ORG_ID)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        everruns_contracts::error::AgentLoopError::ModelNotConfigured
    ));
    assert!(error.is_non_retryable());
}
