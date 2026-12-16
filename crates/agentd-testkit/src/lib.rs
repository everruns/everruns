//! Simulated models and test tools for the chaos and load runs, and the
//! agent definitions the test clients send.
//!
//! The split mirrors production. A node binary is a *host*: it brings model
//! providers and the code behind tools ([`host`]). Agents are data a client
//! sends with each session ([`definition`]); nodes know none of them.
//! Real-model behavior is shown by `examples/assistant`; the simulated
//! models here exist only so failure and scale tests are deterministic and
//! free.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod fake_cp;
pub mod local_sandbox;
pub mod org_token;
pub mod signer;
pub mod stub_mcp;

use std::io::Write;
use std::time::Duration;

use everruns::prelude::*;
use everruns::{LlmSimConfig, OnExhausted, SimToolCall, SimTurn};
use everruns_agentd::StandardHost;
use serde_json::{Value, json};

fn env_ms(name: &str, default: u64) -> Duration {
    Duration::from_millis(
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default),
    )
}

/// Append `session` to the ledger file each time the `work` tool really runs,
/// so a check can compare real executions with `tool.started` events.
fn record(session: &str) {
    if let Ok(path) = std::env::var("AGENTD_LEDGER")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = file.write_all(format!("{session}\n").as_bytes());
    }
}

type WorkHolds =
    parking_lot::Mutex<std::collections::HashMap<String, tokio::sync::oneshot::Receiver<()>>>;
static WORK_HOLDS: std::sync::OnceLock<WorkHolds> = std::sync::OnceLock::new();

/// Pause the next in-process work tool after recording its side effect.
/// Dropping the sender releases it, including when the test unwinds.
pub fn hold_next_work(session: &str) -> tokio::sync::oneshot::Sender<()> {
    let (release, wait) = tokio::sync::oneshot::channel();
    WORK_HOLDS
        .get_or_init(Default::default)
        .lock()
        .insert(session.to_owned(), wait);
    release
}

fn work_tool() -> FunctionTool {
    FunctionTool::with_context(
        "work",
        "Do one unit of work.",
        json!({ "type": "object", "properties": {} }),
        |context, _args: Value| async move {
            let session = context.session_id().to_string();
            record(&session);
            let hold = WORK_HOLDS
                .get()
                .and_then(|holds| holds.lock().remove(&session));
            if let Some(wait) = hold {
                let _ = wait.await;
            } else {
                tokio::time::sleep(env_ms("AGENTD_WORK_MS", 50)).await;
            }
            Ok::<_, String>(json!({ "done": true }))
        },
    )
}

/// A tool a person must approve before it runs (the approval gate).
fn guarded_tool() -> FunctionTool {
    FunctionTool::new(
        "guarded",
        "Change something that needs a person's approval.",
        json!({ "type": "object", "properties": {} }),
        |_args: Value| async move { Ok::<_, String>(json!({ "changed": true })) },
    )
    .always_needs_approval()
}

/// A tool that changes something and says nothing about its risk: the
/// `tool_approval` capability in its protective mode gates it.
fn note_tool() -> FunctionTool {
    FunctionTool::new(
        "note",
        "Write a note.",
        json!({ "type": "object", "properties": {} }),
        |_args: Value| async move { Ok::<_, String>(json!({ "noted": true })) },
    )
}

/// A simulated model that calls `tool`, calls it again once told it was
/// approved (as the Engine asks), then answers.
fn approve_model(tool: &str) -> Model {
    let call = || {
        SimTurn::ToolCalls(vec![SimToolCall {
            name: tool.into(),
            arguments: json!({}),
            id: None,
        }])
    };
    let sim = LlmSimConfig::scripted(vec![
        call(),
        call(),
        SimTurn::Assistant("Changed, as approved.".into()),
    ])
    .with_on_exhausted(OnExhausted::Loop);
    Model::simulated_with_config(sim)
}

fn work_call() -> SimTurn {
    SimTurn::ToolCalls(vec![SimToolCall {
        name: "work".into(),
        arguments: json!({}),
        id: None,
    }])
}

/// A simulated model that calls `work` `steps` times, then answers.
fn worker_model(steps: usize, delay: Option<Duration>) -> Model {
    let mut script: Vec<SimTurn> = (0..steps).map(|_| work_call()).collect();
    script.push(SimTurn::Assistant("All work done.".into()));
    let mut sim = LlmSimConfig::scripted(script).with_on_exhausted(OnExhausted::Loop);
    if let Some(delay) = delay {
        sim = sim.with_response_delay(delay);
    }
    Model::simulated_with_config(sim)
}

/// llmsim with native compaction, the way OpenAI's Responses API compacts:
/// `compact` replaces the history with one opaque item. The engine installs
/// that as a durable checkpoint and later turns send it in place of the
/// messages it covers, so long chats exercise checkpoints end to end.
struct CompactingSim(everruns_llmsim::LlmSimDriver);

#[async_trait::async_trait]
impl everruns::ChatDriver for CompactingSim {
    async fn chat_completion_stream(
        &self,
        endpoint: &everruns::ProviderEndpoint,
        messages: Vec<everruns_contracts::Message>,
        config: &everruns::LlmCallConfig,
    ) -> everruns_contracts::Result<everruns::LlmResponseStream> {
        self.0
            .chat_completion_stream(endpoint, messages, config)
            .await
    }

    fn supports_compact(&self) -> bool {
        true
    }

    async fn compact(
        &self,
        _endpoint: &everruns::ProviderEndpoint,
        request: everruns_contracts::CompactRequest,
    ) -> everruns_contracts::Result<Option<everruns_contracts::CompactResponse>> {
        Ok(Some(everruns_contracts::CompactResponse {
            output: vec![everruns_contracts::CompactOutputItem::Compaction {
                encrypted_content: format!("compacted {} items", request.input.len()),
            }],
            usage: None,
        }))
    }
}

/// A chat model: about a hundred tokens an answer, so a session's context
/// fills (and is compacted) within a few hundred turns.
fn chat_model() -> Model {
    let answer = "Noted; here is what that means for the plan. ".repeat(8);
    Model::new(
        "chat",
        everruns::Provider::new(
            "llmsim",
            CompactingSim(everruns_llmsim::LlmSimDriver::new(LlmSimConfig::fixed(
                answer,
            ))),
        ),
    )
}

/// A model over the session's own workspace: `write <path> <text>` writes a
/// file, `read <path>` reads one, `at <RFC 3339 time> <text>` schedules
/// `text` to arrive then, and the answer after the tool quotes the tool's
/// result. What it plays depends only on the conversation, so any
/// executor, before or after a move, plays the same step.
struct FilesSim;

/// The first words [`FilesSim`] plays.
const FILES_COMMANDS: &[&str] = &[
    "write", "read", "at", "ask", "later", "answer", "mcp", "sh", "call", "tools",
];

#[async_trait::async_trait]
impl everruns::ChatDriver for FilesSim {
    async fn chat_completion_stream(
        &self,
        endpoint: &everruns::ProviderEndpoint,
        messages: Vec<everruns_contracts::Message>,
        config: &everruns::LlmCallConfig,
    ) -> everruns_contracts::Result<everruns::LlmResponseStream> {
        use everruns_contracts::MessageRole;
        let turn = match messages.last() {
            Some(last) if last.role == MessageRole::Tool => {
                SimTurn::Assistant(format!("Result: {}", last.content.to_text()))
            }
            _ => {
                // The newest user message of this turn that says one of the
                // commands: a capability's context update (the `platform`
                // capability's skills note) can follow the person's message.
                // Never an earlier turn's: a scheduled run's message would
                // replay the `at` that scheduled it.
                let said: Vec<String> = messages
                    .iter()
                    .rev()
                    .take_while(|m| m.role != MessageRole::Assistant)
                    .filter(|m| m.role == MessageRole::User)
                    .map(|m| m.content.to_text())
                    .collect();
                // The Framework prepends inline origin and speaker headers;
                // a thread brief may also put commands on their own lines.
                // Interpret that real framing without changing admitted data.
                let command_line = |text: &String| {
                    let mut body = text.as_str();
                    while let Some(rest) = body
                        .strip_prefix('[')
                        .and_then(|header| header.split_once("] ").map(|(_, rest)| rest))
                    {
                        body = rest;
                    }
                    body.lines()
                        .find(|line| {
                            let verb = line.split_whitespace().next().unwrap_or_default();
                            FILES_COMMANDS.contains(&verb)
                        })
                        .map(str::to_owned)
                };
                let text = said
                    .iter()
                    .find_map(command_line)
                    .or(said.first().cloned())
                    .unwrap_or_default();
                let mut words = text.trim().splitn(3, ' ');
                let call = |name: &str, arguments: Value| {
                    SimTurn::ToolCalls(vec![SimToolCall {
                        name: name.into(),
                        arguments,
                        id: None,
                    }])
                };
                match (words.next(), words.next(), words.next()) {
                    (Some("write"), Some(path), content) => call(
                        "write_file",
                        json!({ "path": path, "content": content.unwrap_or_default() }),
                    ),
                    (Some("read"), Some(path), _) => call("read_file", json!({ "path": path })),
                    // Any tool by name, its arguments as JSON (a client's own
                    // tool, which the session declares).
                    (Some("call"), Some(name), arguments) => call(
                        name,
                        arguments
                            .and_then(|a| serde_json::from_str(a).ok())
                            .unwrap_or_else(|| json!({})),
                    ),
                    (Some("at"), Some(time), what) => call(
                        "create_schedule",
                        json!({ "scheduled_at": time, "description": what.unwrap_or("wake up") }),
                    ),
                    // A subagent (a session of this same agent) answers in
                    // the foreground (`ask`) or wakes the parent later
                    // (`later`).
                    (Some(verb @ ("ask" | "later")), Some(_), _) => {
                        let instructions = text.trim()[verb.len()..].trim();
                        let mode = if verb == "ask" {
                            "foreground"
                        } else {
                            "background"
                        };
                        call(
                            "spawn_agent",
                            json!({
                                "name": "helper",
                                "instructions": instructions,
                                "target": { "type": "subagent" },
                                "mode": mode,
                            }),
                        )
                    }
                    // The tools this turn offers, by name.
                    (Some("tools"), _, _) => SimTurn::Assistant(format!(
                        "Tools: {}.",
                        config
                            .tools
                            .iter()
                            .map(|tool| tool.name())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                    (Some("answer"), Some(_), _) => SimTurn::Assistant(format!(
                        "The answer is {}.",
                        text.trim()["answer".len()..].trim()
                    )),
                    // The stub MCP server's `lookup` (`stub_mcp.rs`), by the
                    // name the session's catalog gives it.
                    (Some("mcp"), Some(_), _) => {
                        let query = text.trim()["mcp".len()..].trim();
                        match config
                            .tools
                            .iter()
                            .find(|tool| tool.name().ends_with("lookup"))
                        {
                            Some(tool) => call(tool.name(), json!({ "query": query })),
                            None => SimTurn::Assistant("No MCP lookup tool.".into()),
                        }
                    }
                    // A sandbox's `bash` takes `command`, the in-process
                    // shell's (`bashkit_shell`) `commands`.
                    (Some("sh"), Some(_), _) => {
                        let command = text.trim().trim_start_matches("sh").trim();
                        let parameter = config
                            .tools
                            .iter()
                            .find(|tool| tool.name() == "bash")
                            .filter(|tool| tool.parameters()["properties"]["commands"].is_object())
                            .map_or("command", |_| "commands");
                        call("bash", json!({ parameter: command }))
                    }
                    _ => SimTurn::Assistant("Say write, read, at, ask, mcp or sh.".into()),
                }
            }
        };
        everruns_llmsim::LlmSimDriver::new(LlmSimConfig::scripted(vec![turn]))
            .chat_completion_stream(endpoint, messages, config)
            .await
    }
}

/// Deltas a `stamp` turn streams.
pub const STAMPS: usize = 20;
/// Time between a `stamp` turn's deltas.
pub const STAMP_EVERY: std::time::Duration = std::time::Duration::from_millis(50);

/// A model whose deltas carry the time they were produced.
struct StampSim;

#[async_trait::async_trait]
impl everruns::ChatDriver for StampSim {
    async fn chat_completion_stream(
        &self,
        _endpoint: &everruns::ProviderEndpoint,
        _messages: Vec<everruns_contracts::Message>,
        _config: &everruns::LlmCallConfig,
    ) -> everruns_contracts::Result<everruns::LlmResponseStream> {
        use everruns_contracts::driver_registry::{LlmCompletionMetadata, LlmStreamEvent};
        let stream = futures::stream::unfold(0usize, |n| async move {
            if n > STAMPS {
                return None;
            }
            if n == STAMPS {
                let mut done = LlmCompletionMetadata::default();
                done.prompt_tokens = Some(1);
                done.completion_tokens = Some(STAMPS as u32);
                done.total_tokens = Some(STAMPS as u32 + 1);
                return Some((Ok(LlmStreamEvent::Done(Box::new(done))), n + 1));
            }
            if n > 0 {
                tokio::time::sleep(STAMP_EVERY).await;
            }
            let micros = chrono::Utc::now().timestamp_micros();
            Some((Ok(LlmStreamEvent::TextDelta(format!("@{micros};"))), n + 1))
        });
        Ok(Box::pin(stream))
    }
}

/// A model that says what the person's last message showed it: each
/// image's data URL prefix (`data:image/png;base64`, or the URL) and each
/// file's name, so a test sees what a turn's request carried.
struct EyesSim;

#[async_trait::async_trait]
impl everruns::ChatDriver for EyesSim {
    async fn chat_completion_stream(
        &self,
        endpoint: &everruns::ProviderEndpoint,
        messages: Vec<everruns_contracts::Message>,
        config: &everruns::LlmCallConfig,
    ) -> everruns_contracts::Result<everruns::LlmResponseStream> {
        use everruns_contracts::{LlmContentPart, MessageContent, MessageRole};
        let mut seen = Vec::new();
        let last = messages.iter().rev().find(|m| m.role == MessageRole::User);
        if let Some(MessageContent::Parts(parts)) = last.map(|m| &m.content) {
            for part in parts {
                match part {
                    LlmContentPart::Image { url } => {
                        let head = url.split(',').next().unwrap_or_default();
                        seen.push(format!("image {head}"));
                    }
                    LlmContentPart::File { filename, .. } => {
                        seen.push(format!("file {}", filename.clone().unwrap_or_default()));
                    }
                    _ => {}
                }
            }
        }
        let answer = if seen.is_empty() {
            "Saw nothing.".to_owned()
        } else {
            format!("Saw {}.", seen.join("; "))
        };
        everruns_llmsim::LlmSimDriver::new(LlmSimConfig::scripted(vec![SimTurn::Assistant(answer)]))
            .chat_completion_stream(endpoint, messages, config)
            .await
    }
}

/// The v2 parity verifier's wiring probe (`verifiers/v2-parity`, W1): calls
/// `wiring`, then answers with one JSON line, `{"tools", "registered",
/// "installed"}`: the tools the turn offered the model, the tools registered
/// for it (offered or not), and what the `wiring` tool's context carried
/// (services and extensions, by name).
struct WiringSim;

#[async_trait::async_trait]
impl everruns::ChatDriver for WiringSim {
    async fn chat_completion_stream(
        &self,
        endpoint: &everruns::ProviderEndpoint,
        messages: Vec<everruns_contracts::Message>,
        config: &everruns::LlmCallConfig,
    ) -> everruns_contracts::Result<everruns::LlmResponseStream> {
        use everruns_contracts::MessageRole;
        // The probe's result, wherever it sits: a capability may add a
        // message after it (`current_time` stamps the time). A session here
        // has one turn, so any tool result is this turn's.
        let turn = match messages.iter().rev().find(|m| m.role == MessageRole::Tool) {
            Some(last) => {
                let mut tools: Vec<&str> = config.tools.iter().map(|tool| tool.name()).collect();
                tools.sort_unstable();
                let installed: Value =
                    serde_json::from_str(&last.content.to_text()).unwrap_or(Value::Null);
                SimTurn::Assistant(
                    json!({
                        "tools": tools,
                        "installed": installed["installed"],
                        "registered": installed["registered"],
                    })
                    .to_string(),
                )
            }
            None => SimTurn::ToolCalls(vec![SimToolCall {
                name: "wiring".into(),
                arguments: json!({}),
                id: None,
            }]),
        };
        everruns_llmsim::LlmSimDriver::new(LlmSimConfig::scripted(vec![turn]))
            .chat_completion_stream(endpoint, messages, config)
            .await
    }
}

fn wiring_model() -> Model {
    Model::new("wiring", everruns::Provider::new("llmsim", WiringSim))
}

/// What this call's context carries (services and extensions, by name).
fn wiring_tool() -> FunctionTool {
    FunctionTool::with_context(
        "wiring",
        "Report what this tool call's context carries.",
        json!({ "type": "object", "properties": {} }),
        |context, _args: Value| async move {
            Ok::<_, String>(json!({
                "installed": context.installed(),
                "registered": context.registered_tools(),
            }))
        },
    )
}

fn eyes_model() -> Model {
    Model::new("eyes", everruns::Provider::new("llmsim", EyesSim))
}

fn stamp_model() -> Model {
    Model::new("stamp", everruns::Provider::new("llmsim", StampSim))
}

fn files_model() -> Model {
    Model::new("files", everruns::Provider::new("llmsim", FilesSim))
}

/// A simulated model that hands the message to the member named `worker3`
/// through `delegate`, then reports.
fn lead_model() -> Model {
    let sim = LlmSimConfig::scripted(vec![
        SimTurn::ToolCalls(vec![SimToolCall {
            name: "delegate".into(),
            arguments: json!({ "agent": "worker3", "text": "Do the work." }),
            id: None,
        }]),
        SimTurn::Assistant("The member finished.".into()),
    ])
    .with_on_exhausted(OnExhausted::Loop);
    Model::simulated_with_config(sim)
}

/// Hand work to another agent's session and return its answer.
///
/// The member is one of the agents bundled in the calling session's own
/// definition (`agents`, by name), so the client that defined the lead also
/// defined its members. Hand-off goes over the runtime's own API: the child
/// session and its input get ids derived from this call's idempotency key,
/// so the tool is idempotent. If the lead's executor dies mid-call, resume
/// runs it again, and the retry finds the same child (and its turn) instead
/// of starting a second one.
fn delegate_tool() -> FunctionTool {
    FunctionTool::with_context(
        "delegate",
        "Ask another agent to do a task and wait for its answer.",
        json!({
            "type": "object",
            "properties": { "agent": { "type": "string" }, "text": { "type": "string" } },
            "required": ["agent", "text"]
        }),
        |context, args: Value| async move {
            let key = context
                .idempotency_key()
                .map(str::to_string)
                .unwrap_or_else(|| context.tool_call_id().to_string());
            let derive = |kind: &str| {
                let uuid = uuid::Uuid::new_v5(
                    &uuid::Uuid::NAMESPACE_OID,
                    format!("{kind}:{key}").as_bytes(),
                );
                format!("{kind}_{}", uuid.simple())
            };
            let child = derive("session");
            let base = std::env::var("AGENTD_GATEWAY")
                .map_err(|_| "AGENTD_GATEWAY not set".to_string())?;
            let http = reqwest::Client::builder()
                .no_proxy()
                .build()
                .map_err(|e| e.to_string())?;
            let post = |path: String, body: Value| {
                let http = http.clone();
                let url = format!("http://{base}{path}");
                async move {
                    let response = http
                        .post(url)
                        .json(&body)
                        .send()
                        .await
                        .map_err(|e| e.to_string())?;
                    if !response.status().is_success() {
                        return Err(format!(
                            "{}: {}",
                            response.status(),
                            response.text().await.unwrap_or_default()
                        ));
                    }
                    response.json::<Value>().await.map_err(|e| e.to_string())
                }
            };
            let parent = context.session_id().to_string();
            let definition: Value = http
                .get(format!("http://{base}/v1/sessions/{parent}/agent"))
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            let name = args["agent"].as_str().unwrap_or_default();
            let member = definition["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|agent| agent["name"] == name)
                .cloned()
                .ok_or_else(|| format!("this agent has no member {name}"))?;
            post(
                "/v1/sessions".into(),
                json!({ "id": child, "agent": member }),
            )
            .await?;
            post(
                format!("/v1/sessions/{child}/messages"),
                json!({ "id": derive("message"), "text": args["text"] }),
            )
            .await?;
            loop {
                let view: Value = http
                    .get(format!(
                        "http://{base}/v1/sessions/{child}/wait?turns=1&timeout_ms=30000"
                    ))
                    .send()
                    .await
                    .map_err(|e| e.to_string())?
                    .json()
                    .await
                    .map_err(|e| e.to_string())?;
                if view["turns_completed"].as_u64().unwrap_or(0) >= 1 {
                    break;
                }
            }
            let events: Value = http
                .get(format!("http://{base}/v1/sessions/{child}/events"))
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            let answer = events["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|e| e["type"] == "output.message.completed")
                .filter_map(|e| e["data"]["message"]["content"].as_array())
                .flatten()
                .filter_map(|part| part["text"].as_str())
                .next_back()
                .unwrap_or_default()
                .to_string();
            Ok::<_, String>(json!({ "session": child, "answer": answer }))
        },
    )
    .idempotent()
}

// ------------------------------------------------------------ scenario agent

/// The research notes the Everruns llmsim scenarios read
/// (`/load-test/research.md`).
const RESEARCH: &str =
    "# Research notes\n\nShards hold sessions in memory and replicate them with Raft.\n";

fn scale() -> f64 {
    std::env::var("AGENTD_TOOL_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0)
}

/// A read-only file tool over a fixed `/load-test` tree.
fn file_tool(name: &'static str, description: &'static str) -> FunctionTool {
    FunctionTool::with_context(
        name,
        description,
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string" },
                "offset": { "type": "integer" },
                "limit": { "type": "integer" }
            },
            "required": ["path"]
        }),
        move |context, args: Value| async move {
            record(&context.session_id().to_string());
            tokio::time::sleep(env_ms("AGENTD_FILE_MS", 5).mul_f64(scale())).await;
            let path = args["path"].as_str().unwrap_or("/load-test");
            Ok::<_, String>(match name {
                "list_directory" => json!({ "path": path, "entries": ["research.md"] }),
                "stat_file" => json!({ "path": path, "size": RESEARCH.len(), "kind": "file" }),
                _ => json!({ "path": path, "content": RESEARCH }),
            })
        },
    )
    .idempotent()
}

/// `bash` for the long-tool scenario: honours `sleep N`, scaled by
/// `AGENTD_TOOL_SCALE`, and echoes the rest. Not idempotent, so a cut-off
/// call is reported as interrupted rather than run again.
fn bash_tool() -> FunctionTool {
    FunctionTool::with_context(
        "bash",
        "Run shell commands.",
        json!({
            "type": "object",
            "properties": { "commands": { "type": "string" }, "timeout_ms": { "type": "integer" } },
            "required": ["commands"]
        }),
        |context, args: Value| async move {
            record(&context.session_id().to_string());
            let commands = args["commands"].as_str().unwrap_or_default().to_string();
            let mut output = Vec::new();
            for part in commands.split(';').map(str::trim) {
                if let Some(secs) = part
                    .strip_prefix("sleep ")
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    tokio::time::sleep(Duration::from_secs_f64(secs * scale())).await;
                } else if let Some(text) = part.strip_prefix("echo ") {
                    output.push(text.to_string());
                }
            }
            Ok::<_, String>(json!({ "exit_code": 0, "stdout": output.join("\n") }))
        },
    )
}

/// `blob`: returns `kb` kilobytes of text, for tests of large tool results.
fn blob_tool() -> FunctionTool {
    FunctionTool::with_context(
        "blob",
        "Return a large text.",
        json!({
            "type": "object",
            "properties": { "kb": { "type": "integer" } },
            "required": ["kb"]
        }),
        |_context, args: Value| async move {
            let kb = args["kb"].as_u64().unwrap_or(1) as usize;
            let line = "The quick brown fox jumps over the lazy dog, again and again. ";
            let text: String = line.repeat(kb * 1024 / line.len() + 1);
            Ok::<_, String>(json!({ "text": &text[..kb * 1024] }))
        },
    )
    .idempotent()
}

/// A model that calls `blob` with the size (in KB) given in the message
/// (`blob <kb>`), then answers.
fn blob_model() -> Model {
    Model::new(
        "blob",
        everruns::Provider::new(
            "llmsim",
            CompactingSim(everruns_llmsim::LlmSimDriver::new(BLOB_SIM.clone())),
        ),
    )
}

static BLOB_SIM: std::sync::LazyLock<LlmSimConfig> = std::sync::LazyLock::new(|| {
    let kb: u64 = std::env::var("AGENTD_BLOB_KB")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(64);
    LlmSimConfig::scripted(vec![
        SimTurn::ToolCalls(vec![SimToolCall {
            name: "blob".into(),
            arguments: json!({ "kb": kb }),
            id: None,
        }]),
        SimTurn::Assistant("Read it.".into()),
    ])
    .with_on_exhausted(OnExhausted::Loop)
});

/// The test node's host: simulated models and the test tools.
///
/// Models (`model.provider` = `llmsim`):
/// - `work-1`, `work-3`: call `work` that many times, then answer;
/// - `slow`: `work-1` behind a slow model call (`AGENTD_MODEL_DELAY_MS`);
/// - `cancel-slow`: `work-1` behind a long model call for cancellation tests;
/// - `lead`: delegate to the member `worker3`, then report;
/// - `chat`: a long answer, with no tools, and native compaction;
/// - `files`: writes or reads a workspace file the message names;
/// - `slow-chat`: a plain answer after `AGENTD_MODEL_DELAY_MS` (3 s);
/// - `approve`: calls `guarded`, which waits for a person's approval,
///   then answers;
/// - `gate`: the same with `note`, which the agent's `tool_approval`
///   capability gates;
/// - `stamp`: streams [`STAMPS`] text deltas, each the Unix time in
///   microseconds it was produced (`@<micros>;`), [`STAMP_EVERY`] apart:
///   the streaming latency bench reads them off the wire;
/// - anything else: plays the Everruns llmsim scenario named by a
///   `[[llmsim:<scenario>]]` marker in the message, and otherwise answers
///   "done.".
///   Scenario steps depend only on the conversation, so a turn resumed on
///   another executor plays the same step.
pub fn host() -> StandardHost {
    everruns_agentd_hosted::host()
        .provider("llmsim", |model| {
            Some(match model {
                "work-1" => worker_model(1, None),
                "work-3" => worker_model(3, None),
                "slow" => worker_model(1, Some(env_ms("AGENTD_MODEL_DELAY_MS", 3000))),
                "cancel-slow" => worker_model(1, Some(Duration::from_secs(30))),
                "lead" => lead_model(),
                "chat" => chat_model(),
                "blob" => blob_model(),
                "files" => files_model(),
                "stamp" => stamp_model(),
                "eyes" => eyes_model(),
                "wiring" => wiring_model(),
                "approve" => approve_model("guarded"),
                "gate" => approve_model("note"),
                // A plain answer that takes `AGENTD_MODEL_DELAY_MS`: a turn
                // to cancel, for an agent the control plane defines.
                "slow-chat" => Model::simulated_with_config(
                    LlmSimConfig::fixed("Thought about it for a while.")
                        .with_response_delay(env_ms("AGENTD_MODEL_DELAY_MS", 3000)),
                ),
                _ => Model::simulated("done."),
            })
        })
        .tool(work_tool)
        .tool(guarded_tool)
        .tool(note_tool)
        .tool(delegate_tool)
        .tool(|| file_tool("list_directory", "List a directory."))
        .tool(|| file_tool("read_file", "Read a file."))
        .tool(|| file_tool("stat_file", "Describe a file."))
        .tool(bash_tool)
        .tool(blob_tool)
        .tool(wiring_tool)
        .egress(std::sync::Arc::new(stub_mcp::StubMcpEgress::over_runtime()))
}

// ------------------------------------------------------------ client side

/// The `tools` entries for `names`, from the host's own schemas (a real
/// client would read them from `GET /v1/tools`).
#[expect(
    clippy::expect_used,
    reason = "the names are this file's own test tools; a missing one is a typo the first run must stop on"
)]
fn tools(names: &[&str]) -> Vec<Value> {
    let all = host().tool_definitions();
    names
        .iter()
        .map(|name| {
            all.iter()
                .find(|tool| tool["name"] == *name)
                .cloned()
                .expect("a test tool")
        })
        .collect()
}

fn agent(name: &str, instructions: &str, model: &str, tool_names: &[&str]) -> Value {
    json!({
        "name": name,
        "instructions": instructions,
        "model": { "provider": "llmsim", "model": model },
        "tools": tools(tool_names),
    })
}

/// The agent definitions the test clients send, by name:
/// - `echo`: answers;
/// - `worker`, `worker3`: one or three `work` steps, then an answer;
/// - `slow`: one step behind a slow model call;
/// - `sim`: plays the llmsim scenario named in each message, with file and
///   shell tools;
/// - `chat`: answers, with context compaction (for long sessions);
/// - `files`: writes and reads its workspace (`write <path> <text>`,
///   `read <path>`) and schedules its own runs (`at <time> <text>`);
/// - `sandbox`: the same in a managed sandbox on this machine, and runs
///   `sh <command>` there;
/// - `team`: `files`, with subagents (`ask <text>`, `later <text>`);
/// - `mcp`: `files`, with the stub MCP server (`mcp <query>`);
/// - `lead`: hands each message to its bundled member `worker3`;
/// - `threads`: `files`, with Threads (`call start_thread {...}`; a thread
///   plays the command in its brief, such as `call finish {...}`).
pub fn definition(name: &str) -> Option<Value> {
    Some(match name {
        "echo" => agent("echo", "Answer.", "echo", &[]),
        // Deltas stamped with the time they were made (the latency bench).
        "stamp" => agent("stamp", "Answer.", "stamp", &[]),
        // Says which images and files the person's message showed it.
        "eyes" => agent("eyes", "Answer.", "eyes", &[]),
        // Reports the tools it is offered and what a tool's context carries
        // (the v2 parity verifier's wiring diff).
        "wiring" => agent("wiring", "Answer.", "wiring", &["wiring"]),
        // Calls a tool that waits for a person's approval.
        "approve" => agent("approve", "Ask, then change.", "approve", &["guarded"]),
        // Its `tool_approval` capability gates a state-changing tool.
        "gate" => {
            let mut gate = agent("gate", "Ask, then change.", "gate", &["note"]);
            gate["capabilities"] = json!([{
                "ref": "tool_approval",
                "config": { "mode": "protective" }
            }]);
            gate
        }
        "worker" => agent("worker", "Do the work, then report.", "work-1", &["work"]),
        "worker3" => agent("worker3", "Do the work, then report.", "work-3", &["work"]),
        "slow" => agent("slow", "Do the work, then report.", "slow", &["work"]),
        "cancel-slow" => agent(
            "cancel-slow",
            "Do the work, then report.",
            "cancel-slow",
            &["work"],
        ),
        "sim" => agent(
            "sim",
            "Research with the file tools, then answer.",
            "scenarios",
            &["list_directory", "read_file", "stat_file", "bash"],
        ),
        "chat" => {
            // Many short turns that keep the context growing, so the engine
            // compacts it (a checkpoint) every few hundred turns.
            let mut chat = agent("chat", "Answer.", "chat", &[]);
            chat["capabilities"] = json!([{
                "ref": "compaction",
                "config": { "strategy": "native", "budget_percent": 0.1 }
            }]);
            chat
        }
        "blob" => {
            // A large tool result each turn (`AGENTD_BLOB_KB` on the node).
            let mut blob = agent("blob", "Read, then answer.", "blob", &["blob"]);
            blob["capabilities"] = json!([{
                "ref": "compaction",
                "config": { "strategy": "native", "budget_percent": 0.1 }
            }]);
            blob
        }
        "files" => {
            // The session's durable workspace, through the Framework's own
            // file tools.
            let mut files = agent("files", "Use the files.", "files", &[]);
            files["capabilities"] =
                json!([{ "ref": "session_file_system" }, { "ref": "session_schedule" }]);
            files
        }
        "team" => {
            // `files`, with Spawn agents: sessions of the same agent, placed
            // wherever the gateway puts them.
            let mut team = agent("team", "Ask a helper.", "files", &[]);
            team["capabilities"] = json!([{ "ref": "spawn_agents" }]);
            team
        }
        "threads" => {
            // `files`, with Threads: children of this same agent working
            // assignments the parent holds.
            let mut threads = agent("threads", "Hand work to threads.", "files", &[]);
            threads["capabilities"] = json!([{ "ref": "threads" }]);
            threads
        }
        "mcp" => {
            // `files`, with the stub MCP server (`stub_mcp.rs`): `mcp <query>`
            // calls its `lookup`.
            let mut mcp = agent("mcp", "Look it up.", "files", &[]);
            mcp["mcpServers"] = json!({ "stub": { "url": stub_mcp::URL } });
            mcp
        }
        "sandbox" => {
            // A managed sandbox on this machine (`local_sandbox`): `sh
            // <command>` runs in it, `write`/`read` use its file tools.
            let mut sandbox = agent("sandbox", "Use the sandbox.", "files", &[]);
            sandbox["capabilities"] = json!([local_sandbox::capability(0, 0)]);
            sandbox
        }
        "scripts" => {
            // The shell (`tools scripts`), for saved-script runs.
            let mut scripts = agent("scripts", "Use the shell.", "files", &[]);
            scripts["capabilities"] = json!([{ "ref": "shell_code_mode" }]);
            scripts
        }
        "lead" => {
            let mut lead = agent("lead", "Delegate, then report.", "lead", &["delegate"]);
            lead["agents"] = json!([definition("worker3")?]);
            lead
        }
        _ => return None,
    })
}

mod runtime_host;
pub use runtime_host::host_with_catalog;
