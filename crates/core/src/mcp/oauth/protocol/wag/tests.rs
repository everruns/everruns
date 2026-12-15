use super::*;
use crate::egress::{EgressRequest, EgressResponse, EgressResult, EgressStreamResponse};
use crate::mcp::McpClient;
use aws_lc_rs::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use jsonwebtoken::{DecodingKey, Validation, decode};
use serde_json::{Value, json};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

// A public literal exercises the real MCP DNS pinning path without DNS or sockets.
const RESOURCE: &str = "https://8.8.8.8/mcp";
const ISSUER: &str = "https://identity.example/issuers/acme";
const AS: &str = "https://auth.example/acme";
const TOKEN: &str = "https://token.example/oauth";

struct Host {
    binding: Arc<WorkloadBinding>,
    session: Uuid,
    revoked: AtomicBool,
    metadata: Value,
    resource: Value,
    token: Value,
    status: u16,
    seen: Mutex<Vec<String>>,
    methods: Mutex<Vec<String>>,
}

impl Host {
    fn new() -> Self {
        let key =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .unwrap();
        let issuer = WorkloadIssuer::new(ISSUER.into(), "k1".into(), key.as_ref()).unwrap();
        Self {
            binding: Arc::new(WorkloadBinding {
                issuer: Arc::new(issuer),
                subject: "wl_agent".into(),
                resource: RESOURCE.into(),
                authorization_server: AS.into(),
                token_endpoint: TOKEN.into(),
                target_account: Some("project-a".into()),
                scopes: vec!["tickets:read".into(), "logs:read".into()],
            }),
            session: Uuid::new_v4(),
            revoked: false.into(),
            metadata: json!({"issuer":AS,"token_endpoint":TOKEN,
                "grant_types_supported":[GRANT],"authorization_grant_profiles_supported":[PROFILE]}),
            resource: json!({"resource":RESOURCE,"authorization_servers":[AS]}),
            token: json!({"token_type":"Bearer","access_token":"short-lived","expires_in":300,
                "scope":"logs:read tickets:read"}),
            status: 200,
            seen: Mutex::default(),
            methods: Mutex::default(),
        }
    }

    fn client(self: &Arc<Self>) -> McpClient {
        let provider = WorkloadAuthProvider::new(self.clone(), self.clone());
        McpClient::new(self.clone(), Arc::new(provider)).for_session(self.session)
    }

    fn verify(&self, body: &[u8]) {
        let form: BTreeMap<String, String> = serde_urlencoded::from_bytes(body).unwrap();
        assert_eq!(form.len(), 4);
        assert_eq!(
            form["grant_type"],
            "urn:ietf:params:oauth:grant-type:jwt-bearer"
        );
        assert_eq!(form["resource"], RESOURCE);
        assert_eq!(form["scope"], "tickets:read logs:read");
        let mut check = Validation::new(Algorithm::ES256);
        check.set_issuer(&[ISSUER]);
        check.set_audience(&[AS]);
        let public = DecodingKey::from_jwk(self.binding.issuer.public_jwk()).unwrap();
        let jwt = decode::<Value>(&form["assertion"], &public, &check).unwrap();
        assert_eq!(jwt.header.typ.as_deref(), Some("oauth-wag+jwt"));
        assert_eq!(jwt.header.kid.as_deref(), Some("k1"));
        let c = jwt.claims;
        assert_eq!(c["aud"], AS);
        assert_eq!(c["sub"], "wl_agent");
        assert_eq!(c["aud_tenant"], "project-a");
        assert_eq!(c["scope"], form["scope"]);
        assert_eq!(c["exp"].as_i64().unwrap() - c["iat"].as_i64().unwrap(), 45);
        let jti = c["jti"].as_str().unwrap().to_owned();
        let mut seen = self.seen.lock().unwrap();
        assert!(!seen.contains(&jti));
        seen.push(jti);
    }
}

#[async_trait]
impl WorkloadPolicy for Host {
    async fn authorize(&self, session: Uuid, name: &str) -> Result<Arc<WorkloadBinding>> {
        ensure!(
            session == self.session && name == "tickets" && !self.revoked.load(Ordering::SeqCst),
            "private policy detail"
        );
        Ok(self.binding.clone())
    }
}

#[async_trait]
impl EgressService for Host {
    async fn send(&self, r: EgressRequest) -> EgressResult<EgressResponse> {
        assert!(r.dns_pinning_required);
        assert!(
            !r.headers
                .keys()
                .any(|k| k.eq_ignore_ascii_case("authorization"))
        );
        let (status, body) = match (r.method.as_str(), r.url.as_str()) {
            ("GET", "https://8.8.8.8/.well-known/oauth-protected-resource/mcp") => {
                (200, &self.resource)
            }
            ("GET", "https://auth.example/.well-known/oauth-authorization-server/acme") => {
                (200, &self.metadata)
            }
            ("POST", TOKEN) => {
                self.verify(&r.body);
                (self.status, &self.token)
            }
            _ => panic!("unexpected destination"),
        };
        Ok(EgressResponse {
            status,
            headers: Default::default(),
            body: serde_json::to_vec(body).unwrap(),
        })
    }

    async fn send_stream(&self, r: EgressRequest) -> EgressResult<EgressStreamResponse> {
        assert_eq!(r.url, RESOURCE);
        assert_eq!(r.headers["Authorization"], "Bearer short-lived");
        let rpc: Value = serde_json::from_slice(&r.body).unwrap();
        let method = rpc["method"].as_str().unwrap();
        self.methods.lock().unwrap().push(method.to_owned());
        let result = match method {
            "tools/list" => json!({"tools":[]}),
            "tools/call" => json!({"content":[]}),
            "initialize" => json!({"protocolVersion":"2025-11-25","capabilities":{}}),
            "notifications/initialized" => json!({}),
            _ => panic!("unexpected MCP method"),
        };
        let body =
            serde_json::to_vec(&json!({"jsonrpc":"2.0","id":rpc["id"],"result":result})).unwrap();
        Ok(EgressStreamResponse {
            status: 200,
            headers: Default::default(),
            body: Box::pin(futures::stream::once(async move { Ok(body) })),
        })
    }
}

#[tokio::test]
async fn discovery_and_call_exchange_independent_verified_grants_then_recheck_revocation() {
    let host = Arc::new(Host::new());
    let client = host.client();
    let target = WorkloadAuthProvider::connection("tickets", RESOURCE);
    client.discover(&target).await.unwrap();
    client.call(&target, "list", json!({}), None).await.unwrap();
    assert_eq!(host.seen.lock().unwrap().len(), 2);
    host.revoked.store(true, Ordering::SeqCst);
    let error = client
        .call(&target, "list", json!({}), None)
        .await
        .unwrap_err();
    assert!(!format!("{error:?}").contains("private policy detail"));
    assert_eq!(host.seen.lock().unwrap().len(), 2);
    let methods = host.methods.lock().unwrap();
    assert!(methods.iter().any(|s| s == "tools/list"));
    assert_eq!(methods.iter().filter(|s| *s == "tools/call").count(), 1);
}

#[tokio::test]
async fn denies_cross_session_conflicting_auth_and_unapproved_destination() {
    let host = Arc::new(Host::new());
    let client = host.client();
    let mut target = WorkloadAuthProvider::connection("tickets", RESOURCE);
    assert!(
        host.client()
            .for_session(Uuid::new_v4())
            .discover(&target)
            .await
            .is_err()
    );
    target.acted_as = Some(McpServerActsAs::User);
    assert!(client.discover(&target).await.is_err());
    target.acted_as = Some(McpServerActsAs::Service);
    #[allow(irrefutable_let_patterns)]
    if let McpEndpoint::Http { headers, .. } = &mut target.endpoint {
        headers.insert("authorization".into(), "Bearer other".into());
    }
    assert!(client.discover(&target).await.is_err());
    let mut target = WorkloadAuthProvider::connection("tickets", RESOURCE);
    target.auth_mode = McpServerAuthMode::OAuth;
    assert!(client.discover(&target).await.is_err());
    assert!(
        client
            .discover(&WorkloadAuthProvider::connection(
                "tickets",
                "https://other.example"
            ))
            .await
            .is_err()
    );
    assert!(host.seen.lock().unwrap().is_empty());
    assert!(host.methods.lock().unwrap().is_empty());
}

#[tokio::test]
async fn strict_discovery_before_signing() {
    for field in [
        "issuer",
        "token_endpoint",
        "grant_types_supported",
        "authorization_grant_profiles_supported",
        "resource",
        "authorization_servers",
    ] {
        let mut host = Host::new();
        match field {
            "issuer" | "token_endpoint" => host.metadata[field] = json!("https://other.example"),
            "resource" => host.resource[field] = json!("https://other.example"),
            "authorization_servers" => host.resource[field] = json!(["https://other.example"]),
            _ => host.metadata[field] = json!([]),
        }
        let host = Arc::new(host);
        assert!(
            host.client()
                .discover(&WorkloadAuthProvider::connection("tickets", RESOURCE))
                .await
                .is_err(),
            "{field}"
        );
        assert!(host.seen.lock().unwrap().is_empty());
        assert!(host.methods.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn token_failures_are_redacted_and_never_reach_resource() {
    for (field, value) in [
        ("expires_in", json!(301)),
        ("expires_in", json!(0)),
        ("expires_in", Value::Null),
        ("token_type", json!("Basic")),
        ("access_token", json!("secret\r\nheader")),
        ("refresh_token", json!("secret")),
        ("scope", json!("logs:read")),
        ("scope", json!("logs:read tickets:read write")),
        ("error_description", json!("secret")),
    ] {
        let mut host = Host::new();
        host.token[field] = value;
        if field == "error_description" {
            host.status = 400;
        }
        let host = Arc::new(host);
        let error = host
            .client()
            .discover(&WorkloadAuthProvider::connection("tickets", RESOURCE))
            .await
            .unwrap_err();
        assert!(!format!("{error:?}").contains("secret"));
        assert!(host.methods.lock().unwrap().is_empty());
    }
}

#[test]
fn invalid_configuration_and_credentials_stay_private() {
    for url in [
        "http://auth.example",
        "https://user:pass@auth.example",
        "https://auth.example/#bad",
        "https://auth.example/?secret",
    ] {
        let error = https(url).unwrap_err();
        assert!(!format!("{error:?}").contains(url));
    }
    assert!(WorkloadIssuer::new(ISSUER.into(), "kid".into(), b"invalid").is_err());
    assert!(!format!("{:?}", McpCredential::bearer("secret")).contains("secret"));
}
