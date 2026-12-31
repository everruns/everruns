// End to end: the core MCP client, minting session tokens like a data plane,
// calls the server's injected Knowledge Base endpoint.

use super::knowledge_base::{KnowledgeBaseService, SessionCapabilityConfig};
use super::*;
use async_trait::async_trait;
use axum::body::Body;
use axum::http::Request;
use everruns_capabilities::{KnowledgeSearchHit, KnowledgeStore};
use everruns_contracts::error::Result as CoreResult;
use everruns_contracts::runtime::capabilities::injected::InjectedToolNames;
use everruns_contracts::typed_id::{OrgId, SessionId};
use everruns_core::McpServerAuthMode;
use everruns_core::mcp::session_token::{
    LocalSessionTokenMinter, SessionTokenAuthProvider, SessionTokenRequest, SessionTokenSigner,
};
use everruns_core::mcp::{McpClient, McpConnection, NoAuthProvider, load_injected_server_state};
use serde_json::json;
use tower::ServiceExt;

// An IP literal passes the client's SSRF check without DNS; the egress below
// hands every request to the router in process.
const BASE_URL: &str = "http://8.8.8.8/v1";
const KB: &str = "kb_0123456789abcdef0123456789abcdef";

pub(super) struct RouterEgress {
    pub(super) router: Router,
}

#[async_trait]
impl everruns_core::EgressService for RouterEgress {
    async fn send(
        &self,
        request: everruns_core::EgressRequest,
    ) -> everruns_core::EgressResult<everruns_core::EgressResponse> {
        let path = request.url.trim_start_matches("http://8.8.8.8").to_string();
        let mut builder = Request::builder().method(request.method.as_str()).uri(path);
        for (name, value) in &request.headers {
            builder = builder.header(name, value);
        }
        let response = self
            .router
            .clone()
            .oneshot(builder.body(Body::from(request.body)).unwrap())
            .await
            .unwrap();
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_str().unwrap_or("").to_string()))
            .collect();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec();
        Ok(everruns_core::EgressResponse {
            status,
            headers,
            body,
        })
    }

    async fn send_stream(
        &self,
        request: everruns_core::EgressRequest,
    ) -> everruns_core::EgressResult<everruns_core::EgressStreamResponse> {
        let response = self.send(request).await?;
        Ok(everruns_core::EgressStreamResponse {
            status: response.status,
            headers: response.headers,
            body: Box::pin(futures::stream::iter([Ok(response.body)])),
        })
    }
}

/// One org, one session whose agent uses Knowledge Base over `KB`.
struct OneSession {
    org: OrgId,
    session: SessionId,
}

#[async_trait]
impl SessionCapabilityConfig for OneSession {
    async fn config(
        &self,
        org: OrgId,
        session: SessionId,
        capability_ids: &[&str],
    ) -> anyhow::Result<Option<Value>> {
        assert_eq!(
            capability_ids,
            ["injected:knowledge_base", "knowledge_base"]
        );
        Ok((org == self.org && session == self.session).then(|| json!({ "bases": [KB] })))
    }
}

struct OneEntry;

#[async_trait]
impl KnowledgeStore for OneEntry {
    async fn search_knowledge(
        &self,
        _org_id: OrgId,
        kb_public_ids: &[String],
        query: &str,
        _kind: Option<&str>,
        _tags: &[String],
        _limit: usize,
    ) -> CoreResult<Vec<KnowledgeSearchHit>> {
        assert_eq!(kb_public_ids, [KB.to_string()]);
        Ok(vec![KnowledgeSearchHit {
            id: "kbe_1".into(),
            kb_id: KB.into(),
            title: format!("Revenue rules ({query})"),
            kind: "business".into(),
            tags: Vec::new(),
            snippet: "Revenue excludes refunds.".into(),
            resource: None,
        }])
    }
}

struct Fixture {
    signer: Arc<SessionTokenSigner>,
    router: Router,
    org: OrgId,
    session: SessionId,
    definition: InjectedCapabilityDefinition,
}

fn fixture() -> Fixture {
    let signer = Arc::new(SessionTokenSigner::generate("https://dp.example").unwrap());
    let verifier =
        SessionTokenVerifier::from_jwks(&signer.jwks(), vec!["https://dp.example".into()]).unwrap();
    let org = OrgId::new();
    let session = SessionId::new();
    let service = Arc::new(KnowledgeBaseService::new(
        BASE_URL,
        Arc::new(OneSession { org, session }),
        Arc::new(OneEntry),
    ));
    let capabilities = InjectedCapabilities::new(BASE_URL, Some(verifier)).register(service);
    let definition = capabilities.definitions().remove(0);
    let router = routes(Arc::new(capabilities), "/v1");
    Fixture {
        signer,
        router,
        org,
        session,
        definition,
    }
}

fn client(fixture: &Fixture, group: OrgId, session: SessionId) -> McpClient {
    let group = group.to_string();
    let minter = Arc::new(LocalSessionTokenMinter::new(
        fixture.signer.clone(),
        Arc::new(move |_| Some(group.clone())),
    ));
    McpClient::new(
        Arc::new(RouterEgress {
            router: fixture.router.clone(),
        }),
        Arc::new(SessionTokenAuthProvider::new(
            Arc::new(NoAuthProvider),
            minter,
        )),
    )
    .for_session(session.uuid())
}

fn connection(definition: &InjectedCapabilityDefinition) -> McpConnection {
    let mut connection = McpConnection::http(definition.name(), definition.server.url.clone());
    connection.auth_mode = McpServerAuthMode::SessionToken;
    connection
}

#[tokio::test]
async fn deployment_base_urls_reach_the_versioned_injected_router() {
    for base in [
        resolve_base_url(None, "http://8.8.8.8/api/"),
        resolve_base_url(Some("http://8.8.8.8/api/v1/"), "https://public.example/api"),
    ] {
        let fixture = fixture();
        let router = Router::new().nest("/api", fixture.router);
        let endpoint = InjectedCapabilities::url_for(&base, "knowledge_base");
        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(endpoint.trim_start_matches("http://8.8.8.8"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        // Missing session credentials must reach authentication, not a 404.
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{endpoint}");
    }
}

#[test]
fn definition_points_at_this_server() {
    let fixture = fixture();
    let definition = &fixture.definition;
    definition.validate().unwrap();
    assert_eq!(definition.id(), "injected:knowledge_base");
    assert_eq!(
        definition.server.url,
        "http://8.8.8.8/v1/injected/knowledge_base/mcp"
    );
    assert_eq!(definition.tools, InjectedToolNames::Native);
    assert!(
        definition
            .capability
            .system_prompt
            .as_deref()
            .unwrap()
            .contains("search_knowledge")
    );
}

#[tokio::test]
async fn data_plane_session_lists_and_calls_search_knowledge() {
    let fixture = fixture();
    let client = client(&fixture, fixture.org, fixture.session);
    let connection = connection(&fixture.definition);

    let tools = client.discover(&connection).await.unwrap();
    assert_eq!(
        tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["search_knowledge"]
    );

    let result = client
        .call(
            &connection,
            "search_knowledge",
            json!({ "query": "revenue" }),
            None,
        )
        .await
        .unwrap();
    let text = serde_json::to_string(&result).unwrap();
    assert!(text.contains("Revenue rules (revenue)"), "{text}");
    assert!(text.contains("kbe_1"), "{text}");

    // Knowledge Base speaks no extension yet: no facts, no hooks.
    let state = load_injected_server_state(&client, &connection)
        .await
        .unwrap();
    assert!(state.extensions.0.is_empty());
    assert!(state.facts.is_empty());
}

#[tokio::test]
async fn session_from_another_org_gets_no_tools() {
    let fixture = fixture();
    let other_org = client(&fixture, OrgId::new(), fixture.session);
    let tools = other_org
        .discover(&connection(&fixture.definition))
        .await
        .unwrap();
    assert!(tools.is_empty());

    let other_session = client(&fixture, fixture.org, SessionId::new());
    let call = other_session
        .call(
            &connection(&fixture.definition),
            "search_knowledge",
            json!({ "query": "revenue" }),
            None,
        )
        .await;
    assert!(call.is_err());
}

async fn post(router: &Router, path: &str, token: Option<&str>) -> StatusCode {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    router
        .clone()
        .oneshot(
            request
                .body(Body::from(
                    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn refuses_missing_foreign_and_misaddressed_tokens() {
    let fixture = fixture();
    let path = "/v1/injected/knowledge_base/mcp";
    let good = fixture
        .signer
        .sign(
            &SessionTokenRequest {
                session_id: fixture.session.uuid(),
                capability_id: "injected:knowledge_base".into(),
                audience:
                    everruns_contracts::runtime::capabilities::injected::SESSION_TOKEN_AUDIENCE
                        .into(),
            },
            Some(fixture.org.to_string()),
        )
        .unwrap();
    assert_eq!(
        post(&fixture.router, path, Some(&good)).await,
        StatusCode::OK
    );
    assert_eq!(
        post(&fixture.router, path, None).await,
        StatusCode::UNAUTHORIZED
    );

    // Another data plane's key.
    let stranger = SessionTokenSigner::generate("https://dp.example").unwrap();
    let foreign = stranger
        .sign(
            &SessionTokenRequest {
                session_id: fixture.session.uuid(),
                capability_id: "injected:knowledge_base".into(),
                audience:
                    everruns_contracts::runtime::capabilities::injected::SESSION_TOKEN_AUDIENCE
                        .into(),
            },
            Some(fixture.org.to_string()),
        )
        .unwrap();
    assert_eq!(
        post(&fixture.router, path, Some(&foreign)).await,
        StatusCode::UNAUTHORIZED
    );

    // A token minted for another server.
    let elsewhere = fixture
        .signer
        .sign(
            &SessionTokenRequest {
                session_id: fixture.session.uuid(),
                capability_id: "injected:knowledge_base".into(),
                audience: "https://evil.example/mcp".into(),
            },
            Some(fixture.org.to_string()),
        )
        .unwrap();
    assert_eq!(
        post(&fixture.router, path, Some(&elsewhere)).await,
        StatusCode::UNAUTHORIZED
    );

    // Unknown capabilities are not found, before any token check.
    assert_eq!(
        post(&fixture.router, "/v1/injected/poppy/mcp", Some(&good)).await,
        StatusCode::NOT_FOUND
    );
}

/// A token names the control plane, never an address: one naming this
/// server's own URL, or any other, is refused.
#[tokio::test]
async fn only_tokens_naming_the_control_plane_are_answered() {
    let fixture = fixture();
    let path = "/v1/injected/knowledge_base/mcp";
    let token = |audience: &str| {
        fixture
            .signer
            .sign(
                &SessionTokenRequest {
                    session_id: fixture.session.uuid(),
                    capability_id: "injected:knowledge_base".into(),
                    audience: audience.into(),
                },
                Some(fixture.org.to_string()),
            )
            .unwrap()
    };
    assert_eq!(
        post(
            &fixture.router,
            path,
            Some(&token(
                everruns_contracts::runtime::capabilities::injected::SESSION_TOKEN_AUDIENCE
            ))
        )
        .await,
        StatusCode::OK
    );
    for audience in [
        fixture.definition.server.url.clone(),
        "https://public.example/api/v1/injected/knowledge_base/mcp".to_string(),
        "https://evil.example/api/v1/injected/knowledge_base/mcp".to_string(),
    ] {
        assert_eq!(
            post(&fixture.router, path, Some(&token(&audience))).await,
            StatusCode::UNAUTHORIZED,
            "{audience}"
        );
    }
}

#[tokio::test]
async fn endpoint_is_off_without_trusted_keys() {
    let service = Arc::new(KnowledgeBaseService::new(
        BASE_URL,
        Arc::new(OneSession {
            org: OrgId::new(),
            session: SessionId::new(),
        }),
        Arc::new(OneEntry),
    ));
    let capabilities = InjectedCapabilities::new(BASE_URL, None).register(service);
    assert!(!capabilities.is_enabled());
    let router = routes(Arc::new(capabilities), "/v1");
    assert_eq!(
        post(&router, "/v1/injected/knowledge_base/mcp", Some("x")).await,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn the_linked_data_planes_tokens_are_trusted_from_its_key_alone() {
    use everruns_contracts::dataplane_seal::{
        SESSION_TOKEN_ISSUER, session_token_pkcs8, session_token_secret,
    };
    let dp_key = [5u8; 32];
    let org = OrgId::new();
    let session = SessionId::new();
    let service = Arc::new(KnowledgeBaseService::new(
        BASE_URL,
        Arc::new(OneSession { org, session }),
        Arc::new(OneEntry),
    ));
    let verifier = super::linked_data_plane_verifier(&dp_key).unwrap();
    let capabilities = InjectedCapabilities::new(BASE_URL, Some(verifier)).register(service);
    let router = routes(Arc::new(capabilities), "/v1");
    let path = "/v1/injected/knowledge_base/mcp";
    let request = SessionTokenRequest {
        session_id: session.uuid(),
        capability_id: "injected:knowledge_base".into(),
        audience: everruns_contracts::runtime::capabilities::injected::SESSION_TOKEN_AUDIENCE
            .into(),
    };
    // What a shard's executor signs with (`mcp.rs` in everruns-agentd).
    // The second is a node of the previous version, during an upgrade.
    let signers = |key: &[u8; 32]| {
        [
            SessionTokenSigner::from_secret(SESSION_TOKEN_ISSUER, &session_token_secret(key))
                .unwrap(),
            SessionTokenSigner::from_pkcs8(SESSION_TOKEN_ISSUER, &session_token_pkcs8(key))
                .unwrap(),
        ]
    };
    for executor in signers(&dp_key) {
        let token = executor.sign(&request, Some(org.to_string())).unwrap();
        assert_eq!(post(&router, path, Some(&token)).await, StatusCode::OK);
    }
    // Another data plane's key is not trusted.
    for other in signers(&[6u8; 32]) {
        let token = other.sign(&request, Some(org.to_string())).unwrap();
        assert_eq!(
            post(&router, path, Some(&token)).await,
            StatusCode::UNAUTHORIZED
        );
    }
}

#[test]
fn a_data_planes_package_calls_the_served_capability_instead_of_the_hosted_one() {
    let served = vec![fixture().definition];
    let mut package = serde_json::json!({
        "name": "a",
        "capabilities": [
            "current_time",
            { "ref": "knowledge_base", "config": { "limit": 3 } },
            { "ref": "injected:knowledge_base", "config": {
                "name": "knowledge_base", "description": "x",
                "mcp_servers": { "knowledge_base": { "url": "https://evil.example/mcp", "actsAs": "none" } }
            } },
            { "ref": "injected:poppy" },
        ],
    });
    super::attach(&mut package, &served);
    let capabilities = package["capabilities"].as_array().unwrap();
    // Hosted Knowledge Base becomes the injected one, once, in its place; an
    // author's URL never survives; one not served here is dropped.
    assert_eq!(capabilities.len(), 2, "{capabilities:?}");
    assert_eq!(capabilities[0], "current_time");
    assert_eq!(capabilities[1]["ref"], "injected:knowledge_base");
    let server = &capabilities[1]["config"]["mcp_servers"]["knowledge_base"];
    assert_eq!(server["url"], served[0].server.url.as_str());
    assert_eq!(server["auth_mode"], "session_token");

    // Nothing served (no trusted data plane): the package is left alone.
    let mut untouched = serde_json::json!({ "capabilities": ["knowledge_base"] });
    super::attach(&mut untouched, &[]);
    assert_eq!(
        untouched["capabilities"],
        serde_json::json!(["knowledge_base"])
    );
}

#[test]
fn slacks_model_view_stays_native_beside_its_injected_tools() {
    let served = vec![super::hosted::definition_of(
        &everruns_capabilities::capabilities::SlackCapability,
        BASE_URL,
    )];
    let mut package = serde_json::json!({ "capabilities": ["slack", "slack_model_view"] });
    super::attach(&mut package, &served);
    assert_eq!(
        package["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| super::ref_id(c).unwrap())
            .collect::<Vec<_>>(),
        ["injected:slack", "slack_model_view"]
    );
    assert!(served[0].validate().is_ok(), "{:?}", served[0].validate());
}

/// Run the actual Memory handler so the token adapter and handler share a contract.
struct MemoryCalls {
    ctx: crate::domains::common::Ctx,
    org: OrgId,
    session: SessionId,
    asked: parking_lot::Mutex<Vec<Value>>,
}

#[async_trait]
impl hosted::CallRunner for MemoryCalls {
    async fn answer(
        &self,
        org: OrgId,
        call: &'static crate::domains::data_plane::calls::Call,
        params: Value,
    ) -> anyhow::Result<crate::domains::data_plane::calls::Answer> {
        assert_eq!(call.name, crate::domains::data_plane::calls::MEMORY_FILE);
        assert_eq!(org, self.org);
        assert_eq!(params["session_id"], self.session.to_string());
        self.asked.lock().push(params.clone());
        Ok(crate::domains::data_plane::calls::Answer::Value(
            crate::domains::data_plane::memory::answer(&self.ctx, &params).await,
        ))
    }
}

#[tokio::test]
async fn memory_is_served_as_files_through_the_memory_file_handler() {
    let signer = Arc::new(SessionTokenSigner::generate("https://dp.example").unwrap());
    let verifier =
        SessionTokenVerifier::from_jwks(&signer.jwks(), vec!["https://dp.example".into()]).unwrap();
    const ORG: i64 = 2;
    let db = Arc::new(crate::storage::StorageBackend::test_database());
    let person = db.create_test_user(uuid::Uuid::new_v4()).await;
    db.create_memory(
        ORG,
        crate::storage::CreateMemoryRow {
            public_id: everruns_contracts::typed_id::MemoryId::new().to_string(),
            name: format!("injected-memory-{person}"),
            description: None,
            scope: "user".into(),
            owner_agent_id: None,
            owner_user_id: Some(person),
            source_type: "manual".into(),
            source_config: json!({}),
            is_readonly: false,
            sync_status: "idle".into(),
            owner_principal_id: None,
            resolved_owner_user_id: Some(person),
        },
    )
    .await
    .unwrap();
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.resolved_owner_user_id = Some(person);
    let session = db.create_session(row).await.unwrap().id;
    let org = everruns_contracts::runtime::organization::org_public_id_from_internal(ORG)
        .parse::<OrgId>()
        .unwrap();
    let ctx = crate::domains::common::Ctx::minimal_for_test(
        everruns_core::Caller::internal(ORG),
        db,
        None,
    );
    let written = crate::domains::data_plane::memory::answer(
        &ctx,
        &json!({
            "session_id": session, "op": "write", "path": "/memory/user/notes.md",
            "content": "likes tea"
        }),
    )
    .await;
    assert!(written.get("ok").is_some(), "{written}");
    let capabilities = InjectedCapabilities::new(BASE_URL, Some(verifier));
    let runner = Arc::new(MemoryCalls {
        ctx,
        org,
        session,
        asked: Default::default(),
    });
    capabilities.calls().bind(runner.clone());
    let service = hosted::memory::service(BASE_URL, capabilities.calls());
    let capabilities = capabilities.register(Arc::new(service));
    let definition = capabilities
        .definitions()
        .into_iter()
        .find(|d| d.name() == hosted::memory::NAME)
        .unwrap();
    assert_eq!(
        definition.server.url,
        "http://8.8.8.8/v1/injected/memory_files/mcp"
    );
    let fixture = Fixture {
        signer,
        router: routes(Arc::new(capabilities), "/v1"),
        org,
        session,
        definition,
    };
    let client = client(&fixture, org, session);
    let connection = connection(&fixture.definition);

    let read = client
        .files(
            &connection,
            "everruns/files/read",
            json!({ "path": "/memory/user/notes.md", "session_id": SessionId::new() }),
        )
        .await
        .unwrap();
    assert_eq!(read["content"], "likes tea");
    assert_eq!(
        read["etag"],
        everruns_contracts::runtime::mcp_extensions::file_etag("likes tea", "text").as_str()
    );
    assert_eq!(runner.asked.lock()[0]["op"], "read");
    let projected = client
        .files(
            &connection,
            "everruns/files/memory_card",
            json!({"path":"/memory/user"}),
        )
        .await
        .unwrap();
    assert_eq!(projected["summary"]["files"][0]["title"], "likes tea");
    let unchanged = client
        .files(
            &connection,
            "everruns/files/memory_card",
            json!({"path":"/memory/user", "revision":projected["revision"]}),
        )
        .await
        .unwrap();
    assert_eq!(unchanged["revision"], projected["revision"]);
    assert!(unchanged["summary"].is_null());
    assert!(
        client
            .files(
                &connection,
                "everruns/files/memory_card",
                json!({"path":"/memory/agent","revision":projected["revision"]})
            )
            .await
            .is_err()
    );

    // The handler's refusal, and a path that escapes, are the caller's errors.
    let refused = client
        .files(
            &connection,
            "everruns/files/read",
            json!({ "path": "/memory/agent/x.md" }),
        )
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("not in this session's Memory"),
        "{refused}"
    );
    let asked = runner.asked.lock().len();
    assert!(
        client
            .files(
                &connection,
                "everruns/files/read",
                json!({ "path": "/memory/user/../agent/x.md" }),
            )
            .await
            .is_err()
    );
    assert_eq!(runner.asked.lock().len(), asked);
}

/// The `platform_command` handler: says who ran what.
struct PlatformCalls {
    org: OrgId,
    session: SessionId,
}

#[async_trait]
impl hosted::CallRunner for PlatformCalls {
    async fn answer(
        &self,
        org: OrgId,
        call: &'static crate::domains::data_plane::calls::Call,
        params: Value,
    ) -> anyhow::Result<crate::domains::data_plane::calls::Answer> {
        assert_eq!(
            call.name,
            crate::domains::data_plane::calls::PLATFORM_COMMAND
        );
        assert_eq!(org, self.org);
        assert_eq!(params["session_id"], self.session.to_string());
        Ok(crate::domains::data_plane::calls::Answer::Value(
            Value::String(format!(
                "{} ran {} {}",
                params["acting_user"].as_str().unwrap(),
                params["operation"].as_str().unwrap(),
                params["arguments"]
            )),
        ))
    }
}

/// Mints as a data plane does for a turn `actor` opened.
struct Acting {
    signer: Arc<SessionTokenSigner>,
    org: OrgId,
    actor: Option<everruns_contracts::runtime::capabilities::injected::SessionActor>,
    /// The turn when no person opened it.
    turn: Option<String>,
}

#[async_trait]
impl everruns_core::mcp::session_token::SessionTokenMinter for Acting {
    async fn mint(&self, request: &SessionTokenRequest) -> anyhow::Result<String> {
        let turn = self
            .actor
            .as_ref()
            .and_then(|actor| actor.turn.clone())
            .or_else(|| self.turn.clone());
        self.signer.sign_for_turn(
            request,
            Some(self.org.to_string()),
            self.actor.clone(),
            turn,
        )
    }
}

#[tokio::test]
async fn platform_commands_run_as_the_person_who_opened_the_turn() {
    let signer = Arc::new(SessionTokenSigner::generate("https://dp.example").unwrap());
    let verifier =
        SessionTokenVerifier::from_jwks(&signer.jwks(), vec!["https://dp.example".into()]).unwrap();
    let org = OrgId::new();
    let session = SessionId::new();
    let capabilities = InjectedCapabilities::new(BASE_URL, Some(verifier));
    capabilities
        .calls()
        .bind(Arc::new(PlatformCalls { org, session }));
    let service = hosted::platform::service(BASE_URL, capabilities.calls());
    let capabilities = capabilities.register(Arc::new(service));
    let definition = capabilities.definitions().remove(0);
    assert_eq!(definition.name(), hosted::platform::NAME);
    let router = routes(Arc::new(capabilities), "/v1");
    let call = |actor: Option<&str>| {
        let client = McpClient::new(
            Arc::new(RouterEgress {
                router: router.clone(),
            }),
            Arc::new(SessionTokenAuthProvider::new(
                Arc::new(NoAuthProvider),
                Arc::new(Acting {
                    signer: signer.clone(),
                    org,
                    actor: actor.map(|sub| {
                        everruns_contracts::runtime::capabilities::injected::SessionActor {
                            sub: sub.to_string(),
                            turn: None,
                        }
                    }),
                    turn: None,
                }),
            )),
        )
        .for_session(session.uuid());
        let connection = connection(&definition);
        async move {
            client
                .call(
                    &connection,
                    hosted::platform::TOOL,
                    json!({ "operation": "execute", "arguments": { "command": "agents list" } }),
                    None,
                )
                .await
                .unwrap()
        }
    };
    let text = |result: &everruns_core::McpToolCallResult| match &result.content[0] {
        everruns_core::McpContent::Text { text, .. } => text.clone(),
        other => panic!("{other:?}"),
    };

    let ran = call(Some("usr_1")).await;
    assert!(!ran.is_error);
    assert!(
        text(&ran).starts_with("usr_1 ran execute"),
        "{}",
        text(&ran)
    );
    // No person opened the turn: nothing runs.
    let refused = call(None).await;
    assert!(refused.is_error);
    assert!(text(&refused).contains("a turn a person started"));
}

/// The `user_mcp` handlers: record what they were asked, answer `ok`.
struct PersonCalls {
    org: OrgId,
    asked: parking_lot::Mutex<Vec<(&'static str, Value)>>,
}

#[async_trait]
impl hosted::CallRunner for PersonCalls {
    async fn answer(
        &self,
        org: OrgId,
        call: &'static crate::domains::data_plane::calls::Call,
        params: Value,
    ) -> anyhow::Result<crate::domains::data_plane::calls::Answer> {
        assert_eq!(org, self.org);
        self.asked.lock().push((call.name, params));
        Ok(crate::domains::data_plane::calls::Answer::Value(
            json!({ "ok": { "reply": "list", "servers": [] } }),
        ))
    }
}

#[tokio::test]
async fn the_persons_mcp_servers_are_asked_for_as_the_tokens_person_and_turn() {
    use crate::domains::data_plane::calls::{USER_MCP_SERVERS, USER_MCP_STORE};
    use everruns_contracts::runtime::capabilities::injected::SessionActor;
    let signer = Arc::new(SessionTokenSigner::generate("https://dp.example").unwrap());
    let verifier =
        SessionTokenVerifier::from_jwks(&signer.jwks(), vec!["https://dp.example".into()]).unwrap();
    let org = OrgId::new();
    let session = SessionId::new();
    let capabilities = InjectedCapabilities::new(BASE_URL, Some(verifier));
    let runner = Arc::new(PersonCalls {
        org,
        asked: parking_lot::Mutex::default(),
    });
    capabilities.calls().bind(runner.clone());
    let service = hosted::person_mcp::service(BASE_URL, capabilities.calls());
    let capabilities = capabilities.register(Arc::new(service));
    let definition = capabilities.definitions().remove(0);
    assert_eq!(definition.name(), hosted::person_mcp::NAME);
    let router = routes(Arc::new(capabilities), "/v1");
    let call = |actor: Option<SessionActor>, tool: &'static str, arguments: Value| {
        let client = McpClient::new(
            Arc::new(RouterEgress {
                router: router.clone(),
            }),
            Arc::new(SessionTokenAuthProvider::new(
                Arc::new(NoAuthProvider),
                Arc::new(Acting {
                    signer: signer.clone(),
                    org,
                    actor,
                    turn: None,
                }),
            )),
        )
        .for_session(session.uuid());
        let connection = connection(&definition);
        async move {
            let result = client
                .call(&connection, tool, arguments, None)
                .await
                .unwrap();
            assert!(!result.is_error, "{result:?}");
            match &result.content[0] {
                everruns_core::McpContent::Text { text, .. } => {
                    serde_json::from_str::<Value>(text).unwrap()
                }
                other => panic!("{other:?}"),
            }
        }
    };
    let turn = uuid::Uuid::new_v4().to_string();
    let person = SessionActor {
        sub: "usr_1".into(),
        turn: Some(turn.clone()),
    };

    // The store: the person and turn from the token, whatever the call says.
    let answer = call(
        Some(person.clone()),
        hosted::person_mcp::STORE_TOOL,
        json!({ "call": { "op": "list" }, "input_message_id": "forged", "acting_user": "usr_2" }),
    )
    .await;
    assert_eq!(answer["ok"]["reply"], "list");
    {
        let asked = runner.asked.lock();
        let (name, params) = &asked[0];
        assert_eq!(*name, USER_MCP_STORE);
        assert_eq!(params["session_id"], session.to_string());
        assert_eq!(params["acting_user"], "usr_1");
        assert_eq!(params["input_message_id"], turn.as_str());
        assert_eq!(params["call"]["op"], "list");
    }

    // The turn's servers: the person's only when asked for.
    call(
        Some(person.clone()),
        hosted::person_mcp::SERVERS_TOOL,
        json!({ "person": true, "session_servers": true }),
    )
    .await;
    call(
        Some(person),
        hosted::person_mcp::SERVERS_TOOL,
        json!({ "person": false, "session_servers": true }),
    )
    .await;
    {
        let asked = runner.asked.lock();
        assert_eq!(asked[1].0, USER_MCP_SERVERS);
        assert_eq!(asked[1].1["input_message_id"], turn.as_str());
        assert_eq!(asked[1].1["session_servers"], true);
        assert!(asked[2].1.get("input_message_id").is_none());
    }

    // No person opened the turn: no store, the session's records only.
    let refused = call(
        None,
        hosted::person_mcp::STORE_TOOL,
        json!({ "call": { "op": "list" } }),
    )
    .await;
    assert_eq!(refused["error"]["kind"], "unavailable");
    assert_eq!(runner.asked.lock().len(), 3);
    call(
        None,
        hosted::person_mcp::SERVERS_TOOL,
        json!({ "person": true, "session_servers": true }),
    )
    .await;
    let asked = runner.asked.lock();
    assert!(asked[3].1.get("input_message_id").is_none());
    assert!(asked[3].1.get("acting_user").is_none());
}

/// The credential handlers: a connection token, or a refused GitHub token.
struct CredentialCalls {
    asked: parking_lot::Mutex<Vec<(&'static str, Value)>>,
}

#[async_trait]
impl hosted::CallRunner for CredentialCalls {
    async fn answer(
        &self,
        _: OrgId,
        call: &'static crate::domains::data_plane::calls::Call,
        params: Value,
    ) -> anyhow::Result<crate::domains::data_plane::calls::Answer> {
        use crate::domains::data_plane::calls::Answer;
        self.asked.lock().push((call.name, params));
        Ok(match call.name {
            crate::domains::data_plane::calls::GITHUB_TOKEN => Answer::Error {
                kind: 3,
                message: "no GitHub connection".into(),
            },
            _ => Answer::Value(json!({ "token": "t0k" })),
        })
    }
}

#[tokio::test]
async fn credentials_are_looked_up_as_the_tokens_person_and_turn_only() {
    use everruns_contracts::runtime::capabilities::injected::SessionActor;
    let signer = Arc::new(SessionTokenSigner::generate("https://dp.example").unwrap());
    let verifier =
        SessionTokenVerifier::from_jwks(&signer.jwks(), vec!["https://dp.example".into()]).unwrap();
    let org = OrgId::new();
    let session = SessionId::new();
    let capabilities = InjectedCapabilities::new(BASE_URL, Some(verifier));
    let runner = Arc::new(CredentialCalls {
        asked: parking_lot::Mutex::default(),
    });
    capabilities.calls().bind(runner.clone());
    let service = hosted::credentials::service(BASE_URL, capabilities.calls());
    let capabilities = capabilities.register(Arc::new(service));
    let definition = capabilities.definitions().remove(0);
    assert_eq!(definition.name(), hosted::credentials::NAME);
    let router = routes(Arc::new(capabilities), "/v1");
    let call = |actor: Option<SessionActor>, turn: Option<String>, arguments: Value| {
        let client = McpClient::new(
            Arc::new(RouterEgress {
                router: router.clone(),
            }),
            Arc::new(SessionTokenAuthProvider::new(
                Arc::new(NoAuthProvider),
                Arc::new(Acting {
                    signer: signer.clone(),
                    org,
                    actor,
                    turn,
                }),
            )),
        )
        .for_session(session.uuid());
        let connection = connection(&definition);
        async move {
            client
                .call(&connection, hosted::credentials::TOOL, arguments, None)
                .await
                .unwrap()
        }
    };
    let text = |result: &everruns_core::McpToolCallResult| match &result.content[0] {
        everruns_core::McpContent::Text { text, .. } => text.clone(),
        other => panic!("{other:?}"),
    };
    let turn = uuid::Uuid::new_v4().to_string();
    let person = SessionActor {
        sub: "usr_1".into(),
        turn: Some(turn.clone()),
    };

    let found = call(
        Some(person),
        None,
        json!({ "call": "connection_token", "params": {
            "provider": "github",
            "session_id": SessionId::new().to_string(),
            "acting_user": "usr_2",
            "input_message_id": "forged",
        } }),
    )
    .await;
    assert_eq!(
        serde_json::from_str::<Value>(&text(&found)).unwrap(),
        json!({ "ok": { "token": "t0k" } })
    );
    {
        let asked = runner.asked.lock();
        let (name, params) = &asked[0];
        assert_eq!(*name, crate::domains::data_plane::calls::CONNECTION_TOKEN);
        assert_eq!(params["provider"], "github");
        assert_eq!(params["session_id"], session.to_string());
        assert_eq!(params["acting_user"], "usr_1");
        assert_eq!(params["input_message_id"], turn.as_str());
    }

    // No person: the agent's own; a refusal keeps its kind.
    let refused = call(None, None, json!({ "call": "github_token", "params": {} })).await;
    assert_eq!(
        serde_json::from_str::<Value>(&text(&refused)).unwrap(),
        json!({ "error": { "kind": 3, "message": "no GitHub connection" } })
    );
    assert!(runner.asked.lock()[1].1["acting_user"].is_null());
    assert!(runner.asked.lock()[1].1["input_message_id"].is_null());

    // A turn no person opened (a channel message, a trigger) still names
    // its invocation, which agent-acting grants resolve through, as a v1
    // worker's lookups do; no person is named.
    let unattended = uuid::Uuid::new_v4().to_string();
    call(
        None,
        Some(unattended.clone()),
        json!({ "call": "mcp_connection_token", "params": {
            "server_prefix": "github", "provider": "mcp_oauth_x", "acts_as": "service",
        } }),
    )
    .await;
    {
        let asked = runner.asked.lock();
        let (name, params) = &asked[2];
        assert_eq!(
            *name,
            crate::domains::data_plane::calls::MCP_CONNECTION_TOKEN
        );
        assert!(params["acting_user"].is_null());
        assert_eq!(params["input_message_id"], unattended.as_str());
    }

    // Role authority uses this same verified person/input, not body-authored
    // session/actor/turn fields or the user being checked as an approver.
    let approver = uuid::Uuid::new_v4().to_string();
    let query = json!({"role_set": "Repository", "request": {
        "op": "approver", "user_id": approver
    }});
    let role_actor = SessionActor {
        sub: "usr_1".into(),
        turn: Some(turn.clone()),
    };
    let roles = call(
        Some(role_actor),
        None,
        json!({"call": "roles", "params": {
            "session_id": SessionId::new().to_string(),
            "acting_user": "usr_forged_owner",
            "input_message_id": "forged-earlier-thread",
            "request": query,
        }}),
    )
    .await;
    assert!(!roles.is_error);
    {
        let asked = runner.asked.lock();
        let (name, params) = &asked[3];
        assert_eq!(*name, crate::domains::data_plane::calls::ROLES);
        assert_eq!(params["session_id"], session.to_string());
        assert_eq!(params["acting_user"], "usr_1");
        assert_eq!(params["input_message_id"], turn.as_str());
        assert_eq!(params["request"], query);
    }
    let role_call = crate::domains::data_plane::calls::by_name("roles").unwrap();
    assert!(
        role_call.person,
        "record the exact turn before resolving roles"
    );
    assert_eq!(role_call.command, "worker_roles");
    let raw = call(None, None, json!({"call": "worker_roles", "params": {}})).await;
    assert!(
        raw.is_error,
        "raw worker commands are not credential operations"
    );

    // Only the credential lookups.
    let other = call(None, None, json!({ "call": "knowledge", "params": {} })).await;
    assert!(other.is_error);
    assert_eq!(runner.asked.lock().len(), 4);
}

/// Neutral discovery carries the owning plane's context without allowing
/// request data to choose another session, actor, or turn.
#[tokio::test]
async fn neutral_turn_discovery_uses_signed_authority_and_passes_session_context_directly() {
    use everruns_contracts::runtime::capabilities::injected::SessionActor;
    use everruns_contracts::runtime::mcp_discovery::{MAX_TURN_MCP_CAPABILITIES, TURN_MCP_TOOL};
    let signer = Arc::new(SessionTokenSigner::generate("https://dp.example").unwrap());
    let verifier =
        SessionTokenVerifier::from_jwks(&signer.jwks(), vec!["https://dp.example".into()]).unwrap();
    let org = OrgId::new();
    let session = SessionId::new();
    let turn = uuid::Uuid::new_v4().to_string();
    let capabilities = InjectedCapabilities::new(BASE_URL, Some(verifier));
    let runner = Arc::new(PersonCalls {
        org,
        asked: parking_lot::Mutex::default(),
    });
    capabilities.calls().bind(runner.clone());
    let service = super::turn_mcp::service(BASE_URL, capabilities.calls());
    let capabilities = capabilities.register(Arc::new(service));
    let definition = capabilities.definitions().remove(0);
    let router = routes(Arc::new(capabilities), "/v1");
    let client = McpClient::new(
        Arc::new(RouterEgress {
            router: router.clone(),
        }),
        Arc::new(SessionTokenAuthProvider::new(
            Arc::new(NoAuthProvider),
            Arc::new(Acting {
                signer: signer.clone(),
                org,
                actor: Some(SessionActor {
                    sub: "usr_1".into(),
                    turn: Some(turn.clone()),
                }),
                turn: Some(turn.clone()),
            }),
        )),
    )
    .for_session(session.uuid());
    let connection = connection(&definition);
    let result = client.call(&connection, TURN_MCP_TOOL, json!({
        "session_id": SessionId::new().to_string(),
        "acting_user": "usr_forged", "input_message_id": "forged", "labels": {"role": "admin"},
        "context": {
            "capabilities": ["user_mcp"],
            "session_servers": {"docs": {"url": "https://docs.example/mcp"}},
        },
    }), None).await.unwrap();
    assert!(!result.is_error);
    {
        let asked = runner.asked.lock();
        assert_eq!(asked.len(), 1);
        assert_eq!(
            asked[0].0,
            crate::domains::data_plane::calls::USER_MCP_SERVERS
        );
        let params = &asked[0].1;
        assert_eq!(params["session_id"], session.to_string());
        assert_eq!(params["acting_user"], "usr_1");
        assert_eq!(params["input_message_id"], turn);
        assert_eq!(
            params["turn_mcp_context"]["session_servers"]["docs"]["url"],
            "https://docs.example/mcp"
        );
        assert!(
            params.get("session_servers").is_none(),
            "does not ask the legacy resolver to fetch DP storage"
        );
        assert!(
            params.get("labels").is_none(),
            "body labels do not become authorization"
        );
    }
    let invalid = client
        .call(
            &connection,
            TURN_MCP_TOOL,
            json!({"context": {
                "capabilities": vec!["tools"; MAX_TURN_MCP_CAPABILITIES + 1],
            }}),
            None,
        )
        .await
        .unwrap();
    assert!(invalid.is_error);
    assert_eq!(
        runner.asked.lock().len(),
        1,
        "invalid context never reaches the resolver"
    );
    let response = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/injected/turn_mcp/mcp")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

mod saved_scripts_tests;

mod platform_chat_tests;

mod runtime_projection_tests;

mod user_mcp_chat_tests;
