//! Framework lifecycle around the shared actor driver, under its single epoch.
use super::*;
use crate::{
    Agent, Engine, Harness, Turn, TurnStopReason,
    hooks::{AgentStartContext, CompletionContext, HookRunState, TurnStartContext},
};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::{error::AgentLoopError, typed_id::TurnId};
use everruns_core::{
    event_emitter::EventEmitter as _,
    events::{Event, EventData},
    host::{
        InProcessRuntime, TurnDrive,
        session_actor::{
            ActorHosts, HostTurn, InputPreparation, SessionActorConfig, SessionActorDriver,
            TurnSignals,
        },
    },
};
use serde_json::json;

pub(crate) async fn run(
    engine: &Engine,
    session: SessionId,
    agent: Agent,
    harness: Option<Harness>,
    activation: SessionActivation,
    config: SessionActorConfig,
) -> Result<()> {
    let epoch: Arc<dyn SessionEpoch> =
        Arc::new(super::epoch_cache::EpochCache::new(activation.epoch));
    expire_waits(engine, session, epoch.as_ref()).await?;
    let rejected = epoch
        .records("rejected/")
        .await?
        .into_iter()
        .map(|(key, _)| {
            key.strip_prefix("rejected/")
                .unwrap_or("")
                .parse::<MessageId>()
                .map_err(|_| AgentLoopError::store("invalid input rejection identity"))
        })
        .collect::<Result<std::collections::HashSet<_>>>()?;
    let mut backends = epoch.backends();
    backends.event_log = Arc::new(super::query::InputFilterLog::new(
        backends.event_log,
        rejected,
    ));
    let state = HookRunState::durable(agent.lifecycle_hooks(), epoch.clone());
    let handle = engine.resume_hosted(session).await?;
    let environment = if activation.binding.environment.is_some() {
        engine
            .hosted_environment_for_epoch(session, Some(activation.actor.fence))
            .await?
    } else {
        agent
            .default_session_environment(session)
            .await
            .map_err(|error| AgentLoopError::config(error.to_string()))?
    };
    if let Some(harness) = &harness {
        harness
            .negotiate(&environment)
            .map_err(|e| AgentLoopError::config(e.to_string()))?;
    }
    let mut backends = engine
        .profile()?
        .prepare_activation_for_epoch(
            engine,
            session,
            activation.actor.fence,
            &environment,
            backends,
        )
        .await?;
    #[cfg(not(target_arch = "wasm32"))]
    if backends.native_async_store.is_none()
        && (agent.capability_ids().contains("native_async_tools")
            || harness.as_ref().is_some_and(|harness| {
                harness
                    .capabilities()
                    .iter()
                    .any(|cap| cap.capability_id() == "native_async_tools")
            }))
    {
        let organization = backends
            .session_store
            .get_session(session)
            .await?
            .map(|session| session.organization_id)
            .unwrap_or_else(|| everruns_contracts::runtime::DEFAULT_ORG_PUBLIC_ID.to_owned());
        backends.native_async_store =
            Some(Arc::new(super::native_async::EpochNativeAsyncStore::new(
                epoch.clone(),
                session,
                everruns_core::host::in_process_internal_org_id(&organization),
            )));
    }
    #[cfg(any(not(target_arch = "wasm32"), feature = "turn-loop"))]
    {
        let extensions = &mut backends.extensions;
        if extensions.hooks.turn_loop.is_some() && extensions.stores.turn_loop.is_none() {
            extensions.stores.turn_loop =
                Some(Arc::new(super::turn_loop_store::EpochTurnLoopStore {
                    epoch: epoch.clone(),
                    session,
                }));
        }
    }
    let live = engine.hosted_live_controls(session).await?;
    let event_sink: Arc<dyn everruns_core::host::events::EventSink> = match epoch.live_deltas() {
        Some(deltas) => Arc::new(super::live_deltas::LiveDeltaTee::new(
            handle.inner.event_bus.clone(),
            deltas,
            session,
            activation.actor.fence,
        )),
        None => handle.inner.event_bus.clone(),
    };
    let runtime = match everruns_contracts::rt::timeout(
        config.lease_ttl,
        agent.build_runtime_with_event_sink(
            backends,
            session,
            Some(environment),
            harness.as_ref(),
            event_sink,
            state.clone(),
            Some(live.as_ref()),
        ),
    )
    .await
    {
        Ok(Ok(runtime)) => runtime,
        Ok(Err(error)) => {
            if error.is_non_retryable() {
                epoch.suspend("runtime_configuration_error").await?;
            }
            return Err(error);
        }
        Err(_) => {
            return Err(AgentLoopError::store(
                "Engine runtime construction timed out",
            ));
        }
    };
    // Lifecycle events ride on the next event a reader waits for (data plane
    // v2 step 1): one authority write per batch instead of one per event.
    let emitter = runtime.host_event_emitter();
    let detacher = runtime.host_extensions().hooks.tool_detacher.clone();
    emitter.enable_committed_batches();
    let store: Arc<dyn SessionActorStore> = Arc::new(super::settled_store::SettledStore {
        inner: epoch.actor_store(),
        emitter: emitter.clone(),
    });
    let retries = Arc::new(super::retry::ProviderRetries {
        engine: engine.clone(),
        session,
        epoch: epoch.clone(),
    });
    let renew_poke = epoch.renew_poke();
    let pushes_admissions = renew_poke.is_some() && epoch.pushes_admissions();
    let hand_off = epoch.hand_off();
    let hosts = Arc::new(FrameworkHosts {
        engine: engine.clone(),
        runtime,
        epoch,
        agent,
        state,
        session,
        after_release: activation.actor.attempts == 1,
        supports_tool_batch_redirect: engine.profile()?.supports_tool_batch_redirect(),
        revision: super::TurnRevision {
            behavior: activation.binding.behavior.clone(),
            framework: activation.binding.framework,
        },
    });
    let mut driver = SessionActorDriver::new(hosts, store, config).with_tool_detacher(detacher);
    if let Some(poke) = renew_poke {
        driver = driver.with_renew_poke(poke);
    }
    if let Some(hand_off) = hand_off {
        driver = driver.with_hand_off(hand_off);
    }
    if pushes_admissions {
        driver = driver.with_pushed_inbox();
    }
    let run = everruns_contracts::durable_retry::scope(
        retries,
        Box::pin(driver.run_actor(activation.actor)),
    );
    run.await;
    // Held events left by an epoch that ended between barriers. A lost lease
    // refuses them, which is what a crash at the same point would do.
    if let Err(error) = emitter.flush().await {
        tracing::debug!(error = %error.with_causes(), "held lifecycle events not committed at epoch end");
    }
    Ok(())
}

/// Suspension reason when an activation would finish a turn with another
/// agent build or runtime format than the turn started with.
const TURN_REVISION_MISMATCH: &str = "turn_revision_mismatch";

struct FrameworkHosts {
    engine: Engine,
    runtime: InProcessRuntime,
    epoch: Arc<dyn SessionEpoch>,
    agent: Agent,
    state: Arc<HookRunState>,
    session: SessionId,
    /// The previous lease was released, not lost: no earlier epoch can have
    /// left a receipt for the input this one starts fresh.
    after_release: bool,
    supports_tool_batch_redirect: bool,
    /// What this activation runs; retained on each turn it starts.
    revision: super::TurnRevision,
}

impl FrameworkHosts {
    async fn assignment(&self, key: &str) -> Result<super::TurnAssignment> {
        serde_json::from_value(
            self.epoch
                .record(key)
                .await?
                .ok_or_else(|| AgentLoopError::store("missing retained turn identity"))?,
        )
        .map_err(|_| AgentLoopError::store("invalid retained turn identity"))
    }
}

#[async_trait]
impl ActorHosts for FrameworkHosts {
    type Host = InProcessRuntime;

    fn supports_tool_batch_redirect(&self) -> bool {
        self.supports_tool_batch_redirect
    }

    fn host(&self, _: HostTurn, signals: &TurnSignals) -> Self::Host {
        if let Some(fence) = &signals.fence {
            self.epoch.observe_fence(fence);
        }
        // Capability code the host registered on the Engine (EVE-1297)
        // resolves from the next turn of a running activation.
        for capability in self.engine.registered_capabilities() {
            if let Err(error) =
                crate::session::register_engine_capability(&self.runtime, &capability)
            {
                tracing::warn!(error = %error.with_causes(), "Engine capability not registered on activation runtime");
            }
        }
        self.runtime.clone()
    }

    // Decision: held lifecycle events are not the driver's `flush`. Its
    // flushes guard committing input, which needs only `turn.started` (never
    // held); held events ride on the next barrier, or commit when the turn
    // ends on this worker, before its lease is released or parked.

    async fn flush(&self, host: &Self::Host) -> Result<()> {
        // An interrupted barrier can still commit on the authority. Settle
        // it before the driver decides whether the turn needs cancellation.
        host.host_event_emitter().wait_stored(self.session).await
    }

    fn abandon(&self, host: &Self::Host) {
        host.host_event_emitter().abandon();
    }

    fn waits_on_person(&self) -> Option<everruns_core::host::WaitsOnPerson> {
        self.runtime.waits_on_person_predicate()
    }

    async fn turn_ended(&self, _: &TurnDrive) {
        if let Err(error) = self.runtime.host_event_emitter().flush().await {
            tracing::debug!(error = %error.with_causes(), "held lifecycle events not committed as the turn ended");
        }
    }

    // Decision: a fresh input's turn identity is its assignment. The driver
    // commits the assignment right after asking for the identity, with no
    // event between them, so one receipt does both and `inputs_consumed`
    // finds it already written (data plane v2 step 1: one write fewer).
    // After a clean release the assignment rides on the renew that follows
    // it at once (data plane v2 step 1); that renew is what reports a cancel
    // the assignment turns into this turn's.
    async fn fresh_turn_id(&self, input: MessageId, proposed: TurnId) -> Result<TurnId> {
        let key = format!("assignment/{input}");
        let value = serde_json::to_value(super::TurnAssignment {
            turn_id: proposed,
            steered: false,
            revision: Some(self.revision.clone()),
        })
        .map_err(|_| AgentLoopError::store("invalid turn identity"))?;
        if self.after_release {
            self.epoch.commit_with_lease(&key, value).await?;
            return Ok(proposed);
        }
        if self.epoch.commit(&key, value, true).await? {
            return Ok(proposed);
        }
        let retained = self.assignment(&key).await?;
        // An unfinished turn finishes with what it started with: the
        // authority hands a resumed turn its retained revision (data plane
        // v2 step 1). Finishing it with another build could replay tool
        // calls under different code, so suspend instead.
        if let Some(revision) = retained.revision
            && revision != self.revision
        {
            self.epoch.suspend(TURN_REVISION_MISMATCH).await?;
            return Err(AgentLoopError::config(TURN_REVISION_MISMATCH));
        }
        Ok(retained.turn_id)
    }

    async fn inputs_consumed(&self, drive: &TurnDrive, inputs: &[MessageId]) -> Result<()> {
        if !inputs.is_empty() {
            // Steered input continues the turn from the log: the answer it
            // follows must be there, not held or still committing behind.
            self.runtime.host_event_emitter().flush().await?;
        }
        for input in inputs {
            let key = format!("assignment/{input}");
            let value =
                json!({"turn_id": drive.turn_id, "steered": *input != drive.input_message_id});
            if !self.epoch.commit(&key, value, true).await?
                && self.assignment(&key).await?.turn_id != drive.turn_id
            {
                return Err(AgentLoopError::store(
                    "admission already belongs to another turn",
                ));
            }
        }
        Ok(())
    }

    async fn before_turn(
        &self,
        _: &Self::Host,
        drive: &TurnDrive,
        input: Option<&RuntimeMessage>,
    ) -> Result<InputPreparation> {
        let input = input
            .ok_or_else(|| AgentLoopError::store("admitted input missing from resolved history"))?;
        let result = async {
            self.state
                .durable_agent_start(
                    drive.input_message_id,
                    AgentStartContext {
                        agent_name: self.agent.name().to_owned(),
                        session_id: self.session,
                    },
                )
                .await?;
            self.state
                .durable_turn_start(
                    &drive.turn_id.to_string(),
                    TurnStartContext {
                        agent_name: self.agent.name().to_owned(),
                        session_id: self.session,
                        input: crate::InputMessage::from_message(input),
                    },
                )
                .await
        }
        .await;
        if let Err(failure) = result {
            self.epoch
                .commit(
                    &format!("gate_failure/{}", drive.turn_id),
                    json!(failure),
                    false,
                )
                .await?;
            if self
                .state
                .gate_failure_is_known(drive.input_message_id, &drive.turn_id.to_string(), &failure)
                .await?
            {
                self.epoch
                    .commit(
                        &format!("rejected/{}", drive.input_message_id),
                        json!({"turn_id":drive.turn_id,"failure":failure}),
                        true,
                    )
                    .await?;
                return Ok(InputPreparation::Rejected);
            }
            self.epoch.suspend("lifecycle_gate_failed").await?;
            return Err(AgentLoopError::config("Framework lifecycle gate failed"));
        }
        Ok(InputPreparation::Ready)
    }

    async fn checkpoint(&self, _: &Self::Host, tail: &[Event]) -> Result<()> {
        let Some(mut turn) = project_terminal(tail) else {
            let pending = self.engine.session_status(self.session).await?.waiting;
            self.epoch
                .schedule(pending.iter().filter_map(approval_deadline).min())
                .await?;
            return Ok(());
        };
        self.epoch.schedule(None).await?;
        let key = format!("outcome/{}", turn.turn_id);
        if self.epoch.record(&key).await?.is_some() {
            return Ok(());
        }
        turn.hook_failures.extend(self.state.take_failures());
        for (_, record) in self
            .epoch
            .records(&format!("failure/{}/", turn.turn_id))
            .await?
        {
            let failure: crate::HookFailure = serde_json::from_value(record)
                .map_err(|_| AgentLoopError::store("invalid lifecycle failure receipt"))?;
            if !turn.hook_failures.contains(&failure) {
                turn.hook_failures.push(failure);
            }
        }
        for failure in self.state.recovered_tool_failures(&turn.turn_id).await? {
            if !turn.hook_failures.iter().any(|known| {
                known.point == failure.point
                    && known.handler_index == failure.handler_index
                    && known.tool_call_id == failure.tool_call_id
            }) {
                turn.hook_failures.push(failure);
            }
        }
        if turn.stop_reason != TurnStopReason::Cancelled {
            let context = CompletionContext {
                agent_name: self.agent.name().to_owned(),
                session_id: self.session,
                turn: turn.clone(),
            };
            turn.hook_failures
                .extend(self.state.durable_completion(context).await);
        }
        // The next holder recomputes a lost outcome from the log, so it
        // rides on the release that follows.
        self.epoch.commit_with_lease(&key, json!(turn)).await?;
        Ok(())
    }
}

/// Runtime termination is projected separately from Framework finalization.
pub(crate) fn project_terminal(events: &[Event]) -> Option<Turn> {
    let terminal = events.iter().rev().find(|event| {
        matches!(
            event.data,
            EventData::TurnCompleted(_)
                | EventData::TurnFailed(_)
                | EventData::TurnCancelled(_)
                | EventData::TurnSealed(_)
        )
    })?;
    let turn_id = terminal.context.turn_id?;
    let events = events
        .iter()
        .filter(|event| event.context.turn_id == Some(turn_id));
    let mut turn = Turn {
        response: String::new(),
        turn_id: turn_id.to_string(),
        stop_reason: TurnStopReason::Error,
        iterations: 0,
        tool_calls: 0,
        success: false,
        error: None,
        hook_failures: Vec::new(),
    };
    let mut said = Vec::new();
    for event in events {
        match &event.data {
            EventData::OutputMessageCompleted(data) => {
                if let Some(message) =
                    everruns_core::conversation::SaidMessage::from_message(&data.message)
                {
                    said.push(message);
                }
            }
            EventData::ConversationMessage(data) if !data.text.trim().is_empty() => {
                // Explicit replies are conversation events; completed private notes
                // cannot stand in for the messages the agent actually delivered.
                said.push(everruns_core::conversation::SaidMessage {
                    text: data.text.clone(),
                    with_tool_calls: false,
                });
            }
            EventData::ReasonStarted(_) => turn.iterations += 1,
            EventData::ToolCompleted(_) => turn.tool_calls += 1,
            EventData::TurnCompleted(data) => {
                turn.iterations = data.iterations as usize;
                turn.stop_reason = data.termination_reason.unwrap_or_else(|| {
                    TurnStopReason::from_provider_finish_reason(data.stop_reason.as_deref())
                });
                turn.success = true;
            }
            EventData::TurnFailed(data) => {
                turn.stop_reason = TurnStopReason::Error;
                turn.error = Some(data.error.clone());
            }
            EventData::TurnCancelled(_) => {
                turn.stop_reason = TurnStopReason::Cancelled;
                turn.error = Some("turn cancelled".into());
            }
            EventData::TurnSealed(data) => {
                turn.stop_reason = TurnStopReason::Error;
                turn.error = Some(data.reason.clone());
            }
            _ => {}
        }
    }
    if turn.success {
        turn.response = everruns_core::conversation::final_reply(said).unwrap_or_default();
    }
    Some(turn)
}

pub(crate) fn approval_deadline(call: &crate::ToolCall) -> Option<i64> {
    let request = everruns_contracts::tool_approval_types::ToolApprovalRequired::from_request_call(
        &call.id,
        &call.name,
        &call.arguments,
    )?;
    request
        .expires_at
        .parse::<everruns_contracts::rt::UtcTimestamp>()
        .ok()
        .map(|at| at.timestamp_millis())
}

// Timers only request an activation. The shared Framework execution path
// interprets the deadline and authors a fenced failure, never a permission.
async fn expire_waits(engine: &Engine, session: SessionId, epoch: &dyn SessionEpoch) -> Result<()> {
    let status = engine.session_status(session).await?;
    let expired: Vec<_> = status
        .waiting
        .iter()
        .filter(|call| approval_deadline(call).is_some_and(|at| at <= status.now_ms))
        .collect();
    if expired.is_empty() {
        return Ok(());
    }
    let mut contexts = std::collections::HashMap::new();
    let store = epoch.actor_store();
    let mut after = None;
    loop {
        let page = store.read_actor_journal(session, after, 256).await?;
        for event in &page.events {
            if let EventData::ToolCallRequested(data) = &event.data {
                for call in &data.tool_calls {
                    contexts.insert(call.id.clone(), event.context.clone());
                }
            }
        }
        if !page.has_more {
            break;
        }
        after = page.events.last().and_then(|event| event.sequence);
        if after.is_none() {
            return Err(AgentLoopError::store("invalid journal continuation"));
        }
    }
    for call in expired {
        let context = contexts
            .get(&call.id)
            .ok_or_else(|| AgentLoopError::store("pending request has no canonical context"))?;
        epoch.backends().event_log.append(everruns_core::events::EventRequest::new(session,context.clone(),ToolCompletedData::failure(call.id.clone(),call.name.clone(),"timeout".into(),"Approval request expired without permission. Ask for a new decision before performing this action.".into(),None))).await.map_err(|error|AgentLoopError::store(error.to_string()))?;
    }
    Ok(())
}
