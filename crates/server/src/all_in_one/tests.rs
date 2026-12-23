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
    let app = front::router(edge, &api_url, None, None);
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

#[test]
fn only_names_below_the_chat_domain_are_chat_hosts() {
    for host in [
        "k3m9pq2r7x.chat.example",
        "login.chat.example:443",
        "Work-A1.Chat.Example",
    ] {
        assert!(chat::is_chat_host(host, "chat.example"), "{host}");
    }
    for host in [
        "chat.example",
        "evilchat.example",
        "app.example",
        "chat.example.evil",
        ".chat.example".trim_start_matches('.'),
        "",
        "éxample",
    ] {
        assert!(!chat::is_chat_host(host, "chat.example"), "{host}");
    }
}

fn chat_lookup(name: &str) -> Option<String> {
    let value = match name {
        "CHAT_DOMAIN" => "chat.example",
        "CHAT_OIDC_ISSUER" => "https://id.example",
        "CHAT_OIDC_CLIENT_ID" => "client",
        "CHAT_OIDC_CLIENT_SECRET" => "secret",
        "SECRETS_ENCRYPTION_KEY" => "never-passed",
        "DATABASE_URL" => "never-passed",
        _ => return None,
    };
    Some(value.to_owned())
}

#[test]
fn the_chat_host_gets_its_own_login_and_none_of_the_servers_secrets() {
    let bundled = chat::Database::Bundled {
        port: 5555,
        password: "pw",
    };
    let settings = chat::Chat::from_env(chat_lookup, bundled, || Ok("ab".repeat(32)), 4000)
        .unwrap()
        .unwrap();
    let env: std::collections::BTreeMap<_, _> = settings
        .child_env("http://127.0.0.1:9300/api")
        .into_iter()
        .collect();
    assert_eq!(
        env["CHAT_DATABASE_URL"],
        "postgres://everruns_chat_host:pw@127.0.0.1:5555/everruns"
    );
    assert_eq!(env["CHAT_SESSION_KEY"], "ab".repeat(32));
    assert_eq!(env["CHAT_API_URL"], "http://127.0.0.1:9300/api");
    assert_eq!(env["HOSTNAME"], "127.0.0.1");
    assert!(!env.values().any(|value| value == "never-passed"));
}

#[test]
fn a_partial_chat_configuration_names_what_is_missing() {
    let off = chat::Chat::from_env(|_| None, chat::Database::External, secrets_unused, 1);
    assert!(off.unwrap().is_none(), "no domain: off, not an error");

    let error = chat::Chat::from_env(
        |name| chat_lookup(name).filter(|_| name != "CHAT_OIDC_CLIENT_SECRET"),
        chat::Database::External,
        secrets_unused,
        1,
    )
    .unwrap_err()
    .to_string();
    assert_eq!(error, "missing CHAT_OIDC_CLIENT_SECRET, CHAT_DATABASE_URL");
}

fn secrets_unused() -> Result<String> {
    panic!("no key is made when the chat pages stay off")
}

#[tokio::test]
async fn chat_hostnames_reach_only_the_chat_host() {
    use axum::body::Body;
    use axum::http::{HeaderMap, Request, StatusCode};
    use tower::ServiceExt as _;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let app = axum::Router::new().fallback(|headers: HeaderMap| async move {
            let all = |name| {
                let values: Vec<_> = headers.get_all(name).iter().collect();
                format!("{values:?}")
            };
            format!("chat {} {}", all("host"), all("x-forwarded-host"))
        });
        axum::serve(listener, app).await.unwrap();
    });
    let edge = axum::Router::new().fallback(|| async { "edge" });
    let app = front::router(
        edge,
        "http://127.0.0.1:1",
        None,
        Some(("chat.example".to_owned(), port)),
    );
    let send = |host: &'static str, path: &'static str, length: usize| {
        let app = app.clone();
        async move {
            let request = Request::post(path)
                .header("host", host)
                .header("x-forwarded-host", "forged.example")
                .header("content-length", length)
                .body(Body::from(vec![0; length]))
                .unwrap();
            let response = app.oneshot(request).await.unwrap();
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                .await
                .unwrap();
            (status, String::from_utf8_lossy(&body).into_owned())
        }
    };
    let host = r#"chat ["one.chat.example"] ["one.chat.example"]"#;
    for path in ["/", "/health", "/api/sessions", "/metrics"] {
        assert_eq!(
            send("one.chat.example", path, 1).await,
            (StatusCode::OK, host.to_owned()),
            "{path}"
        );
    }
    assert_eq!(
        send("app.example", "/api/v1/x", 1).await,
        (StatusCode::OK, "edge".to_owned())
    );
    assert_eq!(
        send("one.chat.example", "/api/x", 7 * 1024 * 1024).await.0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
}
