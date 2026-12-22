use super::*;

#[test]
fn api_paths_go_to_the_api_and_the_rest_to_the_console() {
    for path in [
        "/api/v1/platform/sessions",
        "/api",
        "/oauth/authorize",
        "/mcp",
        "/.well-known/jwks.json",
        "/health",
        "/llms.txt",
        "/api-doc/openapi.json",
        "/v1/fsd/mount",
    ] {
        assert!(front::is_api(path), "{path} should reach the API");
    }
    for path in ["/", "/agents", "/_next/static/chunk.js", "/apiary", "/mcpx"] {
        assert!(!front::is_api(path), "{path} should reach the console");
    }
}

#[test]
fn secrets_are_made_once_and_kept_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secrets.env");
    let mut first = secrets::Secrets::load_or_create(&path).unwrap();
    let key = first
        .get_or_create("SECRETS_ENCRYPTION_KEY", secrets::encryption_key)
        .unwrap();
    let dp = first
        .get_or_create("EVERRUNS_DP_KEY", secrets::dp_key)
        .unwrap();
    first.save().unwrap();
    assert!(key.starts_with("kek-v1:"));
    assert!(everruns_contracts::dataplane_seal::key_from_base64(&dp).is_ok());
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let mut again = secrets::Secrets::load_or_create(&path).unwrap();
    assert!(again.contains("SECRETS_ENCRYPTION_KEY"));
    assert_eq!(
        again
            .get_or_create("SECRETS_ENCRYPTION_KEY", secrets::encryption_key)
            .unwrap(),
        key
    );
}

#[test]
fn a_configured_data_plane_link_is_used_as_is() {
    let dir = tempfile::tempdir().unwrap();
    let mut secrets = secrets::Secrets::load_or_create(&dir.path().join("secrets.env")).unwrap();
    let (token, key) = dp_link(&mut secrets, |name| match name {
        "EVERRUNS_DP_TOKEN" => Some("prod-token".to_owned()),
        "EVERRUNS_DP_KEY" => Some("prod-key".to_owned()),
        _ => None,
    })
    .unwrap();
    assert_eq!((token.as_str(), key.as_str()), ("prod-token", "prod-key"));
    assert!(!secrets.contains("EVERRUNS_DP_TOKEN"));

    // A fresh install generates the pair once and keeps it.
    let (token, key) = dp_link(&mut secrets, |_| None).unwrap();
    let again = dp_link(&mut secrets, |_| None).unwrap();
    assert_eq!((token, key), again);
}

#[test]
fn a_second_process_on_one_data_directory_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let _held = lock(dir.path()).unwrap();
    let refused = lock(dir.path()).unwrap_err().to_string();
    assert!(refused.contains("another Everruns"), "{refused}");
}

#[test]
fn an_unspecified_listen_address_is_shown_as_localhost() {
    assert_eq!(
        public_url_for("0.0.0.0:9300".parse().unwrap()),
        "http://localhost:9300"
    );
    assert_eq!(
        public_url_for("127.0.0.1:9300".parse().unwrap()),
        "http://127.0.0.1:9300"
    );
}

#[tokio::test]
async fn without_a_console_only_api_paths_reach_the_edge() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt as _;

    // The API's health check answers with its status; the edge's own
    // `/health` is a bare "ok" that must not stand in for it.
    let api = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_url = format!("http://{}", api.local_addr().unwrap());
    tokio::spawn(async move {
        let app = axum::Router::new()
            .route(
                "/health",
                axum::routing::get(|| async { r#"{"status":"ok"}"# }),
            )
            .route("/health/ready", axum::routing::get(|| async { "ready" }));
        axum::serve(api, app).await.unwrap();
    });
    let edge = axum::Router::new()
        .route("/health", axum::routing::get(|| async { "edge" }))
        .route("/metrics", axum::routing::get(|| async { "secret" }))
        .route("/api/v1/x", axum::routing::get(|| async { "edge api" }));
    let app = front::router(edge, &api_url, None);
    let get = |path: &'static str| {
        let app = app.clone();
        async move {
            let response = app
                .oneshot(Request::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                .await
                .unwrap();
            (status, String::from_utf8_lossy(&body).into_owned())
        }
    };
    assert_eq!(
        get("/health").await,
        (StatusCode::OK, r#"{"status":"ok"}"#.to_owned())
    );
    assert_eq!(
        get("/health/ready").await,
        (StatusCode::OK, "ready".to_owned())
    );
    assert_eq!(
        get("/api/v1/x").await,
        (StatusCode::OK, "edge api".to_owned())
    );
    assert_eq!(get("/metrics").await.0, StatusCode::NOT_FOUND);
    assert_eq!(get("/agents").await.0, StatusCode::NOT_FOUND);
}
