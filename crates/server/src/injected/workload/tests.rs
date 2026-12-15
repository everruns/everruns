use super::*;
use crate::injected::{routes, tests::RouterEgress};
use crate::storage::{entity_changes::NewEntityChange, test_database::test_session_row};
use aws_lc_rs::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use everruns_core::mcp::{
    NoAuthProvider,
    session_token::{
        LocalSessionTokenMinter, SessionTokenAuthProvider, SessionTokenSigner, SessionTokenVerifier,
    },
};
use everruns_core::{
    DEFAULT_ORG_ID, EgressRequest, EgressResponse, EgressResult, EgressStreamResponse,
    McpServerAuthMode,
};
use std::sync::atomic::{AtomicUsize, Ordering};

const RESOURCE: &str = "https://8.8.4.4/mcp";
const AUTH: &str = "https://auth.example";
const TOKEN: &str = "https://auth.example/token";
const BASE: &str = "http://8.8.8.8/v1";

struct Partner {
    org: OrgId,
    session: SessionId,
    calls: AtomicUsize,
    actor: ActorId,
    issuer: String,
    key: std::sync::OnceLock<jsonwebtoken::DecodingKey>,
}

#[async_trait]
impl EgressService for Partner {
    async fn send(&self, r: EgressRequest) -> EgressResult<EgressResponse> {
        let scope = r.scope.unwrap();
        assert_eq!(scope.org_id, Some(self.org));
        assert_eq!(scope.session_id, Some(self.session));
        assert!(r.dns_pinning_required);
        let body = match r.url.as_str() {
            "https://8.8.4.4/.well-known/oauth-protected-resource/mcp" => {
                json!({"resource":RESOURCE,"authorization_servers":[AUTH]})
            }
            "https://auth.example/.well-known/oauth-authorization-server" => {
                json!({"issuer":AUTH,"token_endpoint":TOKEN,"grant_types_supported":["urn:ietf:params:oauth:grant-type:jwt-bearer"],"authorization_grant_profiles_supported":["urn:ietf:params:oauth:grant-profile:wag"]})
            }
            TOKEN => {
                let form: HashMap<String, String> = serde_urlencoded::from_bytes(&r.body).unwrap();
                let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::ES256);
                validation.set_audience(&[AUTH]);
                validation.set_issuer(&[self.issuer.as_str()]);
                let signed = jsonwebtoken::decode::<Value>(
                    &form["assertion"],
                    self.key.get().unwrap(),
                    &validation,
                )
                .unwrap();
                assert_eq!(signed.header.typ.as_deref(), Some("oauth-wag+jwt"));
                assert_eq!(signed.claims["sub"], self.actor.to_string());
                assert_eq!(signed.claims["scope"], "tickets:read");
                assert_eq!(form["resource"], RESOURCE);
                json!({"access_token":"private-token","token_type":"Bearer","expires_in":120})
            }
            _ => panic!("unapproved workload destination"),
        };
        Ok(EgressResponse {
            status: 200,
            headers: Default::default(),
            body: serde_json::to_vec(&body).unwrap(),
        })
    }

    async fn send_stream(&self, r: EgressRequest) -> EgressResult<EgressStreamResponse> {
        assert_eq!(r.url, RESOURCE);
        assert_eq!(r.headers["Authorization"], "Bearer private-token");
        let msg: Value = serde_json::from_slice(&r.body).unwrap();
        let result = match msg["method"].as_str().unwrap() {
            "initialize" => json!({"protocolVersion":"2025-11-25","capabilities":{}}),
            "notifications/initialized" => json!({}),
            "tools/list" => {
                json!({"tools":[{"name":"read","inputSchema":{"type":"object"}},{"name":"write","inputSchema":{"type":"object"}}]})
            }
            "tools/call" => {
                assert_eq!(msg["params"]["name"], "read");
                self.calls.fetch_add(1, Ordering::SeqCst);
                json!({"content":[{"type":"text","text":"ticket 42"}]})
            }
            _ => panic!("unexpected operation"),
        };
        let body =
            serde_json::to_vec(&json!({"jsonrpc":"2.0","id":msg["id"],"result":result})).unwrap();
        Ok(EgressStreamResponse {
            status: 200,
            headers: Default::default(),
            body: Box::pin(futures::stream::iter([Ok(body)])),
        })
    }
}

fn manifest(dir: &std::path::Path, org: OrgId) -> PathBuf {
    let key = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
        .unwrap();
    let private = dir.join("private.der");
    std::fs::write(&private, key.as_ref()).unwrap();
    let path = dir.join("issuers.json");
    std::fs::write(&path,json!([{"org":org,"issuer":"https://issuer.example/acme","kid":"key1","private_key":private,"bindings":dir.join("rules.json")}]).to_string()).unwrap();
    path
}

pub(super) fn default_org() -> OrgId {
    everruns_core::organization::org_public_id_from_internal(DEFAULT_ORG_ID)
        .parse()
        .unwrap()
}

#[tokio::test]
async fn issuer_configuration_rejects_duplicate_organizations_issuers_and_keys() {
    let dir = tempfile::tempdir().unwrap();
    let path = manifest(dir.path(), default_org());
    let config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let second = tempfile::tempdir().unwrap();
    let other: Value = serde_json::from_slice(
        &std::fs::read(manifest(
            second.path(),
            OrgId::from_uuid(Uuid::from_u128(2)),
        ))
        .unwrap(),
    )
    .unwrap();
    for field in ["org", "issuer", "private_key"] {
        let mut next = other[0].clone();
        next["issuer"] = json!("https://issuer.example/other");
        next[field] = config[0][field].clone();
        std::fs::write(&path, json!([config[0], next]).to_string()).unwrap();
        assert!(load(path.clone()).await.is_err(), "{field}");
    }
}

#[tokio::test]
async fn signed_session_only_sees_approved_tools_and_loses_access_after_revocation() {
    exercise_partner(false).await;
}

#[tokio::test]
async fn managed_policy_issues_audits_and_revokes() {
    exercise_partner(true).await;
}

fn managed(db: &StorageBackend) -> Managed {
    let key = crate::storage::generate_encryption_key("test");
    Managed {
        org: DEFAULT_ORG_ID,
        issuer: "https://issuer.example/acme".into(),
        pool: db.pool().clone(),
        encryption: Arc::new(crate::storage::EncryptionService::new(&key, &[]).unwrap()),
    }
}

#[tokio::test]
async fn key_rotation_keeps_only_public_overlap_and_serializes_replicas() {
    let db = StorageBackend::test_database();
    let m = managed(&db);
    assert!(m.signer(None).await.is_err());
    let user = Uuid::new_v4();
    let old = m.signer(Some(user)).await.unwrap();
    assert!(m.signer(Some(user)).await.is_err());
    sqlx::query("UPDATE workload_signers SET rotated_at=now()-interval '91 days'")
        .execute(db.pool())
        .await
        .unwrap();
    let (one, two) = tokio::join!(m.signer(None), m.signer(None));
    let kid = one.unwrap().public_jwk().common.key_id.clone();
    assert_eq!(kid, two.unwrap().public_jwk().common.key_id);
    assert_ne!(kid, old.public_jwk().common.key_id);
    let keys = m.keys().await.unwrap();
    assert_eq!(keys.len(), 2);
    assert!(keys.iter().all(|k| k.get("d").is_none()));
    sqlx::query("UPDATE workload_retired_keys SET expires_at=now()")
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(m.keys().await.unwrap().len(), 1);
    assert!(managed(&db).signer(None).await.is_err());
}

async fn exercise_partner(is_managed: bool) {
    let db = Arc::new(StorageBackend::test_database());
    let org = default_org();
    let agent = AgentId::from_uuid(db.create_test_agent(DEFAULT_ORG_ID, Uuid::now_v7()).await);
    let actor = db.create_test_actor(DEFAULT_ORG_ID).await;
    db.set_actor_id(DEFAULT_ORG_ID, agent, actor).await.unwrap();
    let record = db.get_agent(DEFAULT_ORG_ID, agent).await.unwrap().unwrap();
    let change = |n: i64| NewEntityChange {
        org_id: DEFAULT_ORG_ID,
        entity_kind: "agent".into(),
        entity_ref: record.public_id.clone(),
        command: "update_agent".into(),
        action: "updated".into(),
        reason: None,
        changed_fields: vec!["name".into()],
        actor_kind: "user".into(),
        actor_user_id: None,
        via_session_id: None,
        via_agent_id: None,
        surface: "api".into(),
        request_id: None,
        idempotency_key: None,
        snapshot: Some(json!({"name":n})),
        snapshot_hash: Some(n.to_string()),
        restored_from_revision: None,
        mcp_client: None,
    };
    db.record_entity_change(change(1)).await.unwrap();
    let mut row = test_session_row(DEFAULT_ORG_ID);
    row.agent_id = Some(agent);
    row.harness_id = Some(record.harness_id);
    row.agent_revision = Some(1);
    let id = db.create_session(row).await.unwrap().id;

    let dir = tempfile::tempdir().unwrap();
    let mut config = load(manifest(dir.path(), org)).await.unwrap();
    let rules = dir.path().join("rules.json");
    let approved = json!([{"agent":agent,"actor":actor,"revision":1,"source":"api","resource":RESOURCE,"authorization_server":AUTH,"token_endpoint":TOKEN,"scopes":["tickets:read"],"tools":["read"]}]);
    std::fs::write(&rules, approved.to_string()).unwrap();
    let user = Uuid::new_v4();
    let mut m = managed(&db);
    let rule: Rule = serde_json::from_value(approved[0].clone()).unwrap();
    if is_managed {
        let base = "https://issuer.example/api/v1";
        m.issuer = format!("{base}/workload-issuers/{org}");
        config = Registry {
            files: Default::default(),
            platform: Some(Platform {
                base: base.into(),
                pool: m.pool.clone(),
                encryption: m.encryption.clone(),
            }),
        };
        assert!(!m.provisioned().await.unwrap());
        assert!(m.keys().await.unwrap().is_empty());
        assert!(m.signer(None).await.is_err());
        admin::tests::exercise_management(db.clone(), config.clone(), rule.clone(), user).await;
        assert!(m.provisioned().await.unwrap());
        assert!(m.change(agent, Some(&rule), user).await.is_err());
        let other: OrgId =
            everruns_core::organization::org_public_id_from_internal(DEFAULT_ORG_ID + 1)
                .parse()
                .unwrap();
        let tenant = config.resolve(other).unwrap();
        let Tenant::Managed(other) = tenant.as_ref() else {
            unreachable!()
        };
        assert!(!other.provisioned().await.unwrap());
        assert!(other.keys().await.unwrap().is_empty());
        assert!(other.approved(&agent.to_string()).await.unwrap().is_none());
    }
    let partner = Arc::new(Partner {
        org,
        session: id,
        calls: AtomicUsize::new(0),
        actor,
        issuer: m.issuer.clone(),
        key: Default::default(),
    });
    let signer = Arc::new(SessionTokenSigner::generate("https://dp.example").unwrap());
    let verifier =
        SessionTokenVerifier::from_jwks(&signer.jwks(), vec!["https://dp.example".into()]).unwrap();
    let state = install(
        InjectedCapabilities::new(BASE, Some(verifier)),
        db.clone(),
        partner.clone(),
        config,
    );
    let mut target = McpConnection::http(NAME, state.definitions()[0].server.url.clone());
    target.auth_mode = McpServerAuthMode::SessionToken;
    let router = Arc::new(RouterEgress {
        router: routes(Arc::new(state), "/v1"),
    });
    let public = router
        .send(EgressRequest::new(
            "GET",
            format!("{BASE}/workload-issuers/{org}/jwks"),
            everruns_core::EgressRequestKind::Mcp,
        ))
        .await
        .unwrap();
    let jwks: Value = serde_json::from_slice(&public.body).unwrap();
    if !is_managed {
        assert_eq!(jwks["keys"][0]["kid"], "key1");
    }
    assert!(jwks["keys"][0].get("d").is_none());
    let key = serde_json::from_value(jwks["keys"][0].clone()).unwrap();
    assert!(
        partner
            .key
            .set(jsonwebtoken::DecodingKey::from_jwk(&key).unwrap())
            .is_ok()
    );
    let client = |group: OrgId| {
        let minter = Arc::new(LocalSessionTokenMinter::new(
            signer.clone(),
            Arc::new(move |_| Some(group.to_string())),
        ));
        McpClient::new(
            router.clone(),
            Arc::new(SessionTokenAuthProvider::new(
                Arc::new(NoAuthProvider),
                minter,
            )),
        )
        .for_session(id.uuid())
    };
    assert!(
        client(OrgId::new())
            .discover(&target)
            .await
            .unwrap()
            .is_empty()
    );
    let client = client(org);
    for (field, other) in [
        ("actor", json!(ActorId::new())),
        ("agent", json!(AgentId::new())),
        ("source", json!("schedule")),
        ("trigger_id", json!(Uuid::new_v4())),
        ("revision", json!(2)),
    ] {
        if is_managed {
            break;
        }
        let mut changed = approved.clone();
        changed[0][field] = other;
        std::fs::write(&rules, changed.to_string()).unwrap();
        assert!(
            client.discover(&target).await.unwrap().is_empty(),
            "{field}"
        );
    }
    std::fs::write(&rules, approved.to_string()).unwrap();
    let tools = client.discover(&target).await.unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "read");
    assert!(
        client
            .call(&target, "write", json!({}), None)
            .await
            .is_err()
    );
    let result = client.call(&target, "read", json!({}), None).await.unwrap();
    assert!(
        serde_json::to_string(&result)
            .unwrap()
            .contains("ticket 42")
    );
    if is_managed {
        m.change(agent, None, user).await.unwrap();
    }
    std::fs::write(&rules, "[]").unwrap();
    assert!(client.call(&target, "read", json!({}), None).await.is_err());
    std::fs::write(&rules, approved.to_string()).unwrap();
    if is_managed {
        let events: Vec<String> =
            sqlx::query_scalar("SELECT event FROM workload_events WHERE org_id=$1")
                .bind(DEFAULT_ORG_ID)
                .fetch_all(db.pool())
                .await
                .unwrap();
        for kind in ["approved", "grant_signed", "called", "revoked", "denied"] {
            assert!(events.iter().any(|s| s == kind), "{kind}");
        }
        m.change(agent, Some(&rule), user).await.unwrap();
    }
    db.record_entity_change(change(2)).await.unwrap();
    assert!(client.discover(&target).await.unwrap().is_empty());
    assert_eq!(partner.calls.load(Ordering::SeqCst), 1);
}
