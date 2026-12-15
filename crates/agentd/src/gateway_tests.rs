//! Authorization reads must not trust a lagging replica's session view.

use super::*;
use crate::org_token::{OrgTokenClaims, OrgTokenClaimsExt};
use crate::state::{Left, SessionState, ShardState};
use tower::ServiceExt;

#[tokio::test]
async fn internal_gateway_does_not_expose_install_routes() {
    let (gateway, _dir) = gateway(Arc::new(Mutex::new(ShardState::default()))).await;
    gateway.set_install(crate::install::Install::new(
        crate::install::INSTALL,
        None,
        everruns_contracts::dataplane_seal::random_key(),
        None,
        crate::install_auth::Auth::default(),
    ));
    let request = axum::http::Request::builder()
        .uri("/v1/agents")
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        router_without_install(gateway)
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn install_key_passes_even_when_org_jwks_is_configured() {
    let (gateway, _dir) = gateway(Arc::new(Mutex::new(ShardState::default()))).await;
    gateway.require_org_tokens(Arc::new(crate::org_token::OrgTokens::new(
        Some("http://127.0.0.1:9/jwks".into()),
        Some("agentd".into()),
    )));
    let auth = crate::install_auth::Auth::default()
        .with_keys("app:0123456789abcdef0123456789")
        .unwrap();
    let app = Router::new()
        .route("/v1/ping", get(|| async { "ok" }))
        .layer(axum::middleware::from_fn_with_state(
            gateway,
            check_org_token,
        ))
        .layer(axum::middleware::from_fn_with_state(
            auth,
            crate::install_auth::check,
        ));
    let request = axum::http::Request::builder()
        .uri("/v1/ping")
        .header("authorization", "Bearer 0123456789abcdef0123456789")
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::OK
    );
    let mut request = axum::http::Request::builder()
        .uri("/v1/ping")
        .body(axum::body::Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(crate::install_auth::ClientCert("trusted".into()));
    assert_eq!(
        app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::OK
    );
    let request = axum::http::Request::builder()
        .uri("/v1/ping")
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        app.oneshot(request).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

async fn gateway(state: Arc<Mutex<ShardState>>) -> (Arc<Gateway>, tempfile::TempDir) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    // Model a follower that has applied Create but not Assign. Proposals
    // are forwarded to the leader, whose state includes committed Assign.
    let app = Router::new()
        .route("/shard/sessions/{session}", get(|Path(session): Path<String>| async move {
            Json(json!({"found": "here", "value": {
                "id": session, "agent": "echo", "last_sequence": 0,
                "inbox": 0, "active": null, "turns_completed": 0,
                "placement": "live", "tenant": null
            }}))
        }))
        .route("/shard/propose", post(|State(state): State<Arc<Mutex<ShardState>>>, Json(command): Json<Command>| async move {
            Json(Proposed { response: state.lock().apply(command, &mut Vec::new()), index: 1 })
        }))
        .with_state(state);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("topology.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&crate::cluster::Topology {
            directory_shard: 0,
            shards: BTreeMap::from([(0, BTreeMap::from([(1, addr)]))]),
        })
        .unwrap(),
    )
    .unwrap();
    (Gateway::new(TopologySource { path }), dir)
}

#[tokio::test]
async fn tenant_lookup_uses_committed_assignment_not_lagging_replica() {
    let session = SessionId::new();
    let mut state = ShardState::default();
    state.sessions.insert(
        session,
        SessionState {
            tenant: Some("org-a".into()),
            ..Default::default()
        },
    );
    let (gateway, _dir) = gateway(Arc::new(Mutex::new(state))).await;
    gateway.cache.insert(session, 0);
    let tenant = gateway.session_tenant(session).await.unwrap();
    assert_eq!(tenant.as_deref(), Some("org-a"));
    let mut claims = OrgTokenClaims {
        sub: "user-1".into(),
        org: "org-a".into(),
        dp: "dp-local".into(),
        scope: "sessions:write".into(),
        iat: 0,
        exp: 1,
        jti: "token".into(),
    };
    assert!(claims.may_drive(tenant.as_deref()));
    claims.org = "org-b".into();
    assert!(!claims.may_drive(tenant.as_deref()));
}

#[tokio::test]
async fn tenant_lookup_does_not_cache_before_assignment() {
    let session = SessionId::new();
    let state = Arc::new(Mutex::new(ShardState::default()));
    state
        .lock()
        .sessions
        .insert(session, SessionState::default());
    let (gateway, _dir) = gateway(state.clone()).await;
    gateway.cache.insert(session, 0);
    assert_eq!(gateway.session_tenant(session).await.unwrap(), None);
    state.lock().apply(
        Command::Assign {
            session,
            tenant: "org-a".into(),
            labels: Default::default(),
        },
        &mut Vec::new(),
    );
    assert_eq!(
        gateway.session_tenant(session).await.unwrap().as_deref(),
        Some("org-a")
    );
}

#[test]
fn tenant_lookup_preserves_missing_and_moved_sessions() {
    let session = SessionId::new();
    let mut state = ShardState::default();
    assert!(matches!(
        state.apply(Command::Tenant { session }, &mut Vec::new()),
        Response::NotFound
    ));
    state.forwarded.insert(
        session,
        Left {
            history_branch: None,
            mutation_revision: 0,
            mutable_projection: false,
            shard: 2,
            generation: 1,
        },
    );
    assert!(matches!(
        state.apply(Command::Tenant { session }, &mut Vec::new()),
        Response::Moved { shard: 2 }
    ));
}

#[tokio::test]
async fn tenant_and_placement_reads_do_not_propose() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let session = SessionId::new();
    let mut state = ShardState::default();
    state.sessions.insert(
        session,
        SessionState {
            tenant: Some("org-a".into()),
            ..Default::default()
        },
    );
    let state = Arc::new(Mutex::new(state));
    let proposals = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let app = Router::new()
        .route(
            "/shard/query",
            post(
                |State((state, _)): State<(Arc<Mutex<ShardState>>, Arc<AtomicUsize>)>,
                 Json(command): Json<Command>| async move {
                    let state = state.lock();
                    Json(match command {
                        Command::Tenant { session } => state.tenant_response(session),
                        Command::Locate { session } => state.locate_response(session),
                        _ => panic!("query must be read-only"),
                    })
                },
            ),
        )
        .route(
            "/shard/propose",
            post(
                |State((state, proposals)): State<(Arc<Mutex<ShardState>>, Arc<AtomicUsize>)>,
                 Json(command): Json<Command>| async move {
                    proposals.fetch_add(1, Ordering::Relaxed);
                    Json(Proposed {
                        response: state.lock().apply(command, &mut Vec::new()),
                        index: 1,
                    })
                },
            ),
        )
        .with_state((state, proposals.clone()));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("topology.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&crate::cluster::Topology {
            directory_shard: 0,
            shards: BTreeMap::from([(0, BTreeMap::from([(1, addr)]))]),
        })
        .unwrap(),
    )
    .unwrap();
    let gateway = Gateway::new(TopologySource { path });
    gateway.cache.insert(session, 0);
    assert_eq!(
        gateway.session_tenant(session).await.unwrap().as_deref(),
        Some("org-a")
    );
    assert!(gateway.placement(session).await.unwrap().is_none());
    assert_eq!(proposals.load(Ordering::Relaxed), 0);
}

/// A wait whose shard does not answer still answers by its deadline, with
/// "not yet" (G1 on the Mac mini: one wait ran past a minute).
#[tokio::test]
async fn a_wait_on_a_silent_shard_answers_not_yet_by_its_deadline() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let app = Router::new()
        .route(
            "/shard/directory/{session}",
            get(|| async { Json(json!({"shard": 0, "generation": 1})) }),
        )
        .route(
            "/shard/sessions/{session}/wait",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(3600)).await;
                Json(json!({}))
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("topology.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&crate::cluster::Topology {
            directory_shard: 0,
            shards: BTreeMap::from([(0, BTreeMap::from([(1, addr)]))]),
        })
        .unwrap(),
    )
    .unwrap();
    let gw = Gateway::new(TopologySource { path });
    let session = SessionId::new();
    let started = Instant::now();
    let answer = wait(
        State(gw),
        Path(session.to_string()),
        Query(WaitQuery {
            turns: 1,
            timeout_ms: Some(100),
        }),
    )
    .await;
    let took = started.elapsed();
    assert_eq!(answer.err().map(|(status, _)| status), Some(WAIT_NOT_YET));
    assert!(
        took < Duration::from_millis(100) + WAIT_MARGIN + Duration::from_secs(1),
        "answered after {took:?}"
    );
}
