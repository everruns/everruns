//! Named load-test scenarios: a `[[llmsim:<name>]]` marker in the user message
//! (or an `llmsim-scenario-<name>` model id) plays a scripted conversation
//! from llmsim's scenario engine (tool rounds, long answers, reasoning, slow
//! first tokens, stalls, a 429, a dropped stream).
//!
//! Decisions:
//! - Step selection is llmsim's pure `resolve`: it counts the assistant
//!   replies since the marked user message, so thousands of concurrent
//!   sessions share one driver with no cursor, and any worker or restart
//!   plays the same step.
//! - The built-in set is llmsim's starter library (`ScenarioSet::builtin()`),
//!   so new or retuned scenarios arrive with an llmsim bump. Timing comes from
//!   production observations (first token 0.8 to 1.3 s, about 65 tokens/s).
//!   `luna-agent`, `sol-agent` and `muse-agent` play the same tool-using turn
//!   at timings measured on 2026-10-28 (Luna: first token 2.9 s, 108 tokens/s;
//!   Sol: 2 s, 46 tokens/s; Muse Spark 1.3 Contributor in production: 12.7 s,
//!   136 tokens/s), so a load test can ask how capacity changes with the model.
//! - `subagent-fanout` lives here (`scenarios/`), not in llmsim, because it
//!   drives everruns' own `spawn_agent` tool: three foreground subagents at
//!   once, each playing a built-in scenario from its instructions' marker.
//! - A step that needs a tool, played on a call that offers none (titles,
//!   compaction and other side calls carry the user message but no tools),
//!   falls back to the driver's normal answer instead of failing that call.
//! - A cut stream ends with an in-stream `Error` event after the given number
//!   of tokens and no `Done`, the way the HTTP drivers report a connection
//!   that drops mid-stream, so the agent loop handles it as it would a real
//!   provider.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use everruns_contracts::driver_registry::{
    LlmCompletionMetadata, LlmStreamEvent, Message, MessageRole,
};
use everruns_contracts::error::{AgentLoopError, LlmErrorKind, Result};
use everruns_contracts::reasoning::{ReasoningContentPart, ReasoningText};
use everruns_contracts::tool_types::{ToolCall, ToolDefinition};
use futures::StreamExt;
use futures::stream::{self, BoxStream};

use crate::prompt_cache::PromptUsage;
use llmsim::latency::{DEFAULT_PREFILL_US_PER_TOKEN, LatencyProfile};
use llmsim::scenario::{
    self, AttemptOutcome, AttemptTracker, ConversationMessage, ResolveError, ScenarioSet,
    StepError, ToolSpec,
};
use llmsim::scenario_stream::{Pacing, word_tokens};
use llmsim::{SimError, SimTurn};

/// Scenarios for everruns features llmsim does not know about, such as
/// subagents, and the coding-agent load of the 1M agents verifier
/// (`coding-profile.json`, generated from measured coding sessions by
/// `verifiers/agents-1m/workload/generate.py`, which agents-75k keeps an
/// identical copy of; do not edit by hand). They are parsed by
/// `local_scenarios_are_valid`.
const LOCAL_SCENARIOS: [&str; 3] = [
    include_str!("../scenarios/subagent-fanout.json"),
    include_str!("../scenarios/coding-profile.json"),
    include_str!("../scenarios/dreaming-empty.json"),
];

static BUILTIN_SET: LazyLock<ScenarioSet> = LazyLock::new(|| {
    let mut set = ScenarioSet::builtin();
    for json in LOCAL_SCENARIOS {
        if let Ok(local) = ScenarioSet::from_json(json) {
            set.extend_replacing(local);
        }
    }
    set
});

/// Names of the built-in scenarios a marker can select.
pub fn builtin_scenario_names() -> Vec<String> {
    BUILTIN_SET.names()
}

/// Attempt counts for `fail_first` steps, shared by clones of one driver.
#[derive(Clone, Default)]
pub(crate) struct Attempts(Arc<AttemptTracker>);

/// The scenario stream for this call, or `None` when no scenario applies.
pub(crate) fn play(
    messages: &[Message],
    tools: &[ToolDefinition],
    model: &str,
    latency: LatencyProfile,
    prompt: PromptUsage,
    extra_ttft: Duration,
    attempts: &Attempts,
) -> Option<Result<BoxStream<'static, Result<LlmStreamEvent>>>> {
    let conversation: Vec<ConversationMessage> = messages.iter().map(conversation).collect();
    let specs: Vec<ToolSpec> = tools
        .iter()
        .map(|tool| ToolSpec {
            name: tool.name().to_string(),
            // Simulation generates arguments locally, including for deferred
            // tools whose provider-facing schema is only a discovery stub.
            parameters: Some(tool.full_parameters().clone()),
        })
        .collect();
    let resolution = match scenario::resolve(&conversation, &specs, Some(model), &BUILTIN_SET) {
        Ok(resolution) => resolution?,
        Err(ResolveError::NoToolsOffered { .. }) => return None,
        Err(err) => {
            return Some(Err(AgentLoopError::llm_kind(
                LlmErrorKind::InvalidRequest,
                err.to_string(),
            )));
        }
    };

    // Under a retry host the attempt number is the turn's durable one: a
    // retry may resume in another process, whose own count would start over
    // and make `fail_first` fail every attempt there.
    let attempt = everruns_contracts::durable_retry::attempt_index()
        .unwrap_or_else(|| attempts.0.next_attempt(resolution.fingerprint));
    let cut_after = match resolution.outcome(attempt) {
        AttemptOutcome::Fail(err) => return Some(Err(step_error(&err))),
        AttemptOutcome::Respond { cut_after_tokens } => cut_after_tokens,
    };
    let (text, calls) = match resolution.turn {
        SimTurn::Assistant { text } => (text, Vec::new()),
        SimTurn::ToolCalls { calls } => (String::new(), calls),
        SimTurn::Mixed { text, calls } => (text, calls),
        // Error steps always fail in `outcome`, so this is unreachable.
        SimTurn::Error(err) => return Some(Err(sim_error(&err, None))),
    };
    let tool_calls: Vec<ToolCall> = calls
        .into_iter()
        .enumerate()
        .map(|(i, call)| ToolCall {
            id: call
                .id
                .unwrap_or_else(|| format!("call_llmsim_{}_{i}", resolution.fingerprint)),
            name: call.name,
            arguments: call.arguments,
        })
        .collect();

    // Plan every event with the wait before it, then play the plan.
    let pacing = if instant() {
        let mut timing = resolution.timing;
        timing.ttft = Some(Duration::ZERO);
        timing.inter_token = Some(Duration::ZERO);
        timing.stall = None;
        Pacing::new(timing, LatencyProfile::instant())
    } else {
        Pacing::new(resolution.timing, latency)
    };
    let reasoning = resolution.reasoning.unwrap_or_default();
    let reasoning_tokens = word_tokens(&reasoning);
    let answer_tokens = word_tokens(&text);
    let completion_tokens = (reasoning_tokens.len() + answer_tokens.len()) as u32;
    let mut plan: Vec<(Duration, Result<LlmStreamEvent>)> = Vec::new();
    let tokens = reasoning_tokens
        .into_iter()
        .map(|delta| LlmStreamEvent::ReasoningDelta {
            delta,
            summary: false,
        })
        .chain(answer_tokens.into_iter().map(LlmStreamEvent::TextDelta));
    let mut reasoning_open = !reasoning.is_empty();
    for (emitted, event) in tokens.enumerate() {
        if cut_after.is_some_and(|cut| emitted >= cut) {
            plan.push((
                Duration::ZERO,
                // Worded as a provider server error, so the runtime retries
                // it the way it retries a real connection cut mid-answer.
                Ok(LlmStreamEvent::Error(
                    "server_error: llmsim scenario cut the stream"
                        .to_string()
                        .into(),
                )),
            ));
            return Some(Ok(play_plan(with_prefill(plan, prompt, extra_ttft))));
        }
        // Close the reasoning block before the first answer token.
        if reasoning_open && matches!(event, LlmStreamEvent::TextDelta(_)) {
            plan.push((Duration::ZERO, Ok(reasoning_item(&reasoning))));
            reasoning_open = false;
        }
        let wait = if emitted == 0 {
            pacing.ttft()
        } else {
            pacing.before_token(emitted)
        };
        plan.push((wait, Ok(event)));
    }
    if reasoning_open {
        plan.push((Duration::ZERO, Ok(reasoning_item(&reasoning))));
    }
    if !tool_calls.is_empty() {
        plan.push((
            tool_call_wait(&pacing, &tool_calls, completion_tokens == 0),
            Ok(LlmStreamEvent::ToolCalls(tool_calls)),
        ));
    }
    let mut metadata = LlmCompletionMetadata::default();
    metadata.prompt_tokens = Some(prompt.prompt_tokens());
    metadata.cache_read_tokens = prompt.cache_read_tokens();
    metadata.completion_tokens = Some(completion_tokens);
    metadata.total_tokens = Some(prompt.uncached + prompt.cached + completion_tokens);
    metadata.model = Some(model.to_string());
    metadata.response_model = Some(model.to_string());
    metadata.finish_reason = Some("stop".to_string());
    plan.push((Duration::ZERO, Ok(LlmStreamEvent::Done(Box::new(metadata)))));
    Some(Ok(play_plan(with_prefill(plan, prompt, extra_ttft))))
}

/// Reading the prompt comes before anything the model writes. Scenarios model
/// hosted providers, so they use llmsim's default prefill rate even on the
/// instant `llmsim-default` model. `extra` is provider back-pressure from the
/// model's conditions.
fn with_prefill(
    mut plan: Vec<(Duration, Result<LlmStreamEvent>)>,
    prompt: PromptUsage,
    extra: Duration,
) -> Vec<(Duration, Result<LlmStreamEvent>)> {
    if let Some((wait, _)) = plan.first_mut() {
        *wait += prompt.prefill(DEFAULT_PREFILL_US_PER_TOKEN) + extra;
    }
    plan
}

/// Time a model spends writing tool calls: their arguments are output tokens
/// too, about four characters each, and a reply that is only tool calls still
/// waits for its first token. Without this a tool-only step answered at once,
/// so tool-heavy scenarios ran far faster than any real model.
fn tool_call_wait(pacing: &Pacing, calls: &[ToolCall], first_output: bool) -> Duration {
    let tokens: usize = calls
        .iter()
        .map(|call| (call.name.len() + call.arguments.to_string().len()).div_ceil(4))
        .sum();
    let start = if first_output {
        pacing.ttft()
    } else {
        Duration::ZERO
    };
    start + pacing.inter_token() * tokens as u32
}

fn play_plan(
    plan: Vec<(Duration, Result<LlmStreamEvent>)>,
) -> BoxStream<'static, Result<LlmStreamEvent>> {
    stream::iter(plan)
        .then(|(wait, event)| async move {
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            event
        })
        .boxed()
}

fn conversation(message: &Message) -> ConversationMessage {
    let text = message.content_as_text();
    // Runtime facts use a user-role fallback on providers without scoped system
    // messages. They are context, not a new human turn: otherwise a current-time
    // block hides the scenario marker and resets tool-round progress. Only the
    // simulator's resolver sees this normalization; provider input is unchanged.
    let facts = message.role == MessageRole::User
        && text.trim().starts_with("<facts>\n")
        && text.trim().ends_with("\n</facts>");
    let role = match message.role {
        MessageRole::User if facts => scenario::MessageRole::System,
        MessageRole::System => scenario::MessageRole::System,
        MessageRole::User => scenario::MessageRole::User,
        MessageRole::Assistant => scenario::MessageRole::Assistant,
        MessageRole::Tool => scenario::MessageRole::Tool,
    };
    let ids = message
        .tool_calls
        .iter()
        .flatten()
        .map(|call| call.id.clone())
        .chain(message.tool_call_id.clone());
    ConversationMessage::new(role, text).with_tool_call_ids(ids)
}

fn reasoning_item(text: &str) -> LlmStreamEvent {
    LlmStreamEvent::ReasoningItem(
        ReasoningContentPart::opaque("llmsim")
            .with_item_id("rs_llmsim_scenario")
            .with_encrypted(crate::replay::encrypted_payload(word_tokens(text).len()))
            .with_text(ReasoningText::Plain {
                text: text.to_string(),
            }),
    )
}

fn step_error(err: &StepError) -> AgentLoopError {
    sim_error(&err.error, err.retry_after_secs())
}

fn sim_error(err: &SimError, retry_after_secs: Option<u64>) -> AgentLoopError {
    let error = match err {
        SimError::RateLimit => AgentLoopError::llm_kind(
            LlmErrorKind::RateLimited,
            "llmsim scenario: rate limit exceeded",
        ),
        SimError::Timeout => {
            AgentLoopError::llm_kind(LlmErrorKind::Unavailable, "llmsim scenario: timed out")
        }
        SimError::InvalidRequest { message } => {
            AgentLoopError::llm_kind(LlmErrorKind::InvalidRequest, message.clone())
        }
        SimError::Other {
            message,
            status_code,
        } => {
            let kind = if status_code.unwrap_or(500) >= 500 {
                LlmErrorKind::Unavailable
            } else {
                LlmErrorKind::Other
            };
            AgentLoopError::llm_kind(kind, message.clone())
        }
    };
    match retry_after_secs {
        Some(secs) => error.with_retry_after_secs(secs),
        None => error,
    }
}

/// Whether scenarios play without their timing (`LLMSIM_INSTANT`): their
/// text, tool calls and outputs unchanged, no waits.
///
/// Decision: for memory benches only. The coding scenarios replay a real
/// model's pace (about 80 s a turn), so 25,000 coding sessions took about
/// 35 hours at the executors' concurrency; what a shard holds depends on
/// the history, not on how long it took to write (75k verifier G1).
fn instant() -> bool {
    static INSTANT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *INSTANT.get_or_init(|| std::env::var("LLMSIM_INSTANT").is_ok_and(|v| v == "1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_tool() -> ToolDefinition {
        ToolDefinition::function(
            "read_file",
            "Read a file",
            serde_json::json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"],
            }),
        )
    }

    /// Play one call and collect its events; `None` when no scenario applies.
    async fn call(
        messages: &[Message],
        tools: &[ToolDefinition],
        attempts: &Attempts,
    ) -> Option<Result<Vec<Result<LlmStreamEvent>>>> {
        let played = play(
            messages,
            tools,
            "llmsim-default",
            LatencyProfile::instant(),
            PromptUsage::default(),
            Duration::ZERO,
            attempts,
        )?;
        Some(match played {
            Ok(stream) => Ok(stream.collect().await),
            Err(err) => Err(err),
        })
    }

    fn text(events: &[Result<LlmStreamEvent>]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                Ok(LlmStreamEvent::TextDelta(t)) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    fn tool_calls(events: &[Result<LlmStreamEvent>]) -> Vec<ToolCall> {
        events
            .iter()
            .find_map(|e| match e {
                Ok(LlmStreamEvent::ToolCalls(calls)) => Some(calls.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    fn is_done(events: &[Result<LlmStreamEvent>]) -> bool {
        matches!(events.last(), Some(Ok(LlmStreamEvent::Done(_))))
    }

    /// Append the assistant reply and its tool results, as the loop would.
    fn record(messages: &mut Vec<Message>, events: &[Result<LlmStreamEvent>]) {
        let calls = tool_calls(events);
        let mut reply = Message::text(MessageRole::Assistant, text(events));
        if !calls.is_empty() {
            reply.tool_calls = Some(calls.clone());
        }
        messages.push(reply);
        for c in calls {
            let mut result = Message::text(MessageRole::Tool, "ok");
            result.tool_call_id = Some(c.id);
            messages.push(result);
        }
    }

    #[tokio::test]
    async fn deferred_tools_use_the_original_argument_schema() {
        let mut tool = read_tool();
        let ToolDefinition::ClientSide(ref mut definition) = tool else {
            unreachable!();
        };
        definition.full_parameters = Some(definition.parameters.clone());
        definition.parameters = serde_json::json!({"type": "object", "properties": {}});
        let messages = [Message::text(
            MessageRole::User,
            "Read the repo [[llmsim:research-3-tools speed=0.001]]",
        )];
        let events = call(&messages, &[tool], &Attempts::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            tool_calls(&events)[0].arguments,
            serde_json::json!({"path": "."})
        );
    }

    #[tokio::test]
    async fn file_research_uses_explicit_local_fixture_arguments() {
        let tools: Vec<_> = ["list_directory", "read_file", "stat_file"]
            .into_iter()
            .map(|name| {
                ToolDefinition::function(name, "Local file tool", read_tool().parameters().clone())
            })
            .collect();
        let mut messages = vec![Message::text(
            MessageRole::User,
            "Research [[llmsim:file-research speed=0.001]]",
        )];
        for names in [
            vec!["list_directory"],
            vec!["read_file"],
            vec!["stat_file", "read_file"],
        ] {
            let events = call(&messages, &tools, &Attempts::default())
                .await
                .unwrap()
                .unwrap();
            let calls = tool_calls(&events);
            assert_eq!(
                calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
                names
            );
            for c in calls {
                let path = if c.name == "list_directory" {
                    "/load-test"
                } else {
                    "/load-test/research.md"
                };
                assert_eq!(c.arguments, serde_json::json!({"path": path}));
            }
            record(&mut messages, &events);
        }
        let answer = call(&messages, &tools, &Attempts::default())
            .await
            .unwrap()
            .unwrap();
        assert!(tool_calls(&answer).is_empty());
        assert_eq!(text(&answer).split_whitespace().count(), 600);
    }

    #[tokio::test]
    async fn runtime_facts_preserve_scenario_selection_and_tool_progress() {
        let attempts = Attempts::default();
        let facts = Message::text(
            MessageRole::User,
            "<facts>\n- current_time: 2026-10-29T00:00:00Z\n</facts>",
        );
        let tools = [read_tool()];
        let mut messages = vec![
            Message::text(
                MessageRole::User,
                "Research [[llmsim:console-file-research speed=0.001]]",
            ),
            facts.clone(),
        ];
        for expected in [1, 1, 2] {
            let events = call(&messages, &tools, &attempts)
                .await
                .expect("runtime facts must not hide the human scenario marker")
                .unwrap();
            let calls = tool_calls(&events);
            assert_eq!(calls.len(), expected);
            for tool in calls {
                assert_eq!(tool.name, "read_file");
                assert_eq!(tool.arguments["path"], "/load-test/research.md");
                assert!(
                    tool.arguments["human_intent"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty())
                );
            }
            record(&mut messages, &events);
            messages.push(facts.clone());
        }
        let answer = call(&messages, &tools, &attempts).await.unwrap().unwrap();
        assert!(tool_calls(&answer).is_empty());
        assert_eq!(text(&answer).split_whitespace().count(), 600);
        record(&mut messages, &answer);
        messages.push(Message::text(MessageRole::User, "A new unmarked user turn"));
        messages.push(facts);
        assert!(call(&messages, &tools, &attempts).await.is_none());
    }

    #[tokio::test]
    async fn marker_plays_steps_counted_from_the_conversation() {
        let attempts = Attempts::default();
        let tools = [read_tool()];
        let mut messages = vec![Message::text(
            MessageRole::User,
            "Summarise the repo [[llmsim:research-3-tools speed=0.001]]",
        )];

        // Three tool rounds (1, 1, 2 calls), then the answer.
        for expected_calls in [1, 1, 2] {
            let events = call(&messages, &tools, &attempts).await.unwrap().unwrap();
            let calls = tool_calls(&events);
            assert_eq!(calls.len(), expected_calls);
            assert!(calls.iter().all(|c| c.name == "read_file"));
            assert_eq!(calls[0].arguments, serde_json::json!({"path": "."}));
            assert!(calls[0].id.starts_with("call_llmsim_research-3-tools_"));
            assert!(is_done(&events));
            record(&mut messages, &events);
        }
        let answer = call(&messages, &tools, &attempts).await.unwrap().unwrap();
        assert!(tool_calls(&answer).is_empty());
        assert_eq!(text(&answer).split_whitespace().count(), 600);

        // A fresh session replays the same plan: no shared cursor.
        let fresh = [messages[0].clone()];
        let replay = call(&fresh, &tools, &attempts).await.unwrap().unwrap();
        assert_eq!(tool_calls(&replay).len(), 1);
    }

    #[test]
    fn local_scenarios_are_valid() {
        for json in LOCAL_SCENARIOS {
            ScenarioSet::from_json(json).unwrap();
        }
        let names = builtin_scenario_names();
        assert!(names.iter().any(|n| n == "subagent-fanout"));
        assert!(names.iter().any(|n| n == "coding-p50"));
        assert!(names.iter().any(|n| n == "coding-p99"));
    }

    #[tokio::test(start_paused = true)]
    async fn fanout_spawns_three_subagents_with_their_own_markers() {
        let tools = vec![ToolDefinition::function(
            "spawn_agent",
            "Delegate a task",
            serde_json::json!({"type": "object"}),
        )];
        let messages = [Message::text(
            MessageRole::User,
            "go [[llmsim:subagent-fanout]]",
        )];
        let attempts = Attempts::default();
        let spawn = call(&messages, &tools, &attempts).await.unwrap().unwrap();
        let calls = tool_calls(&spawn);
        assert_eq!(calls.len(), 3);
        for call in &calls {
            assert_eq!(call.name, "spawn_agent");
            let instructions = call.arguments["instructions"].as_str().unwrap();
            assert!(
                scenario::parse_marker(instructions).is_some(),
                "{instructions}"
            );
        }
    }

    #[test]
    fn builtin_set_has_the_agent_scenarios() {
        for name in [
            "luna-agent",
            "sol-agent",
            "muse-agent",
            "long-tool",
            "coding-agent",
            "tool-trouble",
        ] {
            assert!(builtin_scenario_names().iter().any(|n| n == name), "{name}");
        }
    }

    /// A reply that is only tool calls still waits for its first token and
    /// for the arguments to be written, as a real model does.
    #[tokio::test(start_paused = true)]
    async fn tool_only_steps_take_model_time() {
        let tools: Vec<_> = ["list_directory", "read_file", "stat_file"]
            .into_iter()
            .map(|name| {
                ToolDefinition::function(name, "Local file tool", read_tool().parameters().clone())
            })
            .collect();
        let mut messages = vec![Message::text(MessageRole::User, "go [[llmsim:sol-agent]]")];
        let first = call(&messages, &tools, &Attempts::default())
            .await
            .unwrap()
            .unwrap();
        record(&mut messages, &first);
        let started = tokio::time::Instant::now();
        let second = call(&messages, &tools, &Attempts::default())
            .await
            .unwrap()
            .unwrap();
        assert!(text(&second).is_empty());
        assert_eq!(tool_calls(&second).len(), 1);
        // Sol-like: first token after 1.5 to 2.5 s.
        assert!(
            started.elapsed() >= Duration::from_millis(1500),
            "{:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn long_tool_runs_shell_commands_that_hold_the_turn() {
        let bash = ToolDefinition::function(
            "bash",
            "Run a script",
            serde_json::json!({
                "type": "object",
                "properties": {"commands": {"type": "string"}, "timeout_ms": {"type": "integer"}},
                "required": ["commands"],
            }),
        );
        let tools = [bash];
        let mut messages = vec![Message::text(
            MessageRole::User,
            "check [[llmsim:long-tool speed=0.001]]",
        )];
        for _ in 0..2 {
            let events = call(&messages, &tools, &Attempts::default())
                .await
                .unwrap()
                .unwrap();
            let calls = tool_calls(&events);
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].name, "bash");
            let script = calls[0].arguments["commands"].as_str().unwrap();
            assert!(script.starts_with("sleep 25"), "{script}");
            // 25 s stays under the virtual shell's 30 s execution limit.
            assert_eq!(calls[0].arguments["timeout_ms"], 60000);
            record(&mut messages, &events);
        }
        let answer = call(&messages, &tools, &Attempts::default())
            .await
            .unwrap()
            .unwrap();
        assert!(tool_calls(&answer).is_empty());
    }

    #[tokio::test]
    async fn no_marker_or_no_tools_leaves_the_call_to_the_driver() {
        let attempts = Attempts::default();
        let plain = [Message::text(MessageRole::User, "hello")];
        assert!(call(&plain, &[read_tool()], &attempts).await.is_none());

        // A side call (title, compaction) carries the marker but no tools.
        let marked = [Message::text(
            MessageRole::User,
            "hi [[llmsim:research-3-tools]]",
        )];
        assert!(call(&marked, &[], &attempts).await.is_none());
    }

    #[tokio::test]
    async fn unknown_scenario_is_an_invalid_request() {
        let messages = [Message::text(MessageRole::User, "[[llmsim:nope]]")];
        let err = call(&messages, &[], &Attempts::default())
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(err.llm_error_kind(), Some(LlmErrorKind::InvalidRequest));
        assert!(err.to_string().contains("chat-short"), "{err}");
    }

    /// A retry host that holds nothing: enough to put a call in its scope.
    struct NoCheckpoints;

    #[async_trait::async_trait]
    impl everruns_contracts::durable_retry::RetryHost for NoCheckpoints {
        async fn now_ms(&self) -> everruns_contracts::error::Result<i64> {
            Ok(0)
        }
        async fn load(
            &self,
            _: &str,
        ) -> everruns_contracts::error::Result<
            Option<everruns_contracts::durable_retry::RetryCheckpoint>,
        > {
            Ok(None)
        }
        async fn save(
            &self,
            _: &str,
            _: &everruns_contracts::durable_retry::RetryCheckpoint,
        ) -> everruns_contracts::error::Result<()> {
            Ok(())
        }
        async fn schedule(&self, _: i64) -> everruns_contracts::error::Result<()> {
            Ok(())
        }
    }

    /// A parked retry resumes on another executor, whose driver never saw
    /// the first attempt: under a retry host `fail_first` counts the turn's
    /// durable attempts, so the retry succeeds there instead of failing as
    /// that process's "first" attempt.
    #[tokio::test]
    async fn fail_first_counts_durable_attempts_across_processes() {
        use everruns_contracts::durable_retry;
        let tools = [read_tool()];
        let messages = [Message::text(
            MessageRole::User,
            "go [[llmsim:flaky-429 speed=0.001]]",
        )];
        let host: Arc<dyn durable_retry::RetryHost> = Arc::new(NoCheckpoints);
        let first = durable_retry::scope(
            host.clone(),
            durable_retry::attempt_numbered(0, call(&messages, &tools, &Attempts::default())),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(first.is_rate_limited());

        // A fresh driver, as on the executor the retry resumes on.
        let retry = durable_retry::scope(
            host,
            durable_retry::attempt_numbered(1, call(&messages, &tools, &Attempts::default())),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(tool_calls(&retry).len(), 1);
    }

    #[tokio::test]
    async fn fail_first_rate_limits_once_then_succeeds() {
        let attempts = Attempts::default();
        let tools = [read_tool()];
        let messages = [Message::text(
            MessageRole::User,
            "go [[llmsim:flaky-429 speed=0.001]]",
        )];
        let err = call(&messages, &tools, &attempts)
            .await
            .unwrap()
            .unwrap_err();
        assert!(err.is_rate_limited());
        assert_eq!(err.retry_after_secs(), Some(1));

        let retry = call(&messages, &tools, &attempts).await.unwrap().unwrap();
        assert_eq!(tool_calls(&retry).len(), 1);
    }

    #[tokio::test]
    async fn broken_stream_cuts_the_first_attempt_only() {
        let attempts = Attempts::default();
        let messages = [Message::text(
            MessageRole::User,
            "go [[llmsim:broken-stream speed=0.001]]",
        )];
        let cut = call(&messages, &[], &attempts).await.unwrap().unwrap();
        assert_eq!(text(&cut).split_whitespace().count(), 50);
        assert!(matches!(cut.last(), Some(Ok(LlmStreamEvent::Error(_)))));

        let retry = call(&messages, &[], &attempts).await.unwrap().unwrap();
        assert_eq!(text(&retry).split_whitespace().count(), 200);
        assert!(is_done(&retry));
    }

    #[tokio::test]
    async fn thinking_streams_reasoning_before_the_answer() {
        let messages = [Message::text(
            MessageRole::User,
            "go [[llmsim:thinking speed=0.001]]",
        )];
        let events = call(&messages, &[], &Attempts::default())
            .await
            .unwrap()
            .unwrap();
        let first_text = events
            .iter()
            .position(|e| matches!(e, Ok(LlmStreamEvent::TextDelta(_))))
            .unwrap();
        let item = events
            .iter()
            .position(|e| matches!(e, Ok(LlmStreamEvent::ReasoningItem(_))))
            .unwrap();
        let deltas = events[..item]
            .iter()
            .filter(|e| matches!(e, Ok(LlmStreamEvent::ReasoningDelta { .. })))
            .count();
        assert_eq!(deltas, 400);
        assert_eq!(item + 1, first_text);
    }

    /// A long prompt is read before the first token, and the scenario reports
    /// it as prompt and cache-read tokens.
    #[tokio::test(start_paused = true)]
    async fn prompts_are_prefilled_and_billed() {
        let messages = vec![Message::text(MessageRole::User, "hi [[llmsim:chat-short]]")];
        let mut times = Vec::new();
        for prompt in [
            PromptUsage::default(),
            PromptUsage {
                uncached: 100_000,
                cached: 0,
            },
            PromptUsage {
                uncached: 0,
                cached: 100_000,
            },
        ] {
            let started = tokio::time::Instant::now();
            let events: Vec<_> = play(
                &messages,
                &[],
                "llmsim-default",
                LatencyProfile::instant(),
                prompt,
                Duration::ZERO,
                &Attempts::default(),
            )
            .unwrap()
            .unwrap()
            .collect()
            .await;
            times.push(started.elapsed());
            let Some(Ok(LlmStreamEvent::Done(metadata))) = events.last() else {
                panic!("no metadata");
            };
            assert_eq!(metadata.prompt_tokens, Some(prompt.uncached));
            assert_eq!(metadata.cache_read_tokens, prompt.cache_read_tokens());
        }
        // 100k cold tokens at 50 us each add 5 s; cached ones a tenth of that.
        assert!(times[1] >= times[0] + Duration::from_secs(5), "{times:?}");
        assert!(
            times[2] >= times[0] + Duration::from_millis(500),
            "{times:?}"
        );
        assert!(times[2] < times[1], "{times:?}");
    }
}
