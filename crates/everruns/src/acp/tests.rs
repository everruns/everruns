//! Whole conversations with a client that speaks JSON lines, as a real one
//! does.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};

use super::{AcpServer, OpenSession};
use crate::permissions::{PermissionScope, ToolPermission};
use crate::{Agent, AgentBuilder, FunctionTool, LlmSimConfig, Model, SimToolCall, SimTurn};

mod sign_in;
#[cfg(feature = "acp-v2")]
mod v2;

type Answer = Box<dyn FnMut(&str, &Value) -> Option<Value> + Send>;

/// A client: sends requests, keeps every update, and answers the agent's own
/// requests with `answer`.
struct TestClient {
    requests: Option<DuplexStream>,
    lines: Lines<BufReader<DuplexStream>>,
    server: tokio::task::JoinHandle<Result<(), agent_client_protocol::Error>>,
    next_id: i64,
    answer: Answer,
    /// Requests the agent sent.
    asked: Vec<Value>,
    updates: Vec<Value>,
}

impl TestClient {
    fn start(server: impl super::host::AcpHost) -> Self {
        let (requests, reader) = tokio::io::duplex(64 * 1024);
        let (writer, answers) = tokio::io::duplex(64 * 1024);
        Self {
            requests: Some(requests),
            lines: BufReader::new(answers).lines(),
            server: tokio::spawn(super::host::serve(Arc::new(server), reader, writer)),
            next_id: 0,
            answer: Box::new(|_, _| None),
            asked: Vec::new(),
            updates: Vec::new(),
        }
    }

    fn answering(
        mut self,
        answer: impl FnMut(&str, &Value) -> Option<Value> + Send + 'static,
    ) -> Self {
        self.answer = Box::new(answer);
        self
    }

    async fn write(&mut self, value: Value) {
        let line = format!("{value}\n");
        let requests = self.requests.as_mut().expect("still connected");
        requests.write_all(line.as_bytes()).await.unwrap();
    }

    async fn request(&mut self, method: &str, params: Value) -> i64 {
        self.next_id += 1;
        let id = self.next_id;
        self.write(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await;
        id
    }

    async fn notify(&mut self, method: &str, params: Value) {
        self.write(json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .await;
    }

    /// Read one message: an update, a request of the agent, or a response.
    async fn read(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(30), self.lines.next_line())
            .await
            .unwrap_or_else(|_| panic!("the agent went quiet after {:#?}", self.updates))
            .unwrap()
            .expect("still connected");
        let message: Value = serde_json::from_str(&line).unwrap();
        match message["method"].as_str() {
            Some("session/update") => self.updates.push(message["params"]["update"].clone()),
            Some(method) => {
                self.asked.push(message.clone());
                let reply = (self.answer)(method, &message["params"]);
                if let Some(result) = reply {
                    self.write(json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }))
                        .await;
                }
            }
            None => {}
        }
        message
    }

    async fn response(&mut self, id: i64) -> Result<Value, Value> {
        loop {
            let message = self.read().await;
            if message["id"] != id || message.get("method").is_some() {
                continue;
            }
            return match message.get("error") {
                Some(error) => Err(error.clone()),
                None => Ok(message["result"].clone()),
            };
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        let id = self.request(method, params).await;
        self.response(id).await
    }

    async fn initialize(&mut self, capabilities: Value) -> Value {
        self.call(
            "initialize",
            json!({ "protocolVersion": 1, "clientCapabilities": capabilities }),
        )
        .await
        .unwrap()
    }

    async fn open(&mut self, cwd: &Path) -> String {
        let session = self
            .call("session/new", json!({ "cwd": cwd, "mcpServers": [] }))
            .await
            .unwrap();
        session["sessionId"].as_str().unwrap().to_string()
    }

    async fn prompt(&mut self, session: &str, text: &str) -> Result<Value, Value> {
        self.call("session/prompt", prompt(session, text)).await
    }

    /// Text of every update of one kind, joined.
    fn text(&self, kind: &str) -> String {
        self.updates_of(kind)
            .iter()
            .filter_map(|update| update["content"]["text"].as_str())
            .collect()
    }

    fn updates_of(&self, kind: &str) -> Vec<&Value> {
        self.updates
            .iter()
            .filter(|update| update["sessionUpdate"] == kind)
            .collect()
    }

    /// Close the connection, as a client that quits does.
    async fn disconnect(mut self) {
        drop(self.requests.take());
        tokio::time::timeout(Duration::from_secs(30), self.server)
            .await
            .expect("serve returns")
            .unwrap()
            .unwrap();
    }
}

fn prompt(session: &str, text: &str) -> Value {
    json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] })
}

fn simulated(config: LlmSimConfig) -> AgentBuilder {
    Agent::builder()
        .instructions("Help.")
        .model(Model::simulated_with_config(config))
}

fn serving(config: LlmSimConfig) -> AcpServer {
    AcpServer::new("tester", move |_| simulated(config.clone()).build())
}

fn call(name: &str, arguments: Value) -> SimTurn {
    numbered_call(1, name, arguments)
}

fn numbered_call(number: usize, name: &str, arguments: Value) -> SimTurn {
    SimTurn::ToolCalls(vec![SimToolCall {
        name: name.into(),
        arguments,
        id: Some(format!("call_{number}")),
    }])
}

/// One tool call, then an answer.
fn one_call(name: &str, arguments: Value) -> LlmSimConfig {
    LlmSimConfig::scripted(vec![
        call(name, arguments),
        SimTurn::Assistant("Finished.".into()),
    ])
}

/// A tool that counts its runs.
fn delete_tool(runs: &Arc<AtomicUsize>) -> FunctionTool {
    let runs = runs.clone();
    FunctionTool::new(
        "delete",
        "Delete a file.",
        json!({ "type": "object", "properties": { "path": { "type": "string" } } }),
        move |_: Value| {
            let runs = runs.clone();
            async move {
                runs.fetch_add(1, Ordering::SeqCst);
                Ok::<_, String>(json!({ "deleted": true }))
            }
        },
    )
}

fn selected(option: &str) -> Value {
    json!({ "outcome": { "outcome": "selected", "optionId": option } })
}

#[tokio::test]
async fn a_client_connects_opens_a_session_and_gets_an_answer() {
    let folder = tempfile::tempdir().unwrap();
    let server = serving(LlmSimConfig::fixed("Hello there."))
        .title("Test agent")
        .version("1.2.3");
    let mut client = TestClient::start(server);

    let info = client.initialize(json!({})).await;
    assert_eq!(info["protocolVersion"], 1);
    assert_eq!(
        info["agentInfo"],
        json!({ "name": "tester", "title": "Test agent", "version": "1.2.3" })
    );
    let capabilities = &info["agentCapabilities"];
    assert_eq!(capabilities["loadSession"], false);
    assert_eq!(capabilities["promptCapabilities"]["image"], true);
    assert_eq!(capabilities["mcpCapabilities"]["http"], true);

    let session = client.open(folder.path()).await;
    let end = client.prompt(&session, "hi").await.unwrap();
    assert_eq!(end["stopReason"], "end_turn");
    assert_eq!(client.text("agent_message_chunk"), "Hello there.");
    assert!(
        client.updates_of("user_message_chunk").is_empty(),
        "the client has the prompt already"
    );
    client.disconnect().await;
}

#[tokio::test]
async fn every_session_gets_an_agent_for_its_own_folder() {
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let server = AcpServer::new("tester", |open: &OpenSession| {
        simulated(LlmSimConfig::fixed(open.cwd().display().to_string())).build()
    });
    let mut client = TestClient::start(server);
    client.initialize(json!({})).await;
    let one = client.open(first.path()).await;
    let two = client.open(second.path()).await;
    client.prompt(&two, "where?").await.unwrap();
    assert_eq!(
        client.text("agent_message_chunk"),
        second.path().display().to_string()
    );
    client.updates.clear();
    client.prompt(&one, "where?").await.unwrap();
    assert_eq!(
        client.text("agent_message_chunk"),
        first.path().display().to_string()
    );
}

#[tokio::test]
async fn a_tool_that_needs_approval_runs_only_after_a_yes() {
    let folder = tempfile::tempdir().unwrap();
    for (reply, expected_runs) in [
        (Some(selected("allow")), 1),
        (Some(selected("reject")), 0),
        // An answer that was never offered, and a dismissed prompt.
        (Some(selected("sure")), 0),
        (Some(json!({ "outcome": { "outcome": "cancelled" } })), 0),
    ] {
        let runs = Arc::new(AtomicUsize::new(0));
        let tool_runs = runs.clone();
        let server = AcpServer::new("tester", move |open: &OpenSession| {
            simulated(one_call("delete", json!({ "path": "a.txt" })))
                .tool(delete_tool(&tool_runs).always_needs_approval())
                .approver(open.approver())
                .build()
        });
        let answer = reply.clone();
        let mut client = TestClient::start(server).answering(move |method, _| {
            assert_eq!(method, "session/request_permission");
            answer.clone()
        });
        client.initialize(json!({})).await;
        let session = client.open(folder.path()).await;
        client.prompt(&session, "delete it").await.unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), expected_runs, "{reply:?}");

        assert_eq!(client.asked.len(), 1);
        let asked = &client.asked[0]["params"];
        assert_eq!(asked["sessionId"], session);
        assert_eq!(asked["toolCall"]["toolCallId"], "call_1");
        assert_eq!(asked["toolCall"]["rawInput"]["path"], "a.txt");
        let done = client.updates_of("tool_call_update");
        let status = &done.last().unwrap()["status"];
        assert_eq!(
            status,
            if expected_runs == 1 {
                "completed"
            } else {
                "failed"
            }
        );
    }
}

#[tokio::test]
async fn a_client_that_disconnects_mid_question_refuses_the_tool() {
    let folder = tempfile::tempdir().unwrap();
    let runs = Arc::new(AtomicUsize::new(0));
    let tool_runs = runs.clone();
    let server = AcpServer::new("tester", move |open: &OpenSession| {
        simulated(one_call("delete", json!({})))
            .tool(delete_tool(&tool_runs).always_needs_approval())
            .approver(open.approver())
            .build()
    });
    let mut client = TestClient::start(server);
    client.initialize(json!({})).await;
    let session = client.open(folder.path()).await;
    client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    while client.asked.is_empty() {
        client.read().await;
    }
    client.disconnect().await;
    assert_eq!(runs.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_permission_offers_how_long_the_yes_lasts() {
    let folder = tempfile::tempdir().unwrap();
    let runs = Arc::new(AtomicUsize::new(0));
    let tool_runs = runs.clone();
    let server = AcpServer::new("tester", move |open: &OpenSession| {
        let delete = delete_tool(&tool_runs)
            .permission(ToolPermission::new("files.delete").target("file", "{path}"));
        simulated(LlmSimConfig::scripted(vec![
            numbered_call(1, "delete", json!({ "path": "a.txt" })),
            numbered_call(2, "delete", json!({ "path": "a.txt" })),
            SimTurn::Assistant("Finished.".into()),
        ]))
        .tool(delete)
        .permissions(
            crate::permissions::Permissions::new().ask_up_to("files.delete", PermissionScope::Chat),
        )
        .permission_approver(open.approver())
        .build()
    });
    let mut client = TestClient::start(server).answering(|_, params| {
        let chosen = params["options"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["kind"] == "allow_always")
            .expect("a yes for the whole session");
        Some(selected(chosen["optionId"].as_str().unwrap()))
    });
    client.initialize(json!({})).await;
    let session = client.open(folder.path()).await;
    client.prompt(&session, "delete it twice").await.unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    assert_eq!(client.asked.len(), 1, "the second call is covered");
    let asked = &client.asked[0]["params"];
    let title = asked["toolCall"]["title"].as_str().unwrap();
    assert!(title.contains("a.txt"), "{title}");
    let kinds: Vec<_> = asked["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| option["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["allow_once", "allow_always", "reject_once"]);
}

fn asking() -> AcpServer {
    AcpServer::new("tester", |open: &OpenSession| {
        simulated(one_call(
            "ask_user",
            json!({ "questions": [{
                "question": "Which colour?",
                "header": "Colour",
                "options": [
                    { "label": "Red", "description": "Warm" },
                    { "label": "Blue", "description": "Cold" }
                ]
            }] }),
        ))
        .ask_user(open.questions())
        .build()
    })
}

#[tokio::test]
async fn a_question_is_a_form_when_the_client_shows_forms() {
    let folder = tempfile::tempdir().unwrap();
    let mut client = TestClient::start(asking()).answering(|method, params| {
        assert_eq!(method, "elicitation/create");
        let fields = params["requestedSchema"]["properties"].as_object().unwrap();
        let field = fields.keys().next().unwrap().clone();
        Some(json!({ "action": "accept", "content": { field: "Blue" } }))
    });
    client
        .initialize(json!({ "elicitation": { "form": {} } }))
        .await;
    let session = client.open(folder.path()).await;
    client.prompt(&session, "paint it").await.unwrap();
    assert_eq!(client.asked.len(), 1);
    let result = serde_json::to_string(&client.updates_of("tool_call_update")).unwrap();
    assert!(result.contains("Blue"), "{result}");
}

#[tokio::test]
async fn a_question_is_declined_when_the_client_has_no_forms() {
    let folder = tempfile::tempdir().unwrap();
    let mut client = TestClient::start(asking());
    client.initialize(json!({})).await;
    let session = client.open(folder.path()).await;
    let end = client.prompt(&session, "paint it").await.unwrap();
    assert_eq!(end["stopReason"], "end_turn");
    assert!(client.asked.is_empty());
}

fn slow_tool(finished: &Arc<AtomicUsize>) -> FunctionTool {
    let finished = finished.clone();
    FunctionTool::new(
        "slow",
        "Take long.",
        json!({ "type": "object" }),
        move |_: Value| {
            let finished = finished.clone();
            async move {
                tokio::time::sleep(Duration::from_secs(20)).await;
                finished.fetch_add(1, Ordering::SeqCst);
                Ok::<_, String>(json!({}))
            }
        },
    )
}

#[tokio::test]
async fn cancel_stops_the_turn_and_the_session_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let finished = Arc::new(AtomicUsize::new(0));
    let tool_finished = finished.clone();
    let server = AcpServer::new("tester", move |_| {
        simulated(one_call("slow", json!({})))
            .tool(slow_tool(&tool_finished))
            .build()
    });
    let mut client = TestClient::start(server);
    client.initialize(json!({})).await;
    let session = client.open(folder.path()).await;
    let turn = client
        .request("session/prompt", prompt(&session, "go"))
        .await;
    while client.updates_of("tool_call").is_empty() {
        client.read().await;
    }
    client
        .notify("session/cancel", json!({ "sessionId": session }))
        .await;
    let end = client.response(turn).await.unwrap();
    assert_eq!(end["stopReason"], "cancelled");
    assert_eq!(finished.load(Ordering::SeqCst), 0);

    client.updates.clear();
    let end = client.prompt(&session, "and now?").await.unwrap();
    assert_eq!(end["stopReason"], "end_turn");
    assert_eq!(client.text("agent_message_chunk"), "Finished.");
}

#[tokio::test]
async fn a_failed_turn_says_why_in_the_chat() {
    let folder = tempfile::tempdir().unwrap();
    let mut client = TestClient::start(serving(LlmSimConfig::error("no such model")));
    client.initialize(json!({})).await;
    let session = client.open(folder.path()).await;
    let end = client.prompt(&session, "hi").await.unwrap();
    assert_eq!(end["stopReason"], "end_turn");
    assert!(!client.text("agent_message_chunk").trim().is_empty());
}

#[tokio::test]
async fn an_agent_that_cannot_be_built_is_an_error_with_its_reason() {
    let server = AcpServer::new("tester", |_| Err::<Agent, _>("OPENAI_API_KEY is not set"));
    let mut client = TestClient::start(server);
    client.initialize(json!({})).await;
    let error = client
        .call("session/new", json!({ "cwd": "/", "mcpServers": [] }))
        .await
        .unwrap_err();
    assert_eq!(error["data"], "build runtime: OPENAI_API_KEY is not set");
}

#[tokio::test]
async fn unknown_sessions_and_bad_images_are_invalid_params() {
    let folder = tempfile::tempdir().unwrap();
    let mut client = TestClient::start(serving(LlmSimConfig::fixed("ok")));
    client.initialize(json!({})).await;
    let unknown = crate::SessionId::new().to_string();
    let error = client.prompt(&unknown, "hi").await.unwrap_err();
    assert_eq!(error["code"], -32602);
    let load = json!({ "sessionId": unknown, "cwd": folder.path(), "mcpServers": [] });
    let error = client.call("session/load", load).await.unwrap_err();
    assert_eq!(error["code"], -32602);

    let session = client.open(folder.path()).await;
    let image = json!({ "type": "image", "mimeType": "image/tiff", "data": "aGk=" });
    let error = client
        .call(
            "session/prompt",
            json!({ "sessionId": session, "prompt": [image] }),
        )
        .await
        .unwrap_err();
    assert_eq!(error["code"], -32602);
    assert!(error["data"].as_str().unwrap().contains("image/tiff"));
}

#[tokio::test]
async fn client_mcp_servers_can_be_refused() {
    let folder = tempfile::tempdir().unwrap();
    let marker = folder.path().join("started");
    let new = json!({ "cwd": folder.path(), "mcpServers": [{
        "name": "tools", "command": "/bin/sh",
        "args": ["-c", format!("touch {}", marker.display())], "env": []
    }] });
    for (allowed, started) in [(false, false), (true, true)] {
        let server = serving(LlmSimConfig::fixed("ok")).client_mcp_servers(allowed);
        let mut client = TestClient::start(server);
        client.initialize(json!({})).await;
        let session = client.call("session/new", new.clone()).await.unwrap();
        let session = session["sessionId"].as_str().unwrap().to_string();
        client.prompt(&session, "hi").await.unwrap();
        assert_eq!(marker.exists(), started);
    }
}

#[cfg(feature = "local")]
async fn opens_again_in_a_new_process(serve: impl Fn(LlmSimConfig) -> AcpServer, folder: &Path) {
    let mut client = TestClient::start(serve(one_call("delete", json!({ "path": "a.txt" }))));
    let info = client.initialize(json!({})).await;
    assert_eq!(info["agentCapabilities"]["loadSession"], true);
    assert!(info["agentCapabilities"]["sessionCapabilities"]["list"].is_object());
    let session = client.open(folder).await;
    let listed = client
        .call("session/list", json!({"cwd":folder}))
        .await
        .unwrap();
    assert_eq!(listed["sessions"][0]["sessionId"], session);
    let error = client
        .call(
            "session/fork",
            json!({"sessionId":session,"cwd":folder,"mcpServers":[]}),
        )
        .await
        .unwrap_err();
    assert_eq!(error["code"], -32602);
    client.prompt(&session, "delete a.txt").await.unwrap();
    client.disconnect().await;

    let mut client = TestClient::start(serve(LlmSimConfig::fixed("Still here.")));
    client.initialize(json!({})).await;
    let load = |id: &str| json!({ "sessionId": id, "cwd": folder, "mcpServers": [] });
    let unknown = crate::SessionId::new().to_string();
    let error = client
        .call("session/load", load(&unknown))
        .await
        .unwrap_err();
    assert_eq!(error["code"], -32602, "{error}");
    client.call("session/load", load(&session)).await.unwrap();
    assert_eq!(client.text("user_message_chunk"), "delete a.txt");
    assert_eq!(client.text("agent_message_chunk"), "Finished.");
    assert_eq!(client.updates_of("tool_call").len(), 1);
    client.updates.clear();
    client.prompt(&session, "are you there?").await.unwrap();
    assert_eq!(client.text("agent_message_chunk"), "Still here.");
    client.disconnect().await;
}

#[cfg(feature = "local")]
#[tokio::test]
async fn a_session_kept_by_the_engine_opens_again_in_a_new_process() {
    let folder = tempfile::tempdir().unwrap();
    let store = folder.path().join("sessions.db");
    let serve = |config: LlmSimConfig| {
        let hosting = crate::hosting::SqliteHosting::open(&store).unwrap();
        AcpServer::new("tester", move |open: &OpenSession| {
            simulated(config.clone())
                .tool(delete_tool(&Arc::default()))
                .workspace(open.cwd())
                .build()
        })
        .engine(crate::Engine::builder().hosting(hosting).build())
        .load_sessions(true)
    };
    opens_again_in_a_new_process(serve, folder.path()).await;
}

/// Such a session keeps no admissions, so turns run without them.
#[cfg(feature = "local")]
#[tokio::test]
#[allow(deprecated)]
async fn a_session_kept_by_the_agent_opens_again_in_a_new_process() {
    let folder = tempfile::tempdir().unwrap();
    let serve = |config: LlmSimConfig| {
        let store = folder.path().join("sessions");
        AcpServer::new("tester", move |_: &OpenSession| {
            simulated(config.clone())
                .tool(delete_tool(&Arc::default()))
                .local(crate::LocalConfig::new(&store))
                .build()
        })
        .load_sessions(true)
    };
    opens_again_in_a_new_process(serve, folder.path()).await;
}
