//! Actual client/router signatures preserve the personal tool surface and actor.
use super::*;
struct Config;
#[async_trait]
impl SessionCapabilityConfig for Config {
    async fn config(
        &self,
        _org: OrgId,
        _session: SessionId,
        ids: &[&str],
    ) -> anyhow::Result<Option<Value>> {
        assert_eq!(ids, ["injected:user_mcp", "user_mcp"]);
        Ok(Some(json!({"use":true,"manage":true})))
    }
}
#[derive(Default)]
struct Runner {
    asked: parking_lot::Mutex<Vec<Value>>,
}
#[async_trait]
impl hosted::CallRunner for Runner {
    async fn answer(
        &self,
        _org: OrgId,
        call: &'static crate::domains::data_plane::calls::Call,
        params: Value,
    ) -> anyhow::Result<crate::domains::data_plane::calls::Answer> {
        assert_eq!(call.name, crate::domains::data_plane::calls::USER_MCP_STORE);
        use everruns_core::mcp::{McpLogin, UserMcpStoreReply};
        let reply = match params["call"]["op"].as_str() {
            Some("list") => UserMcpStoreReply::Servers { servers: vec![] },
            Some("start_login") => UserMcpStoreReply::Login {
                login: McpLogin::Pending {
                    provider: "mcp:notes".into(),
                    setup_url: "/settings/mcp/notes".into(),
                    for_agent: false,
                    connect_in_chat: Default::default(),
                },
            },
            _ => panic!("unexpected personal MCP operation"),
        };
        self.asked.lock().push(params);
        Ok(crate::domains::data_plane::calls::Answer::Value(
            json!({"ok":reply}),
        ))
    }
}
#[tokio::test]
async fn personal_management_is_injected_and_bound_to_verified_input() {
    let signer = Arc::new(SessionTokenSigner::generate("https://dp.example").unwrap());
    let verifier =
        SessionTokenVerifier::from_jwks(&signer.jwks(), vec!["https://dp.example".into()]).unwrap();
    let org = OrgId::new();
    let session = SessionId::new();
    let input = uuid::Uuid::new_v4();
    let caps = InjectedCapabilities::new(BASE_URL, Some(verifier));
    let runner = Arc::new(Runner::default());
    caps.calls().bind(runner.clone());
    let service = super::super::user_mcp_chat::service(BASE_URL, Arc::new(Config), caps.calls());
    let caps = caps.register(Arc::new(service));
    let definition = caps.definitions().remove(0);
    let router = routes(Arc::new(caps), "/v1");
    let client = |actor: Option<&str>| {
        McpClient::new(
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
                            sub: sub.into(),
                            turn: Some(input.to_string()),
                        }
                    }),
                    turn: None,
                }),
            )),
        )
        .for_session(session.uuid())
    };
    let connection = connection(&definition);
    let tools = client(Some("member")).discover(&connection).await.unwrap();
    for name in [
        "list_user_mcp_servers",
        "add_user_mcp_server",
        "connect_mcp_server",
    ] {
        assert!(tools.iter().any(|tool| tool.name == name), "{name}");
    }
    let listed = client(Some("member"))
        .call(&connection, "list_user_mcp_servers", json!({}), None)
        .await
        .unwrap();
    assert!(!listed.is_error);
    let asked = runner.asked.lock()[0].clone();
    assert_eq!(asked["session_id"], session.to_string());
    assert_eq!(asked["acting_user"], "member");
    assert_eq!(asked["input_message_id"], input.to_string());
    assert!(asked.get("org_id").is_none());
    // Exercise both sides of the injected MCP boundary. A pending login
    // must reach the caller as a connect card, not just a text error.
    everruns_core::mcp::trust_controller_origin(BASE_URL);
    let pending = client(Some("member"))
        .call_as_tool_result(
            &connection,
            "connect",
            "connect_mcp_server",
            json!({"name":"notes"}),
            None,
        )
        .await
        .unwrap();
    let required = pending.connection_required.expect("lost sign-in request");
    assert!(pending.error.is_some());
    assert_eq!(required.provider, "mcp:notes");
    assert_eq!(
        required.subject,
        Some(everruns_contracts::tool_types::ConnectionRequiredSubject::User)
    );
    assert_eq!(required.setup_url.as_deref(), Some("/settings/mcp/notes"));
    let asked = runner.asked.lock()[1].clone();
    assert_eq!(asked["call"], json!({"op":"start_login","name":"notes"}));
    assert_eq!(asked["acting_user"], "member");
    assert_eq!(asked["input_message_id"], input.to_string());
    let before = runner.asked.lock().len();
    let blocked = client(None)
        .call(
            &connection,
            "connect_mcp_server",
            json!({"name":"notes"}),
            None,
        )
        .await
        .unwrap();
    assert!(blocked.is_error);
    let unattended = client(None)
        .call(&connection, "list_user_mcp_servers", json!({}), None)
        .await
        .unwrap();
    assert!(unattended.is_error);
    assert_eq!(runner.asked.lock().len(), before);
}
