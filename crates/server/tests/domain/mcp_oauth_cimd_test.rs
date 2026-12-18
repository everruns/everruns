//! Client ID Metadata Documents (CIMD) on the MCP authorization server, end to
//! end: a client that sends the HTTPS URL of its metadata document as
//! `client_id` is shown with the document's host, name and logo, exchanges its
//! code as a public client or with a `private_key_jwt` assertion, and appears
//! in Settings > AI clients. Documents are served by a fake fetcher, so no
//! network is used.
//!
//! Run with: `cargo test -p everruns-server --test domain mcp_oauth_cimd_test::`

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use base64::Engine as _;
use serde_json::{Value, json};
use tower::ServiceExt;

use everruns_server::api::state::ApiState;
use everruns_server::auth::backend::AuthBackend;
use everruns_server::auth::config::{AuthConfig, AuthMode, JwtConfig};
use everruns_server::auth::mcp_oauth::cimd::{ClientDocumentFetcher, FetchedResource};
use everruns_server::auth::{self, AuthState, BuiltinAuthBackend};
use everruns_server::services::CapabilityService;
use everruns_server::storage::StorageBackend;

const REDIRECT_URI: &str = "http://localhost:9999/callback";
// RFC 7636 Appendix B test vector.
const CODE_VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CODE_CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// Serves fixed documents by URL.
#[derive(Default)]
struct FakeFetcher(HashMap<String, (Option<String>, Vec<u8>)>);

impl FakeFetcher {
    fn json(mut self, url: &str, body: Value) -> Self {
        self.0.insert(
            url.to_string(),
            (
                Some("application/json".into()),
                body.to_string().into_bytes(),
            ),
        );
        self
    }
    fn image(mut self, url: &str, body: &[u8]) -> Self {
        self.0
            .insert(url.to_string(), (Some("image/png".into()), body.to_vec()));
        self
    }
}

#[async_trait]
impl ClientDocumentFetcher for FakeFetcher {
    async fn fetch(
        &self,
        url: &str,
        max_bytes: usize,
        _accept: &str,
    ) -> anyhow::Result<FetchedResource> {
        let (content_type, body) = self
            .0
            .get(url)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("404"))?;
        anyhow::ensure!(body.len() <= max_bytes, "too large");
        Ok(FetchedResource { content_type, body })
    }
}

/// An ES256 key a confidential CIMD client signs assertions with.
struct ClientKey {
    encoding: jsonwebtoken::EncodingKey,
    jwks: Value,
}

impl ClientKey {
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
                "kty": "EC", "crv": "P-256", "alg": "ES256", "kid": "k1",
                "x": b64(&point[1..33]), "y": b64(&point[33..65]),
            }] }),
        }
    }

    fn assertion(&self, client_id: &str, aud: &str, jti: &str) -> String {
        let now = chrono::Utc::now().timestamp();
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::ES256);
        header.kid = Some("k1".into());
        jsonwebtoken::encode(
            &header,
            &json!({"iss": client_id, "sub": client_id, "aud": aud, "iat": now, "exp": now + 60, "jti": jti}),
            &self.encoding,
        )
        .unwrap()
    }
}

fn harness(fetcher: FakeFetcher) -> Router {
    let db = Arc::new(StorageBackend::test_database());
    let config = AuthConfig {
        mode: AuthMode::Full,
        frontend_url: "http://localhost:3000".to_string(),
        jwt: JwtConfig {
            secret: "test-secret-for-cimd-clients".to_string(),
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
        Arc::new(CapabilityService::new(db, None)),
        auth_state,
    );
    let mut router = auth::routes(backend.clone())
        .merge(everruns_server::api::connected_clients::routes(api_state));
    if let Some(public) = backend.public_routes() {
        router = router.merge(public);
    }
    router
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

async fn register_user(router: &Router) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let (status, headers, body) = send(
        router,
        Method::POST,
        "/v1/platform/auth/register",
        Some((
            "application/json",
            json!({"name": "Ava Cimd", "email": format!("cimd-{nanos}@example.com"), "password": "longenough123"}).to_string(),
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

fn authorize_path(client_id: &str, redirect_uri: &str) -> String {
    format!(
        "/oauth/authorize?response_type=code&client_id={}\
         &redirect_uri={}&scope=mcp&state=s1\
         &code_challenge={CODE_CHALLENGE}&code_challenge_method=S256",
        urlencoding::encode(client_id),
        urlencoding::encode(redirect_uri),
    )
}

/// Approve on the consent page; returns the consent HTML and the code.
async fn approve(router: &Router, client_id: &str, cookie: &str) -> (String, String) {
    let (status, _, html) = send(
        router,
        Method::GET,
        &authorize_path(client_id, REDIRECT_URI),
        None,
        Some(cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{html}");
    let marker = r#"name="csrf_token" value=""#;
    let start = html.find(marker).unwrap() + marker.len();
    let csrf = html[start..start + html[start..].find('"').unwrap()].to_string();
    let form = format!(
        "client_id={}&redirect_uri={}&response_type=code\
         &code_challenge={CODE_CHALLENGE}&code_challenge_method=S256\
         &state=s1&scope=mcp&csrf_token={csrf}",
        urlencoding::encode(client_id),
        urlencoding::encode(REDIRECT_URI),
    );
    let (status, headers, body) = send(
        router,
        Method::POST,
        "/oauth/authorize",
        Some(("application/x-www-form-urlencoded", form)),
        Some(cookie),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER, "{body}");
    let location = headers[header::LOCATION].to_str().unwrap();
    let code = location
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();
    (html, code)
}

async fn token(router: &Router, body: Value) -> (StatusCode, Value) {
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

const CLAUDE: &str = "https://claude.example/oauth/mcp-oauth-client-metadata";
const CHATGPT: &str = "https://chatgpt.example/oauth/client.json";

fn claude_document() -> Value {
    json!({
        "client_id": CLAUDE,
        "client_name": "Claude",
        "client_uri": "https://claude.example",
        "logo_uri": "https://claude.example/logo.png",
        "redirect_uris": [REDIRECT_URI],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    })
}

#[tokio::test]
async fn metadata_advertises_cimd_and_private_key_jwt() {
    let router = harness(FakeFetcher::default());
    let (status, _, body) = send(
        &router,
        Method::GET,
        "/.well-known/oauth-authorization-server",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let metadata: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(metadata["client_id_metadata_document_supported"], true);
    assert!(
        metadata["token_endpoint_auth_methods_supported"]
            .as_array()
            .unwrap()
            .contains(&json!("private_key_jwt"))
    );
    // DCR keeps working beside CIMD.
    assert!(metadata["registration_endpoint"].is_string());
}

#[tokio::test]
async fn public_metadata_document_client_connects_with_name_logo_and_host() {
    let router = harness(
        FakeFetcher::default()
            .json(CLAUDE, claude_document())
            .image("https://claude.example/logo.png", PNG),
    );
    let cookie = register_user(&router).await;

    let (html, code) = approve(&router, CLAUDE, &cookie).await;
    assert!(html.contains("metadata document at <strong>claude.example</strong>"));
    assert!(html.contains(r#"href="https://claude.example""#));

    // Public client: PKCE alone, no secret.
    let (status, tokens) = token(
        &router,
        json!({
            "grant_type": "authorization_code",
            "code": code,
            "client_id": CLAUDE,
            "redirect_uri": REDIRECT_URI,
            "code_verifier": CODE_VERIFIER,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tokens}");
    let refresh = tokens["refresh_token"].as_str().unwrap().to_string();

    // A secret is never accepted from a metadata-document client.
    let (status, body) = token(
        &router,
        json!({"grant_type": "refresh_token", "refresh_token": refresh, "client_id": CLAUDE, "client_secret": "guess"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_client");
    let (status, body) = token(
        &router,
        json!({"grant_type": "refresh_token", "refresh_token": refresh, "client_id": CLAUDE}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The logo is fetched in the background and then served as data: URL.
    let mut listed = Value::Null;
    for _ in 0..50 {
        let (status, _, body) = send(
            &router,
            Method::GET,
            "/v1/platform/user/connected-clients",
            None,
            Some(&cookie),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        listed = serde_json::from_str::<Value>(&body).unwrap()["data"][0].clone();
        if listed["logo"].is_string() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(listed["client_name"], "Claude");
    assert_eq!(listed["metadata_document_host"], "claude.example");
    assert_eq!(listed["client_uri"], "https://claude.example");
    assert!(
        listed["logo"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );
    let (_, _, html) = send(
        &router,
        Method::GET,
        &authorize_path(CLAUDE, REDIRECT_URI),
        None,
        Some(&cookie),
    )
    .await;
    assert!(html.contains(r#"<img class="client-logo" src="data:image/png;base64,"#));
}

#[tokio::test]
async fn invalid_documents_and_unlisted_redirects_are_refused() {
    let mut wrong_id = claude_document();
    wrong_id["client_id"] = json!("https://claude.example/other.json");
    let mut secret = claude_document();
    secret["client_secret"] = json!("published");
    let router = harness(
        FakeFetcher::default()
            .json(CLAUDE, claude_document())
            .json("https://evil.example/claude.json", wrong_id)
            .json("https://secret.example/client.json", {
                secret["client_id"] = json!("https://secret.example/client.json");
                secret
            }),
    );
    let cookie = register_user(&router).await;
    for client_id in [
        "https://evil.example/claude.json",
        "https://secret.example/client.json",
        "https://missing.example/client.json",
    ] {
        let (status, _, body) = send(
            &router,
            Method::GET,
            &authorize_path(client_id, REDIRECT_URI),
            None,
            Some(&cookie),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{client_id}: {body}");
    }
    let (status, _, _) = send(
        &router,
        Method::GET,
        &authorize_path(CLAUDE, "https://attacker.example/cb"),
        None,
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn private_key_jwt_client_must_sign_each_token_request_once() {
    let key = ClientKey::generate();
    let router = harness(
        FakeFetcher::default()
            .json(
                CHATGPT,
                json!({
                    "client_id": CHATGPT,
                    "client_name": "ChatGPT",
                    "redirect_uris": [REDIRECT_URI],
                    "token_endpoint_auth_method": "private_key_jwt",
                    "jwks_uri": "https://chatgpt.example/oauth/jwks.json",
                    "grant_types": ["authorization_code", "refresh_token"],
                    "response_types": ["code"]
                }),
            )
            .json("https://chatgpt.example/oauth/jwks.json", key.jwks.clone()),
    );
    let cookie = register_user(&router).await;
    let (_, code) = approve(&router, CHATGPT, &cookie).await;
    let token_url = "http://localhost:9300/oauth/token";
    let exchange = |assertion: Option<String>| {
        let mut body = json!({
            "grant_type": "authorization_code",
            "code": code,
            "redirect_uri": REDIRECT_URI,
            "code_verifier": CODE_VERIFIER,
        });
        if let Some(assertion) = assertion {
            body["client_assertion_type"] =
                json!("urn:ietf:params:oauth:client-assertion-type:jwt-bearer");
            body["client_assertion"] = json!(assertion);
        } else {
            body["client_id"] = json!(CHATGPT);
        }
        body
    };

    // Without an assertion, the declared method is enforced.
    let (status, body) = token(&router, exchange(None)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "invalid_client");
    // A key the client does not publish is refused.
    let stranger = ClientKey::generate().assertion(CHATGPT, token_url, "j0");
    let (status, _) = token(&router, exchange(Some(stranger))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // The real key works, and the client_id comes from the assertion.
    let issuer = {
        let (_, _, body) = send(
            &router,
            Method::GET,
            "/.well-known/oauth-authorization-server",
            None,
            None,
        )
        .await;
        serde_json::from_str::<Value>(&body).unwrap()["token_endpoint"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let assertion = key.assertion(CHATGPT, &issuer, "j1");
    let (status, tokens) = token(&router, exchange(Some(assertion.clone()))).await;
    assert_eq!(status, StatusCode::OK, "{tokens}");

    // Each assertion is single use.
    let refresh = tokens["refresh_token"].as_str().unwrap();
    let (status, body) = token(
        &router,
        json!({
            "grant_type": "refresh_token",
            "refresh_token": refresh,
            "client_assertion_type": "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
            "client_assertion": assertion,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = token(
        &router,
        json!({
            "grant_type": "refresh_token",
            "refresh_token": refresh,
            "client_assertion_type": "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
            "client_assertion": key.assertion(CHATGPT, &issuer, "j2"),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn registration_accepts_logo_and_links() {
    let router = harness(FakeFetcher::default().image("https://cursor.example/logo.png", PNG));
    let (status, _, body) = send(
        &router,
        Method::POST,
        "/oauth/register",
        Some((
            "application/json",
            json!({
                "client_name": "Cursor",
                "redirect_uris": [REDIRECT_URI],
                "logo_uri": "https://cursor.example/logo.png",
                "client_uri": "https://cursor.example",
                "tos_uri": "http://cursor.example/tos"
            })
            .to_string(),
        )),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let registered: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(registered["logo_uri"], "https://cursor.example/logo.png");
    // Non-HTTPS links are dropped.
    assert!(registered.get("tos_uri").is_none());
}
