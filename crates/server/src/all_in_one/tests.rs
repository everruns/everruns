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

    let edge = axum::Router::new()
        .route("/health", axum::routing::get(|| async { "edge" }))
        .route("/metrics", axum::routing::get(|| async { "secret" }));
    let app = front::router(edge, None);
    let status = |path: &'static str| {
        let app = app.clone();
        async move {
            app.oneshot(Request::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(status("/health").await, StatusCode::OK);
    assert_eq!(status("/metrics").await, StatusCode::NOT_FOUND);
    assert_eq!(status("/agents").await, StatusCode::NOT_FOUND);
}
