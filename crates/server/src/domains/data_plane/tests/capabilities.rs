use super::*;

#[tokio::test]
async fn config_negotiates_new_secret_sources_without_blocking_baseline_writes() {
    let (url, seen) = stub().await;
    let plane = HttpDataPlane::new(
        crate::storage::DataPlaneRow {
            data_plane_id: "dp-test".into(),
            url: url.clone(),
            admin_url: url,
        },
        &Link::default(),
        reqwest::Client::new(),
    );
    let baseline = ConfigUpdate {
        epoch: 1,
        version: 1,
        base_version: 0,
        changes: vec![],
    };
    let baseline = baseline.required_features().unwrap();
    assert!(plane.check_features(&baseline).await.is_ok());
    assert_eq!(seen.lock().capability_reads, 0);

    let external = ConfigUpdate {
        epoch: 1,
        version: 2,
        base_version: 1,
        changes: vec![
            ConfigChange::Secret(dp::SealedSecret {
                secret_id: "test".into(),
                revision: 1,
                ciphertext: "sealed".into(),
                nonce: "nonce".into(),
                data_key_id: "key".into(),
                source: dp::SecretSource::Env,
            })
            .to_value(),
        ],
    };
    let external = external.required_features().unwrap();
    let refused = plane.check_features(&external).await.unwrap_err();
    assert!(refused.to_string().contains(dp::SECRET_SOURCE_ENV));

    seen.lock().capabilities = Some(dp::LinkCapabilities::data_plane());
    assert!(plane.check_features(&external).await.is_ok());
}

#[tokio::test]
async fn shared_input_sealer_uses_the_durable_floor_and_survives_readiness_loss() {
    use crate::domains::messages::trusted_provenance::{Input, seal_for_plane};
    let (cp, seen, _) = control_plane().await;
    let session = cp
        .db
        .create_session(crate::storage::test_database::test_session_row(ORG))
        .await
        .unwrap()
        .id;
    let message = everruns_contracts::typed_id::MessageId::new();
    let parts = json!([{"type":"text","text":"scheduled work"}]);
    let metadata = json!({"source":"schedule","slack_channel":"C_ORIGINAL"});
    let provenance = json!({"initiator":{"type":"channel","channel_id":"achn_original"},
        "acting_principal_id":"principal_original","participant_id":"participant_original"});
    let actor = Value::Null;
    let input = || Input {
        org: ORG,
        session,
        message,
        parts: &parts,
        metadata: &metadata,
        actor: &actor,
    };
    let plane = for_org(&cp, ORG).await.unwrap();
    // An old placement emits no stamp, even though CP can encrypt one.
    assert!(
        seal_for_plane(&cp, plane.as_ref(), input(), &provenance)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(cp.db.dp_runtime_protocol_floor("dp-1").await.unwrap(), 0);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_input_provenance")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    let mut capabilities = dp::LinkCapabilities::data_plane();
    capabilities
        .features
        .insert(dp::INJECTED_RUNTIME_SERVICES.into());
    seen.lock().capabilities = Some(capabilities);
    let first = seal_for_plane(&cp, plane.as_ref(), input(), &provenance)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cp.db.dp_runtime_protocol_floor("dp-1").await.unwrap(), 5);
    let reads = seen.lock().capability_reads;
    seen.lock().capabilities_refused = true;
    // A retained floor does not consult current worker readiness, and reuses
    // the exact immutable ciphertext rather than creating a new admission.
    let retry = seal_for_plane(&cp, plane.as_ref(), input(), &provenance)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retry, first);
    assert_eq!(seen.lock().capability_reads, reads);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_input_provenance")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn shared_channel_sealer_rejects_rebound_business_input_and_cp_authority() {
    use crate::domains::messages::trusted_provenance::{Input, seal_for_plane};
    let (cp, _, _) = control_plane().await;
    assert!(cp.db.dp_record_runtime_protocol("dp-1", 5).await.unwrap());
    let plane = for_org(&cp, ORG).await.unwrap();
    let session = cp
        .db
        .create_session(crate::storage::test_database::test_session_row(ORG))
        .await
        .unwrap()
        .id;
    let message = everruns_contracts::typed_id::MessageId::new();
    let parts = json!([{"type":"text","text":"scheduled work"}]);
    let original_metadata = json!({"source":"schedule","slack_channel":"C_ORIGINAL"});
    let original_provenance = json!({"initiator":{"type":"channel","channel_id":"achn_original"},
        "acting_principal_id":"principal_original","participant_id":"participant_original"});
    let actor = Value::Null;
    let first = seal_for_plane(
        &cp,
        plane.as_ref(),
        Input {
            org: ORG,
            session,
            message,
            parts: &parts,
            metadata: &original_metadata,
            actor: &actor,
        },
        &original_provenance,
    )
    .await
    .unwrap()
    .unwrap();
    for changed_authority in [false, true] {
        let mut metadata = original_metadata.clone();
        let mut provenance = original_provenance.clone();
        if changed_authority {
            provenance["acting_principal_id"] = json!("principal_other");
        } else {
            metadata["slack_channel"] = json!("C_OTHER");
        }
        let error = seal_for_plane(
            &cp,
            plane.as_ref(),
            Input {
                org: ORG,
                session,
                message,
                parts: &parts,
                metadata: &metadata,
                actor: &actor,
            },
            &provenance,
        )
        .await
        .unwrap_err();
        assert!(
            error
                .downcast_ref::<crate::errors::ConflictError>()
                .is_some(),
            "{error}"
        );
    }
    assert_eq!(
        seal_for_plane(
            &cp,
            plane.as_ref(),
            Input {
                org: ORG,
                session,
                message,
                parts: &parts,
                metadata: &original_metadata,
                actor: &actor,
            },
            &original_provenance
        )
        .await
        .unwrap()
        .unwrap(),
        first
    );
}
