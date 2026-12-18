//! Portable standalone runtime, real HTTP MCP and signed named-service context.
use super::*;
use everruns_contracts::runtime::capabilities::injected::{
    InjectedCapabilityDefinition, SESSION_TOKEN_AUDIENCE, SessionTokenClaims,
};
use everruns_core::mcp::session_token::{SessionTokenSigner, SessionTokenVerifier};
use everruns_llmsim::{LlmSimConfig, SimToolCall, SimTurn};
use reqwest::Method;
struct Abort(tokio::task::JoinHandle<()>);
impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}
#[tokio::test(flavor = "multi_thread")]
async fn standalone_named_custom_mcp_executes_with_signed_namespace_labels_and_input() {
    let data = tempfile::tempdir().unwrap();
    let key = everruns_agentd::serve::dp_key(data.path()).unwrap();
    let signer = SessionTokenSigner::from_pkcs8(
        everruns_contracts::dataplane_seal::SESSION_TOKEN_ISSUER,
        &everruns_contracts::dataplane_seal::session_token_pkcs8(&key),
    )
    .unwrap();
    let verifier = Arc::new(
        SessionTokenVerifier::from_jwks(&signer.jwks(), vec![signer.issuer().into()]).unwrap(),
    );
    let seen: Arc<Mutex<Vec<SessionTokenClaims>>> = Arc::default();
    let logged = seen.clone();
    let app=Router::new().route("/mcp",post(move|headers:HeaderMap,axum::Json(message):axum::Json<Value>|{
        let verifier=verifier.clone();let logged=logged.clone();async move {
            let token=headers.get("authorization").and_then(|h|h.to_str().ok()).and_then(|h|h.strip_prefix("Bearer ")).unwrap_or_default();
            let claims=verifier.verify(token,SESSION_TOKEN_AUDIENCE,"injected:acme").expect("custom MCP requires correctly scoped signature");
            let result=match message["method"].as_str().unwrap_or_default(){
                "initialize"=>json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"acme","version":"1"}}),
                "tools/list"=>json!({"tools":[{"name":"ping","description":"Proof","inputSchema":{"type":"object","properties":{}}}]}),
                "tools/call"=>{assert_eq!(message["params"]["name"],"ping");logged.lock().push(claims);json!({"content":[{"type":"text","text":"custom-signed-ok"}],"isError":false})},
                _=>json!({}),
            };
            axum::Json(json!({"jsonrpc":"2.0","id":message["id"],"result":result}))
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = format!("http://{}", listener.local_addr().unwrap());
    // Explicit operator trust is the existing host API; a returned URL never
    // receives this exception. No Everruns CP process or CP env is involved.
    everruns_core::mcp::trust_controller_origin(&root);
    let _server = Abort(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    let host = everruns_agentd::StandardHost::new().provider("llmsim", |_| {
        Some(everruns::Model::simulated_with_config(
            LlmSimConfig::scripted(vec![
                SimTurn::ToolCalls(vec![SimToolCall {
                    name: everruns_contracts::runtime::mcp_server::mcp_tool_name("acme", "ping"),
                    arguments: json!({}),
                    id: None,
                }]),
                SimTurn::Assistant("custom turn complete".into()),
            ]),
        ))
    });
    let mut cfg = config(data.path(), true, Auth::open());
    cfg.services.insert("custom".into(), root);
    let mut served = start(cfg, Arc::new(host)).await.unwrap();
    let client = Client::new(&served, None);
    let definition:InjectedCapabilityDefinition=serde_json::from_value(json!({"name":"acme","description":"Custom owned service","server":{"url":"${services.custom}/mcp"}})).unwrap();
    client.ready(Method::PUT,"/v1/agents/custom",json!({"name":"custom","model":{"provider":"llmsim","model":"custom"},"capabilities":[{"ref":"injected:acme","config":definition.to_declarative()}]})).await;
    let created = client
        .ready(
            Method::POST,
            "/v1/sessions",
            json!({"agent_id":"custom","labels":{"org":"acme-org","team":"sandbox"}}),
        )
        .await;
    let session = created["id"].as_str().unwrap();
    let input = everruns_contracts::typed_id::MessageId::new();
    let (status, waited) = client
        .call(
            Method::POST,
            &format!("/v1/sessions/{session}/messages?wait=true"),
            Some(json!({"id":input,"text":"ping"})),
        )
        .await;
    served.shutdown().await;
    assert_eq!(status, 200, "{waited}");
    assert_eq!(waited["status"], "completed", "{waited}");
    let observed = seen.lock().clone();
    assert_eq!(observed.len(), 1, "no duplicate or missing custom dispatch");
    assert_eq!(
        observed[0].sub,
        session
            .parse::<everruns_contracts::typed_id::SessionId>()
            .unwrap()
            .uuid()
            .to_string()
    );
    // `grp` names the session's namespace.
    assert_eq!(observed[0].grp.as_deref(), Some("default"));
    assert_eq!(
        observed[0].labels.get("team").map(String::as_str),
        Some("sandbox")
    );
    assert_eq!(observed[0].turn(), Some(input.uuid().to_string().as_str()));
}
