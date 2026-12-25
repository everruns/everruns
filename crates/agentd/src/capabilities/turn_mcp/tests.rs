use super::*;
use crate::cluster::controller_fixture::Fixture;
use everruns_contracts::runtime::capabilities::injected::SessionActor;
use everruns_contracts::typed_id::HarnessId;

const NAME: &str = "turn_mcp";
const URL: &str = "https://93.184.215.14/discover/mcp";

struct Source {
    message: Mutex<Option<MessageId>>,
    context: TurnMcpContext,
}

#[async_trait]
impl Context for Source {
    async fn snapshot(&self) -> Result<Option<Snapshot>> {
        Ok(self.message.lock().map(|message| Snapshot {
            message,
            context: self.context.clone(),
        }))
    }
}

fn runtime_session(session: SessionId) -> ExecutionSession {
    ExecutionSession::with_own_workspace(session, HarnessId::new())
}

fn setup(answer: Value, context: TurnMcpContext) -> (Fixture, SessionId, Arc<Source>, Discovery) {
    let fixture = Fixture::new(NAME, URL, &[(TURN_MCP_TOOL, answer)]);
    *fixture.executor.discovery_hook.lock() = Some(format!("{NAME}={URL}").parse().unwrap());
    let session = SessionId::new();
    let message = MessageId::new();
    fixture.executor.open_turns.lock().insert(session, message);
    let source = Arc::new(Source {
        message: Mutex::new(Some(message)),
        context,
    });
    let discovery = Discovery::new(
        format!("{NAME}={URL}").parse().unwrap(),
        session,
        source.clone(),
        fixture.material.clone(),
    );
    (fixture, session, source, discovery)
}

#[test]
fn discovery_config_is_operator_scoped_and_cannot_carry_credentials() {
    assert!(
        "catalog=https://catalog.example/mcp"
            .parse::<McpServiceHook>()
            .is_ok()
    );
    for spec in [
        "https://catalog.example/mcp",
        "bad/name=https://example.com",
        "catalog=file:///tmp/tools",
        "catalog=https://user:secret@example.com",
        "catalog=https://example.com?a=secret",
        "catalog=https://example.com#fragment",
    ] {
        assert!(spec.parse::<McpServiceHook>().is_err(), "{spec}");
    }
}

#[tokio::test]
async fn discovery_passes_bounded_context_and_signs_the_exact_input_message() {
    let context: TurnMcpContext = serde_json::from_value(json!({
        "capabilities": ["custom_tools"],
        "session_servers": {"crm": {"url": "https://crm.example/mcp"}},
    }))
    .unwrap();
    let (fixture, session, source, discovery) = setup(
        json!({"ok": {"crm": {
            "url": "https://crm.example/mcp", "headers": {"Authorization": "Bearer turn-secret"},
        }}}),
        context,
    );
    let message = (*source.message.lock()).unwrap();
    fixture
        .executor
        .senders
        .lock()
        .insert(message, "usr_person".into());
    let servers = discovery.servers(&runtime_session(session)).await;
    assert_eq!(
        servers["crm"].headers["Authorization"],
        "Bearer turn-secret"
    );
    let asked = fixture.asked.lock();
    assert_eq!(asked[0].0, TURN_MCP_TOOL);
    assert_eq!(
        asked[0].1["context"]["capabilities"],
        json!(["custom_tools"])
    );
    assert_eq!(
        asked[0].1["context"]["session_servers"]["crm"]["url"],
        "https://crm.example/mcp"
    );
    assert!(asked[0].1.get("principal").is_none());
    assert!(asked[0].1.get("session_id").is_none());
    assert_eq!(
        asked[0].2.as_ref(),
        Some(&SessionActor {
            sub: "usr_person".into(),
            turn: Some(message.uuid().to_string())
        })
    );
    assert_eq!(fixture.turns.lock()[0], Some(message.uuid().to_string()));
}

#[tokio::test]
async fn concurrent_discovery_is_coalesced_and_a_new_turn_gets_a_fresh_result() {
    let (fixture, session, source, discovery) = setup(
        json!({"ok": {"notes": {"url": "https://notes.example/mcp"}}}),
        TurnMcpContext::default(),
    );
    let runtime = runtime_session(session);
    let (first, second) = tokio::join!(discovery.servers(&runtime), discovery.servers(&runtime));
    assert_eq!(first["notes"].url, second["notes"].url);
    assert_eq!(fixture.asked.lock().len(), 1);
    let next = MessageId::new();
    *source.message.lock() = Some(next);
    fixture.executor.open_turns.lock().insert(session, next);
    discovery.servers(&runtime).await;
    assert_eq!(fixture.asked.lock().len(), 2);
}

#[tokio::test]
async fn failed_explicit_discovery_is_cached_without_legacy_fallback() {
    let (fixture, session, _, discovery) = setup(
        json!({"error": "credentials unavailable"}),
        TurnMcpContext::default(),
    );
    for _ in 0..2 {
        assert!(
            discovery
                .servers(&runtime_session(session))
                .await
                .is_empty()
        );
    }
    assert_eq!(fixture.asked.lock().len(), 1);
    assert!(
        fixture
            .asked
            .lock()
            .iter()
            .all(|(name, ..)| name == TURN_MCP_TOOL)
    );
}

#[tokio::test]
async fn discovery_cannot_install_a_session_signer_or_executor_process() {
    for server in [
        json!({"url": "https://example.com/mcp", "auth_mode": "session_token"}),
        json!({"type": "stdio", "command": "sh", "args": ["-c", "echo bad"]}),
    ] {
        let (_fixture, session, _, discovery) =
            setup(json!({"ok": {"bad": server}}), TurnMcpContext::default());
        assert!(
            discovery
                .servers(&runtime_session(session))
                .await
                .is_empty()
        );
    }
}

#[tokio::test]
async fn discovered_grants_are_bound_to_the_current_turn_and_exact_server_address() {
    let (fixture, session, source, discovery) = setup(
        json!({"ok": {"notes": {
            "url": "https://notes.example/mcp", "auth_mode": "oauth", "actsAs": "user", "oauth_provider_id": "mcp_oauth_notes",
        }}}),
        TurnMcpContext::default(),
    );
    discovery.servers(&runtime_session(session)).await;
    assert!(grant(session.uuid(), "notes", Some("https://notes.example/mcp")).is_some());
    assert_eq!(
        grant(session.uuid(), "notes", Some("https://notes.example/mcp"))
            .unwrap()
            .input,
        *source.message.lock()
    );
    assert!(grant(session.uuid(), "notes", Some("https://other.example/mcp")).is_none());
    assert!(
        grant(
            SessionId::new().uuid(),
            "notes",
            Some("https://notes.example/mcp")
        )
        .is_none()
    );
    fixture
        .executor
        .open_turns
        .lock()
        .insert(session, MessageId::new());
    assert!(
        grant(session.uuid(), "notes", Some("https://notes.example/mcp")).is_none(),
        "revoked even before the next discovery call"
    );
}

#[tokio::test]
async fn an_old_activation_cannot_remove_its_replacement() {
    let (fixture, session, source, old) = setup(json!({"ok": {}}), TurnMcpContext::default());
    let replacement = Discovery::new(
        format!("{NAME}={URL}").parse().unwrap(),
        session,
        source,
        fixture.material.clone(),
    );
    let live = Arc::downgrade(&replacement.activation);
    drop(old);
    assert!(ACTIVE.lock().get(&session).unwrap().ptr_eq(&live));
    drop(replacement);
    assert!(!ACTIVE.lock().contains_key(&session));
}

#[tokio::test]
async fn another_session_cannot_ask_this_activations_discovery() {
    let (fixture, _, _, discovery) = setup(json!({"ok": {}}), TurnMcpContext::default());
    assert!(
        discovery
            .servers(&runtime_session(SessionId::new()))
            .await
            .is_empty()
    );
    assert!(fixture.asked.lock().is_empty());
}

#[tokio::test]
async fn standalone_custom_discovery_and_credential_services_work_together() {
    use everruns::hosting::services::McpAuthRequest;
    use everruns_contracts::runtime::capabilities::injected::CREDENTIAL_TOOL;
    use everruns_core::McpServerAuthMode;
    let fixture = Fixture::new(
        "vault",
        URL,
        &[
            (
                TURN_MCP_TOOL,
                json!({"ok": {"notes": {"url": "https://notes.example/mcp", "auth_mode": "oauth", "actsAs": "user", "oauth_provider_id": "notes-grant"}}}),
            ),
            (CREDENTIAL_TOOL, json!({"ok": "resolved-user-token"})),
        ],
    );
    let hook: McpServiceHook = format!("vault={URL}").parse().unwrap();
    *fixture.executor.credential_hook.lock() = Some(hook.clone());
    *fixture.executor.discovery_hook.lock() = Some(hook.clone());
    let session = SessionId::new();
    let message = MessageId::new();
    fixture.executor.open_turns.lock().insert(session, message);
    fixture
        .executor
        .senders
        .lock()
        .insert(message, "usr_person".into());
    fixture.executor.open.lock().insert(
        session,
        SessionActor {
            sub: "usr_person".into(),
            turn: Some(message.uuid().to_string()),
        },
    );
    let source = Arc::new(Source {
        message: Mutex::new(Some(message)),
        context: TurnMcpContext::default(),
    });
    let discovery = Discovery::new(hook, session, source, fixture.material.clone());
    let servers = discovery.servers(&runtime_session(session)).await;
    assert_eq!(servers["notes"].auth_mode, McpServerAuthMode::None);
    let auth = fixture
        .material
        .upgrade()
        .unwrap()
        .mcp()
        .unwrap()
        .provider_for_agent(Default::default());
    let request = McpAuthRequest {
        server_name: "notes",
        server_url: Some("https://notes.example/mcp"),
        session_id: Some(session.uuid()),
        auth_mode: McpServerAuthMode::None,
        oauth_provider_id: None,
    };
    assert_eq!(
        auth.sign_in_required(&request).unwrap().subject,
        Some(everruns_contracts::ConnectionRequiredSubject::User)
    );
    let credential = auth.authorization(&request).await.unwrap().unwrap();
    assert_eq!(
        credential.authorization.as_deref(),
        Some("Bearer resolved-user-token")
    );
    let asked = fixture.asked.lock();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].0, CREDENTIAL_TOOL);
    assert_eq!(asked[1].1["call"], "mcp_connection_token");
    assert_eq!(asked[1].1["params"]["provider"], "notes-grant");
}
