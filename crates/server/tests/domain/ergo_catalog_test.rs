#![allow(clippy::unwrap_used, clippy::expect_used)]

use everruns_core::{Caller, DEFAULT_ORG_ID};
use everruns_server::domains::models::ModelService;
use everruns_server::storage::{CreateModelRow, CreateProviderRow, StorageBackend};
use std::sync::Arc;

#[tokio::test]
async fn ergo_catalog_review_and_us_pricing_survive_shared_profile_identity() {
    let db = Arc::new(StorageBackend::test_database());
    let service = ModelService::new(db.clone());
    let caller = Caller::internal(DEFAULT_ORG_ID);
    let provider = db
        .create_provider(
            DEFAULT_ORG_ID,
            CreateProviderRow {
                name: "Bedrock Ergo".into(),
                provider_type: "bedrock".into(),
                base_url: None,
                api_key_encrypted: Some(b"inert-catalog-test-credential".to_vec()),
                settings: None,
            },
        )
        .await
        .unwrap();
    let catalog = service
        .list_all_with_filters(&caller, None, true, false)
        .await
        .unwrap();
    let global = catalog
        .iter()
        .find(|model| {
            model.provider_id == provider.id && model.model_id == "global.amazon.ergo-1.0"
        })
        .expect("Bedrock offline catalog is available for review");
    assert!(!global.enabled);
    assert_eq!(global.profile_key, "amazon/ergo-1.0");
    db.create_model(
        DEFAULT_ORG_ID,
        CreateModelRow {
            provider_id: provider.id,
            model_id: "us.amazon.ergo-1.0".into(),
            display_name: "Ergo US".into(),
            capabilities: vec!["chat".into()],
            enabled: true,
            is_favorite: false,
            source: "manual".into(),
            provider_metadata: None,
        },
    )
    .await
    .unwrap();
    let catalog = service
        .list_all_with_filters(&caller, None, true, false)
        .await
        .unwrap();
    let us = catalog
        .iter()
        .find(|model| model.model_id == "us.amazon.ergo-1.0")
        .unwrap();
    assert_eq!(us.profile_key, global.profile_key);
    assert_eq!(
        us.profile.as_ref().unwrap().cost.as_ref().unwrap().input,
        1.1
    );
    assert_eq!(
        catalog
            .iter()
            .filter(|model| model.provider_id == provider.id)
            .count(),
        2
    );
}
