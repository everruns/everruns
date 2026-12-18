//! Connected AI clients (MCP OAuth grants), end to end.
//!
//! Drives the real flow in [`AuthMode::Full`]: register a client, approve it on
//! the consent page, exchange the code, then check the token on the `/mcp`
//! authentication path, list the client over the REST API, revoke it, and
//! confirm the token, its refresh token and a re-approval behave.
//!
//! Run with: `cargo test -p everruns-server --test domain mcp_connected_clients_test::`

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use everruns_server::api::state::ApiState;
use everruns_server::auth::backend::AuthBackend;
use everruns_server::auth::config::{AuthConfig, AuthMode, JwtConfig};
use everruns_server::auth::middleware::{AuthUser, extract_mcp_auth_user};
use everruns_server::auth::pat_scope::PatScope;
use everruns_server::auth::{self, AuthState, BuiltinAuthBackend};
use everruns_server::services::CapabilityService;
use everruns_server::storage::StorageBackend;

const REDIRECT_URI: &str = "http://localhost:9999/callback";
// RFC 7636 Appendix B test vector.
const CODE_VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CODE_CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

struct Harness {
    router: Router,
    auth_state: AuthState,
    db: Arc<StorageBackend>,
}

fn harness() -> Harness {
    let db = Arc::new(StorageBackend::test_database());
    let config = AuthConfig {
        mode: AuthMode::Full,
        frontend_url: "http://localhost:3000".to_string(),
        jwt: JwtConfig {
            secret: "test-secret-for-connected-clients".to_string(),
            access_token_lifetime: Duration::from_secs(900),
            refresh_token_lifetime: Duration::from_secs(86400),
        },
        ..Default::default()
    };
    let backend = BuiltinAuthBackend::new(
        config.clone(),
        db.clone(),
        Arc::new(everruns_server::platform::oss_host_composition()),
    );
    let auth_state = AuthState::new(config, Arc::new(backend.clone()));
    let api_state = ApiState::basic(
        db.clone(),
        None,
        Arc::new(CapabilityService::new(db.clone(), None)),
        auth_state.clone(),
    );
    let mut router = auth::routes(backend.clone())
        .merge(everruns_server::api::connected_clients::routes(api_state));
    if let Some(public) = backend.public_routes() {
        router = router.merge(public);
    }
    Harness {
        router,
        auth_state,
        db,
    }
}

/// Register a user who owns an organization of their own (registration alone
/// leaves a user without one until onboarding). Returns the session cookie
/// and the organization's public id.
async fn register_owner(router: &Router, db: &StorageBackend, prefix: &str) -> (String, String) {
    let email = unique_email(prefix);
    let cookie = register_user(router, &email).await;
    let user = db.get_user_by_email(&email).await.unwrap().unwrap();
    let public_id = format!("org_{}", uuid::Uuid::now_v7().simple());
    let org = db
        .create_organization(everruns_server::storage::CreateOrganizationRow {
            public_id: public_id.clone(),
            name: format!("{prefix} org"),
            created_by: Some(user.id),
        })
        .await
        .unwrap();
    db.add_organization_member(org.org_id, user.id, "owner")
        .await
        .unwrap();
    (cookie, public_id)
}

async fn send(
    router: &Router,
    method: Method,
    uri: &str,
    body: Option<(&str, String)>,
    cookie: Option<&str>,
) -> (StatusCode, HeaderMap, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some((content_type, _)) = &body {
        builder = builder.header(header::CONTENT_TYPE, *content_type);
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    let req = builder
        .body(body.map(|(_, b)| Body::from(b)).unwrap_or_else(Body::empty))
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (status, headers, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn register_user(router: &Router, email: &str) -> String {
    let (status, headers, body) = send(
        router,
        Method::POST,
        "/v1/platform/auth/register",
        Some((
            "application/json",
            json!({"name": "Ava Clients", "email": email, "password": "longenough123"}).to_string(),
        )),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let cookie = headers
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap())
        .find(|c| c.starts_with("access_token="))
        .expect("session cookie");
    cookie.split(';').next().unwrap().to_string()
}

async fn register_client(router: &Router) -> String {
    let (status, _, body) = send(
        router,
        Method::POST,
        "/oauth/register",
        Some((
            "application/json",
            json!({"client_name": "Cursor", "redirect_uris": [REDIRECT_URI]}).to_string(),
        )),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    serde_json::from_str::<Value>(&body).unwrap()["client_id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Approve the client on the consent page and return the authorization code.
async fn approve(router: &Router, client_id: &str, cookie: &str) -> String {
    approve_with(router, client_id, cookie, "mcp", "").await
}

/// Approve with a requested scope and extra consent form fields
/// (`&access=read_only&org_scope=selected&org=...`).
async fn approve_with(
    router: &Router,
    client_id: &str,
    cookie: &str,
    scope: &str,
    choices: &str,
) -> String {
    let path = format!(
        "/oauth/authorize?response_type=code&client_id={client_id}\
         &redirect_uri={REDIRECT_URI}&scope={scope}&state=s1\
         &code_challenge={CODE_CHALLENGE}&code_challenge_method=S256"
    );
    let (status, _, html) = send(router, Method::GET, &path, None, Some(cookie)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(html.contains("self-declared name"));
    assert!(html.contains("Selected redirect host"));
    assert!(html.contains("Localhost does not verify"));
    assert!(html.contains(r#"name="access" value="read_only""#));
    let marker = r#"name="csrf_token" value=""#;
    let start = html.find(marker).unwrap() + marker.len();
    let csrf = &html[start..start + html[start..].find('"').unwrap()];

    let form = format!(
        "client_id={client_id}&redirect_uri={REDIRECT_URI}&response_type=code\
         &code_challenge={CODE_CHALLENGE}&code_challenge_method=S256\
         &state=s1&scope={scope}&csrf_token={csrf}{choices}"
    );
    let (status, headers, _) = send(
        router,
        Method::POST,
        "/oauth/authorize",
        Some(("application/x-www-form-urlencoded", form)),
        Some(cookie),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let location = headers[header::LOCATION].to_str().unwrap();
    location
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string()
}

async fn token_request(router: &Router, body: Value) -> (StatusCode, Value) {
    let (status, _, body) = send(
        router,
        Method::POST,
        "/oauth/token",
        Some(("application/json", body.to_string())),
        None,
    )
    .await;
    (status, serde_json::from_str(&body).unwrap())
}

async fn exchange(router: &Router, client_id: &str, code: &str) -> Value {
    let (status, body) = token_request(
        router,
        json!({
            "grant_type": "authorization_code",
            "code": code,
            "client_id": client_id,
            "redirect_uri": REDIRECT_URI,
            "code_verifier": CODE_VERIFIER,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn claims(token: &str) -> Value {
    use base64::Engine;
    let payload = token.split('.').nth(1).unwrap();
    serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .unwrap(),
    )
    .unwrap()
}

/// Authenticate a bearer token the way the `/mcp` endpoint does.
async fn mcp_auth(auth_state: &AuthState, token: &str) -> Result<(), StatusCode> {
    mcp_user(auth_state, token).await.map(|_| ())
}

async fn mcp_user(auth_state: &AuthState, token: &str) -> Result<AuthUser, StatusCode> {
    let resource = claims(token)["aud"].as_str().unwrap().to_string();
    let (mut parts, _) = Request::builder()
        .uri("/mcp")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(())
        .unwrap()
        .into_parts();
    extract_mcp_auth_user(&mut parts, auth_state, Some(&resource))
        .await
        .map_err(|e| e.status)
}

#[tokio::test]
async fn revoked_client_is_cut_off_and_reapproval_starts_a_new_grant() {
    let Harness {
        router, auth_state, ..
    } = harness();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let cookie = register_user(&router, &format!("clients-{nanos}@example.com")).await;
    let client_id = register_client(&router).await;

    // Approve and exchange: the access token names the client and its grant.
    let code = approve(&router, &client_id, &cookie).await;
    let tokens = exchange(&router, &client_id, &code).await;
    let access = tokens["access_token"].as_str().unwrap().to_string();
    let refresh = tokens["refresh_token"].as_str().unwrap().to_string();
    let token_claims = claims(&access);
    assert_eq!(token_claims["client_id"], client_id.as_str());
    let grant_id = token_claims["grant_id"].as_str().unwrap().to_string();
    assert_eq!(mcp_auth(&auth_state, &access).await, Ok(()));

    // The person sees the client, with its redirect host.
    let (status, _, body) = send(
        &router,
        Method::GET,
        "/v1/platform/user/connected-clients",
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let list: Value = serde_json::from_str(&body).unwrap();
    let items = list["data"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], grant_id.as_str());
    assert_eq!(items[0]["client_name"], "Cursor");
    assert_eq!(items[0]["redirect_hosts"], json!(["localhost"]));
    assert_eq!(items[0]["access"], "read_and_run");
    assert_eq!(items[0]["all_organizations"], true);
    assert!(
        items[0]["last_used_at"].is_string(),
        "the /mcp check stamps last_used_at: {body}"
    );

    // Revoke.
    let (status, _, body) = send(
        &router,
        Method::DELETE,
        &format!("/v1/platform/user/connected-clients/{grant_id}"),
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // The still-unexpired access token is rejected on /mcp.
    assert_eq!(
        mcp_auth(&auth_state, &access).await,
        Err(StatusCode::UNAUTHORIZED)
    );
    // Its refresh token is gone.
    let (status, body) = token_request(
        &router,
        json!({"grant_type": "refresh_token", "refresh_token": refresh, "client_id": client_id}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_grant");
    // And the list is empty; revoking twice is a 404.
    let (_, _, body) = send(
        &router,
        Method::GET,
        "/v1/platform/user/connected-clients",
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["data"],
        json!([])
    );
    let (status, _, _) = send(
        &router,
        Method::DELETE,
        &format!("/v1/platform/user/connected-clients/{grant_id}"),
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Reconnecting creates a new grant; the old token stays dead.
    let code = approve(&router, &client_id, &cookie).await;
    let tokens = exchange(&router, &client_id, &code).await;
    let new_access = tokens["access_token"].as_str().unwrap();
    assert_ne!(claims(new_access)["grant_id"], grant_id.as_str());
    assert_eq!(mcp_auth(&auth_state, new_access).await, Ok(()));
    assert_eq!(
        mcp_auth(&auth_state, &access).await,
        Err(StatusCode::UNAUTHORIZED)
    );
}

#[tokio::test]
async fn connected_clients_require_a_session() {
    let Harness { router, .. } = harness();
    let (status, _, _) = send(
        &router,
        Method::GET,
        "/v1/platform/user/connected-clients",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

async fn list_clients(router: &Router, cookie: &str) -> Value {
    let (status, _, body) = send(
        router,
        Method::GET,
        "/v1/platform/user/connected-clients",
        None,
        Some(cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str(&body).unwrap()
}

fn unique_email(prefix: &str) -> String {
    format!("{prefix}-{}@example.com", uuid::Uuid::now_v7())
}

#[tokio::test]
async fn unknown_scope_is_refused_before_consent() {
    let Harness { router, .. } = harness();
    let cookie = register_user(&router, &unique_email("scope")).await;
    let client_id = register_client(&router).await;
    let path = format!(
        "/oauth/authorize?response_type=code&client_id={client_id}&redirect_uri={REDIRECT_URI}&scope=mcp:write&state=s1&code_challenge={CODE_CHALLENGE}&code_challenge_method=S256"
    );
    let (status, _, _) = send(&router, Method::GET, &path, None, Some(&cookie)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(list_clients(&router, &cookie).await["data"], json!([]));
}

#[tokio::test]
async fn a_read_only_request_stays_read_only_even_if_the_form_asks_for_more() {
    let Harness {
        router, auth_state, ..
    } = harness();
    let cookie = register_user(&router, &unique_email("readonly")).await;
    let client_id = register_client(&router).await;

    // A forged form field cannot raise a mcp:read request.
    let code = approve_with(
        &router,
        &client_id,
        &cookie,
        "mcp:read",
        "&access=read_and_run",
    )
    .await;
    let tokens = exchange(&router, &client_id, &code).await;
    assert_eq!(tokens["scope"], "mcp:read");
    let access = tokens["access_token"].as_str().unwrap();

    // /mcp sees the same read scope a read-only personal access token has.
    let user = mcp_user(&auth_state, access).await.unwrap();
    assert_eq!(user.pat_scope, Some(PatScope::Read));

    let list = list_clients(&router, &cookie).await;
    assert_eq!(list["data"][0]["access"], "read_only");

    // Refresh keeps the grant's access, not a wider default.
    let (status, refreshed) = token_request(
        &router,
        json!({
            "grant_type": "refresh_token",
            "refresh_token": tokens["refresh_token"],
            "client_id": client_id,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{refreshed}");
    assert_eq!(refreshed["scope"], "mcp:read");
}

#[tokio::test]
async fn the_person_narrows_a_client_in_manage_and_it_applies_on_mcp() {
    let Harness {
        router,
        auth_state,
        db,
    } = harness();
    let (cookie, _) = register_owner(&router, &db, "manage").await;
    let client_id = register_client(&router).await;
    let code = approve(&router, &client_id, &cookie).await;
    let tokens = exchange(&router, &client_id, &code).await;
    assert_eq!(tokens["scope"], "mcp");
    let access = tokens["access_token"].as_str().unwrap();
    let before = mcp_user(&auth_state, access).await.unwrap();
    assert_eq!(before.pat_scope, None);
    assert!(!before.organizations.is_empty());

    let list = list_clients(&router, &cookie).await;
    let grant_id = list["data"][0]["id"].as_str().unwrap().to_string();
    let orgs = list["data"][0]["organizations"].as_array().unwrap().clone();
    assert!(orgs.iter().all(|org| org["selected"] == true));
    let org_id = orgs[0]["id"].as_str().unwrap().to_string();

    // An organization the person is not in is refused.
    let (status, _, body) = send(
        &router,
        Method::PATCH,
        &format!("/v1/platform/user/connected-clients/{grant_id}"),
        Some((
            "application/json",
            json!({"access": "read_only", "organization_ids": ["org_00000000000000000000000000000000"]})
                .to_string(),
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, _, body) = send(
        &router,
        Method::PATCH,
        &format!("/v1/platform/user/connected-clients/{grant_id}"),
        Some((
            "application/json",
            json!({"access": "read_only", "organization_ids": [org_id]}).to_string(),
        )),
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    // The same token is narrowed at once on this replica.
    let after = mcp_user(&auth_state, access).await.unwrap();
    assert_eq!(after.pat_scope, Some(PatScope::Read));
    assert_eq!(after.organizations.len(), 1);
    assert_eq!(after.organizations[0].public_id, org_id);
    let list = list_clients(&router, &cookie).await;
    assert_eq!(list["data"][0]["access"], "read_only");
    assert_eq!(list["data"][0]["all_organizations"], false);
}

#[tokio::test]
async fn an_organization_admin_sees_blocks_and_removes_a_client() {
    let Harness {
        router,
        auth_state,
        db,
    } = harness();
    let (cookie, org) = register_owner(&router, &db, "orgadmin").await;
    let client_id = register_client(&router).await;
    let code = approve(&router, &client_id, &cookie).await;
    let tokens = exchange(&router, &client_id, &code).await;
    let access = tokens["access_token"].as_str().unwrap();
    let user = mcp_user(&auth_state, access).await.unwrap();
    assert!(user.organizations.iter().any(|o| o.public_id == org));

    // The admin view lists the client, the person using it, and its status.
    let (status, _, body) = send(
        &router,
        Method::GET,
        &format!("/v1/platform/orgs/{org}/ai-clients"),
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let view: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(view["mode"], "any");
    assert_eq!(view["clients"][0]["client_id"], client_id.as_str());
    assert_eq!(view["clients"][0]["status"], "allowed_by_policy");
    assert_eq!(view["clients"][0]["people"][0]["access"], "read_and_run");
    let user_id = view["clients"][0]["people"][0]["user_id"].clone();

    // Verified-only refuses this self-registered client here.
    let (status, _, body) = send(
        &router,
        Method::PUT,
        &format!("/v1/platform/orgs/{org}/ai-clients/mode"),
        Some(("application/json", json!({"mode": "verified"}).to_string())),
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let user = mcp_user(&auth_state, access).await.unwrap();
    assert!(user.organizations.iter().all(|o| o.public_id != org));
    let list = list_clients(&router, &cookie).await;
    let here = list["data"][0]["organizations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == org.as_str())
        .unwrap()
        .clone();
    assert!(here["refused_because"].is_string(), "{list}");

    // Allowing the client overrides the mode.
    let rule = |body: Value| {
        let router = router.clone();
        let cookie = cookie.clone();
        let org = org.clone();
        async move {
            send(
                &router,
                Method::PUT,
                &format!("/v1/platform/orgs/{org}/ai-clients/rules"),
                Some(("application/json", body.to_string())),
                Some(&cookie),
            )
            .await
            .0
        }
    };
    assert_eq!(
        rule(json!({"client_id": client_id, "rule": "allow"})).await,
        StatusCode::NO_CONTENT
    );
    let user = mcp_user(&auth_state, access).await.unwrap();
    assert!(user.organizations.iter().any(|o| o.public_id == org));

    // Removing one person beats the allow; a member rule cannot be "allow".
    assert_eq!(
        rule(json!({"client_id": client_id, "user_id": user_id, "rule": "allow"})).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        rule(json!({"client_id": client_id, "user_id": user_id, "rule": "block"})).await,
        StatusCode::NO_CONTENT
    );
    let user = mcp_user(&auth_state, access).await.unwrap();
    assert!(user.organizations.iter().all(|o| o.public_id != org));
    let (_, _, body) = send(
        &router,
        Method::GET,
        &format!("/v1/platform/orgs/{org}/ai-clients"),
        None,
        Some(&cookie),
    )
    .await;
    let view: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(view["clients"][0]["people"][0]["removed"], true);
}
