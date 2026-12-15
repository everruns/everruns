use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};

use everruns_contracts::dataplane::{Connection, RefreshOwner};
use everruns_contracts::dataplane_seal::{Key, random_nonce, seal, unseal};
use everruns_core::{
    EgressError, EgressRequest, EgressResponse, EgressResult, EgressService, EgressStreamResponse,
    McpServerAuthMode,
};

use super::*;
use crate::control::{Feed, Orgs};

const ORG: &str = "org-a";
const KEY: Key = [7u8; 32];
const GRANT: &str = "mcp_oauth:grant-1";
const TOKEN_URL: &str = "https://auth.example/token";

/// The directory shard and the org's sealed secrets, in memory: what every
/// executor reads and leases through.
#[derive(Default)]
struct Directory {
    state: parking_lot::Mutex<(Orgs, Feed)>,
    sessions: parking_lot::Mutex<HashMap<SessionId, String>>,
    /// Who opened each session's turn.
    senders: parking_lot::Mutex<HashMap<SessionId, String>>,
}

impl Directory {
    fn put(&self, secret_id: &str, revision: u64, plain: &[u8]) {
        let sealed = seal(&KEY, "dk", ORG, secret_id, revision, plain, random_nonce()).unwrap();
        let mut state = self.state.lock();
        let config = state.0.orgs.entry(ORG.into()).or_default();
        config.secrets.insert(secret_id.into(), sealed);
    }

    fn connect(&self, id: &str) {
        let mut state = self.state.lock();
        let config = state.0.orgs.entry(ORG.into()).or_default();
        config.connections.insert(
            id.into(),
            Connection {
                connection_id: id.into(),
                kind: MCP_OAUTH.into(),
                settings: serde_json::json!({}),
                token_secret_id: id.into(),
                refresh_owner: RefreshOwner::DataPlane,
            },
        );
    }

    fn opened(&self, secret_id: &str) -> (u64, Vec<u8>) {
        let state = self.state.lock();
        let sealed = &state.0.orgs[ORG].secrets[secret_id];
        (sealed.revision, unseal(&KEY, ORG, sealed).unwrap())
    }
}

#[async_trait::async_trait]
impl OrgMaterial for Directory {
    fn tenant(&self, session: SessionId) -> Option<String> {
        self.sessions.lock().get(&session).cloned()
    }

    fn session_labels(&self, _session: SessionId) -> BTreeMap<String, String> {
        BTreeMap::from([("team".into(), "blue".into())])
    }

    fn data_plane_key(&self) -> Option<Key> {
        Some(KEY)
    }

    fn turn_actor(
        &self,
        session: SessionId,
    ) -> Option<everruns_contracts::runtime::capabilities::injected::SessionActor> {
        let sub = self.senders.lock().get(&session).cloned()?;
        Some(everruns_contracts::runtime::capabilities::injected::SessionActor { sub, turn: None })
    }

    async fn connection(&self, org: &str, id: &str) -> anyhow::Result<Option<Connection>> {
        let state = self.state.lock();
        Ok(state
            .0
            .orgs
            .get(org)
            .and_then(|c| c.connections.get(id).cloned()))
    }

    async fn secret(&self, org: &str, secret_id: &str) -> anyhow::Result<Vec<u8>> {
        self.open_secret(org, secret_id)
            .await?
            .map(|s| s.plain)
            .ok_or_else(|| anyhow::anyhow!("no secret"))
    }

    async fn open_secret(
        &self,
        org: &str,
        secret_id: &str,
    ) -> anyhow::Result<Option<OpenedSecret>> {
        let state = self.state.lock();
        let Some(sealed) = state.0.orgs.get(org).and_then(|c| c.secrets.get(secret_id)) else {
            return Ok(None);
        };
        Ok(Some(OpenedSecret {
            revision: sealed.revision,
            plain: unseal(&KEY, org, sealed)?,
            data_key: KEY,
            data_key_id: "dk".into(),
        }))
    }

    async fn secret_op(&self, org: &str, op: SecretOp) -> anyhow::Result<SecretReply> {
        let mut state = self.state.lock();
        let (orgs, feed) = &mut *state;
        let now = chrono::Utc::now().timestamp_millis();
        match crate::secrets::apply(orgs, feed, 1, org, op, now) {
            crate::state::Response::Value { value } => Ok(serde_json::from_value(value)?),
            other => anyhow::bail!("{other:?}"),
        }
    }
}

/// A token endpoint that rotates the refresh token on every refresh, and
/// refuses one it already spent (as rotating providers do).
#[derive(Default)]
struct TokenEndpoint {
    refreshes: AtomicUsize,
    spent: parking_lot::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl EgressService for TokenEndpoint {
    async fn send(&self, request: EgressRequest) -> EgressResult<EgressResponse> {
        assert_eq!(request.url, TOKEN_URL);
        // Slow enough that concurrent callers overlap.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let form = String::from_utf8(request.body.clone()).unwrap_or_default();
        let refresh = form
            .split('&')
            .find_map(|pair| pair.strip_prefix("refresh_token="))
            .unwrap_or_default()
            .to_owned();
        let mut spent = self.spent.lock();
        if spent.contains(&refresh) {
            return Ok(EgressResponse {
                status: 400,
                headers: BTreeMap::new(),
                body: br#"{"error":"invalid_grant"}"#.to_vec(),
            });
        }
        spent.push(refresh);
        let n = self.refreshes.fetch_add(1, Ordering::SeqCst) + 1;
        let body = serde_json::json!({
            "access_token": format!("access-{n}"),
            "refresh_token": format!("refresh-{n}"),
            "token_type": "Bearer",
            "expires_in": 3600,
        });
        Ok(EgressResponse {
            status: 200,
            headers: BTreeMap::new(),
            body: body.to_string().into_bytes(),
        })
    }

    async fn send_stream(&self, _request: EgressRequest) -> EgressResult<EgressStreamResponse> {
        Err(EgressError::Transport("unsupported".to_string()))
    }
}

fn expired_tokens() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "access_token": "access-0",
        "refresh_token": "refresh-0",
        "token_type": "Bearer",
        "expires_at": (chrono::Utc::now() - chrono::Duration::seconds(5)).to_rfc3339(),
        "token_endpoint": TOKEN_URL,
        "resource": "https://mcp.example/mcp",
        "client_id": "client-1",
    }))
    .unwrap()
}

fn executor(directory: &Arc<Directory>, egress: Arc<dyn EgressService>) -> Arc<OrgMcp> {
    let mcp = Arc::new(OrgMcp::new(egress));
    let material: Arc<dyn OrgMaterial> = directory.clone();
    // The same allocation as `directory`, which the test holds.
    mcp.bind(Arc::downgrade(&material));
    mcp
}

fn request(server: &str, session: SessionId) -> McpAuthRequest<'_> {
    McpAuthRequest {
        server_url: Some("https://mcp.example/mcp"),
        server_name: server,
        auth_mode: McpServerAuthMode::None,
        oauth_provider_id: None,
        session_id: Some(session.uuid()),
    }
}

/// An agent with one server, `crm`, acting through connection `id`.
fn crm(id: &str) -> Bindings {
    let mut bindings = Bindings::default();
    bindings.oauth.insert("crm".into(), id.into());
    bindings
}

#[test]
fn placeholders_leave_the_definition_and_literal_headers_stay() {
    let mut servers: everruns_core::ScopedMcpServers = serde_json::from_value(serde_json::json!({
        "docs": {
            "url": "https://docs.example/mcp",
            "headers": {
                "Authorization": "${MCP_DOCS_AUTHORIZATION}",
                "X-Team": "blue",
                "X-Api-Key": "${DOCS_KEY}",
            },
        },
        "open": { "url": "https://open.example/mcp" },
        "crm": {
            "url": "https://crm.example/mcp",
            "auth_mode": "oauth",
            "oauth_provider_id": GRANT,
        },
    }))
    .unwrap();
    let bindings = take_bindings(&mut servers);
    assert_eq!(
        bindings.headers.get("docs"),
        Some(&vec![
            (
                "Authorization".to_owned(),
                "MCP_DOCS_AUTHORIZATION".to_owned()
            ),
            ("X-Api-Key".to_owned(), "DOCS_KEY".to_owned()),
        ])
    );
    assert!(!bindings.headers.contains_key("open"));
    let headers = &servers["docs"].headers;
    assert_eq!(headers.len(), 1);
    assert_eq!(headers["X-Team"], "blue");
    // The connection leaves too, and with it any sign-in of the server's own.
    assert_eq!(bindings.oauth.get("crm").map(String::as_str), Some(GRANT));
    assert_eq!(servers["crm"].oauth_provider_id, None);
    assert_eq!(servers["crm"].auth_mode, McpServerAuthMode::None);
}

/// A server that acts as the turn's person keeps its provider out of the
/// definition, and its token is asked of the control plane's credentials
/// server for the session's open turn on every use
/// (`lookups::open_turn_mcp_token`), never kept: the next turn may be
/// another person's.
#[tokio::test]
async fn a_person_acting_server_asks_for_the_open_turns_token_each_time() {
    let mut servers: everruns_core::ScopedMcpServers = serde_json::from_value(serde_json::json!({
        "My Notes": {
            "url": "https://notes.example/mcp",
            "auth_mode": "oauth",
            "oauth_provider_id": "mcp_oauth_notes",
            "acts_as": "user",
        },
        "plain": { "url": "https://plain.example/mcp", "auth_mode": "oauth" },
    }))
    .unwrap();
    let bindings = take_bindings(&mut servers);
    assert_eq!(
        bindings.per_turn.get("My Notes"),
        Some(&PerTurnGrant {
            input: None,
            provider: "mcp_oauth_notes".into(),
            acts_as: everruns_core::McpServerActsAs::User,
        })
    );
    let notes = &servers["My Notes"];
    assert_eq!(notes.oauth_provider_id, None);
    assert_eq!(notes.auth_mode, McpServerAuthMode::None);
    assert!(notes.acts_as.is_none());
    // A server acting as no one is left as it is.
    assert!(!bindings.per_turn.contains_key("plain"));

    // Without the control plane's credentials server: no token, and the
    // server's call is unauthorized, which tells the person to connect.
    let directory = Arc::new(Directory::default());
    let session = SessionId::new();
    directory.sessions.lock().insert(session, ORG.into());
    let auth = executor(&directory, Arc::new(TokenEndpoint::default())).for_agent(bindings);
    assert!(
        auth.authorization(&request("My Notes", session))
            .await
            .unwrap()
            .is_none()
    );
    // The person, not the agent's managers, is asked to sign in: the same
    // Connect card the control plane's worker shows.
    let required = auth
        .sign_in_required(&request("My Notes", session))
        .expect("a sign-in for the person");
    assert_eq!(required.provider, "mcp_oauth_notes");
    assert_eq!(
        required.subject,
        Some(everruns_contracts::ConnectionRequiredSubject::User)
    );
    assert_eq!(required.setup_url, None);
    // A server with no login of anyone's asks nobody.
    assert!(auth.sign_in_required(&request("plain", session)).is_none());
}

/// The agent's own login is its managers' to sign in again, named by its
/// connection.
#[test]
fn an_agent_acting_server_asks_the_agents_managers() {
    let directory = Arc::new(Directory::default());
    let auth = executor(&directory, Arc::new(TokenEndpoint::default())).for_agent(crm(GRANT));
    let required = auth
        .sign_in_required(&request("crm", SessionId::new()))
        .expect("a sign-in for the agent");
    assert_eq!(required.provider, GRANT);
    assert_eq!(
        required.subject,
        Some(everruns_contracts::ConnectionRequiredSubject::Agent)
    );
    assert_eq!(required.setup_url, None);
}

#[tokio::test]
async fn a_sessions_org_fills_its_agents_header_placeholders() {
    let directory = Arc::new(Directory::default());
    directory.put(
        &mcp_binding_secret("MCP_DOCS_AUTHORIZATION"),
        1,
        b"Bearer docs-key",
    );
    let session = SessionId::new();
    directory.sessions.lock().insert(session, ORG.into());
    let mcp = executor(&directory, Arc::new(TokenEndpoint::default()));
    let mut bindings = Bindings::default();
    bindings.headers.insert(
        "docs".into(),
        vec![
            ("Authorization".into(), "MCP_DOCS_AUTHORIZATION".into()),
            ("X-Api-Key".into(), "NOT_SET".into()),
        ],
    );
    let auth = mcp.for_agent(bindings);
    let credential = auth
        .authorization(&request("docs", session))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(credential.authorization.as_deref(), Some("Bearer docs-key"));
    // No secret behind it: sent as written, as the platform's workers do.
    assert_eq!(credential.headers["X-Api-Key"], "${NOT_SET}");
    // Another org's session, or no session, gets nothing.
    let stranger = SessionId::new();
    let none = auth
        .authorization(&request("docs", stranger))
        .await
        .unwrap();
    assert!(none.is_none());
    let mut anonymous = request("docs", session);
    anonymous.session_id = None;
    assert!(auth.authorization(&anonymous).await.unwrap().is_none());
}

#[tokio::test]
async fn one_executor_refreshes_an_expired_grant_and_every_executor_uses_it() {
    let directory = Arc::new(Directory::default());
    directory.connect(GRANT);
    directory.put(GRANT, 1, &expired_tokens());
    let session = SessionId::new();
    directory.sessions.lock().insert(session, ORG.into());
    let endpoint = Arc::new(TokenEndpoint::default());
    let executors: Vec<Arc<OrgMcp>> = (0..4)
        .map(|_| executor(&directory, endpoint.clone()))
        .collect();
    let calls = executors.iter().map(|mcp| {
        let auth = mcp.for_agent(crm(GRANT));
        async move { auth.authorization(&request("crm", session)).await }
    });
    let credentials = futures::future::join_all(calls).await;
    for credential in credentials {
        assert_eq!(
            credential.unwrap().unwrap().authorization.as_deref(),
            Some("Bearer access-1")
        );
    }
    assert_eq!(endpoint.refreshes.load(Ordering::SeqCst), 1, "one refresh");
    let (revision, plain) = directory.opened(GRANT);
    assert_eq!(revision, 2);
    let stored: TokenSet = serde_json::from_slice(&plain).unwrap();
    assert_eq!(stored.refresh_token.as_deref(), Some("refresh-1"));
    assert_eq!(stored.token_endpoint.as_deref(), Some(TOKEN_URL));
    let state = directory.state.lock();
    assert!(matches!(
        state.1.records.back().map(|r| &r.record),
        Some(crate::dp::Record::SecretRefreshed { revision: 2, .. })
    ));
    assert_eq!(executors[0].refreshes.get(&[("outcome", "stored")]), 1);
}

#[tokio::test]
async fn a_fresh_grant_is_used_without_a_refresh_and_a_missing_one_gives_nothing() {
    let directory = Arc::new(Directory::default());
    directory.connect(GRANT);
    let mut fresh: serde_json::Value = serde_json::from_slice(&expired_tokens()).unwrap();
    fresh["expires_at"] =
        serde_json::json!((chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339());
    directory.put(GRANT, 1, &serde_json::to_vec(&fresh).unwrap());
    let session = SessionId::new();
    directory.sessions.lock().insert(session, ORG.into());
    let endpoint = Arc::new(TokenEndpoint::default());
    let mcp = executor(&directory, endpoint.clone());
    let credential = mcp
        .for_agent(crm(GRANT))
        .authorization(&request("crm", session))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(credential.authorization.as_deref(), Some("Bearer access-0"));
    assert_eq!(endpoint.refreshes.load(Ordering::SeqCst), 0);
    let missing = mcp
        .for_agent(crm("mcp_oauth:other"))
        .authorization(&request("crm", session))
        .await
        .unwrap();
    assert!(missing.is_none());
}

#[tokio::test]
async fn an_injected_capabilitys_server_gets_a_session_token_naming_the_session_and_its_org() {
    use everruns_core::mcp::session_token::SessionTokenVerifier;
    const URL: &str = "https://cp.example/api/v1/injected/knowledge_base/mcp";
    const CAP: &str = "injected:knowledge_base";
    use everruns_contracts::runtime::capabilities::injected::SESSION_TOKEN_AUDIENCE as AUDIENCE;
    let directory = Arc::new(Directory::default());
    let session = SessionId::new();
    directory.sessions.lock().insert(session, ORG.into());
    let mcp = executor(&directory, Arc::new(TokenEndpoint::default()));
    let auth = mcp.provider_for_agent(Bindings::default());
    let call = |session: Option<SessionId>| McpAuthRequest {
        server_url: Some(URL),
        server_name: "knowledge_base",
        auth_mode: McpServerAuthMode::SessionToken,
        oauth_provider_id: None,
        session_id: session.map(|s| s.uuid()),
    };

    let credential = auth
        .authorization(&call(Some(session)))
        .await
        .unwrap()
        .unwrap();
    let token = credential
        .authorization
        .as_deref()
        .and_then(|v| v.strip_prefix("Bearer "))
        .expect("a bearer token");
    // What the control plane derives from the same data plane key.
    let signer = SessionTokenSigner::from_pkcs8(
        everruns_contracts::dataplane_seal::SESSION_TOKEN_ISSUER,
        &everruns_contracts::dataplane_seal::session_token_pkcs8(&KEY),
    )
    .unwrap();
    let verifier =
        SessionTokenVerifier::from_jwks(&signer.jwks(), vec![signer.issuer().into()]).unwrap();
    let claims = verifier.verify(token, AUDIENCE, CAP).unwrap();
    assert_eq!(claims.sub, session.uuid().to_string());
    assert_eq!(claims.grp.as_deref(), Some(ORG));
    assert_eq!(claims.labels.get("team").map(String::as_str), Some("blue"));
    assert_eq!(claims.act, None, "no person opened the turn");
    // The person who opened the turn, as the session's record has it.
    directory.senders.lock().insert(session, "usr_1".into());
    let credential = auth
        .authorization(&call(Some(session)))
        .await
        .unwrap()
        .unwrap();
    let acted = credential.authorization.unwrap();
    let acted = verifier
        .verify(acted.strip_prefix("Bearer ").unwrap(), AUDIENCE, CAP)
        .unwrap();
    assert_eq!(acted.act.map(|a| a.sub).as_deref(), Some("usr_1"));
    // For the control plane, not the server's address; and not for
    // another capability.
    assert!(verifier.verify(token, URL, CAP).is_err());
    assert!(verifier.verify(token, AUDIENCE, "injected:poppy").is_err());

    // A session not running here, or no session: refused, never unsigned.
    assert!(
        auth.authorization(&call(Some(SessionId::new())))
            .await
            .is_err()
    );
    assert!(auth.authorization(&call(None)).await.is_err());

    // Every other server still gets the agent's own credentials.
    let mut other = call(Some(session));
    other.auth_mode = McpServerAuthMode::None;
    other.server_name = "docs";
    assert!(auth.authorization(&other).await.unwrap().is_none());
}
