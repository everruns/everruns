//! The same conversations over protocol version 2.

use super::*;

impl TestClient {
    async fn initialize_v2(&mut self) -> Value {
        self.call(
            "initialize",
            json!({
                "protocolVersion": 2,
                "info": { "name": "test-client", "version": "1.0.0" },
                "capabilities": {},
            }),
        )
        .await
        .unwrap()
    }

    fn states(&self) -> Vec<&str> {
        self.updates_of("state_update")
            .iter()
            .filter_map(|update| update["state"].as_str())
            .collect()
    }

    /// Read until foreground work ended, and return that update.
    pub(super) async fn idle(&mut self) -> Value {
        loop {
            let message = self.read().await;
            let update = &message["params"]["update"];
            if update["state"] == "idle" && !update["stopReason"].is_null() {
                return update.clone();
            }
        }
    }
}

#[tokio::test]
async fn a_prompt_is_acknowledged_and_then_reports_its_state() {
    let folder = tempfile::tempdir().unwrap();
    let mut client = TestClient::start(serving(LlmSimConfig::fixed("Hello there.")));
    let info = client.initialize_v2().await;
    assert_eq!(info["protocolVersion"], 2);
    assert_eq!(info["info"]["name"], "tester");
    let session = &info["capabilities"]["session"];
    assert!(session["prompt"]["image"].is_object());
    for absent in ["delete", "systemPrompt", "additionalDirectories"] {
        assert!(session[absent].is_null(), "{absent} is off by default");
    }

    let session = client.open(folder.path()).await;
    let accepted = client.prompt(&session, "hi").await.unwrap();
    let echo = client.updates_of("user_message")[0];
    assert_eq!(echo["messageId"], accepted["messageId"]);
    let end = client.idle().await;
    assert_eq!(end["stopReason"], "end_turn");
    assert_eq!(client.states(), ["running", "idle"]);
    assert_eq!(client.text("agent_message_chunk"), "Hello there.");
    let usage = client.updates_of("token_usage");
    assert_eq!(usage.len(), 1, "one model call");
    assert!(usage[0]["usage"]["totalTokens"].as_u64().unwrap() > 0);
    client.disconnect().await;
}

#[tokio::test]
async fn sending_a_prompt_twice_under_one_key_runs_it_once() {
    let folder = tempfile::tempdir().unwrap();
    let mut client = TestClient::start(serving(LlmSimConfig::fixed("Once.")));
    client.initialize_v2().await;
    let session = client.open(folder.path()).await;
    let mut keyed = prompt(&session, "hi");
    keyed["idempotencyKey"] = json!("key-1");
    let first = client.call("session/prompt", keyed.clone()).await.unwrap();
    client.idle().await;
    let again = client.call("session/prompt", keyed).await.unwrap();
    assert_eq!(again["messageId"], first["messageId"]);
    client.prompt(&session, "something else").await.unwrap();
    client.idle().await;
    assert_eq!(client.updates_of("user_message").len(), 2);
    assert_eq!(client.text("agent_message_chunk"), "Once.Once.");
}

#[tokio::test]
async fn a_permission_request_shows_that_the_person_is_needed() {
    let folder = tempfile::tempdir().unwrap();
    let runs = Arc::new(AtomicUsize::new(0));
    let tool_runs = runs.clone();
    let server = AcpServer::new("tester", move |open: &OpenSession| {
        simulated(one_call("delete", json!({ "path": "a.txt" })))
            .tool(delete_tool(&tool_runs).always_needs_approval())
            .approver(open.approver())
            .build()
    });
    let mut client = TestClient::start(server).answering(|_, params| {
        assert_eq!(params["subject"]["toolCall"]["toolCallId"], "call_1");
        assert!(params["title"].as_str().unwrap().contains("delete"));
        Some(selected("allow"))
    });
    client.initialize_v2().await;
    let session = client.open(folder.path()).await;
    client.prompt(&session, "delete it").await.unwrap();
    client.idle().await;
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(
        client.states(),
        ["running", "requires_action", "running", "idle"]
    );
}

#[tokio::test]
async fn cancel_ends_running_work_and_drops_waiting_prompts() {
    let folder = tempfile::tempdir().unwrap();
    let finished = Arc::new(AtomicUsize::new(0));
    let tool_finished = finished.clone();
    let server = AcpServer::new("tester", move |_| {
        simulated(one_call("slow", json!({})))
            .tool(slow_tool(&tool_finished))
            .build()
    });
    let mut client = TestClient::start(server);
    client.initialize_v2().await;
    let session = client.open(folder.path()).await;
    client.prompt(&session, "go").await.unwrap();
    while client.updates_of("tool_call_update").is_empty() {
        client.read().await;
    }
    let waiting = client
        .request("session/prompt", prompt(&session, "next"))
        .await;
    client
        .notify("session/cancel", json!({ "sessionId": session }))
        .await;
    client.response(waiting).await.unwrap_err();
    if !client.states().ends_with(&["idle"]) {
        assert_eq!(client.idle().await["stopReason"], "cancelled");
    }
    assert_eq!(finished.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_failed_turn_ends_with_an_error() {
    let folder = tempfile::tempdir().unwrap();
    let mut client = TestClient::start(serving(LlmSimConfig::error("no such model")));
    client.initialize_v2().await;
    let session = client.open(folder.path()).await;
    client.prompt(&session, "hi").await.unwrap();
    let end = client.idle().await;
    assert_eq!(end["stopReason"], "error", "{end}");
    assert!(!end["error"]["message"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn a_session_is_listed_replayed_and_closed() {
    let (folder, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut client = TestClient::start(serving(LlmSimConfig::fixed("Noted.")));
    client.initialize_v2().await;
    let session = client.open(folder.path()).await;
    client.open(other.path()).await;
    client.prompt(&session, "remember this").await.unwrap();
    client.idle().await;

    let listed = client
        .call("session/list", json!({ "cwd": folder.path() }))
        .await
        .unwrap();
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(listed["sessions"][0]["sessionId"], session);

    client
        .call("session/close", json!({ "sessionId": session }))
        .await
        .unwrap();
    let error = client.prompt(&session, "hi").await.unwrap_err();
    assert_eq!(error["code"], -32002);

    client.updates.clear();
    let resume = json!({
        "sessionId": session, "cwd": folder.path(), "mcpServers": [],
        "replayFrom": { "type": "start" },
    });
    client.call("session/resume", resume.clone()).await.unwrap();
    assert_eq!(client.text("user_message_chunk"), "remember this");
    assert_eq!(client.text("agent_message_chunk"), "Noted.");
    assert_eq!(client.updates_of("replay_complete").len(), 1);
    assert!(
        client.updates_of("token_usage").is_empty(),
        "usage is reported once, never again on replay"
    );
    client.updates.clear();
    client.prompt(&session, "and this").await.unwrap();
    client.idle().await;
    assert_eq!(client.text("agent_message_chunk"), "Noted.");

    let mut unknown = resume;
    unknown["sessionId"] = json!(crate::SessionId::new().to_string());
    let error = client.call("session/resume", unknown).await.unwrap_err();
    assert_eq!(error["code"], -32002);
}

#[tokio::test]
async fn an_edited_file_is_reported_as_a_diff() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("a.txt"), "old\n").unwrap();
    let server = AcpServer::new("tester", |open: &OpenSession| {
        simulated(LlmSimConfig::scripted(vec![
            numbered_call(1, "read_file", json!({ "path": "/workspace/a.txt" })),
            numbered_call(
                2,
                "write_file",
                json!({ "path": "/workspace/a.txt", "content": "new\n",
                        "expected_hash": "sha256:01d09d19c2139a46aebfb577780d123d7396e97201bc7ead210a2ebff8239dee" }),
            ),
            SimTurn::Assistant("Finished.".into()),
        ]))
        .workspace(open.cwd())
        .workspace_policy(crate::WorkspacePolicy::read_write())
        .build()
    });
    let mut client = TestClient::start(server);
    client.initialize_v2().await;
    let session = client.open(folder.path()).await;
    client.prompt(&session, "edit it").await.unwrap();
    client.idle().await;
    let updates = serde_json::to_string(&client.updates_of("tool_call_update")).unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.path().join("a.txt")).unwrap(),
        "new\n",
        "{updates}"
    );
    assert!(updates.contains("git_patch"), "{updates}");
}

#[tokio::test]
async fn checkpoints_are_scoped_to_the_announcing_session() {
    use crate::acp::host::{AcpHost, AcpSession, AgentInfo, HostError, HostFeatures, OpenError};
    use async_trait::async_trait;
    use everruns_core::RuntimeMessage;

    struct HistoryHost(AcpServer, Arc<AtomicUsize>);
    struct HistorySession(Arc<dyn AcpSession>);
    #[async_trait]
    impl AcpHost for HistoryHost {
        fn info(&self) -> AgentInfo {
            self.0.info()
        }
        fn features(&self) -> HostFeatures {
            HostFeatures::new().history(true).delete_sessions(true)
        }
        async fn delete_session(&self, _id: crate::SessionId) -> Result<(), HostError> {
            self.1.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        async fn open(&self, open: OpenSession) -> Result<Arc<dyn AcpSession>, OpenError> {
            Ok(Arc::new(HistorySession(self.0.open(open).await?)))
        }
    }
    #[async_trait]
    impl AcpSession for HistorySession {
        fn session(&self) -> &crate::Session {
            self.0.session()
        }
        fn checkpoints(&self) -> std::collections::BTreeMap<i32, String> {
            (0..64).map(|n| (n, format!("mark-{n}"))).collect()
        }
        async fn rewind(&self, id: &str) -> Result<(), agent_client_protocol::Error> {
            assert!(id.starts_with("mark-"));
            Ok(())
        }
        async fn fork_history(
            &self,
            before: Option<String>,
        ) -> Result<Vec<RuntimeMessage>, agent_client_protocol::Error> {
            Ok(before
                .map(|_| RuntimeMessage::user("example"))
                .into_iter()
                .collect())
        }
        async fn seed_history(&self, history: Vec<RuntimeMessage>) -> Result<(), HostError> {
            if history.is_empty() {
                return Err("seed failed".into());
            }
            Ok(())
        }
    }

    let folder = tempfile::tempdir().unwrap();
    let removed = Arc::new(AtomicUsize::new(0));
    let mut client = TestClient::start(HistoryHost(
        serving(LlmSimConfig::fixed("ok")),
        removed.clone(),
    ));
    let info=client.call("initialize",json!({"protocolVersion":2,"info":{"name":"test","version":"1"},"capabilities":{"session":{"rewind":{}}}})).await.unwrap();
    assert!(info["capabilities"]["session"]["fork"].is_object());
    let id = client.open(folder.path()).await;
    let accepted = client.prompt(&id, "hi").await.unwrap();
    client.idle().await;
    let cursors = client.updates_of("cursor_update");
    assert_eq!(cursors.len(), 1);
    assert_eq!(cursors[0]["anchor"]["messageId"], accepted["messageId"]);
    let cursor = cursors[0]["cursorId"].clone();
    let fork = client
        .call(
            "session/fork",
            json!({"sessionId":id,"cwd":folder.path(),"mcpServers":[],"cursorId":cursor}),
        )
        .await
        .unwrap();
    assert_ne!(fork["sessionId"], id);
    assert_eq!(removed.load(Ordering::SeqCst), 0);
    let failed = client
        .call(
            "session/fork",
            json!({"sessionId":id,"cwd":folder.path(),"mcpServers":[]}),
        )
        .await
        .unwrap_err();
    assert_eq!(failed["code"], -32603);
    assert_eq!(removed.load(Ordering::SeqCst), 1);
    let err = client
        .call(
            "session/rewind",
            json!({"sessionId":fork["sessionId"],"cursorId":cursor}),
        )
        .await
        .unwrap_err();
    assert_eq!(err["code"], -32602);
    client
        .call("session/rewind", json!({"sessionId":id,"cursorId":cursor}))
        .await
        .unwrap();
    assert_eq!(client.updates_of("session_rewound")[0]["cursorId"], cursor);
    client.disconnect().await;
}
