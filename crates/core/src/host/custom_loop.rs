//! A host's own turn loop: the extension point for agents whose model loop
//! lives outside Everruns.
//!
//! Decision: a custom loop replaces only the choice of model calls. It is
//! driven from the same seam as the built-in loop (`turn_loop::drive_outcome`)
//! and settles every step through the same code (`TurnTally`, the engine's
//! decisions, `dispatch_act`), so leases, input delivery, approvals, limits,
//! completion checks, parking and recovery cannot differ between the two.
//!
//! Decision: the loop is given methods, not events to write. The log fold
//! that resumes a turn depends on the exact events and their order, so
//! [`LoopTurn`] writes them; [`LoopTurn::emit`] takes observations only.
//!
//! Decision: an output is identified by its message id, and handing one over
//! again replays it. A loop therefore has one recovery rule (save, then hand
//! over, then after a restart hand over again) and never has to compare its
//! state with the log to find out whether a crash fell before or after a
//! write.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::tool_types::ToolCall;
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::events::EventData;
use crate::host::TurnDrive;
use crate::runtime_context::AssembledTurnContext;
use crate::{RuntimeMessage, TokenUsage};

// The portable host mounts this file with `#[path]`, so name the child's file.
#[path = "custom_loop/drive.rs"]
mod drive;
use drive::Steps;
pub(super) use drive::drive_custom;

/// Runs a session's turns in place of the built-in reason/act loop.
///
/// Implement it to run an agent whose model loop lives elsewhere (an agent
/// harness in a child process, a vendor's agent SDK, a planner of your own)
/// on Everruns sessions. To change the model, the prompt or the tools of an
/// ordinary agent, use a provider driver or a capability instead: both keep
/// the built-in loop.
///
/// **Stability: experimental.** Trusted hosts only; there is no Framework
/// builder method for it. Part of the `host` feature; a portable (Wasm) host
/// adds the `turn-loop` feature.
///
/// # Who does what
///
/// | The loop | Everruns |
/// |---|---|
/// | Which model to call, and calling it | The session lease, and one turn at a time |
/// | The prompt and the context window | Input: the first message, and messages that arrive during the turn |
/// | Reading the model's output | Running tools: hooks, approvals, client-side tools, timeouts, parallelism |
/// | Its own state between steps | Limits: iterations, turn duration, budgets |
/// | Streaming deltas and `llm.generation` | The turn's other events, its end, and resuming it after a crash |
///
/// The loop makes the model calls, so parts of an agent that act inside the
/// built-in model call do not apply to it: provider retries and fallbacks,
/// automatic compaction, output guardrails, native asynchronous tools and
/// loading attachments the messages hold by reference. The loop emits
/// [`llm.generation`](crate::events::LlmGenerationData) itself; without it,
/// usage is not metered and budgets are not debited.
///
/// # The shape of a turn
///
/// [`run`](Self::run) receives a [`LoopTurn`] and repeats:
///
/// 1. [`LoopTurn::begin_step`], then one model call with the context it
///    returned.
/// 2. [`LoopTurn::call_tools`] when the model asked for tools, or
///    [`LoopTurn::finish`] when it answered.
///
/// Each returns [`LoopStep::Go`] to carry on, or [`LoopStep::Ended`] when the
/// turn stopped there: it finished, reached a limit, was refused by a budget
/// or a hook, or waits for a person or a client. On `Ended`, return the
/// [`LoopEnd`] at once; it is the only way to return `Ok`.
///
/// ```
/// use async_trait::async_trait;
/// use everruns_contracts::error::Result;
/// use everruns_contracts::tool_types::ToolCall;
/// use everruns_core::RuntimeMessage;
/// use everruns_core::host::{LoopEnd, LoopOutput, LoopStep, LoopTurn, TurnLoop};
///
/// # struct Reply { text: String, tool_calls: Vec<ToolCall> }
/// # struct MyModel;
/// # impl MyModel {
/// #     async fn call(&self, _: &str, _: &[RuntimeMessage]) -> Result<Reply> { unimplemented!() }
/// # }
/// struct MyLoop {
///     model: MyModel,
/// }
///
/// #[async_trait]
/// impl TurnLoop for MyLoop {
///     async fn run(&self, turn: &mut LoopTurn<'_>) -> Result<LoopEnd> {
///         // An output handed over before a restart is handed over again.
///         let mut output: Option<LoopOutput> = turn.load_turn_state("output").await?;
///         loop {
///             if let Some(output) = output.take() {
///                 let ended = if output.tool_calls.is_empty() {
///                     match turn.finish(output).await? {
///                         // More input arrived: answer it in this turn.
///                         LoopStep::Go(()) => None,
///                         LoopStep::Ended(end) => Some(end),
///                     }
///                 } else {
///                     match turn.call_tools(output).await? {
///                         // The next step's context has the results.
///                         LoopStep::Go(_results) => None,
///                         LoopStep::Ended(end) => Some(end),
///                     }
///                 };
///                 if let Some(end) = ended {
///                     return Ok(end);
///                 }
///             }
///             let context = match turn.begin_step().await? {
///                 LoopStep::Go(step) => step.context,
///                 LoopStep::Ended(end) => return Ok(end),
///             };
///             let reply = self
///                 .model
///                 .call(&context.turn_agent.system_prompt, &context.messages)
///                 .await?;
///             let next = LoopOutput::with_tools(reply.text, reply.tool_calls);
///             // Saved before it is handed over.
///             turn.save_turn_state("output", &next).await?;
///             output = Some(next);
///         }
///     }
/// }
/// ```
///
/// # Installing it
///
/// Set [`HookExtensions::turn_loop`](crate::host::HookExtensions::turn_loop)
/// on the [`HostExtensions`](crate::host::HostExtensions) of the runtime's
/// [`HostBackends`](crate::host::HostBackends). A session host does that in
/// its activation hook, where it knows the session and its agent, so one host
/// can run some agents on a loop of its own and others on the built-in one:
///
/// ```
/// use std::sync::Arc;
/// use everruns_core::host::{HostBackends, TurnLoop};
///
/// fn with_loop(mut backends: HostBackends, turn_loop: Arc<dyn TurnLoop>) -> HostBackends {
///     backends.extensions.hooks.turn_loop = Some(turn_loop);
///     backends
/// }
/// ```
///
/// A host with its own [`RuntimeHostAdapter`](crate::host::RuntimeHostAdapter)
/// overrides [`turn_loop`](crate::host::RuntimeHostAdapter::turn_loop). The
/// loop applies wherever whole turns are driven; a host that schedules single
/// reason and act activities itself never calls it.
///
/// # Restarts
///
/// A turn survives the process that runs it. Another process then calls
/// `run` again for the same turn, on a new [`LoopTurn`], with nothing in
/// memory. Three rules make that safe:
///
/// - **Save before you hand over.** Before [`call_tools`](LoopTurn::call_tools)
///   and [`finish`](LoopTurn::finish), save the [`LoopOutput`] with
///   [`LoopTurn::save_turn_state`]. Save it last, after anything else the
///   loop keeps: once it is there, the step is done.
/// - **After a restart, hand the saved output over again.** Its
///   [`id`](LoopOutput::id) tells Everruns whether the log has it already. If
///   not, it is recorded and run now. If so, nothing is written or run twice:
///   `call_tools` returns the recorded results, and `finish` returns `Go`.
///   Before `run` is called, every tool call in the log already has a result;
///   one that was cut off and is not safe to repeat has an error result that
///   says so.
/// - **Treat [`StepInput::context`] as the truth.** Its messages are the whole
///   conversation. A turn can be cancelled, or fail, after the loop saved
///   its state, and other turns can add messages the loop never saw. A loop
///   that keeps its own transcript compares message ids and adds what it
///   lacks.
///
/// [`LoopTurn::save_state`] keeps a value for the session instead, to carry a
/// conversation from one turn to the next. Never keep the output to hand over
/// there: a turn cancelled at that point would leave it to be sent as the
/// answer to the next one.
///
/// # Cancellation
///
/// The future `run` returns is dropped, at whatever await it is on, when the
/// turn is cancelled or the session's lease is lost. Nothing runs after that:
/// release what the loop holds in a `Drop` implementation (kill the child
/// process, close the connection). Do not move work that uses the turn to a
/// detached task.
///
/// # Errors
///
/// An error from a [`LoopTurn`] method ends the turn's drive; return it with
/// `?`. It cannot be handled: later calls on the same turn fail too.
///
/// An error of the loop's own is treated by its kind. A retryable one (a
/// store or transport error) runs the turn again from the log a few times. A
/// non-retryable one fails the turn. When the model call itself failed for
/// good, call [`LoopTurn::fail`]. Retry a failed model call inside the
/// loop, in the same step.
#[async_trait]
pub trait TurnLoop: Send + Sync {
    /// Run one turn, or the rest of one, until a [`LoopTurn`] method ends it.
    async fn run(&self, turn: &mut LoopTurn<'_>) -> Result<LoopEnd>;
}

/// Durable values a [`TurnLoop`] keeps for itself, per session.
///
/// Session hosting supplies one over the session's own records, so most hosts
/// do not implement this. A host that does must keep two promises: a value is
/// stored when `save` returns, and `save` fails once the caller no longer
/// owns the session, so a process that lost its lease cannot overwrite the
/// state of the one that took over.
///
/// **Stability: experimental.**
#[async_trait]
pub trait TurnLoopStore: Send + Sync {
    /// The value last saved under `key`, or `None`.
    async fn load(&self, session_id: SessionId, key: &str) -> Result<Option<Value>>;

    /// Store `value` under `key`, replacing the previous one.
    async fn save(&self, session_id: SessionId, key: &str, value: Value) -> Result<()>;
}

/// A [`TurnLoopStore`] in memory, for tests and for runtimes whose sessions
/// end with the process.
#[derive(Debug, Default)]
pub struct InMemoryTurnLoopStore {
    values: Mutex<HashMap<(SessionId, String), Value>>,
}

#[async_trait]
impl TurnLoopStore for InMemoryTurnLoopStore {
    async fn load(&self, session_id: SessionId, key: &str) -> Result<Option<Value>> {
        let values = self.values.lock().unwrap_or_else(|p| p.into_inner());
        Ok(values.get(&(session_id, key.to_owned())).cloned())
    }

    async fn save(&self, session_id: SessionId, key: &str, value: Value) -> Result<()> {
        let mut values = self.values.lock().unwrap_or_else(|p| p.into_inner());
        values.insert((session_id, key.to_owned()), value);
        Ok(())
    }
}

/// Proof that the turn ended: what [`TurnLoop::run`] returns.
///
/// Only a [`LoopTurn`] method makes one. It carries nothing to read; Everruns
/// already knows how the turn ended.
#[derive(Debug)]
#[must_use = "return it from `TurnLoop::run`"]
pub struct LoopEnd(());

/// Whether the turn goes on after a [`LoopTurn`] method.
#[derive(Debug)]
#[must_use = "an ended turn must return its `LoopEnd`"]
pub enum LoopStep<T> {
    /// The turn goes on.
    Go(T),
    /// The turn stopped here. Return this from [`TurnLoop::run`].
    Ended(LoopEnd),
}

/// What one model step starts from.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct StepInput {
    /// The agent and the conversation, assembled as for a built-in model
    /// call: the system prompt, tool definitions and limits
    /// ([`turn_agent`](AssembledTurnContext::turn_agent)), the resolved
    /// model, and every message so far. Changes a prompt hook made are
    /// applied here and are not in the stored history.
    pub context: AssembledTurnContext,
    /// Messages that joined the turn since the last step, the message that
    /// started it included. They are in `context` too.
    pub new_input: Vec<MessageId>,
}

/// What a model said in one step, or the tools a loop wants to run.
///
/// Serializable, so a loop can save it as it is before handing it over.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct LoopOutput {
    /// The id of the agent message this becomes. Create the output before
    /// streaming to use the id in `output.message.*` deltas, and keep it when
    /// handing the output over again after a restart.
    pub id: MessageId,
    /// The text. With [`tool_calls`](Self::tool_calls) it is commentary; on
    /// its own it is the answer.
    pub text: String,
    /// The tools to run. Each call id must be new in this turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// Tokens the model call used, summed into the turn's usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
    /// The provider's finish reason, which decides the turn's stop reason
    /// (for example `length`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
}

impl LoopOutput {
    /// An answer, for [`LoopTurn::finish`].
    pub fn answer(text: impl Into<String>) -> Self {
        Self::with_tools(text, Vec::new())
    }

    /// Text (may be empty) and the tool calls that follow it, for
    /// [`LoopTurn::call_tools`].
    pub fn with_tools(text: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            id: MessageId::new(),
            text: text.into(),
            tool_calls,
            usage: None,
            finish_reason: None,
        }
    }

    /// Set the tokens the model call used.
    pub fn usage(mut self, usage: TokenUsage) -> Self {
        self.usage = Some(usage);
        self
    }

    /// Set the provider's finish reason.
    pub fn finish_reason(mut self, reason: impl Into<String>) -> Self {
        self.finish_reason = Some(reason.into());
        self
    }
}

/// The turn a [`TurnLoop`] is running, and everything it may do to it.
///
/// See [`TurnLoop`] for the order of calls and the rules around restarts.
pub struct LoopTurn<'a> {
    steps: &'a mut dyn Steps,
}

impl LoopTurn<'_> {
    /// The turn's identity: its session, turn, input message, agent and
    /// workspace. The same after a restart.
    pub fn identity(&self) -> &TurnDrive {
        self.steps.identity()
    }

    /// Begin one model step. Call it before every model call.
    ///
    /// Takes the messages that arrived since the last step, asks the budget
    /// and the prompt hooks, assembles the context and records that a model
    /// call starts. It is also where a draining process hands the turn to
    /// another one, which shows as `Ended`.
    ///
    /// Each step counts against the agent's iteration limit. One left open,
    /// with neither [`call_tools`](Self::call_tools) nor
    /// [`finish`](Self::finish) after it, is closed by the next `begin_step`
    /// as a model call that said nothing; a loop compacting its own context
    /// can use that.
    pub async fn begin_step(&mut self) -> Result<LoopStep<StepInput>> {
        self.check()?;
        let result = self.steps.begin_step().await;
        self.settle(result)
    }

    /// Record an output with tool calls, run them, and return their results
    /// in the order of the calls.
    ///
    /// The batch runs as the built-in loop would run it, with the same hooks,
    /// approvals, limits and events. Results are the messages the history
    /// holds, so a failed call is a message with an error, not an `Err`.
    ///
    /// Returns `Ended` when the turn cannot go on now: a limit was reached
    /// (the calls do not run), or a call waits for a person, a client or a
    /// detached job. In the waiting case `run` is called again once the
    /// results are recorded.
    ///
    /// May be called several times in one step, for a model whose code calls
    /// tools as it runs. The first call after [`begin_step`](Self::begin_step)
    /// carries the step's text and usage. Batches never overlap: put calls
    /// that may run together in one output.
    pub async fn call_tools(
        &mut self,
        output: LoopOutput,
    ) -> Result<LoopStep<Vec<RuntimeMessage>>> {
        self.check()?;
        let result = self.steps.call_tools(output).await;
        self.settle(result)
    }

    /// Record the answer and end the turn.
    ///
    /// Returns `Go` when the turn must carry on: a message arrived before it
    /// could end, or a completion check found the work unfinished. The new
    /// message is in the next step's context.
    ///
    /// Text without tool calls always means an answer. Attach commentary to
    /// the tool calls that follow it, or stream it as a delta.
    pub async fn finish(&mut self, output: LoopOutput) -> Result<LoopStep<()>> {
        self.check()?;
        let result = self.steps.finish(output).await;
        self.settle(result)
    }

    /// Fail the turn, as a built-in model call that failed for good does.
    ///
    /// The person gets a message for the kind of error `error` is classified
    /// as, never its text unless the agent's error disclosure allows it. The
    /// text itself is kept in the step's `reason.completed` event.
    pub async fn fail(&mut self, error: impl Into<String> + Send) -> Result<LoopEnd> {
        self.check()?;
        let result = self.steps.fail(error.into()).await;
        match self.settle(result.map(|()| LoopStep::<()>::Ended(LoopEnd(()))))? {
            LoopStep::Go(()) | LoopStep::Ended(_) => Ok(LoopEnd(())),
        }
    }

    /// Emit something to observe about the current step.
    ///
    /// Takes `output.message.started` and `.delta`, `reason.thinking.*`,
    /// `reason.item` and `llm.generation`. Every other event is refused:
    /// `LoopTurn` writes those itself, and resuming a turn depends on them.
    pub async fn emit(&self, data: impl Into<EventData> + Send) -> Result<()> {
        self.check()?;
        let result = self.steps.emit(data.into()).await;
        self.latch(result)
    }

    /// The value [`save_state`](Self::save_state) last stored under `key`
    /// for this session, or `None`.
    ///
    /// Fails when the host has no
    /// [`TurnLoopStore`](crate::host::StoreExtensions::turn_loop), or when
    /// the saved value is not a `T`: keep reading what older versions of the
    /// loop saved, since a turn may outlive a deployment.
    pub async fn load_state<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.load(format!("session/{key}")).await
    }

    /// Save `value` under `key` for this session, durably. Later turns read
    /// it too: use it for the conversation.
    ///
    /// First waits until the events of earlier steps are stored, so state is
    /// never more than one output ahead of the log. Values are stored whole
    /// and hosts bound their size (2 MiB on SQLite hosting): keep a long
    /// transcript under several keys instead of rewriting one.
    pub async fn save_state<T: Serialize + Sync + ?Sized>(
        &self,
        key: &str,
        value: &T,
    ) -> Result<()> {
        self.save(format!("session/{key}"), value).await
    }

    /// The value [`save_turn_state`](Self::save_turn_state) last stored under
    /// `key` in this turn, or `None`. A value an earlier turn saved is
    /// `None`. Fails as [`load_state`](Self::load_state) does.
    pub async fn load_turn_state<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let saved: Option<TurnValue<Value>> = self.load(format!("turn/{key}")).await?;
        let value = saved
            .filter(|saved| saved.turn_id == self.identity().turn_id)
            .map(|saved| serde_json::from_value(saved.value))
            .transpose()
            .map_err(|error| unreadable(key, &error));
        self.latch(value)
    }

    /// Save `value` under `key` for the rest of this turn, durably: use it
    /// for the output about to be handed over. Otherwise as
    /// [`save_state`](Self::save_state).
    pub async fn save_turn_state<T: Serialize + Sync + ?Sized>(
        &self,
        key: &str,
        value: &T,
    ) -> Result<()> {
        let turn_id = self.identity().turn_id;
        self.save(format!("turn/{key}"), &TurnValue { turn_id, value })
            .await
    }

    async fn load<T: DeserializeOwned>(&self, key: String) -> Result<Option<T>> {
        self.check()?;
        let loaded = self.steps.load(&key).await.and_then(|value| {
            value
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| unreadable(&key, &error))
        });
        self.latch(loaded)
    }

    async fn save<T: Serialize + Sync + ?Sized>(&self, key: String, value: &T) -> Result<()> {
        self.check()?;
        let saved = match serde_json::to_value(value) {
            Ok(value) => self.steps.save(&key, value).await,
            Err(error) => Err(misuse(format!("state {key:?} cannot be saved: {error}"))),
        };
        self.latch(saved)
    }

    fn check(&self) -> Result<()> {
        self.steps.usable()
    }

    fn latch<T>(&self, result: Result<T>) -> Result<T> {
        result.map_err(|error| self.steps.latch(error))
    }

    /// A parked act is not a failure: it ends the drive like any pause.
    fn settle<T>(&mut self, result: Result<LoopStep<T>>) -> Result<LoopStep<T>> {
        match result {
            Err(error) if everruns_contracts::durable_retry::is_parked(&error) => {
                self.steps.park_for_retry();
                Ok(LoopStep::Ended(LoopEnd(())))
            }
            other => self.latch(other),
        }
    }
}

/// A value that belongs to one turn. One row per key: the next turn's value
/// replaces it, so turns leave nothing behind.
#[derive(Serialize, Deserialize)]
struct TurnValue<T> {
    turn_id: TurnId,
    value: T,
}

fn unreadable(key: &str, error: &serde_json::Error) -> AgentLoopError {
    misuse(format!("state {key:?} cannot be read: {error}"))
}

fn misuse(message: impl Into<String>) -> AgentLoopError {
    AgentLoopError::config(format!("turn loop: {}", message.into()))
}
