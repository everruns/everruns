//! Enterprise sign-in for AI clients (Identity Assertion JWT Authorization
//! Grants, ID-JAG), end to end: an organization admin trusts an identity
//! provider, an authenticated client exchanges an assertion the provider
//! signed for an access token limited to that organization, the member sees it
//! as managed by the provider, and removing the provider ends it. Provider
//! keys are served by a fake fetcher, so no network is used.
//!
//! Run with: `cargo test -p everruns-server --test domain mcp_oauth_id_jag_test::`

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use base64::Engine as _;
use serde_json::{Value, json};
use tower::ServiceExt;

use everruns_server::api::state::ApiState;
use everruns_server::auth::backend::AuthBackend;
use everruns_server::auth::config::{AuthConfig, AuthMode, JwtConfig};
use everruns_server::auth::mcp_oauth::cimd::{ClientDocumentFetcher, FetchedResource};
use everruns_server::auth::middleware::{AuthUser, extract_mcp_auth_user};
use everruns_server::auth::{self, AuthState, BuiltinAuthBackend};
use everruns_server::services::CapabilityService;
use everruns_server::storage::StorageBackend;

const FRONTEND: &str = "http://localhost:3000";
const GRANT: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

/// Serves fixed JSON documents by URL.
#[derive(Default)]
struct FakeFetcher(HashMap<String, Vec<u8>>);

impl FakeFetcher {
    fn json(mut self, url: &str, body: Value) -> Self {
        self.0
            .insert(url.to_string(), body.to_string().into_bytes());
        self
    }
}

#[async_trait]
impl ClientDocumentFetcher for FakeFetcher {
    async fn fetch(&self, url: &str, max_bytes: usize, _: &str) -> anyhow::Result<FetchedResource> {
        let body = self
            .0
            .get(url)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("404"))?;
        anyhow::ensure!(body.len() <= max_bytes, "too large");
        Ok(FetchedResource {
            content_type: Some("application/json".into()),
            body,
        })
    }
}

/// An identity provider's ES256 signing key.
struct ProviderKey {
    encoding: jsonwebtoken::EncodingKey,
    jwks: Value,
}

impl ProviderKey {
    fn generate() -> Self {
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .unwrap();
        let pair =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref()).unwrap();
        let point = pair.public_key().as_ref();
        let b64 = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        Self {
            encoding: jsonwebtoken::EncodingKey::from_ec_der(pkcs8.as_ref()),
            jwks: json!({ "keys": [{
                "kty": "EC", "crv": "P-256", "alg": "ES256", "kid": "idp1",
                "x": b64(&point[1..33]), "y": b64(&point[33..65]),
            }] }),
        }
    }

    fn sign(&self, typ: &str, claims: Value) -> String {
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::ES256);
        header.kid = Some("idp1".into());
        header.typ = Some(typ.into());
        jsonwebtoken::encode(&header, &claims, &self.encoding).unwrap()
    }

    /// An ID-JAG for `client_id` naming `sub` (and `email`).
    /// `aud` is this server's issuer, `resource` its `/mcp`.
    fn id_jag(
        &self,
        aud: &str,
        iss: &str,
        client_id: &str,
        sub: &str,
        email: Option<&str>,
    ) -> String {
        let now = chrono::Utc::now().timestamp();
        let mut claims = json!({
            "iss": iss, "sub": sub, "aud": aud, "client_id": client_id,
            "jti": uuid::Uuid::now_v7().to_string(), "iat": now, "exp": now + 300,
            "resource": format!("{aud}/mcp"), "scope": "mcp",
        });
        if let Some(email) = email {
            claims["email"] = json!(email);
        }
        self.sign("oauth-id-jag+jwt", claims)
    }
}

struct Harness {
    router: Router,
    /// This server's issuer, the `aud` of every assertion.
    issuer: String,
    auth_state: AuthState,
    db: Arc<StorageBackend>,
}

async fn harness(fetcher: FakeFetcher) -> Harness {
    let db = Arc::new(StorageBackend::test_database());
    let config = AuthConfig {
        mode: AuthMode::Full,
        frontend_url: FRONTEND.to_string(),
        jwt: JwtConfig {
            secret: "test-secret-for-id-jag".to_string(),
            access_token_lifetime: Duration::from_secs(900),
            refresh_token_lifetime: Duration::from_secs(86400),
        },
        ..Default::default()
    };
    let backend = BuiltinAuthBackend::new(
        config.clone(),
        db.clone(),
        Arc::new(everruns_server::platform::oss_host_composition()),
    )
    .with_client_document_fetcher(Arc::new(fetcher));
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
    let (status, body, _) = send(
        &router,
        Method::GET,
        "/.well-known/oauth-authorization-server",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let issuer = serde_json::from_str::<Value>(&body).unwrap()["issuer"]
        .as_str()
        .unwrap()
        .to_string();
    Harness {
        router,
        issuer,
        auth_state,
        db,
    }
}

async fn send(
    router: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    cookie: Option<&str>,
) -> (StatusCode, String, Option<String>) {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    let req = builder
        .body(
            body.map(|b| Body::from(b.to_string()))
                .unwrap_or_else(Body::empty),
        )
        .unwrap();
    let resp = router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let cookie = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap())
        .find(|c| c.starts_with("access_token="))
        .map(|c| c.split(';').next().unwrap().to_string());
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap(), cookie)
}

fn unique_email(prefix: &str) -> String {
    format!("{prefix}-{}@example.com", uuid::Uuid::now_v7().simple())
}

/// Register a person; returns their session cookie.
async fn register(router: &Router, email: &str) -> String {
    let (status, body, cookie) = send(
        router,
        Method::POST,
        "/v1/platform/auth/register",
        Some(json!({"name": "Ida Jag", "email": email, "password": "longenough123"})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    cookie.expect("session cookie")
}

/// An organization with an owner (admin) and a member. Returns the owner's
/// cookie, the member's cookie and email, and the organization public id.
async fn organization(h: &Harness, prefix: &str) -> (String, String, String, String) {
    let owner_email = unique_email(&format!("{prefix}-owner"));
    let owner_cookie = register(&h.router, &owner_email).await;
    let member_email = unique_email(&format!("{prefix}-member"));
    let member_cookie = register(&h.router, &member_email).await;
    let owner = h.db.get_user_by_email(&owner_email).await.unwrap().unwrap();
    let member =
        h.db.get_user_by_email(&member_email)
            .await
            .unwrap()
            .unwrap();
    let public_id = format!("org_{}", uuid::Uuid::now_v7().simple());
    let org =
        h.db.create_organization(everruns_server::storage::CreateOrganizationRow {
            public_id: public_id.clone(),
            name: format!("{prefix} org"),
            created_by: Some(owner.id),
        })
        .await
        .unwrap();
    h.db.add_organization_member(org.org_id, owner.id, "owner")
        .await
        .unwrap();
    h.db.add_organization_member(org.org_id, member.id, "member")
        .await
        .unwrap();
    (owner_cookie, member_cookie, member_email, public_id)
}

/// A confidential client (DCR): its id and secret.
async fn register_client(router: &Router) -> (String, String) {
    let (status, body, _) = send(
        router,
        Method::POST,
        "/oauth/register",
        Some(json!({"client_name": "Claude", "redirect_uris": ["http://localhost:9999/cb"]})),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let body: Value = serde_json::from_str(&body).unwrap();
    (
        body["client_id"].as_str().unwrap().to_string(),
        body["client_secret"].as_str().unwrap().to_string(),
    )
}

async fn token(router: &Router, body: Value) -> (StatusCode, Value) {
    let (status, body, _) = send(router, Method::POST, "/oauth/token", Some(body), None).await;
    (status, serde_json::from_str(&body).unwrap())
}

async fn mcp_user(auth_state: &AuthState, token: &str) -> Result<AuthUser, StatusCode> {
    let (mut parts, _) = Request::builder()
        .uri("/mcp")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(())
        .unwrap()
        .into_parts();
    use base64::Engine;
    let payload = token.split('.').nth(1).unwrap();
    let claims: Value = serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .unwrap(),
    )
    .unwrap();
    let resource = claims["aud"].as_str().unwrap().to_string();
    extract_mcp_auth_user(&mut parts, auth_state, Some(&resource))
        .await
        .map_err(|e| e.status)
}

async fn add_provider(router: &Router, cookie: &str, org: &str, body: Value) -> StatusCode {
    send(
        router,
        Method::POST,
        &format!("/v1/platform/orgs/{org}/identity-providers"),
        Some(body),
        Some(cookie),
    )
    .await
    .0
}

#[tokio::test]
async fn metadata_advertises_the_id_jag_profile() {
    let h = harness(FakeFetcher::default()).await;
    let (status, body, _) = send(
        &h.router,
        Method::GET,
        "/.well-known/oauth-authorization-server",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let metadata: Value = serde_json::from_str(&body).unwrap();
    assert!(
        metadata["grant_types_supported"]
            .as_array()
            .unwrap()
            .contains(&json!(GRANT))
    );
    assert_eq!(
        metadata["authorization_grant_profiles_supported"],
        json!(["urn:ietf:params:oauth:grant-profile:id-jag"])
    );
}

#[tokio::test]
async fn a_member_signs_in_through_the_identity_provider_and_the_admin_ends_it() {
    let idp = format!("https://idp-{}.example", uuid::Uuid::now_v7().simple());
    let key = ProviderKey::generate();
    let h = harness(FakeFetcher::default().json(&format!("{idp}/keys"), key.jwks.clone())).await;
    let (owner, member, member_email, org) = organization(&h, "idjag").await;
    let (client_id, secret) = register_client(&h.router).await;

    // Only admins add providers; the issuer must be HTTPS.
    let provider = json!({"name": "Acme IdP", "issuer": idp, "jwks_uri": format!("{idp}/keys")});
    assert_eq!(
        add_provider(&h.router, &member, &org, provider.clone()).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        add_provider(
            &h.router,
            &owner,
            &org,
            json!({"name": "X", "issuer": "http://idp"})
        )
        .await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        add_provider(&h.router, &owner, &org, provider.clone()).await,
        StatusCode::CREATED
    );
    assert_eq!(
        add_provider(&h.router, &owner, &org, provider).await,
        StatusCode::CONFLICT
    );

    // The client exchanges the provider's assertion: no consent, no refresh
    // token, access to this organization only.
    let assertion = key.id_jag(
        &h.issuer,
        &idp,
        &client_id,
        "sub-1",
        Some(&member_email.to_uppercase()),
    );
    let request = json!({
        "grant_type": GRANT, "assertion": assertion,
        "client_id": client_id, "client_secret": secret,
    });
    let (status, tokens) = token(&h.router, request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{tokens}");
    assert_eq!(tokens["scope"], "mcp");
    assert!(tokens.get("refresh_token").is_none());
    let access = tokens["access_token"].as_str().unwrap().to_string();
    let user = mcp_user(&h.auth_state, &access).await.unwrap();
    let orgs: Vec<&str> = user
        .organizations
        .iter()
        .map(|o| o.public_id.as_str())
        .collect();
    assert_eq!(orgs, vec![org.as_str()]);

    // An assertion is used once.
    let (status, error) = token(&h.router, request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["error"], "invalid_grant");

    // The subject is linked now: a later assertion without email still maps,
    // and asking for read only gets read only.
    let (status, tokens) = token(
        &h.router,
        json!({
            "grant_type": GRANT, "scope": "mcp:read",
            "assertion": key.id_jag(&h.issuer, &idp, &client_id, "sub-1", None),
            "client_id": client_id, "client_secret": secret,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tokens}");
    assert_eq!(tokens["scope"], "mcp:read");

    // The member sees the connection as managed by the provider, and cannot
    // widen it in Manage.
    let (_, body, _) = send(
        &h.router,
        Method::GET,
        "/v1/platform/user/connected-clients",
        None,
        Some(&member),
    )
    .await;
    let list: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(list["data"][0]["managed_by"], "Acme IdP", "{list}");
    assert_eq!(list["data"][0]["all_organizations"], false);
    let grant_id = list["data"][0]["id"].as_str().unwrap().to_string();
    let (status, _, _) = send(
        &h.router,
        Method::PATCH,
        &format!("/v1/platform/user/connected-clients/{grant_id}"),
        Some(json!({"access": "read_and_run"})),
        Some(&member),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The admin sees the provider and who came through it, then removes it:
    // the connection ends.
    let (_, body, _) = send(
        &h.router,
        Method::GET,
        &format!("/v1/platform/orgs/{org}/identity-providers"),
        None,
        Some(&owner),
    )
    .await;
    let providers: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(providers["data"][0]["linked_people"], 1, "{providers}");
    let provider_id = providers["data"][0]["id"].as_str().unwrap().to_string();
    let (_, body, _) = send(
        &h.router,
        Method::GET,
        &format!("/v1/platform/orgs/{org}/ai-clients"),
        None,
        Some(&owner),
    )
    .await;
    let view: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        view["clients"][0]["people"][0]["via_identity_provider"], "Acme IdP",
        "{view}"
    );
    let (status, _, _) = send(
        &h.router,
        Method::DELETE,
        &format!("/v1/platform/orgs/{org}/identity-providers/{provider_id}"),
        None,
        Some(&owner),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(mcp_user(&h.auth_state, &access).await.is_err());
    let (status, error) = token(
        &h.router,
        json!({
            "grant_type": GRANT,
            "assertion": key.id_jag(&h.issuer, &idp, &client_id, "sub-1", None),
            "client_id": client_id, "client_secret": secret,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["error"], "invalid_grant");
}

#[tokio::test]
async fn bad_assertions_and_unauthenticated_clients_are_refused() {
    let idp = format!("https://idp-{}.example", uuid::Uuid::now_v7().simple());
    let key = ProviderKey::generate();
    let other_key = ProviderKey::generate();
    // No jwks_uri: keys come from the OpenID configuration.
    let h = harness(
        FakeFetcher::default()
            .json(
                &format!("{idp}/.well-known/openid-configuration"),
                json!({"issuer": idp, "jwks_uri": format!("{idp}/jwks")}),
            )
            .json(&format!("{idp}/jwks"), key.jwks.clone()),
    )
    .await;
    let (owner, _, member_email, org) = organization(&h, "idjagbad").await;
    let (client_id, secret) = register_client(&h.router).await;
    let (other_client, _) = register_client(&h.router).await;
    assert_eq!(
        add_provider(
            &h.router,
            &owner,
            &org,
            json!({"name": "Acme IdP", "issuer": idp, "max_access": "read_only"}),
        )
        .await,
        StatusCode::CREATED
    );
    let now = chrono::Utc::now().timestamp();
    let claims = |aud: &str, client: &str, email: &str| {
        json!({
            "iss": idp, "sub": format!("s-{}", uuid::Uuid::now_v7()), "aud": aud,
            "client_id": client, "jti": uuid::Uuid::now_v7().to_string(),
            "iat": now, "exp": now + 300, "email": email,
        })
    };
    let attempt = |assertion: String, secret: Option<&str>| {
        let mut body = json!({"grant_type": GRANT, "assertion": assertion, "client_id": client_id});
        if let Some(secret) = secret {
            body["client_secret"] = json!(secret);
        }
        let router = h.router.clone();
        async move { token(&router, body).await }
    };
    let cases = [
        // Signed by a key the provider does not publish.
        (
            other_key.sign(
                "oauth-id-jag+jwt",
                claims(&h.issuer, &client_id, &member_email),
            ),
            "invalid_grant",
        ),
        // Not an ID-JAG.
        (
            key.sign("JWT", claims(&h.issuer, &client_id, &member_email)),
            "invalid_grant",
        ),
        // For another server.
        (
            key.sign(
                "oauth-id-jag+jwt",
                claims("https://elsewhere.example", &client_id, &member_email),
            ),
            "invalid_grant",
        ),
        // Issued to another client.
        (
            key.sign(
                "oauth-id-jag+jwt",
                claims(&h.issuer, &other_client, &member_email),
            ),
            "invalid_grant",
        ),
        // Nobody in the organization has this email.
        (
            key.sign(
                "oauth-id-jag+jwt",
                claims(&h.issuer, &client_id, "stranger@example.com"),
            ),
            "invalid_grant",
        ),
    ];
    for (assertion, expected) in cases {
        let (status, error) = attempt(assertion, Some(&secret)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        assert_eq!(error["error"], expected, "{error}");
    }

    // A client that does not authenticate is refused even with a good assertion.
    let good = key.sign(
        "oauth-id-jag+jwt",
        claims(&h.issuer, &client_id, &member_email),
    );
    let (_, error) = attempt(good.clone(), None).await;
    assert_eq!(error["error"], "invalid_client", "{error}");

    // The provider's ceiling caps the access.
    let (status, tokens) = attempt(good, Some(&secret)).await;
    assert_eq!(status, StatusCode::OK, "{tokens}");
    assert_eq!(tokens["scope"], "mcp:read");
}
