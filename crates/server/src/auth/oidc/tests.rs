use std::collections::HashMap;

use serde_json::{Value, json};
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::api::channel_auth::test_keys::{Signer, signer, token};

const CLIENT: &str = "client-1";

fn vars(pairs: &[(&str, &str)]) -> Result<Option<OidcConfig>, String> {
    let vars: HashMap<String, String> = pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    OidcConfig::from_vars("https://app.example.com/api/", |key| vars.get(key).cloned())
}

fn required(extra: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
    let mut pairs = vec![
        ("AUTH_OIDC_ISSUER", "https://id.example.com"),
        ("AUTH_OIDC_CLIENT_ID", CLIENT),
        ("AUTH_OIDC_CLIENT_SECRET", "s"),
    ];
    pairs.extend_from_slice(extra);
    pairs
}

#[test]
fn settings_default_and_override() {
    assert!(vars(&[]).unwrap().is_none());

    let config = vars(&required(&[])).unwrap().unwrap();
    assert_eq!(
        config.base.redirect_uri,
        "https://app.example.com/api/v1/auth/callback/oidc"
    );
    assert_eq!(config.display_name, "SSO");
    assert_eq!(config.provider_id, "oidc");

    let config = vars(&required(&[
        ("AUTH_OIDC_NAME", "Acme"),
        ("AUTH_OIDC_PROVIDER_ID", "acme-id"),
        ("AUTH_OIDC_REDIRECT_URI", "https://other.example.com/cb"),
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(config.display_name, "Acme");
    assert_eq!(config.provider_id, "acme-id");
    assert_eq!(config.base.redirect_uri, "https://other.example.com/cb");
}

#[test]
fn incomplete_or_unsafe_settings_are_refused() {
    assert!(vars(&[("AUTH_OIDC_ISSUER", "https://id.example.com")]).is_err());
    for issuer in [
        "http://id.example.com",
        "https://user:pw@id.example.com",
        "https://id.example.com?x=1",
        "id.example.com",
    ] {
        assert!(
            vars(&[
                ("AUTH_OIDC_ISSUER", issuer),
                ("AUTH_OIDC_CLIENT_ID", CLIENT),
                ("AUTH_OIDC_CLIENT_SECRET", "s"),
            ])
            .is_err(),
            "{issuer}"
        );
    }
    for id in ["google", "github", "local", "Has Space"] {
        assert!(
            vars(&required(&[("AUTH_OIDC_PROVIDER_ID", id)])).is_err(),
            "{id}"
        );
    }
}

/// A provider that answers the whole flow, with `claims` in its ID token.
struct Provider {
    server: MockServer,
    signer: Signer,
    config: OidcConfig,
    flow: OidcFlow,
}

impl Provider {
    async fn start(auth_methods: Value) -> Self {
        let server = MockServer::start().await;
        let signer = signer();
        let uri = server.uri();
        let mut discovery = json!({
            "issuer": uri,
            "authorization_endpoint": format!("{uri}/authorize?tenant=a"),
            "token_endpoint": format!("{uri}/token"),
            "jwks_uri": format!("{uri}/jwks"),
            "userinfo_endpoint": format!("{uri}/userinfo"),
        });
        if !auth_methods.is_null() {
            discovery["token_endpoint_auth_methods_supported"] = auth_methods;
        }
        Mock::given(path("/.well-known/openid-configuration"))
            .respond_with(ResponseTemplate::new(200).set_body_json(discovery))
            .mount(&server)
            .await;
        Mock::given(path("/jwks"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&signer.jwks))
            .mount(&server)
            .await;
        let config = OidcConfig {
            base: OAuthProviderConfig {
                client_id: CLIENT.into(),
                client_secret: "secret".into(),
                redirect_uri: "https://app.example.com/cb".into(),
            },
            issuer: uri,
            display_name: "Acme".into(),
            provider_id: "acme".into(),
        };
        Self {
            server,
            signer,
            config,
            flow: OidcFlow::generate(),
        }
    }

    fn claims(&self) -> Value {
        json!({
            "iss": self.config.issuer,
            "sub": "user-1",
            "aud": CLIENT,
            "exp": chrono::Utc::now().timestamp() + 300,
            "nonce": self.flow.nonce,
            "email": "ann@example.com",
            "email_verified": true,
            "name": "Ann",
            "picture": "https://cdn.example.com/a.png",
        })
    }

    async fn sign_in(&self, id_token: String) -> Result<OAuthUserInfo> {
        Mock::given(method("POST"))
            .and(path("/token"))
            .and(body_string_contains(format!(
                "code_verifier={}",
                self.flow.verifier
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id_token": id_token, "access_token": "at", "token_type": "Bearer",
            })))
            .mount(&self.server)
            .await;
        OidcService::new(&self.config)
            .exchange_code("code", &self.flow)
            .await
    }

    async fn sign_in_with(&self, change: impl FnOnce(&mut Value)) -> Result<OAuthUserInfo> {
        let mut claims = self.claims();
        change(&mut claims);
        self.sign_in(token(&self.signer, claims)).await
    }
}

#[tokio::test]
async fn authorization_url_carries_pkce_state_and_nonce() {
    let provider = Provider::start(Value::Null).await;
    let url = OidcService::new(&provider.config)
        .authorization_url("st", &provider.flow)
        .await
        .unwrap();
    let query: HashMap<_, _> = Url::parse(&url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(query["tenant"], "a", "the provider's own query survives");
    assert_eq!(query["state"], "st");
    assert_eq!(query["nonce"], provider.flow.nonce);
    assert_eq!(query["code_challenge"], provider.flow.challenge());
    assert_eq!(query["code_challenge_method"], "S256");
    assert!(!url.contains(&provider.flow.verifier));
}

#[tokio::test]
async fn sign_in_returns_the_verified_identity() {
    let provider = Provider::start(json!(["client_secret_post"])).await;
    let user = provider.sign_in_with(|_| {}).await.unwrap();
    assert_eq!(user.provider_id, "user-1");
    assert_eq!(user.email, "ann@example.com");
    assert_eq!(user.name, "Ann");
    assert!(user.email_verified);
    assert_eq!(
        user.avatar_url.as_deref(),
        Some("https://cdn.example.com/a.png")
    );
    let requests = provider.server.received_requests().await.unwrap();
    let body = requests.iter().find(|r| r.url.path() == "/token").unwrap();
    assert!(String::from_utf8_lossy(&body.body).contains("client_secret=secret"));
    assert!(!body.headers.contains_key("authorization"));
}

#[tokio::test]
async fn client_authenticates_with_basic_by_default() {
    let provider = Provider::start(Value::Null).await;
    provider.sign_in_with(|_| {}).await.unwrap();
    let requests = provider.server.received_requests().await.unwrap();
    let request = requests.iter().find(|r| r.url.path() == "/token").unwrap();
    assert!(request.headers.contains_key("authorization"));
    assert!(!String::from_utf8_lossy(&request.body).contains("client_secret"));
}

#[tokio::test]
async fn unverified_or_absent_email_verification_is_reported_as_unverified() {
    let provider = Provider::start(Value::Null).await;
    let user = provider
        .sign_in_with(|claims| {
            claims.as_object_mut().unwrap().remove("email_verified");
            claims["picture"] = json!("javascript:alert(1)");
            claims.as_object_mut().unwrap().remove("name");
        })
        .await
        .unwrap();
    assert!(!user.email_verified);
    assert_eq!(user.avatar_url, None);
    assert_eq!(user.name, "ann@example.com");
}

#[tokio::test]
async fn forged_or_misdirected_id_tokens_are_refused() {
    type Change = fn(&mut Value);
    let cases: [(&str, Change); 8] = [
        ("nonce", |c| c["nonce"] = json!("other")),
        ("no nonce", |c| {
            c.as_object_mut().unwrap().remove("nonce");
        }),
        ("issuer", |c| c["iss"] = json!("https://evil.example.com")),
        ("audience", |c| c["aud"] = json!("client-2")),
        ("expired", |c| c["exp"] = json!(1)),
        ("subject", |c| c["sub"] = json!(" ")),
        ("azp", |c| c["azp"] = json!("client-2")),
        ("several audiences without azp", |c| {
            c["aud"] = json!([CLIENT, "client-2"])
        }),
    ];
    for (name, change) in cases {
        let provider = Provider::start(Value::Null).await;
        assert!(provider.sign_in_with(change).await.is_err(), "{name}");
    }

    // Signed by someone else under the published key id.
    let provider = Provider::start(Value::Null).await;
    let forged = token(&signer(), provider.claims());
    assert!(provider.sign_in(forged).await.is_err());

    // A shared-secret signature made with the client secret.
    let provider = Provider::start(Value::Null).await;
    let mut header = jsonwebtoken::Header::new(Algorithm::HS256);
    header.kid = Some("k1".into());
    let hmac = jsonwebtoken::encode(
        &header,
        &provider.claims(),
        &jsonwebtoken::EncodingKey::from_secret(b"secret").unwrap(),
    )
    .unwrap();
    assert!(provider.sign_in(hmac).await.is_err());
}

#[tokio::test]
async fn profile_comes_from_userinfo_when_the_id_token_has_none() {
    for (subject, accepted) in [("user-1", true), ("user-2", false)] {
        let provider = Provider::start(Value::Null).await;
        Mock::given(path("/userinfo"))
            .and(header("authorization", "Bearer at"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "sub": subject, "email": "ann@example.com", "email_verified": true,
                "preferred_username": "ann",
            })))
            .mount(&provider.server)
            .await;
        let result = provider
            .sign_in_with(|claims| {
                for key in ["email", "email_verified", "name"] {
                    claims.as_object_mut().unwrap().remove(key);
                }
            })
            .await;
        assert_eq!(result.is_ok(), accepted, "{subject}");
        if let Ok(user) = result {
            assert_eq!((user.name.as_str(), user.email_verified), ("ann", true));
        }
    }
}

#[tokio::test]
async fn discovery_must_match_the_issuer_and_stay_on_https() {
    for discovery in [
        json!({
            "issuer": "https://evil.example.com",
            "authorization_endpoint": "https://evil.example.com/a",
            "token_endpoint": "https://evil.example.com/t",
            "jwks_uri": "https://evil.example.com/j",
        }),
        json!({
            "issuer": "SELF",
            "authorization_endpoint": "http://evil.example.com/a",
            "token_endpoint": "https://evil.example.com/t",
            "jwks_uri": "https://evil.example.com/j",
        }),
    ] {
        let server = MockServer::start().await;
        let body = discovery.to_string().replace("SELF", &server.uri());
        Mock::given(path("/.well-known/openid-configuration"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;
        let config = OidcConfig {
            issuer: server.uri(),
            ..Provider::start(Value::Null).await.config
        };
        assert!(
            OidcService::new(&config)
                .authorization_url("st", &OidcFlow::generate())
                .await
                .is_err()
        );
    }
}
