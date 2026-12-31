// Braintrust Event Listener
//
// This listener sends agentic loop events to Braintrust for observability.
// Braintrust provides tracing, logging, and evaluation capabilities for LLM applications.
//
// See knowledge/operations/observability.md for full specification.
//
#[path = "braintrust_quality.rs"]
pub(super) mod quality;

use super::braintrust_delivery::{
    DeliveryAttempt, PermanentFailureReporting, report_permanent_failure,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use everruns_contracts::error_causes::WithCauses as _;
use rand::RngExt;
use reqwest::Client;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{self, Duration};
use tracing::{debug, error, warn};

use crate::{
    ACT_COMPLETED, ACT_STARTED, Event, EventData, EventListener, LLM_GENERATION, REASON_COMPLETED,
    REASON_STARTED, REASON_THINKING_COMPLETED, REASON_THINKING_STARTED, ReasonStartedData,
    SESSION_ACTIVATED, SESSION_IDLED, SESSION_STARTED, TOOL_COMPLETED, TOOL_STARTED,
    TURN_CANCELLED, TURN_COMPLETED, TURN_FAILED, TURN_STARTED,
};

pub use super::braintrust_config::{
    BraintrustConfig, BraintrustContentConfig, BraintrustDeliveryConfig, BraintrustPayloadMode,
    BraintrustThinkingMode,
};
#[cfg(test)]
#[allow(unused_imports)]
use super::braintrust_config::{
    env_bool, env_bool_value, env_payload_mode, env_thinking_mode, env_u32, env_u64, env_usize,
    parse_env_bool,
};

#[derive(Debug, Default, Clone)]
pub(super) struct BraintrustSessionState {
    harness_id: Option<String>,
    agent_id: Option<String>,
    model_id: Option<String>,
    last_status: Option<String>,
    last_turn_id: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub(super) struct BraintrustTurnState {
    input_message_id: Option<String>,
    turn_started_sequence: Option<i32>,
    harness_id: Option<String>,
    agent_id: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    retry_attempts: Option<u32>,
    retry_wait_ms: Option<u64>,
    compaction: Option<serde_json::Value>,
    session_status: Option<String>,
    thinking_spans: HashMap<String, String>,
}

pub(super) struct BraintrustState {
    pub(super) config: BraintrustConfig,
    client: Client,
    egress: Option<std::sync::Arc<dyn crate::EgressService>>,
    sender: Mutex<Option<mpsc::Sender<DeliveryMessage>>>,
    receiver: Mutex<Option<mpsc::Receiver<DeliveryMessage>>>,
    sessions: Mutex<HashMap<String, BraintrustSessionState>>,
    turns: Mutex<HashMap<String, BraintrustTurnState>>,
    dropped_events: AtomicU64,
    retried_batches: AtomicU64,
    failed_batches: AtomicU64,
    permanent_failure_reporting: Mutex<PermanentFailureReporting>,
}

enum DeliveryMessage {
    Event(Box<BraintrustLogEvent>),
    Flush(oneshot::Sender<Result<(), String>>),
}

/// Braintrust span metrics (token counts and timing)
#[derive(Debug, Clone, Serialize)]
pub(super) struct BraintrustMetrics {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) start: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) end: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) prompt_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) completion_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) time_to_first_token: Option<f64>,
    /// Prompt caching: tokens read from cache (Claude, OpenAI)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "prompt_cached_tokens")]
    pub(super) cache_read_tokens: Option<u32>,
    /// Prompt caching: tokens written to cache (Claude)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "prompt_cache_creation_tokens")]
    pub(super) cache_creation_tokens: Option<u32>,
}

/// Braintrust span attributes
#[derive(Debug, Clone, Serialize)]
pub(super) struct BraintrustSpanAttributes {
    pub(super) name: String,
    #[serde(rename = "type")]
    pub(super) span_type: String,
}

/// Braintrust log event with parent-child support
///
/// According to Braintrust API, spans must include both `span_id` and `root_span_id`, or neither.
/// Everruns root spans self-reference with `turn_id` for both fields so child spans can link to
/// the root without inventing a second identifier.
#[derive(Debug, Clone, Serialize)]
pub(super) struct BraintrustLogEvent {
    pub(super) id: String,
    pub(super) created: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) input: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) output: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) error: Option<String>,
    pub(super) metadata: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) metrics: Option<BraintrustMetrics>,
    pub(super) span_attributes: BraintrustSpanAttributes,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) tags: Option<Vec<String>>,
    /// Span ID for this event (required for child spans)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) span_id: Option<String>,
    /// Root span ID for parent-child relationships (required if span_id is set)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) root_span_id: Option<String>,
    /// Parent span IDs
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) span_parents: Option<Vec<String>>,
    /// When true, merge with existing event instead of replacing
    /// Required for started/completed event pairs to combine properly
    #[serde(rename = "_is_merge", skip_serializing_if = "Option::is_none")]
    pub(super) is_merge: Option<bool>,
}

/// Request body for Braintrust insert endpoint
#[derive(Debug, Serialize)]
struct BraintrustInsertRequest {
    events: Vec<BraintrustLogEvent>,
}

/// Event listener that sends agentic loop events to Braintrust
pub struct BraintrustListener {
    pub(super) state: Arc<BraintrustState>,
}

impl BraintrustListener {
    /// Create a new Braintrust listener with the given configuration.
    ///
    /// Returns `Err` if the HTTP client cannot be constructed (e.g. a
    /// misconfigured TLS/proxy environment). Telemetry init must never panic
    /// the host process, so callers should treat this as "Braintrust disabled".
    pub fn new(config: BraintrustConfig) -> Result<Self, reqwest::Error> {
        let client = Client::builder()
            .timeout(config.delivery.request_timeout)
            .build()?;
        let (sender, receiver) = mpsc::channel(config.delivery.queue_capacity);
        let state = Arc::new(BraintrustState {
            config,
            client,
            egress: None,
            sender: Mutex::new(Some(sender)),
            receiver: Mutex::new(Some(receiver)),
            sessions: Mutex::new(HashMap::new()),
            turns: Mutex::new(HashMap::new()),
            dropped_events: AtomicU64::new(0),
            retried_batches: AtomicU64::new(0),
            failed_batches: AtomicU64::new(0),
            permanent_failure_reporting: Mutex::new(PermanentFailureReporting::default()),
        });

        Ok(Self { state })
    }

    /// Use the host network boundary instead of a direct transport.
    pub fn with_egress(
        mut self,
        egress: std::sync::Arc<dyn crate::EgressService>,
    ) -> Result<Self, &'static str> {
        let state = std::sync::Arc::get_mut(&mut self.state)
            .ok_or("Configure egress before sharing the listener")?;
        state.egress = Some(egress);
        Ok(self)
    }

    /// Create a new listener from environment configuration.
    ///
    /// Returns `None` if configuration is not available OR if the HTTP client
    /// fails to build. A bad TLS/proxy env var must disable Braintrust, never
    /// panic the host process during telemetry init.
    pub fn from_env() -> Option<Self> {
        let config = BraintrustConfig::from_env()?;
        match Self::new(config) {
            Ok(listener) => Some(listener),
            Err(err) => {
                warn!(
                    error = %err.with_causes(),
                    "Failed to build Braintrust HTTP client; Braintrust integration disabled"
                );
                None
            }
        }
    }

    fn ensure_delivery_worker(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            warn!("Braintrust delivery requires an active Tokio runtime");
            return;
        };
        let receiver = self
            .state
            .receiver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(receiver) = receiver {
            Self::spawn_delivery_worker(&runtime, Arc::clone(&self.state), receiver);
        }
    }

    fn spawn_delivery_worker(
        runtime: &tokio::runtime::Handle,
        state: Arc<BraintrustState>,
        mut receiver: mpsc::Receiver<DeliveryMessage>,
    ) {
        runtime.spawn(async move {
            let mut batch = Vec::with_capacity(state.config.delivery.max_batch_size);
            let mut ticker = time::interval_at(
                time::Instant::now() + state.config.delivery.flush_interval,
                state.config.delivery.flush_interval,
            );

            loop {
                tokio::select! {
                    maybe_event = receiver.recv() => {
                        match maybe_event {
                            Some(DeliveryMessage::Event(event)) => {
                                batch.push(*event);
                                if batch.len() >= state.config.delivery.max_batch_size {
                                    Self::flush_batch(&state, &mut batch).await;
                                }
                            }
                            Some(DeliveryMessage::Flush(completion)) => {
                                Self::flush_batch(&state, &mut batch).await;
                                let _ = completion.send(quality::delivery_result(&state));
                            }
                            None => {
                                if !batch.is_empty() {
                                    Self::flush_batch(&state, &mut batch).await;
                                }
                                break;
                            }
                        }
                    }
                    _ = ticker.tick() => {
                        if !batch.is_empty() {
                            Self::flush_batch(&state, &mut batch).await;
                        }
                    }
                }
            }
        });
    }

    async fn flush_batch(state: &BraintrustState, batch: &mut Vec<BraintrustLogEvent>) {
        let events = std::mem::take(batch);
        if events.is_empty() {
            return;
        }

        Self::send_events(state, events).await;
    }

    async fn send_events(state: &BraintrustState, events: Vec<BraintrustLogEvent>) {
        let url = format!(
            "{}/v1/project_logs/{}/insert",
            state.config.api_url, state.config.project_id
        );
        let request = BraintrustInsertRequest { events };

        if state.config.content.debug_payloads
            && let Ok(payload) = serde_json::to_string_pretty(&request)
        {
            debug!(
                url = %url,
                payload = %payload,
                "Sending batch to Braintrust"
            );
        }

        for attempt in 0..=state.config.delivery.max_retries {
            match Self::send_batch_attempt(state, &url, &request).await {
                DeliveryAttempt::Success => return,
                DeliveryAttempt::Retryable(reason)
                    if attempt < state.config.delivery.max_retries =>
                {
                    state.retried_batches.fetch_add(1, Ordering::Relaxed);
                    let backoff = Self::retry_delay(&state.config.delivery, attempt);
                    // Retries are the expected handling of transient upstream
                    // errors; only exhausting them is worth surfacing.
                    debug!(
                        attempt = attempt + 1,
                        max_retries = state.config.delivery.max_retries,
                        retry_in_ms = backoff.as_millis(),
                        reason = %reason,
                        "Retrying Braintrust batch"
                    );
                    time::sleep(backoff).await;
                }
                DeliveryAttempt::Retryable(reason) => {
                    state.failed_batches.fetch_add(1, Ordering::Relaxed);
                    error!(reason = %reason, "Failed to send Braintrust batch");
                    return;
                }
                DeliveryAttempt::Permanent { class, reason } => {
                    state.failed_batches.fetch_add(1, Ordering::Relaxed);
                    report_permanent_failure(&state.permanent_failure_reporting, &class, &reason);
                    return;
                }
            }
        }
    }

    async fn send_batch_attempt(
        state: &BraintrustState,
        url: &str,
        request: &BraintrustInsertRequest,
    ) -> DeliveryAttempt {
        if let Some(egress) = &state.egress {
            return super::braintrust_egress::send(egress, url, &state.config.api_key, request)
                .await;
        }
        let result = state
            .client
            .post(url)
            .header("Authorization", format!("Bearer {}", state.config.api_key))
            .header("Content-Type", "application/json")
            .json(request)
            .send()
            .await;

        match result {
            Ok(response) => {
                if response.status().is_success() {
                    debug!("Successfully sent events to Braintrust");
                    DeliveryAttempt::Success
                } else if response.status().as_u16() == 429 || response.status().is_server_error() {
                    let status = response.status();
                    DeliveryAttempt::Retryable(format!("HTTP {}", status))
                } else {
                    let status = response.status();
                    DeliveryAttempt::Permanent {
                        // The numeric status, not `Display`, which appends the
                        // reason phrase and would make the class wordier without
                        // distinguishing anything.
                        class: format!("HTTP {}", status.as_u16()),
                        reason: format!("HTTP {}", status),
                    }
                }
            }
            Err(e) => {
                if e.is_timeout() || e.is_connect() || e.is_request() {
                    DeliveryAttempt::Retryable("Braintrust transport failed".into())
                } else {
                    // One class for every non-transient transport failure: the
                    // Display text carries request-specific detail, so it would
                    // re-report on noise rather than on a changed fault.
                    DeliveryAttempt::Permanent {
                        class: "transport".to_string(),
                        reason: "Braintrust transport failed".into(),
                    }
                }
            }
        }
    }

    fn retry_delay(config: &BraintrustDeliveryConfig, attempt: u32) -> Duration {
        let exponent = 2u64.saturating_pow(attempt.min(12));
        let base_ms = config.base_retry_delay.as_millis() as u64;
        let capped_ms =
            (base_ms.saturating_mul(exponent)).min(config.max_retry_delay.as_millis() as u64);
        let jitter_ms = rand::rng().random_range(0..=capped_ms / 4);
        Duration::from_millis(capped_ms.saturating_add(jitter_ms))
    }

    fn enqueue_event(&self, bt_event: BraintrustLogEvent) {
        let Some(sender) = self.delivery_sender() else {
            return;
        };
        if let Err(error) = sender.try_send(DeliveryMessage::Event(Box::new(bt_event))) {
            self.state.dropped_events.fetch_add(1, Ordering::Relaxed);
            warn!(
                dropped_events = self.state.dropped_events.load(Ordering::Relaxed),
                error = %error.with_causes(),
                "Dropping Braintrust event because the delivery queue is full"
            );
        }
    }

    pub(super) fn current_session_state(&self, session_id: &str) -> Option<BraintrustSessionState> {
        self.state
            .sessions
            .lock()
            .ok()
            .and_then(|sessions| sessions.get(session_id).cloned())
    }

    pub(super) fn current_turn_state(&self, turn_id: &str) -> Option<BraintrustTurnState> {
        self.state
            .turns
            .lock()
            .ok()
            .and_then(|turns| turns.get(turn_id).cloned())
    }

    fn upsert_turn_state<F>(&self, turn_id: &str, update: F)
    where
        F: FnOnce(&mut BraintrustTurnState),
    {
        if let Ok(mut turns) = self.state.turns.lock() {
            let state = turns.entry(turn_id.to_string()).or_default();
            update(state);
        }
    }

    fn update_session_state<F>(&self, session_id: &str, update: F)
    where
        F: FnOnce(&mut BraintrustSessionState),
    {
        if let Ok(mut sessions) = self.state.sessions.lock() {
            if self.state.egress.is_some() && sessions.len() >= 1024 {
                sessions.clear();
            }
            let state = sessions.entry(session_id.to_string()).or_default();
            update(state);
        }
    }

    pub(super) fn remove_turn_state(&self, turn_id: &str) {
        if let Ok(mut turns) = self.state.turns.lock() {
            turns.remove(turn_id);
        }
    }

    pub(super) fn remove_session_state(&self, session_id: &str) {
        if let Ok(mut sessions) = self.state.sessions.lock() {
            sessions.remove(session_id);
        }
    }

    /// [`Self::annotate_metadata`] for a child span, keyed by the event's turn.
    pub(super) fn annotate_event_metadata(&self, event: &Event, metadata: &mut serde_json::Value) {
        let turn_id = event.context.turn_id.as_ref().map(ToString::to_string);
        self.annotate_metadata(event, metadata, turn_id.as_deref());
    }

    pub(super) fn annotate_metadata(
        &self,
        event: &Event,
        metadata: &mut serde_json::Value,
        turn_id: Option<&str>,
    ) {
        metadata["session_id"] = serde_json::json!(event.session_id.to_string());
        metadata["deployment_grade"] =
            serde_json::json!(self.state.config.deployment_grade.to_string());
        super::provider_attrs::annotate_braintrust(event, metadata);
        quality::annotate_costs(event, metadata);
        if let Some(sequence) = event.sequence {
            metadata["session_event_sequence"] = serde_json::json!(sequence);
        }

        if let Some(turn_id) = turn_id {
            metadata["turn_id"] = serde_json::json!(turn_id);
            if let Some(turn_state) = self.current_turn_state(turn_id) {
                if let Some(input_message_id) = turn_state.input_message_id {
                    metadata["input_message_id"] = serde_json::json!(input_message_id);
                }
                if let Some(turn_started_sequence) = turn_state.turn_started_sequence {
                    metadata["turn_started_sequence"] = serde_json::json!(turn_started_sequence);
                }
                if let Some(harness_id) = turn_state.harness_id {
                    metadata["harness_id"] = serde_json::json!(harness_id);
                }
                if let Some(agent_id) = turn_state.agent_id {
                    metadata["agent_id"] = serde_json::json!(agent_id);
                }
                if let Some(model) = turn_state.model {
                    metadata["model"] = serde_json::json!(model);
                }
                if let Some(provider) = turn_state.provider {
                    metadata["provider"] = serde_json::json!(provider);
                }
                if let Some(retry_attempts) = turn_state.retry_attempts {
                    metadata["llm_retry_attempts"] = serde_json::json!(retry_attempts);
                }
                if let Some(retry_wait_ms) = turn_state.retry_wait_ms {
                    metadata["llm_retry_wait_ms"] = serde_json::json!(retry_wait_ms);
                }
                if let Some(compaction) = turn_state.compaction {
                    metadata["llm_compaction"] = compaction;
                }
                if let Some(session_status) = turn_state.session_status {
                    metadata["session_status"] = serde_json::json!(session_status);
                }
            }
        }

        if let Some(session_state) = self.current_session_state(&event.session_id.to_string()) {
            if metadata.get("harness_id").is_none()
                && let Some(harness_id) = session_state.harness_id
            {
                metadata["harness_id"] = serde_json::json!(harness_id);
            }
            if metadata.get("agent_id").is_none()
                && let Some(agent_id) = session_state.agent_id
            {
                metadata["agent_id"] = serde_json::json!(agent_id);
            }
            if metadata.get("model_id").is_none()
                && let Some(model_id) = session_state.model_id
            {
                metadata["model_id"] = serde_json::json!(model_id);
            }
            if metadata.get("session_status").is_none()
                && let Some(status) = session_state.last_status
            {
                metadata["session_status"] = serde_json::json!(status);
            }
            if metadata.get("last_session_turn_id").is_none()
                && let Some(turn_id) = session_state.last_turn_id
            {
                metadata["last_session_turn_id"] = serde_json::json!(turn_id);
            }
        }
    }

    pub(super) fn summarize_text(text: &str, limit: usize) -> String {
        let summary: String = text.chars().take(limit).collect();
        if text.chars().count() > limit {
            format!("{}...", summary)
        } else {
            summary
        }
    }

    pub(super) fn summarize_json_value(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => serde_json::json!({
                "type": "object",
                "keys": map.keys().collect::<Vec<_>>(),
            }),
            serde_json::Value::Array(items) => serde_json::json!({
                "type": "array",
                "item_count": items.len(),
            }),
            serde_json::Value::String(text) => serde_json::json!({
                "type": "string",
                "char_count": text.chars().count(),
            }),
            serde_json::Value::Number(_) => serde_json::json!({
                "type": "number",
            }),
            serde_json::Value::Bool(_) => serde_json::json!({
                "type": "bool",
            }),
            serde_json::Value::Null => serde_json::json!({
                "type": "null",
            }),
        }
    }

    pub(super) fn summarize_content_parts(parts: &[crate::ContentPart]) -> serde_json::Value {
        serde_json::json!({
            "part_count": parts.len(),
            "part_types": parts.iter().map(|part| match part {
                crate::ContentPart::Text(_) => "text",
                crate::ContentPart::Image(_) => "image",
                crate::ContentPart::ImageFile(_) => "image_file",
                crate::ContentPart::File(_) => "file",
                crate::ContentPart::ToolCall(_) => "tool_call",
                crate::ContentPart::ToolResult(_) => "tool_result",
                crate::ContentPart::Reasoning(_) => "reasoning",
                // Required because `ContentPart` is `#[non_exhaustive]`;
                // unreachable in-workspace, where every crate shares one core
                // version. A future part type is reported rather than dropped.
                _ => "unknown",
            }).collect::<Vec<_>>(),
            "text_part_count": parts.iter().filter(|part| matches!(part, crate::ContentPart::Text(_))).count(),
        })
    }

    pub(super) fn summarize_messages(messages: &[crate::RuntimeMessage]) -> serde_json::Value {
        serde_json::json!({
            "message_count": messages.len(),
            "roles": messages.iter().map(|message| message.role.to_string()).collect::<Vec<_>>(),
            "phases": messages.iter().filter_map(|message| message.phase.map(|phase| phase.to_string())).collect::<Vec<_>>(),
        })
    }

    pub(super) fn serialize_tool_arguments(
        &self,
        arguments: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        match self.state.config.content.tool_args_mode {
            BraintrustPayloadMode::Full => Some(arguments.clone()),
            BraintrustPayloadMode::Summary | BraintrustPayloadMode::Redacted => {
                Some(serde_json::json!({
                    "redacted": true,
                    "summary": Self::summarize_json_value(arguments),
                }))
            }
            BraintrustPayloadMode::None => None,
        }
    }

    pub(super) fn include_tool_call_labels(&self) -> bool {
        !matches!(
            self.state.config.content.tool_args_mode,
            BraintrustPayloadMode::Redacted | BraintrustPayloadMode::None
        )
    }

    pub(super) fn serialize_tool_call_for_llm(
        &self,
        id: &str,
        name: &str,
        arguments: &serde_json::Value,
    ) -> serde_json::Value {
        let arguments = self
            .serialize_tool_arguments(arguments)
            .unwrap_or_else(|| serde_json::json!({}));

        serde_json::json!({
            "id": id,
            "type": "function",
            "function": {
                "name": name,
                "arguments": serde_json::to_string(&arguments).unwrap_or_else(|_| "{}".to_string()),
            }
        })
    }

    pub(super) fn serialize_tool_result(
        &self,
        result: Option<&Vec<crate::ContentPart>>,
        error: Option<&String>,
    ) -> Option<serde_json::Value> {
        match self.state.config.content.tool_results_mode {
            BraintrustPayloadMode::Full => result
                .map(|result| serde_json::json!(result))
                .or_else(|| error.map(|error| serde_json::json!({ "error": error }))),
            BraintrustPayloadMode::Summary | BraintrustPayloadMode::Redacted => result
                .map(|result| {
                    serde_json::json!({
                        "redacted": true,
                        "summary": Self::summarize_content_parts(result),
                    })
                })
                .or_else(|| {
                    error.map(|error| {
                        serde_json::json!({
                            "redacted": true,
                            "error": true,
                            "summary": Self::summarize_json_value(&serde_json::json!(error)),
                        })
                    })
                }),
            BraintrustPayloadMode::None => None,
        }
    }

    pub(super) fn serialize_tool_result_message_content(
        &self,
        result: Option<&serde_json::Value>,
        error: Option<&String>,
    ) -> String {
        match self.state.config.content.tool_results_mode {
            BraintrustPayloadMode::Full => {
                if let Some(error) = error {
                    format!("Error: {}", error)
                } else if let Some(result) = result {
                    serde_json::to_string(result).unwrap_or_else(|_| "{}".to_string())
                } else {
                    "{}".to_string()
                }
            }
            BraintrustPayloadMode::Summary | BraintrustPayloadMode::Redacted => {
                let sanitized = result
                    .map(|result| {
                        serde_json::json!({
                            "redacted": true,
                            "summary": Self::summarize_json_value(result),
                        })
                    })
                    .or_else(|| {
                        error.map(|error| {
                            serde_json::json!({
                                "redacted": true,
                                "error": true,
                                "summary": Self::summarize_json_value(&serde_json::json!(error)),
                            })
                        })
                    })
                    .unwrap_or_else(|| serde_json::json!({}));

                serde_json::to_string(&sanitized).unwrap_or_else(|_| "{}".to_string())
            }
            BraintrustPayloadMode::None => String::new(),
        }
    }

    pub(super) fn serialize_message_for_llm_input(
        &self,
        message: &crate::RuntimeMessage,
    ) -> serde_json::Value {
        let mut serialized = message.to_openai_format();

        match message.role {
            crate::RuntimeMessageRole::Agent if !message.tool_calls().is_empty() => {
                let tool_calls = message
                    .tool_calls()
                    .into_iter()
                    .map(|tool_call| {
                        self.serialize_tool_call_for_llm(
                            &tool_call.id,
                            &tool_call.name,
                            &tool_call.arguments,
                        )
                    })
                    .collect::<Vec<_>>();
                serialized["tool_calls"] = serde_json::Value::Array(tool_calls);
            }
            crate::RuntimeMessageRole::ToolResult => {
                if let Some(tool_result) = message.tool_result_content() {
                    serialized["content"] =
                        serde_json::json!(self.serialize_tool_result_message_content(
                            tool_result.result.as_ref(),
                            tool_result.error.as_ref(),
                        ));
                }
            }
            _ => {}
        }

        serialized
    }

    pub(super) fn llm_input_payload(
        &self,
        data: &crate::LlmGenerationData,
    ) -> Option<serde_json::Value> {
        if self.state.config.content.record_content {
            let input: Vec<serde_json::Value> = data
                .messages
                .iter()
                .map(|message| self.serialize_message_for_llm_input(message))
                .collect();
            Some(serde_json::json!(input))
        } else {
            Some(Self::summarize_messages(&data.messages))
        }
    }

    pub(super) fn llm_output_payload(
        &self,
        data: &crate::LlmGenerationData,
    ) -> Option<serde_json::Value> {
        if self.state.config.content.record_content {
            let tool_calls: Vec<serde_json::Value> = data
                .output
                .tool_calls
                .iter()
                .map(|tool_call| {
                    self.serialize_tool_call_for_llm(
                        &tool_call.id,
                        &tool_call.name,
                        &tool_call.arguments,
                    )
                })
                .collect();
            if tool_calls.is_empty() {
                Some(serde_json::json!({ "text": data.output.text }))
            } else {
                Some(serde_json::json!({
                    "text": data.output.text,
                    "tool_calls": tool_calls,
                }))
            }
        } else {
            Some(serde_json::json!({
                "text_recorded": false,
                "text_present": data.output.text.is_some(),
                "tool_call_count": data.output.tool_calls.len(),
                "tool_names": data.output.tool_calls.iter().map(|tool_call| tool_call.name.clone()).collect::<Vec<_>>(),
            }))
        }
    }

    pub(super) fn thinking_output_payload(&self, thinking: &str) -> Option<serde_json::Value> {
        match self.state.config.content.record_thinking {
            BraintrustThinkingMode::None => None,
            BraintrustThinkingMode::Summary => Some(serde_json::json!({
                "thinking_preview": Self::summarize_text(thinking, 160),
            })),
            BraintrustThinkingMode::Full => Some(serde_json::json!({
                "thinking": thinking,
            })),
        }
    }

    fn record_turn_started_state(&self, event: &Event, data: &crate::TurnStartedData) {
        let turn_id = data.turn_id.to_string();
        self.upsert_turn_state(&turn_id, |turn_state| {
            turn_state.input_message_id = Some(data.input_message_id.to_string());
            turn_state.turn_started_sequence = event.sequence;
        });
    }

    fn record_reason_started_state(&self, event: &Event, data: &ReasonStartedData) {
        let session_id = event.session_id.to_string();
        let harness_id = data.harness_id.to_string();
        let agent_id = data.agent_id.map(|id| id.to_string());
        let model_id = data
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.model_id.map(|id| id.to_string()));

        self.update_session_state(&session_id, |session_state| {
            session_state.harness_id = Some(harness_id.clone());
            session_state.agent_id = agent_id.clone();
            session_state.model_id = model_id.clone();
        });

        if let Some(turn_id) = event.context.turn_id.as_ref().map(ToString::to_string) {
            self.upsert_turn_state(&turn_id, |turn_state| {
                turn_state.harness_id = Some(harness_id);
                turn_state.agent_id = agent_id;
                if let Some(model) = &data.metadata {
                    turn_state.model = Some(model.model.clone());
                }
            });
        }
    }

    fn record_llm_state(&self, event: &Event, data: &crate::LlmGenerationData) {
        if let Some(turn_id) = event.context.turn_id.as_ref().map(ToString::to_string) {
            self.upsert_turn_state(&turn_id, |turn_state| {
                turn_state.model = Some(data.metadata.model.clone());
                turn_state.provider = data.metadata.provider.clone();
                turn_state.retry_attempts =
                    data.metadata.retry.as_ref().map(|retry| retry.attempts);
                turn_state.retry_wait_ms = data
                    .metadata
                    .retry
                    .as_ref()
                    .map(|retry| retry.total_wait_ms);
                turn_state.compaction = data
                    .metadata
                    .compaction
                    .as_ref()
                    .map(|compaction| serde_json::json!(compaction));
            });
        }
    }

    fn record_session_status(&self, event: &Event, turn_id: Option<&str>, status: &str) {
        let session_id = event.session_id.to_string();
        self.update_session_state(&session_id, |session_state| {
            session_state.last_status = Some(status.to_string());
            session_state.last_turn_id = turn_id.map(ToOwned::to_owned);
        });

        if let Some(turn_id) = turn_id {
            self.upsert_turn_state(turn_id, |turn_state| {
                turn_state.session_status = Some(status.to_string());
            });
        }
    }

    /// Compute span linkage for child events using OTel-style context
    ///
    /// Returns (span_id, root_span_id, span_parents) tuple:
    /// - span_id: This span's unique ID from context.span_id, or event.id as fallback
    /// - root_span_id: Root span from context.trace_id, or turn_id as fallback
    /// - span_parents: Direct parent from context.parent_span_id
    pub(super) fn compute_child_span_linkage(
        event: &Event,
    ) -> (Option<String>, Option<String>, Option<Vec<String>>) {
        // Use OTel-style fields from context if available
        let span_id = event.context.span_id.clone();
        let trace_id = event.context.trace_id.clone();
        let parent_span_id = event.context.parent_span_id.clone();
        let turn_id = event.context.turn_id.as_ref();

        // Determine root_span_id (prefer trace_id, fallback to turn_id)
        let root_span_id = trace_id.or_else(|| turn_id.map(|t| t.to_string()));

        // Determine span_id (prefer context.span_id, fallback to event.id)
        let final_span_id = span_id.or_else(|| root_span_id.as_ref().map(|_| event.id.to_string()));

        // Determine span_parents (prefer context.parent_span_id, fallback to turn_id)
        let span_parents = match (parent_span_id, turn_id) {
            (Some(pid), _) => Some(vec![pid]),
            (None, Some(tid)) => Some(vec![tid.to_string()]),
            _ => None,
        };

        match root_span_id {
            Some(rsid) => (final_span_id, Some(rsid), span_parents),
            None => (None, None, None),
        }
    }
}

#[async_trait]
impl EventListener for BraintrustListener {
    async fn on_event(&self, event: &Event) {
        self.ensure_delivery_worker();
        let bt_event = match &event.data {
            // Turn lifecycle events (root task spans)
            EventData::TurnStarted(data) => {
                debug!(turn_id = %data.turn_id, "Processing turn.started for Braintrust");
                self.record_turn_started_state(event, data);
                self.convert_turn_started(event, data)
            }
            EventData::TurnCompleted(data) => {
                debug!(turn_id = %data.turn_id, "Processing turn.completed for Braintrust");
                self.record_session_status(event, Some(&data.turn_id.to_string()), "idle");
                self.convert_turn_completed(event, data)
            }
            EventData::TurnFailed(data) => {
                debug!(turn_id = %data.turn_id, "Processing turn.failed for Braintrust");
                self.record_session_status(event, Some(&data.turn_id.to_string()), "idle");
                self.convert_turn_failed(event, data)
            }
            EventData::TurnCancelled(data) => {
                debug!(turn_id = %data.turn_id, "Processing turn.cancelled for Braintrust");
                self.record_session_status(event, Some(&data.turn_id.to_string()), "idle");
                self.convert_turn_cancelled(event, data)
            }

            // Atom lifecycle events (reason/act phases)
            EventData::ReasonStarted(data) => {
                debug!(agent_id = ?data.agent_id, "Processing reason.started for Braintrust");
                self.record_reason_started_state(event, data);
                self.convert_reason_started(event, data)
            }
            EventData::ReasonCompleted(data) => {
                debug!(
                    success = data.success,
                    "Processing reason.completed for Braintrust"
                );
                self.convert_reason_completed(event, data)
            }

            // Extended thinking events (e.g., Claude extended thinking mode)
            EventData::ReasonThinkingStarted(data) => {
                debug!(turn_id = %data.turn_id, "Processing reason.thinking.started for Braintrust");
                self.convert_reason_thinking_started(event, data)
            }
            EventData::ReasonThinkingCompleted(data) => {
                debug!(turn_id = %data.turn_id, "Processing reason.thinking.completed for Braintrust");
                self.convert_reason_thinking_completed(event, data)
            }

            EventData::ActStarted(data) => {
                debug!(
                    tool_count = data.tool_calls.len(),
                    "Processing act.started for Braintrust"
                );
                self.convert_act_started(event, data)
            }
            EventData::ActCompleted(data) => {
                debug!(
                    success_count = data.success_count,
                    error_count = data.error_count,
                    "Processing act.completed for Braintrust"
                );
                self.convert_act_completed(event, data)
            }

            // LLM generation events
            EventData::LlmGeneration(data) => {
                debug!(
                    event_id = %event.id,
                    model = %data.metadata.model,
                    "Processing llm.generation for Braintrust"
                );
                self.record_llm_state(event, data);
                self.reparent_thinking(event);
                self.convert_llm_generation(event, data)
            }

            // Tool events
            EventData::ToolStarted(data) => {
                debug!(
                    tool_name = %data.tool_call.name,
                    tool_call_id = %data.tool_call.id,
                    "Processing tool.started for Braintrust"
                );
                self.convert_tool_call_started(event, data)
            }
            EventData::ToolCompleted(data) => {
                debug!(
                    tool_name = %data.tool_name,
                    tool_call_id = %data.tool_call_id,
                    "Processing tool.completed for Braintrust"
                );
                self.convert_tool_call_completed(event, data)
            }

            EventData::SessionStarted(data) => {
                self.update_session_state(&event.session_id.to_string(), |session_state| {
                    session_state.harness_id = Some(data.harness_id.to_string());
                    session_state.agent_id = data.agent_id.map(|id| id.to_string());
                    session_state.model_id = data.model_id.map(|id| id.to_string());
                    session_state.last_status = Some("started".to_string());
                });
                self.convert_session_lifecycle(
                    event,
                    "started",
                    None,
                    serde_json::json!({
                        "harness_id": data.harness_id.to_string(),
                        "agent_id": data.agent_id.map(|id| id.to_string()),
                        "model_id": data.model_id.map(|id| id.to_string()),
                    }),
                )
            }
            EventData::SessionActivated(data) => {
                let turn_id = data.turn_id.to_string();
                self.record_session_status(event, Some(&turn_id), "active");
                self.convert_session_lifecycle(
                    event,
                    "activated",
                    Some(&turn_id),
                    serde_json::json!({
                        "turn_id": turn_id,
                        "input_message_id": data.input_message_id.to_string(),
                        "status": "active",
                    }),
                )
            }
            EventData::SessionIdled(data) => {
                let turn_id = data.turn_id.to_string();
                self.record_session_status(event, Some(&turn_id), "idle");
                self.convert_session_lifecycle(
                    event,
                    "idled",
                    Some(&turn_id),
                    serde_json::json!({
                        "turn_id": turn_id,
                        "iterations": data.iterations,
                        "usage": data.usage,
                        "status": "idle",
                    }),
                )
            }

            _ => return, // Ignore other event types
        };
        self.enqueue_event(bt_event);

        match &event.data {
            EventData::TurnCompleted(data) => self.remove_turn_state(&data.turn_id.to_string()),
            EventData::TurnFailed(data) => self.remove_turn_state(&data.turn_id.to_string()),
            EventData::TurnCancelled(data) => self.remove_turn_state(&data.turn_id.to_string()),
            EventData::SessionIdled(_) => self.remove_session_state(&event.session_id.to_string()),
            _ => {}
        }
    }

    async fn flush(&self) -> Result<(), String> {
        self.ensure_delivery_worker();
        let (completion, completed) = oneshot::channel();
        self.delivery_sender()
            .ok_or_else(|| "Braintrust listener stopped".to_string())?
            .send(DeliveryMessage::Flush(completion))
            .await
            .map_err(|_| "Braintrust delivery worker stopped".to_string())?;
        completed
            .await
            .map_err(|_| "Braintrust flush was interrupted".to_string())?
    }

    fn event_types(&self) -> Option<Vec<&'static str>> {
        Some(vec![
            // Turn lifecycle
            TURN_STARTED,
            TURN_COMPLETED,
            TURN_FAILED,
            TURN_CANCELLED,
            // Atom lifecycle (reason/act phases)
            REASON_STARTED,
            REASON_COMPLETED,
            ACT_STARTED,
            ACT_COMPLETED,
            // Extended thinking (e.g., Claude extended thinking mode)
            REASON_THINKING_STARTED,
            REASON_THINKING_COMPLETED,
            // LLM generation
            LLM_GENERATION,
            // Tool execution
            TOOL_STARTED,
            TOOL_COMPLETED,
            // Session lifecycle
            SESSION_STARTED,
            SESSION_ACTIVATED,
            SESSION_IDLED,
        ])
    }

    fn name(&self) -> &'static str {
        "BraintrustListener"
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
#[path = "braintrust_tests.rs"]
mod tests;
