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
    assert!(plane.push_config("org", &baseline).await.is_ok());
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
    let refused = plane.push_config("org", &external).await.unwrap_err();
    assert!(refused.to_string().contains(dp::SECRET_SOURCE_ENV));
    assert_eq!(seen.lock().updates.len(), 1);

    seen.lock().capabilities = Some(dp::LinkCapabilities::data_plane());
    assert!(plane.push_config("org", &external).await.is_ok());
    assert_eq!(seen.lock().updates.len(), 2);
}
