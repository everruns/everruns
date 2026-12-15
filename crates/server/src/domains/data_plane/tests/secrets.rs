use super::*;

#[tokio::test]
async fn hosted_secret_refuses_in_band_source_marker() {
    let (cp, _, _) = control_plane().await;
    let error = put_secret(&cp, ORG, "marker", b"\0agentd-source\0{}")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("NUL"), "{error}");
    assert!(
        cp.db
            .dp_item(ORG, "secret", "marker")
            .await
            .unwrap()
            .is_none()
    );
}
