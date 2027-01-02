//! Signing in, and messages that wait until someone did.

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use agent_client_protocol::v1::schema::{
    AuthAccount, AuthMethod, AuthMethodAgent, AuthMethodTerminal, AuthState, AuthStatusResponse,
};
use async_trait::async_trait;

use super::*;
use crate::acp::host::{
    AcpHost, AcpSession, AgentInfo, ClientHandle, CommandCall, HostError, OpenError,
};
use crate::{InputMessage, Session};

/// Needs a sign-in before it answers, and keeps the last message until then.
struct Locked {
    agent: AcpServer,
    /// Holds the session store.
    _folder: tempfile::TempDir,
    signed_in: Arc<AtomicBool>,
}

struct LockedSession {
    inner: Arc<dyn AcpSession>,
    signed_in: Arc<AtomicBool>,
    draft: Mutex<Option<InputMessage>>,
}

fn locked() -> (Locked, Arc<AtomicBool>) {
    let signed_in = Arc::new(AtomicBool::new(false));
    let folder = tempfile::tempdir().unwrap();
    let agent = serving(LlmSimConfig::fixed("Answer."));
    // Hosted sessions accept prompts ahead of their turn, which is what
    // holding one has to prevent.
    #[cfg(feature = "local")]
    let agent = agent.engine(
        crate::Engine::builder()
            .hosting(
                crate::hosting::SqliteHosting::open(folder.path().join("sessions.db")).unwrap(),
            )
            .build(),
    );
    let host = Locked {
        agent,
        _folder: folder,
        signed_in: signed_in.clone(),
    };
    (host, signed_in)
}

#[async_trait]
impl AcpHost for Locked {
    fn info(&self) -> AgentInfo {
        self.agent.info()
    }

    fn auth_methods(&self) -> Vec<AuthMethod> {
        vec![
            AuthMethod::Agent(AuthMethodAgent::new("browser", "Browser")),
            AuthMethod::Terminal(
                AuthMethodTerminal::new("terminal", "Terminal").args(vec!["login".to_string()]),
            ),
        ]
    }

    fn auth_status(&self) -> Option<AuthStatusResponse> {
        Some(if self.signed_in.load(Ordering::SeqCst) {
            AuthStatusResponse::new(AuthState::Authenticated)
                .accounts(vec![AuthAccount::new("work").active(true)])
        } else {
            AuthStatusResponse::new(AuthState::Unauthenticated)
        })
    }

    async fn authenticate(&self, _method_id: &str) -> Result<(), HostError> {
        self.signed_in.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn logout(&self) -> Result<(), HostError> {
        self.signed_in.store(false, Ordering::SeqCst);
        Ok(())
    }

    async fn open(&self, open: OpenSession) -> Result<Arc<dyn AcpSession>, OpenError> {
        Ok(Arc::new(LockedSession {
            inner: self.agent.open(open).await?,
            signed_in: self.signed_in.clone(),
            draft: Mutex::new(None),
        }))
    }

    fn config_refresh_interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(20))
    }
}

#[async_trait]
impl AcpSession for LockedSession {
    fn session(&self) -> &Session {
        self.inner.session()
    }

    async fn signed_in(&self, method_id: Option<&str>, client: &ClientHandle) {
        client.say(format!("<signed in by {method_id:?}>"));
    }

    fn holds_prompts(&self) -> bool {
        !self.signed_in.load(Ordering::SeqCst)
    }

    async fn hold_prompt(&self, input: &InputMessage, client: &ClientHandle) -> bool {
        if !self.holds_prompts() {
            return false;
        }
        *self.draft.lock().unwrap() = Some(input.clone());
        client.say("<held>");
        true
    }

    fn parse_command(
        &self,
        prompt: &str,
        _commands: &[crate::acp::host::AcpCommand],
    ) -> Option<CommandCall> {
        CommandCall::parse(prompt)
    }

    async fn command_prompt(&self, call: &CommandCall) -> Option<InputMessage> {
        (call.name == "send").then(|| self.draft.lock().unwrap().take())?
    }
}

impl TestClient {
    async fn auth_update(&mut self) -> Value {
        loop {
            let message = self.read().await;
            if message["method"] == "auth/status_update" {
                return message["params"].clone();
            }
        }
    }
}

fn ids(methods: &Value, key: &str) -> Vec<String> {
    let methods = methods.as_array().unwrap().iter();
    methods
        .map(|method| method[key].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn terminal_sign_in_is_offered_only_to_clients_with_a_terminal() {
    let mut client = TestClient::start(locked().0);
    let info = client.initialize(json!({})).await;
    assert_eq!(ids(&info["authMethods"], "id"), ["browser"]);
    assert!(info["agentCapabilities"]["auth"]["status"].is_object());
    assert!(info["agentCapabilities"]["auth"]["logout"].is_object());

    let mut client = TestClient::start(locked().0);
    let info = client
        .initialize(json!({ "auth": { "terminal": true } }))
        .await;
    assert_eq!(ids(&info["authMethods"], "id"), ["browser", "terminal"]);
    assert_eq!(info["authMethods"][1]["args"], json!(["login"]));
    let error = client
        .call("authenticate", json!({ "methodId": "terminal" }))
        .await
        .unwrap_err();
    assert_eq!(error["code"], -32602);
}

#[tokio::test]
async fn a_host_without_sign_in_advertises_none() {
    let mut client = TestClient::start(serving(LlmSimConfig::fixed("Hi.")));
    let info = client.initialize(json!({})).await;
    let auth = &info["agentCapabilities"]["auth"];
    assert!(auth["status"].is_null() && auth["logout"].is_null());
    let error = client.call("auth/status", json!({})).await.unwrap_err();
    assert_eq!(error["code"], -32601);
}

#[tokio::test]
async fn the_status_follows_sign_in_logout_and_outside_changes() {
    let (host, signed_in) = locked();
    let mut client = TestClient::start(host);
    client.initialize(json!({})).await;
    // No session is open yet.
    let status = client.call("auth/status", json!({})).await.unwrap();
    assert_eq!(status["state"], "unauthenticated");

    signed_in.store(true, Ordering::SeqCst);
    let update = client.auth_update().await;
    assert_eq!(update["state"], "authenticated");
    assert_eq!(update["accounts"].as_array().unwrap().len(), 1);

    client.call("logout", json!({})).await.unwrap();
    assert_eq!(client.auth_update().await["state"], "unauthenticated");
    client
        .call("authenticate", json!({ "methodId": "browser" }))
        .await
        .unwrap();
    let status = client.call("auth/status", json!({})).await.unwrap();
    assert_eq!(status["state"], "authenticated");
}

#[tokio::test]
async fn a_held_message_runs_once_it_is_sent() {
    let folder = tempfile::tempdir().unwrap();
    let mut client = TestClient::start(locked().0);
    client.initialize(json!({})).await;
    let session = client.open(folder.path()).await;
    let end = client.prompt(&session, "the question").await.unwrap();
    assert_eq!(end["stopReason"], "end_turn");
    assert_eq!(client.text("agent_message_chunk"), "<held>");

    client
        .call("authenticate", json!({ "methodId": "browser" }))
        .await
        .unwrap();
    client.updates.clear();
    client.prompt(&session, "/send").await.unwrap();
    let text = client.text("agent_message_chunk");
    assert!(text.contains(r#"<signed in by Some("browser")>"#), "{text}");
    assert!(text.ends_with("Answer."), "{text}");
}

#[cfg(feature = "acp-v2")]
#[tokio::test]
async fn version_2_offers_and_holds_the_same() {
    let folder = tempfile::tempdir().unwrap();
    let mut client = TestClient::start(locked().0);
    let info = client
        .call(
            "initialize",
            json!({
                "protocolVersion": 2,
                "info": { "name": "test-client", "version": "1.0.0" },
                "capabilities": { "auth": { "terminal": {} } },
            }),
        )
        .await
        .unwrap();
    assert_eq!(
        ids(&info["authMethods"], "methodId"),
        ["browser", "terminal"]
    );
    assert!(info["capabilities"]["auth"]["status"].is_object());
    let status = client.call("auth/status", json!({})).await.unwrap();
    assert_eq!(status["state"], "unauthenticated");

    let session = client.open(folder.path()).await;
    client.prompt(&session, "the question").await.unwrap();
    client.idle().await;
    assert_eq!(client.text("agent_message_chunk"), "<held>");

    client
        .call("auth/login", json!({ "methodId": "browser" }))
        .await
        .unwrap();
    assert_eq!(client.auth_update().await["state"], "authenticated");
    client.updates.clear();
    client.prompt(&session, "/send").await.unwrap();
    client.idle().await;
    let text = client.text("agent_message_chunk");
    assert!(text.ends_with("Answer."), "{text}");
}
