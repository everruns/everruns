//! Plane credentials must never authorize another plane's organizations.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use base64::Engine as _;
use everruns_contracts::dataplane_seal as seal;
use everruns_contracts::runtime::capabilities::injected::{
    SESSION_TOKEN_AUDIENCE, SESSION_TOKEN_TYP, SessionTokenClaims,
};
use everruns_core::mcp::session_token::{SessionTokenRequest, SessionTokenSigner};
use everruns_server::domains::data_plane::{ControlPlane, Link, credentials, org_public};
use everruns_server::injected::routes;
use everruns_server::storage::{CreateOrganizationRow, EncryptionService, StorageBackend};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

struct Fixture {
    api: axum::Router,
    cp: ControlPlane,
    keys: [seal::Key; 2],
    tokens: [String; 2],
}

async fn fixture() -> Fixture {
    let db = Arc::new(StorageBackend::test_database());
    let encryption = Arc::new(
        EncryptionService::new("kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &[]).unwrap(),
    );
    let cp = ControlPlane::new(db.clone(), Some(encryption.clone()), Link::default());
    let keys = [seal::random_key(), seal::random_key()];
    let tokens = [
        format!("plane-a-{}", uuid::Uuid::new_v4()),
        format!("plane-b-{}", uuid::Uuid::new_v4()),
    ];
    for (index, plane) in ["plane-a", "plane-b"].into_iter().enumerate() {
        cp.db
            .dp_upsert_data_plane(plane, "http://127.0.0.1:1", "http://127.0.0.1:1")
            .await
            .unwrap();
        credentials::configure(
            &cp,
            plane,
            credentials::CredentialInput {
                dp_key: base64::engine::general_purpose::STANDARD.encode(keys[index]),
                token: tokens[index].clone(),
            },
        )
        .await
        .unwrap();
        let org = index as i64 + 2;
        cp.db
            .create_organization_with_id(
                org,
                CreateOrganizationRow {
                    public_id: org_public(org),
                    name: format!("plane organization {org}"),
                    created_by: None,
                },
            )
            .await
            .unwrap();
        cp.db
            .dp_insert_org(
                org,
                plane,
                "org-key",
                &cp.encryption()
                    .unwrap()
                    .encrypt(&seal::random_key())
                    .unwrap(),
            )
            .await
            .unwrap();
    }
    let ctx = everruns_server::domains::common::Ctx::minimal(
        everruns_core::Caller::internal(2),
        db.clone(),
        Some(encryption),
        Arc::new(everruns_core::DefaultPermissionResolver),
    );
    let api = everruns_server::api::data_plane::routes(everruns_server::api::state::ApiState::new(
        ctx,
        everruns_server::auth::AuthState::builtin(everruns_server::auth::AuthConfig::default(), db),
    ));
    Fixture {
        api,
        cp,
        keys,
        tokens,
    }
}

async fn post(
    app: &axum::Router,
    path: &str,
    authorization: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::post(path)
                .header("authorization", authorization)
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let body = serde_json::from_slice(&body)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned()));
    (status, body)
}

fn signer(key: &seal::Key) -> SessionTokenSigner {
    SessionTokenSigner::from_secret(seal::SESSION_TOKEN_ISSUER, &seal::session_token_secret(key))
        .unwrap()
}

#[tokio::test]
async fn hosted_endpoint_verifies_the_organization_owners_key_even_without_a_kid() {
    let f = fixture().await;
    // Exercise production startup wiring: no opt-in verifier can bypass the
    // placement-bound provider installed by from_env.
    let state = everruns_server::injected::from_env(
        f.cp.db.clone(),
        Some(Arc::new(f.cp.encryption().unwrap().clone())),
        "http://localhost/api",
    )
    .await;
    let definition = state
        .definitions()
        .into_iter()
        .find(|definition| definition.name() == "email")
        .unwrap();
    let path = format!("/v1/injected/{}/mcp", definition.name());
    let app = routes(Arc::new(state), "/v1");
    let request = SessionTokenRequest {
        session_id: uuid::Uuid::new_v4(),
        capability_id: definition.id(),
        audience: SESSION_TOKEN_AUDIENCE.into(),
    };
    let a = signer(&f.keys[0]);
    let b = signer(&f.keys[1]);
    let correct_a = a.sign(&request, Some(org_public(2))).unwrap();
    let claims_a = jsonwebtoken::dangerous::insecure_decode::<SessionTokenClaims>(&correct_a)
        .unwrap()
        .claims;
    let correct_b = b.sign(&request, Some(org_public(3))).unwrap();
    let forged = a.sign(&request, Some(org_public(3))).unwrap();
    let claims = jsonwebtoken::dangerous::insecure_decode::<SessionTokenClaims>(&forged)
        .unwrap()
        .claims;
    // A node of the previous version signs with the derived Ed25519 key.
    let previous = SessionTokenSigner::from_pkcs8(
        seal::SESSION_TOKEN_ISSUER,
        &seal::session_token_pkcs8(&f.keys[0]),
    )
    .unwrap();
    let kid_b = jsonwebtoken::decode_header(&correct_b).unwrap().kid;
    let secret_a =
        jsonwebtoken::EncodingKey::from_secret(&seal::session_token_secret(&f.keys[0])).unwrap();
    let mut tokens = vec![
        (
            previous.sign(&request, Some(org_public(2))).unwrap(),
            StatusCode::OK,
        ),
        (
            previous.sign(&request, Some(org_public(3))).unwrap(),
            StatusCode::UNAUTHORIZED,
        ),
        (correct_a, StatusCode::OK),
        (correct_b, StatusCode::OK),
        (forged, StatusCode::UNAUTHORIZED),
    ];
    let mut no_kid = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
    no_kid.typ = Some(SESSION_TOKEN_TYP.into());
    tokens.push((
        jsonwebtoken::encode(&no_kid, &claims_a, &secret_a).unwrap(),
        StatusCode::OK,
    ));
    for kid in [None, kid_b] {
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
        header.typ = Some(SESSION_TOKEN_TYP.into());
        header.kid = kid;
        tokens.push((
            jsonwebtoken::encode(&header, &claims, &secret_a).unwrap(),
            StatusCode::UNAUTHORIZED,
        ));
    }
    for (token, expected) in tokens {
        let response = app
            .clone()
            .oneshot(
                Request::post(&path)
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }
}

#[tokio::test]
async fn link_tokens_cannot_spoof_a_feed_plane_or_an_allowance_organization() {
    let f = fixture().await;
    for (token_index, plane, expected) in [
        (0, "plane-a", StatusCode::OK),
        (1, "plane-b", StatusCode::OK),
        (0, "plane-b", StatusCode::UNAUTHORIZED),
        (1, "plane-a", StatusCode::UNAUTHORIZED),
    ] {
        let authorization = format!("Bearer {}", f.tokens[token_index]);
        let (status, reply) = post(&f.api, "/dp/v1/feed", &authorization,
            json!({"data_plane":plane,"source":format!("{plane}-source"),"incarnation":1,"records":[]})).await;
        assert_eq!(status, expected, "{reply}");
    }
    let authorization = format!("Bearer {}", f.tokens[0]);
    let (status, reply) = post(
        &f.api,
        &format!("/dp/v1/tenants/{}/allowances", org_public(3)),
        &authorization,
        json!({"request_id":"forged","shard":"a","incarnation":1,"want_micros":1,"settlements":[]}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{reply}");
}

#[tokio::test]
async fn credentials_are_encrypted_unique_and_follow_a_plane_rename() {
    let f = fixture().await;
    let row =
        f.cp.db
            .dp_link_credentials("plane-a")
            .await
            .unwrap()
            .unwrap();
    assert_eq!(
        f.cp.encryption()
            .unwrap()
            .decrypt(&row.wrapping_key_encrypted)
            .unwrap(),
        f.keys[0]
    );
    assert_eq!(
        f.cp.encryption()
            .unwrap()
            .decrypt_to_string(&row.token_encrypted)
            .unwrap(),
        f.tokens[0]
    );
    assert_ne!(row.token_encrypted.as_slice(), f.tokens[0].as_bytes());
    for (key, token) in [
        (f.keys[0], f.tokens[1].clone()),
        (f.keys[1], f.tokens[0].clone()),
    ] {
        assert!(
            credentials::configure(
                &f.cp,
                "plane-b",
                credentials::CredentialInput {
                    dp_key: base64::engine::general_purpose::STANDARD.encode(key),
                    token,
                }
            )
            .await
            .is_err(),
            "a key/token cannot be assigned to another plane"
        );
    }
    assert!(
        f.cp.db
            .dp_rename_data_plane("plane-a", "plane-b")
            .await
            .is_err()
    );
    assert_eq!(
        f.cp.db.dp_org(2).await.unwrap().unwrap().data_plane_id,
        "plane-a"
    );
    f.cp.db
        .dp_rename_data_plane("plane-a", "renamed-a")
        .await
        .unwrap();
    assert_eq!(
        f.cp.db
            .dp_link_credentials("plane-a")
            .await
            .unwrap()
            .unwrap()
            .data_plane_id,
        "renamed-a"
    );
    assert_eq!(
        credentials::token_plane(&f.cp, &f.tokens[0])
            .await
            .unwrap()
            .as_deref(),
        Some("renamed-a")
    );
    let link = credentials::link_for(&f.cp, "renamed-a").await.unwrap();
    assert_eq!(link.dp_key, Some(f.keys[0]));
    assert_eq!(link.token, Some(f.tokens[0].clone()));
    assert!(
        credentials::same_plane(&f.cp, "renamed-a", "plane-a")
            .await
            .unwrap()
    );
    assert!(
        !credentials::same_plane(&f.cp, "renamed-a", "plane-b")
            .await
            .unwrap()
    );
    let (status, reply) = post(
        &f.api,
        "/dp/v1/feed",
        &format!("Bearer {}", f.tokens[0]),
        json!({"data_plane":"plane-a","source":"rename-source","incarnation":1,"records":[]}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "old-name reports stay authenticated during rename: {reply}"
    );
    f.cp.db
        .dp_rename_data_plane("plane-a", "renamed-a")
        .await
        .unwrap();
}

#[tokio::test]
async fn outbound_clients_select_the_addressed_planes_credentials_without_a_global_link() {
    use axum::{Json, Router, extract::State, http::HeaderMap, routing::get};
    let f = fixture().await;
    for (index, plane) in ["plane-a", "plane-b"].into_iter().enumerate() {
        let app = Router::new()
            .route(
                "/v1/namespaces/{ns}/check",
                get(
                    |State(expected): State<String>, headers: HeaderMap| async move {
                        Json(json!(
                            headers
                                .get("authorization")
                                .and_then(|value| value.to_str().ok())
                                == Some(expected.as_str())
                        ))
                    },
                ),
            )
            .with_state(format!("Bearer {}", f.tokens[index]));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        f.cp.db
            .dp_upsert_data_plane(plane, &url, &url)
            .await
            .unwrap();
        let client = everruns_server::domains::data_plane::for_org(&f.cp, index as i64 + 2)
            .await
            .unwrap();
        assert_eq!(
            client
                .namespace("org-check", reqwest::Method::GET, "/check", None)
                .await
                .unwrap(),
            true
        );
        let link = credentials::link_for(&f.cp, plane).await.unwrap();
        assert_eq!(link.dp_key, Some(f.keys[index]));
        server.abort();
    }
}

#[tokio::test]
async fn a_legacy_link_is_usable_for_one_plane_and_fails_closed_when_ambiguous() {
    let db = Arc::new(StorageBackend::test_database());
    let encryption = Arc::new(
        EncryptionService::new("kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &[]).unwrap(),
    );
    let key = seal::random_key();
    let token = format!("legacy-{}", uuid::Uuid::new_v4());
    let cp = ControlPlane::new(
        db,
        Some(encryption),
        Link {
            dp_key: Some(key),
            token: Some(token.clone()),
        },
    );
    cp.db
        .dp_upsert_data_plane("legacy", "http://localhost:1", "http://localhost:1")
        .await
        .unwrap();
    cp.db
        .dp_insert_org(
            2,
            "legacy",
            "org-key",
            &cp.encryption()
                .unwrap()
                .encrypt(&seal::random_key())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        credentials::link_for(&cp, "legacy").await.unwrap().dp_key,
        Some(key)
    );
    assert_eq!(
        credentials::token_plane(&cp, &token)
            .await
            .unwrap()
            .as_deref(),
        Some("legacy")
    );
    let signed = signer(&key)
        .sign(
            &SessionTokenRequest {
                session_id: uuid::Uuid::new_v4(),
                capability_id: "injected:probe".into(),
                audience: SESSION_TOKEN_AUDIENCE.into(),
            },
            Some(org_public(2)),
        )
        .unwrap();
    assert!(
        credentials::verify_session(&cp, &signed, SESSION_TOKEN_AUDIENCE, "injected:probe")
            .await
            .is_ok()
    );
    cp.db
        .dp_upsert_data_plane("other", "http://localhost:2", "http://localhost:2")
        .await
        .unwrap();
    // A registered plane without organizations leaves the link unambiguous,
    // and it gets no authority from it.
    assert!(credentials::link_for(&cp, "legacy").await.is_ok());
    assert!(credentials::link_for(&cp, "other").await.is_err());
    assert_eq!(
        credentials::token_plane(&cp, &token)
            .await
            .unwrap()
            .as_deref(),
        Some("legacy")
    );
    // Organizations on two planes make it ambiguous: fail closed.
    cp.db
        .dp_insert_org(
            3,
            "other",
            "org-key-3",
            &cp.encryption()
                .unwrap()
                .encrypt(&seal::random_key())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(credentials::link_for(&cp, "legacy").await.is_err());
    assert!(
        credentials::token_plane(&cp, &token)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        credentials::verify_session(&cp, &signed, SESSION_TOKEN_AUDIENCE, "injected:probe")
            .await
            .is_err()
    );

    // Global credentials cannot be reassigned to another unconfigured plane.
    assert!(
        credentials::configure(
            &cp,
            "other",
            credentials::CredentialInput {
                dp_key: base64::engine::general_purpose::STANDARD.encode(key),
                token: format!("other-{}", uuid::Uuid::new_v4()),
            },
        )
        .await
        .is_err()
    );
    credentials::configure(
        &cp,
        "other",
        credentials::CredentialInput {
            dp_key: base64::engine::general_purpose::STANDARD.encode(seal::random_key()),
            token: format!("fresh-{}", uuid::Uuid::new_v4()),
        },
    )
    .await
    .unwrap();
    assert!(credentials::link_for(&cp, "legacy").await.is_err());
    assert!(
        credentials::token_plane(&cp, &token)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        credentials::verify_session(&cp, &signed, SESSION_TOKEN_AUDIENCE, "injected:probe")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn feed_isolates_usage_and_cursors_but_keeps_valid_siblings_progressing() {
    use everruns_contracts::dataplane::{FeedBatch, FeedRecord, Record};
    let f = fixture().await;
    let usage = |org: i64, index: u64| FeedRecord {
        labels: Default::default(),
        index,
        ordinal: 0,
        org_id: org_public(org),
        at_unix_ms: 1_800_000_000_000,
        record: Record::Usage {
            session_id: "s1".into(),
            turn_id: "t1".into(),
            attempt_id: format!("attempt-{index}"),
            unresolved: false,
            agent_id: "ak_1".into(),
            agent_hash: String::new(),
            provider: "openrouter".into(),
            model: "muse-1.3-contributor".into(),
            input_tokens: 10,
            output_tokens: 5,
            cached_tokens: 0,
            cost_micros: 1000,
            kind: "model".into(),
        },
    };
    let batch = FeedBatch {
        data_plane: "plane-a".into(),
        source: "shared-source".into(),
        incarnation: 1,
        records: vec![usage(3, 1), usage(2, 2)],
    };
    for _ in 0..2 {
        let (status, reply) = post(
            &f.api,
            "/dp/v1/feed",
            &format!("Bearer {}", f.tokens[0]),
            serde_json::to_value(&batch).unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{reply}");
        assert_eq!(reply["stored_through"], json!([2, 0]), "{reply}");
    }
    drain_feed_core(&f.cp).await;
    for (org, cost, count) in [(2_i64, 1000_i64, 1_i64), (3, 0, 0)] {
        let stored: i64 =
            sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = $1")
                .bind(org)
                .fetch_one(f.cp.db.pool())
                .await
                .unwrap();
        assert_eq!(stored, cost);
        let journal: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM usage_journal WHERE org_id = $1 AND source_type = 'data_plane'",
        )
        .bind(org)
        .fetch_one(f.cp.db.pool())
        .await
        .unwrap();
        assert_eq!(journal, count);
    }
    let (status, reply) = post(
        &f.api,
        "/dp/v1/feed",
        &format!("Bearer {}", f.tokens[1]),
        json!({"data_plane":"plane-b","source":"shared-source","incarnation":1,"records":[]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(
        reply["stored_through"],
        json!([0, 0]),
        "the other plane has an independent cursor: {reply}"
    );
    // Identical attempt ids in different organizations must each be metered.
    let other = FeedBatch {
        data_plane: "plane-b".into(),
        source: "shared-source".into(),
        incarnation: 1,
        records: vec![usage(3, 2)],
    };
    let (status, reply) = post(
        &f.api,
        "/dp/v1/feed",
        &format!("Bearer {}", f.tokens[1]),
        serde_json::to_value(other).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    drain_feed_core(&f.cp).await;
    let cost: i64 = sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = 3")
        .fetch_one(f.cp.db.pool())
        .await
        .unwrap();
    assert_eq!(cost, 1000);
    // Old unscoped journal entries still suppress replay within their own org.
    sqlx::query("INSERT INTO usage_journal (org_id, kind, source_type, source_id) VALUES (2, 'llm_generation', 'data_plane', 'attempt-3')")
        .execute(f.cp.db.pool()).await.unwrap();
    let legacy = FeedBatch {
        data_plane: "plane-a".into(),
        source: "shared-source".into(),
        incarnation: 1,
        records: vec![usage(2, 3)],
    };
    let (status, reply) = post(
        &f.api,
        "/dp/v1/feed",
        &format!("Bearer {}", f.tokens[0]),
        serde_json::to_value(legacy).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    drain_feed_core(&f.cp).await;
    let cost: i64 = sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = 2")
        .fetch_one(f.cp.db.pool())
        .await
        .unwrap();
    assert_eq!(cost, 1000);
}

#[tokio::test]
async fn legacy_live_rename_materializes_credentials_and_keeps_old_reports_working() {
    let db = Arc::new(StorageBackend::test_database());
    let key = seal::random_key();
    let cp = ControlPlane::new(
        db,
        Some(Arc::new(
            EncryptionService::new("kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &[])
                .unwrap(),
        )),
        Link {
            dp_key: Some(key),
            token: Some("legacy-token".into()),
        },
    );
    cp.db
        .dp_upsert_data_plane("old", "http://localhost:1", "http://localhost:1")
        .await
        .unwrap();
    credentials::prepare_rename(&cp, "old", "new")
        .await
        .unwrap();
    cp.db
        .dp_set_feed_position("existing-source", 1, (7, 0))
        .await
        .unwrap();
    let old_cursor = cp
        .db
        .dp_feed_cursor("existing-source", "old")
        .await
        .unwrap();
    assert_eq!(
        old_cursor, "existing-source",
        "preserve the legacy position"
    );
    cp.db.dp_rename_data_plane("old", "new").await.unwrap();
    assert_eq!(
        credentials::token_plane(&cp, "legacy-token")
            .await
            .unwrap()
            .as_deref(),
        Some("new")
    );
    assert!(credentials::same_plane(&cp, "new", "old").await.unwrap());
    assert_eq!(
        cp.db
            .dp_feed_cursor("existing-source", "new")
            .await
            .unwrap(),
        old_cursor
    );
    assert_eq!(
        cp.db.dp_feed_position(&old_cursor, 1).await.unwrap(),
        Some((7, 0))
    );
    assert_eq!(
        credentials::link_for(&cp, "new").await.unwrap().dp_key,
        Some(key)
    );
    credentials::prepare_rename(&cp, "old", "new")
        .await
        .unwrap();
    cp.db.dp_rename_data_plane("old", "new").await.unwrap();
}

#[tokio::test]
async fn feed_cannot_overwrite_another_organizations_existing_summary() {
    use everruns_contracts::dataplane::{FeedBatch, FeedRecord, Record};
    let f = fixture().await;
    sqlx::query("INSERT INTO dp_session_summaries (session_id, org_id, data_plane_id, agent_id, session_version, title, status, created_at, last_activity_at)
        VALUES ('existing-session', 3, 'plane-b', 'agent-b', 1, 'private title', 'idle', now(), now())")
        .execute(f.cp.db.pool()).await.unwrap();
    let batch = FeedBatch {
        data_plane: "plane-a".into(),
        source: "summary-source".into(),
        incarnation: 1,
        records: vec![FeedRecord {
            labels: Default::default(),
            index: 1,
            ordinal: 0,
            org_id: org_public(2),
            at_unix_ms: 1_800_000_000_000,
            record: Record::Session {
                history_branch: None,
                projection_only: false,
                session_id: "existing-session".into(),
                session_version: 999,
                agent_id: "agent-a".into(),
                title: "forged title".into(),
                status: "failed".into(),
                created_unix_ms: 1_800_000_000_000,
                last_activity_unix_ms: 1_800_000_000_000,
                turns: 1,
                cost_micros: 0,
                last_turn: "failed".into(),
            },
        }],
    };
    let (status, reply) = post(
        &f.api,
        "/dp/v1/feed",
        &format!("Bearer {}", f.tokens[0]),
        serde_json::to_value(batch).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    drain_feed_core(&f.cp).await;
    let stored: (i64, String, String, i64) = sqlx::query_as("SELECT org_id, data_plane_id, title, session_version FROM dp_session_summaries WHERE session_id = 'existing-session'")
        .fetch_one(f.cp.db.pool()).await.unwrap();
    assert_eq!(stored, (3, "plane-b".into(), "private title".into(), 1));
}

#[tokio::test]
async fn registered_credentials_rotate_without_the_previous_encryption_key() {
    use everruns_server::storage::{ENCRYPTED_COLUMNS, encryption_rotation};
    let f = fixture().await;
    let next = format!(
        "next:{}",
        base64::engine::general_purpose::STANDARD.encode(seal::random_key())
    );
    let old = "kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    let rotating = EncryptionService::new(&next, &[old]).unwrap();
    let columns: Vec<_> = ENCRYPTED_COLUMNS
        .iter()
        .filter(|column| column.table == "dp_link_credentials")
        .collect();
    assert_eq!(columns.len(), 2);
    for column in columns {
        assert_eq!(
            encryption_rotation::process_table(f.cp.db.pool(), &rotating, column, 1, false)
                .await
                .unwrap(),
            (2, 2)
        );
        assert_eq!(
            encryption_rotation::process_table(f.cp.db.pool(), &rotating, column, 1, false)
                .await
                .unwrap(),
            (2, 0)
        );
    }
    let mut cp = f.cp.clone();
    cp.encryption = Some(Arc::new(EncryptionService::new(&next, &[]).unwrap()));
    for (index, id) in ["plane-a", "plane-b"].into_iter().enumerate() {
        let link = credentials::link_for(&cp, id).await.unwrap();
        assert_eq!(link.dp_key, Some(f.keys[index]));
        assert_eq!(link.token.as_deref(), Some(f.tokens[index].as_str()));
        assert_eq!(
            credentials::token_plane(&cp, &f.tokens[index])
                .await
                .unwrap()
                .as_deref(),
            Some(id)
        );
    }
}

#[tokio::test]
async fn cached_allowance_ids_cannot_return_another_planes_grant_or_commit_settlements() {
    let f = fixture().await;
    let path = |org| format!("/dp/v1/tenants/{}/allowances", org_public(org));
    let body = |id: &str, amount| {
        json!({
            "request_id": id, "shard": "shard-0", "incarnation": 1,
            "want_micros": amount, "settlements": [],
        })
    };
    let request_a = format!("shard-0/1/{}/0", org_public(2));
    let request_b = format!("shard-0/1/{}/0", org_public(3));
    let auth_a = format!("Bearer {}", f.tokens[0]);
    let auth_b = format!("Bearer {}", f.tokens[1]);
    let (status, a) = post(&f.api, &path(2), &auth_a, body(&request_a, 1000)).await;
    assert_eq!(status, StatusCode::OK, "{a}");
    assert_eq!(a["granted_micros"], 1000);
    let (status, b) = post(&f.api, &path(3), &auth_b, body(&request_b, 2000)).await;
    assert_eq!(status, StatusCode::OK, "{b}");
    assert_eq!(b["granted_micros"], 2000);

    // Both callers are correctly authenticated for their own placement. The
    // attack is the opaque cached ID, not access to the other org's endpoint.
    let mut attack = body(&request_a, 9000);
    attack["settlements"] = json!([
        { "grant_id": b["grant_id"], "used_micros": 1500, "reserved_micros": 0, "closed": true },
        { "grant_id": a["grant_id"], "used_micros": 999, "reserved_micros": 0, "closed": true }
    ]);
    let (status, refused) = post(&f.api, &path(3), &auth_b, attack).await;
    assert!(
        !status.is_success(),
        "a foreign legacy request-ID collision must fail closed: {refused}"
    );
    assert!(
        refused.get("grant_id").is_none(),
        "a foreign cached grant must never be returned"
    );
    for (org, grant, expected) in [(2_i64, &a, 1000_i64), (3, &b, 2000)] {
        let totals: (i64, i64) = sqlx::query_as("SELECT count(*)::bigint, COALESCE(sum(granted_micros),0)::bigint FROM dp_grants WHERE org_id = $1")
            .bind(org).fetch_one(f.cp.db.pool()).await.unwrap();
        assert_eq!(
            totals,
            (1, expected),
            "collision allocated no additional money"
        );
        let settled: (i64, bool) =
            sqlx::query_as("SELECT used_micros, closed FROM dp_grants WHERE grant_id = $1")
                .bind(grant["grant_id"].as_str().unwrap())
                .fetch_one(f.cp.db.pool())
                .await
                .unwrap();
        assert_eq!(
            settled,
            (0, false),
            "collision rolled back both own and foreign settlement attempts"
        );
    }
    // The old owner's receipt and each valid caller's normal idempotence
    // remain unchanged after the rejected cross-plane request.
    for (org, auth, id, original) in [(2, &auth_a, &request_a, &a), (3, &auth_b, &request_b, &b)] {
        let (status, replay) = post(&f.api, &path(org), auth, body(id, 90_000)).await;
        assert_eq!(status, StatusCode::OK, "{replay}");
        assert_eq!(&replay, original);
    }
}

/// The hosted plane was renamed (dp-live -> us-east-1) before link
/// credentials existed; the rename keeps the former row. Upgrading must not
/// read that row as a second plane: the environment link, session tokens and
/// the existing feed position all stay with the renamed plane.
#[tokio::test]
async fn a_plane_renamed_before_credentials_keeps_the_environment_link() {
    let db = Arc::new(StorageBackend::test_database());
    let key = seal::random_key();
    let token = format!("env-{}", uuid::Uuid::new_v4());
    let cp = ControlPlane::new(
        db,
        Some(Arc::new(
            EncryptionService::new("kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &[])
                .unwrap(),
        )),
        Link {
            dp_key: Some(key),
            token: Some(token.clone()),
        },
    );
    cp.db
        .dp_upsert_data_plane("dp-live", "http://localhost:1", "http://localhost:1")
        .await
        .unwrap();
    cp.db
        .dp_insert_org(
            2,
            "dp-live",
            "org-key",
            &cp.encryption()
                .unwrap()
                .encrypt(&seal::random_key())
                .unwrap(),
        )
        .await
        .unwrap();
    cp.db
        .dp_set_feed_position("shard-0", 1, (41, 0))
        .await
        .unwrap();
    // The rename as it ran before this release: no credentials to carry.
    cp.db
        .dp_rename_data_plane("dp-live", "us-east-1")
        .await
        .unwrap();
    assert!(
        cp.db.dp_data_plane("dp-live").await.unwrap().is_some(),
        "the former row is kept"
    );

    assert_eq!(
        credentials::token_plane(&cp, &token)
            .await
            .unwrap()
            .as_deref(),
        Some("us-east-1")
    );
    assert_eq!(
        credentials::link_for(&cp, "us-east-1")
            .await
            .unwrap()
            .dp_key,
        Some(key)
    );
    assert!(credentials::link_for(&cp, "dp-live").await.is_err());
    let signed = signer(&key)
        .sign(
            &SessionTokenRequest {
                session_id: uuid::Uuid::new_v4(),
                capability_id: "injected:probe".into(),
                audience: SESSION_TOKEN_AUDIENCE.into(),
            },
            Some(org_public(2)),
        )
        .unwrap();
    assert!(
        credentials::verify_session(&cp, &signed, SESSION_TOKEN_AUDIENCE, "injected:probe")
            .await
            .is_ok()
    );
    let cursor = cp.db.dp_feed_cursor("shard-0", "us-east-1").await.unwrap();
    assert_eq!(cursor, "shard-0", "keep the stored feed position");
    assert_eq!(
        cp.db.dp_feed_position(&cursor, 1).await.unwrap(),
        Some((41, 0))
    );
}

async fn drain_feed_core(cp: &ControlPlane) {
    for _ in 0..32 {
        everruns_server::domains::data_plane::feed_worker::process_one(cp, &[], false)
            .await
            .unwrap();
    }
}
