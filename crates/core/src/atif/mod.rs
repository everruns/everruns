//! ATIF-v1.7 trajectory conversion for embedded hosts and server exports.
//!
//! Pure conversion over an ordered session event log. Secret scrubbing is
//! always applied; optional content redaction preserves trajectory structure.
//! This module performs no IO or authorization. The host must authorize access
//! to the input log and enforce its own memory and response limits. Image and
//! child-session references retain the platform routes used by server exports.
//!
//! ```
//! use everruns_core::atif::{build_trajectory, AtifOptions};
//! let exported = build_trajectory(Some("session_example"), &[], Default::default(), AtifOptions::default());
//! assert_eq!(exported.document["schema_version"], "ATIF-v1.7");
//! ```

use crate::events::{
    Event, EventData, TokenUsage, TurnCancelledData, TurnCompletedData, TurnFailedData,
    TurnSealedData,
};
use crate::message::{ContentPart, RuntimeMessage};
use chrono::{DateTime, Utc};
use everruns_contracts::secret_scrub::{REDACTED, sanitize_export_value as sanitize_value};
use serde_json::{Map, Value, json};

mod messages;
mod segments;
pub use messages::build_trajectory_from_messages;
pub use segments::{CursorError, SegmentedTrajectory, build_segment, decode_segment_cursor};

/// Pinned ATIF schema version produced by exports. The server importer
/// tolerates other versions independently of this export API.
pub const ATIF_SCHEMA_VERSION: &str = "ATIF-v1.7";

/// Hard cap on a single serialized ATIF session-export document, in bytes.
///
/// The session export (`?format=atif`) is a synchronous single-document
/// response, so an unbounded fold of a very large event log could pin server
/// memory and saturate the response path (TM-DOS-026). Documents over this
/// cap are rejected with HTTP 413 at the export route; the recoverable path is
/// segmented export (`?format=atif&segmented=true`, see [`build_segment`]), which
/// bounds every response to this cap and links segments via ATIF
/// `continued_trajectory_ref`.
pub const ATIF_EXPORT_MAX_BYTES: usize = 50 * 1024 * 1024;

/// Options for building a trajectory.
#[derive(Debug, Clone, Copy, Default)]
pub struct AtifOptions {
    /// Replace content-bearing strings (messages, reasoning, tool arguments,
    /// observation contents) with a placeholder, preserving structure. Secret
    /// scrubbing is applied regardless.
    pub redact_content: bool,
}

/// A built trajectory document plus fold facts that callers surface
/// out-of-band (e.g. the `X-Atif-Images-Omitted` header on session export).
#[derive(Debug)]
pub struct BuiltTrajectory {
    /// The scrubbed ATIF-v1.7 JSON document.
    pub document: Value,
    /// Image content parts that could NOT be materialized into an ATIF image
    /// ContentPart (an inline image carrying neither a URL nor base64 bytes) and
    /// were therefore flattened to `"[image]"` markers across the whole document
    /// (step messages and observation content). Materialized images (URL, file
    /// reference, or inlined base64) are exported as real content parts and do
    /// NOT count here, so this is typically 0. Event-log exports also record
    /// this as root `extra.images_omitted` when non-zero; model-view messages
    /// retain their existing per-step omission records.
    pub images_omitted: usize,
}

/// Fold a session's events into one ATIF trajectory document.
///
/// `root_extra` lets callers attach provenance/reward at the ATIF extension
/// point (`extra`); ATIF itself has no reward field, so the dataset export
/// puts reward there using `root_extra`.
pub fn build_trajectory(
    session_id: Option<&str>,
    events: &[Event],
    mut root_extra: Map<String, Value>,
    options: AtifOptions,
) -> BuiltTrajectory {
    let folded = fold_events(events, options.redact_content);
    let FoldOutput {
        steps,
        turns,
        totals,
        model_name,
        images_omitted,
    } = folded;

    if !turns.is_empty() {
        root_extra.insert("turns".to_string(), Value::Array(turns));
    }
    if images_omitted > 0 {
        root_extra.insert("images_omitted".to_string(), json!(images_omitted));
    }

    let final_metrics = totals.to_final_metrics(steps.len());
    let mut value = assemble_document(
        session_id,
        None,
        model_name,
        final_metrics,
        steps,
        root_extra,
    );
    // Always-on secret scrubbing over every exported string. Content redaction
    // was already applied structurally during the fold, so scrub-only here.
    sanitize_value(&mut value, false);
    BuiltTrajectory {
        document: value,
        images_omitted,
    }
}

/// Raw fold outputs shared by the whole-document and segmented export paths.
/// `steps` already carry their absolute 1-based `step_id`.
struct FoldOutput {
    steps: Vec<Value>,
    turns: Vec<Value>,
    totals: Totals,
    model_name: Option<String>,
    images_omitted: usize,
}

/// Fold an event slice into ATIF pieces once. The single event→step mapping
/// (`Fold`) is shared by every export surface; callers assemble the outer
/// document (whole-doc or one segment) from these pieces.
fn fold_events(events: &[Event], redact: bool) -> FoldOutput {
    let mut fold = Fold::new(redact);
    for event in events {
        fold.push(event);
    }
    let (steps, turns, totals, model_name, images_omitted) = fold.finish();
    FoldOutput {
        steps,
        turns,
        totals,
        model_name,
        images_omitted,
    }
}

/// Assemble one ATIF root document from already-folded steps. `trajectory_id`
/// is set only for segments (the whole-doc export has none). Not scrubbed here
/// — callers run `sanitize_value` after assembly.
fn assemble_document(
    session_id: Option<&str>,
    trajectory_id: Option<&str>,
    model_name: Option<String>,
    final_metrics: Value,
    steps: Vec<Value>,
    root_extra: Map<String, Value>,
) -> Value {
    let mut agent = Map::new();
    agent.insert("name".to_string(), json!("everruns"));
    agent.insert("version".to_string(), json!(env!("CARGO_PKG_VERSION")));
    if let Some(model) = model_name {
        agent.insert("model_name".to_string(), json!(model));
    }

    let mut root = Map::new();
    root.insert("schema_version".to_string(), json!(ATIF_SCHEMA_VERSION));
    if let Some(sid) = session_id {
        root.insert("session_id".to_string(), json!(sid));
    }
    if let Some(tid) = trajectory_id {
        root.insert("trajectory_id".to_string(), json!(tid));
    }
    root.insert("agent".to_string(), Value::Object(agent));
    root.insert("final_metrics".to_string(), final_metrics);
    root.insert("steps".to_string(), Value::Array(steps));
    if !root_extra.is_empty() {
        root.insert("extra".to_string(), Value::Object(root_extra));
    }
    Value::Object(root)
}

/// Aggregated token totals across agent steps.
#[derive(Debug, Default)]
struct Totals {
    prompt: u64,
    completion: u64,
    cached: u64,
    cost_usd: Option<f64>,
    any: bool,
}

impl Totals {
    fn add(&mut self, usage: &TokenUsage) {
        self.any = true;
        self.prompt += prompt_tokens(usage);
        self.completion += usage.output_tokens as u64;
        self.cached += usage.cache_read_tokens.unwrap_or(0) as u64;
        if let Some(cost) = usage.effective_cost_usd() {
            *self.cost_usd.get_or_insert(0.0) += cost;
        }
    }

    fn to_final_metrics(&self, total_steps: usize) -> Value {
        let mut m = Map::new();
        if self.any {
            m.insert("total_prompt_tokens".to_string(), json!(self.prompt));
            m.insert(
                "total_completion_tokens".to_string(),
                json!(self.completion),
            );
            m.insert("total_cached_tokens".to_string(), json!(self.cached));
            if let Some(cost) = self.cost_usd {
                m.insert("total_cost_usd".to_string(), json!(cost));
            }
        }
        m.insert("total_steps".to_string(), json!(total_steps));
        Value::Object(m)
    }
}

/// Total prompt tokens for ATIF `prompt_tokens`: everruns keeps the prompt
/// buckets disjoint (see `TokenUsage`), while ATIF expects the inclusive
/// prompt count with `cached_tokens` as the cached subset.
fn prompt_tokens(usage: &TokenUsage) -> u64 {
    usage.input_tokens as u64
        + usage.cache_read_tokens.unwrap_or(0) as u64
        + usage.cache_creation_tokens.unwrap_or(0) as u64
}

fn usage_to_metrics(usage: &TokenUsage) -> Value {
    let mut m = Map::new();
    m.insert("prompt_tokens".to_string(), json!(prompt_tokens(usage)));
    m.insert(
        "completion_tokens".to_string(),
        json!(usage.output_tokens as u64),
    );
    if let Some(cached) = usage.cache_read_tokens {
        m.insert("cached_tokens".to_string(), json!(cached as u64));
    }
    if let Some(cost) = usage.effective_cost_usd() {
        m.insert("cost_usd".to_string(), json!(cost));
    }
    Value::Object(m)
}

/// An in-progress agent step (one reasoning iteration).
struct AgentStepAcc {
    timestamp: DateTime<Utc>,
    model_name: Option<String>,
    /// ATIF `message` value: a JSON string for text-only content, or a
    /// ContentPart array (RFC v1.6 multimodal) when materialized image parts
    /// are present.
    message: Value,
    reasoning: Option<String>,
    tool_calls: Vec<Value>,
    observations: Vec<Value>,
    usage: Option<TokenUsage>,
    extra: Map<String, Value>,
}

impl AgentStepAcc {
    fn new(timestamp: DateTime<Utc>) -> Self {
        Self {
            timestamp,
            model_name: None,
            message: Value::String(String::new()),
            reasoning: None,
            tool_calls: Vec::new(),
            observations: Vec::new(),
            usage: None,
            extra: Map::new(),
        }
    }

    fn has_tool_call(&self, id: &str) -> bool {
        self.tool_calls
            .iter()
            .any(|tc| tc.get("tool_call_id").and_then(Value::as_str) == Some(id))
    }
}

struct Fold {
    redact: bool,
    steps: Vec<Value>,
    turns: Vec<Value>,
    totals: Totals,
    open: Option<AgentStepAcc>,
    pending_thinking: Option<String>,
    last_model: Option<String>,
    /// Image content parts that could not be materialized and were flattened to
    /// `"[image]"` markers so far (materialized images do not count).
    images_omitted: usize,
}

impl Fold {
    fn new(redact: bool) -> Self {
        Self {
            redact,
            steps: Vec::new(),
            turns: Vec::new(),
            totals: Totals::default(),
            open: None,
            pending_thinking: None,
            last_model: None,
            images_omitted: 0,
        }
    }

    fn content_or_redacted(&self, content: String) -> String {
        if self.redact {
            REDACTED.to_string()
        } else {
            content
        }
    }

    fn push(&mut self, event: &Event) {
        match &event.data {
            EventData::InputMessage(data) => {
                self.flush();
                let mut omitted = Vec::new();
                let message = build_message_content(&data.message, self.redact, &mut omitted);
                self.images_omitted += omitted.len();
                let mut step = Map::new();
                step.insert("timestamp".to_string(), json!(timestamp(event)));
                step.insert("source".to_string(), json!("user"));
                step.insert("message".to_string(), message);
                let mut extra = Map::new();
                append_omitted_images(&mut extra, omitted);
                if !extra.is_empty() {
                    step.insert("extra".to_string(), Value::Object(extra));
                }
                self.steps.push(Value::Object(step));
            }
            EventData::OutputMessageCompleted(data) => {
                self.flush();
                let mut acc = AgentStepAcc::new(event.ts);
                let mut omitted = Vec::new();
                acc.message = build_message_content(&data.message, self.redact, &mut omitted);
                self.images_omitted += omitted.len();
                append_omitted_images(&mut acc.extra, omitted);
                acc.reasoning = data
                    .message
                    .reasoning_display_text()
                    .or_else(|| self.pending_thinking.take())
                    .map(|t| self.content_or_redacted(t));
                for part in &data.message.content {
                    if let ContentPart::ToolCall(call) = part {
                        acc.tool_calls.push(json!({
                            "tool_call_id": call.id,
                            "function_name": call.name,
                            "arguments": self.arguments_or_redacted(&call.arguments),
                        }));
                    }
                }
                if let Some(meta) = &data.metadata {
                    acc.model_name = Some(meta.model.clone());
                    self.last_model = Some(meta.model.clone());
                }
                acc.usage = data.usage.clone();
                if let Some(code) = &data.error_code {
                    acc.extra.insert("error_code".to_string(), json!(code));
                }
                self.pending_thinking = None;
                self.open = Some(acc);
            }
            EventData::ReasonThinkingCompleted(data) => {
                self.pending_thinking = Some(data.thinking.clone());
            }
            EventData::ReasonCompleted(data) => {
                if data.success {
                    if let Some(acc) = self.open.as_mut() {
                        if acc.usage.is_none() {
                            acc.usage = data.usage.clone();
                        }
                        if let Some(d) = data.duration_ms {
                            acc.extra.insert("reason_duration_ms".to_string(), json!(d));
                        }
                    }
                } else {
                    // A failed LLM call with no assistant message still counts
                    // as an agent step so the failure is visible in sequence.
                    self.flush();
                    let mut acc = AgentStepAcc::new(event.ts);
                    if let Some(err) = &data.error {
                        acc.extra.insert(
                            "error".to_string(),
                            json!(self.content_or_redacted(err.clone())),
                        );
                    }
                    if let Some(d) = data.duration_ms {
                        acc.extra.insert("reason_duration_ms".to_string(), json!(d));
                    }
                    self.open = Some(acc);
                    self.flush();
                }
            }
            EventData::ToolStarted(data) => {
                let arguments = self.arguments_or_redacted(&data.tool_call.arguments);
                let acc = self.open.get_or_insert_with(|| AgentStepAcc::new(event.ts));
                // Assistant messages normally carry tool-call parts already;
                // this covers paths that only emit `tool.started`.
                if !acc.has_tool_call(&data.tool_call.id) {
                    acc.tool_calls.push(json!({
                        "tool_call_id": data.tool_call.id,
                        "function_name": data.tool_call.name,
                        "arguments": arguments,
                    }));
                }
            }
            EventData::ToolCallRequested(data) => {
                let calls: Vec<(String, String, Value)> = data
                    .tool_calls
                    .iter()
                    .map(|call| {
                        (
                            call.id.clone(),
                            call.name.clone(),
                            self.arguments_or_redacted(&call.arguments),
                        )
                    })
                    .collect();
                let acc = self.open.get_or_insert_with(|| AgentStepAcc::new(event.ts));
                for (id, name, arguments) in calls {
                    if !acc.has_tool_call(&id) {
                        acc.tool_calls.push(json!({
                            "tool_call_id": id,
                            "function_name": name,
                            "arguments": arguments,
                        }));
                    }
                }
            }
            EventData::ToolCompleted(data) => {
                let mut omitted = Vec::new();
                let content: Value = if let Some(err) = &data.error {
                    Value::String(self.content_or_redacted(format!("[error] {err}")))
                } else {
                    match &data.result {
                        Some(parts) => build_observation_content(parts, self.redact, &mut omitted),
                        None => Value::String(String::new()),
                    }
                };
                self.images_omitted += omitted.len();
                let mut extra = Map::new();
                extra.insert("tool_name".to_string(), json!(data.tool_name));
                extra.insert("status".to_string(), json!(data.status));
                if let Some(d) = data.duration_ms {
                    extra.insert("duration_ms".to_string(), json!(d));
                }
                let acc = self.open.get_or_insert_with(|| AgentStepAcc::new(event.ts));
                append_omitted_images(&mut acc.extra, omitted);
                let mut observation = Map::new();
                observation.insert("source_call_id".to_string(), json!(data.tool_call_id));
                observation.insert("content".to_string(), content);
                observation.insert("extra".to_string(), Value::Object(extra));
                // Subagent linkage (Harbor RFC 0001): when this tool call spawned
                // a subagent, attach a `subagent_trajectory_ref` pointing at the
                // child session's own ATIF export. Ref-only — the child's events
                // are not embedded (this fold sees only one session's events; see
                // knowledge/evaluation/atif-adoption.md, "Subagent trajectories").
                if let Some(child) = subagent_child_session(data) {
                    observation.insert(
                        "subagent_trajectory_ref".to_string(),
                        subagent_trajectory_ref(&child),
                    );
                }
                acc.observations.push(Value::Object(observation));
            }
            // Turn events are boundaries, not steps: close the open step and
            // record turn stats at the root extension point.
            EventData::TurnCompleted(TurnCompletedData {
                turn_id,
                iterations,
                duration_ms,
                ..
            }) => {
                self.flush();
                let mut t = Map::new();
                t.insert("turn_id".to_string(), json!(turn_id.to_string()));
                t.insert("status".to_string(), json!("completed"));
                t.insert("iterations".to_string(), json!(iterations));
                if let Some(d) = duration_ms {
                    t.insert("duration_ms".to_string(), json!(d));
                }
                self.turns.push(Value::Object(t));
            }
            EventData::TurnFailed(TurnFailedData { turn_id, error, .. }) => {
                self.flush();
                self.turns.push(json!({
                    "turn_id": turn_id.to_string(),
                    "status": "failed",
                    "error": self.content_or_redacted(error.clone()),
                }));
            }
            EventData::TurnSealed(TurnSealedData {
                turn_id,
                reason,
                iterations,
                ..
            }) => {
                self.flush();
                let mut t = Map::new();
                t.insert("turn_id".to_string(), json!(turn_id.to_string()));
                t.insert("status".to_string(), json!("sealed"));
                t.insert("reason".to_string(), json!(reason));
                if let Some(i) = iterations {
                    t.insert("iterations".to_string(), json!(i));
                }
                self.turns.push(Value::Object(t));
            }
            EventData::TurnCancelled(TurnCancelledData {
                turn_id, reason, ..
            }) => {
                self.flush();
                let mut t = Map::new();
                t.insert("turn_id".to_string(), json!(turn_id.to_string()));
                t.insert("status".to_string(), json!("cancelled"));
                if let Some(r) = reason {
                    t.insert("reason".to_string(), json!(r));
                }
                self.turns.push(Value::Object(t));
            }
            // Everything else (deltas, lifecycle, budget, voice, ...) is
            // observability detail with no ATIF equivalent.
            _ => {}
        }
    }

    fn arguments_or_redacted(&self, arguments: &Value) -> Value {
        if self.redact {
            Value::String(REDACTED.to_string())
        } else {
            arguments.clone()
        }
    }

    fn flush(&mut self) {
        let Some(acc) = self.open.take() else {
            return;
        };
        if let Some(usage) = &acc.usage {
            self.totals.add(usage);
        }
        let mut step = Map::new();
        step.insert("timestamp".to_string(), json!(acc.timestamp.to_rfc3339()));
        step.insert("source".to_string(), json!("agent"));
        if let Some(model) = acc.model_name.or_else(|| self.last_model.clone()) {
            step.insert("model_name".to_string(), json!(model));
        }
        step.insert("message".to_string(), acc.message);
        if let Some(reasoning) = acc.reasoning {
            step.insert("reasoning_content".to_string(), json!(reasoning));
        }
        if !acc.tool_calls.is_empty() {
            step.insert("tool_calls".to_string(), Value::Array(acc.tool_calls));
        }
        if !acc.observations.is_empty() {
            step.insert(
                "observation".to_string(),
                json!({ "results": acc.observations }),
            );
        }
        if let Some(usage) = &acc.usage {
            step.insert("metrics".to_string(), usage_to_metrics(usage));
        }
        if !acc.extra.is_empty() {
            step.insert("extra".to_string(), Value::Object(acc.extra));
        }
        self.steps.push(Value::Object(step));
    }

    /// Finish the fold: flush the trailing step and assign 1-based step ids.
    fn finish(mut self) -> (Vec<Value>, Vec<Value>, Totals, Option<String>, usize) {
        self.flush();
        for (i, step) in self.steps.iter_mut().enumerate() {
            if let Value::Object(map) = step {
                map.insert("step_id".to_string(), json!(i + 1));
            }
        }
        (
            self.steps,
            self.turns,
            self.totals,
            self.last_model,
            self.images_omitted,
        )
    }
}

fn timestamp(event: &Event) -> String {
    event.ts.to_rfc3339()
}

/// Build the ATIF `message` value for a step message. Tool-call/tool-result
/// parts are represented elsewhere on the step and are skipped here.
fn build_message_content(
    message: &RuntimeMessage,
    redact: bool,
    omitted: &mut Vec<Value>,
) -> Value {
    build_content_value(&message.content, redact, false, omitted)
}

/// Build the ATIF observation `content` value for a tool result. Non-media
/// parts (tool calls/results embedded in a result) are serialized to text as
/// before.
fn build_observation_content(
    parts: &[ContentPart],
    redact: bool,
    omitted: &mut Vec<Value>,
) -> Value {
    build_content_value(parts, redact, true, omitted)
}

/// Fold content parts into an ATIF `message`/`content` value.
///
/// Text-only content yields a JSON **string** (backward compatible, and what
/// text-only consumers/scorers expect). When at least one image part can be
/// materialized into an ATIF image ContentPart, the value is a ContentPart
/// **array** (Harbor RFC 0001 / ATIF v1.6 multimodal): ordered text and image
/// parts. The RFC allows `message`/`content` to be a string OR an array, so
/// both shapes are spec-legal; consumers that only read text can still project
/// the `text` parts out of an array.
///
/// `serialize_other` controls non-media parts (`ToolCall`/`ToolResult`): step
/// messages skip them (represented elsewhere on the step), observations
/// serialize them to a JSON text part as before.
///
/// An image that cannot be materialized (an inline image with neither a URL nor
/// base64 bytes) is flattened to an `"[image]"` text marker and its locator is
/// appended to `omitted`; such images keep the legacy `extra.omitted_images`
/// bookkeeping.
fn build_content_value(
    parts: &[ContentPart],
    redact: bool,
    serialize_other: bool,
    omitted: &mut Vec<Value>,
) -> Value {
    let redacted = |s: &str| {
        if redact {
            REDACTED.to_string()
        } else {
            s.to_string()
        }
    };
    let mut atif_parts: Vec<Value> = Vec::new();
    let mut has_image = false;
    for part in parts {
        match part {
            ContentPart::Text(t) => {
                atif_parts.push(json!({ "type": "text", "text": redacted(&t.text) }));
            }
            ContentPart::File(_) => match file_source(part, redact) {
                Some(source) => {
                    atif_parts.push(json!({ "type": "file", "source": source }));
                }
                None => {
                    atif_parts.push(json!({ "type": "text", "text": "[file]" }));
                }
            },
            ContentPart::Image(_) | ContentPart::ImageFile(_) => match image_source(part, redact) {
                Some(source) => {
                    has_image = true;
                    atif_parts.push(json!({ "type": "image", "source": source }));
                }
                None => {
                    // Genuinely unmaterializable: keep the marker + locator so
                    // the omission is still visible and counted.
                    atif_parts.push(json!({ "type": "text", "text": "[image]" }));
                    omitted.extend(omitted_image_ref(part, redact));
                }
            },
            ContentPart::ToolCall(_) | ContentPart::ToolResult(_) => {
                if serialize_other {
                    atif_parts.push(json!({
                        "type": "text",
                        "text": redacted(&serde_json::to_string(part).unwrap_or_default()),
                    }));
                }
            }
            // Reasoning is exported as ATIF `reasoning_content` on the step, not
            // as message content. Serializing the part here would also put the
            // opaque signature and encrypted payload into the export.
            ContentPart::Reasoning(_) => {}
            // `ContentPart` is `#[non_exhaustive]`; this arm is required outside
            // `everruns-core` and is unreachable in-workspace, where every crate
            // shares one core version.
            _ => {}
        }
    }
    if has_image {
        Value::Array(atif_parts)
    } else {
        // No materialized image → collapse to the text projection (a string),
        // preserving the prior behavior for text-only and omitted-image content.
        let text = atif_parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        Value::String(text)
    }
}

/// Build an ATIF image ContentPart `source` for an image part, or `None` when
/// the image cannot be materialized (an inline image with neither URL nor
/// base64). Prefers a lean reference over inlined bytes:
/// - `Image { url }` → `source.path = url`.
/// - `ImageFile { image_id }` → `source.path` = the org-scoped file-serving
///   route (`/v1/platform/images/{image_id}`); a consumer with the same auth fetches the
///   bytes. Keeps documents small and within the export size cap.
/// - `Image { base64 }` (no URL) → an inline `data:` URI in `source.path`. This
///   is the only self-contained representation, but it bloats the document and
///   counts toward the segment byte cap, so it is a last resort.
///
/// `media_type` (structural) is preserved when known. Under `redact`, the
/// content-bearing `path` is blanked while the structural `media_type` is kept.
fn image_source(part: &ContentPart, redact: bool) -> Option<Value> {
    let mut source = Map::new();
    match part {
        ContentPart::Image(image) => {
            // Materializable only if there is some locator to point at.
            if image.url.is_none() && image.base64.is_none() {
                return None;
            }
            if let Some(media_type) = &image.media_type {
                source.insert("media_type".to_string(), json!(media_type));
            }
            let path = if redact {
                REDACTED.to_string()
            } else if let Some(url) = &image.url {
                url.clone()
            } else {
                let b64 = image.base64.as_deref().unwrap_or_default();
                let media_type = image.media_type.as_deref().unwrap_or("image/png");
                format!("data:{media_type};base64,{b64}")
            };
            source.insert("path".to_string(), json!(path));
        }
        ContentPart::ImageFile(file) => {
            let path = if redact {
                REDACTED.to_string()
            } else {
                format!("/v1/platform/images/{}", file.image_id)
            };
            source.insert("path".to_string(), json!(path));
        }
        _ => return None,
    }
    Some(Value::Object(source))
}

/// Resolve a file (e.g. PDF) attachment to its ATIF `source`: a lean
/// reference to the file bytes via the files API.
fn file_source(part: &ContentPart, redact: bool) -> Option<Value> {
    let redacted = |s: &str| {
        if redact {
            REDACTED.to_string()
        } else {
            s.to_string()
        }
    };
    match part {
        ContentPart::File(f) => {
            let mut source = Map::new();
            source.insert(
                "path".to_string(),
                json!(format!("/v1/platform/files/{}", f.file_id)),
            );
            if let Some(filename) = &f.filename {
                source.insert("filename".to_string(), json!(redacted(filename)));
            }
            Some(Value::Object(source))
        }
        _ => None,
    }
}

/// The child session id of a subagent spawn, if this tool result is one.
///
/// The `spawn_agent` tool (subagent target) returns a JSON object carrying
/// `subagent_id` = the child session id; the tool result is emitted as
/// a single text ContentPart holding that JSON. Returns `None` for any other
/// tool or a result without a `subagent_id`.
fn subagent_child_session(data: &crate::events::ToolCompletedData) -> Option<String> {
    if data.tool_name != "spawn_agent" {
        return None;
    }
    for part in data.result.as_ref()? {
        if let ContentPart::Text(t) = part
            && let Ok(value) = serde_json::from_str::<Value>(&t.text)
            && let Some(id) = value.get("subagent_id").and_then(Value::as_str)
            && !id.is_empty()
        {
            return Some(id.to_string());
        }
    }
    None
}

/// Build the `subagent_trajectory_ref` array for an observation that spawned the
/// child session `child_session_id`. Ref-only: `trajectory_path` points at the
/// child's own ATIF export (a resolvable location per Harbor RFC 0001, which
/// requires at least one of `trajectory_id`/`trajectory_path`); `session_id` is
/// informational. The child trajectory is not embedded (see the ToolCompleted
/// handler).
fn subagent_trajectory_ref(child_session_id: &str) -> Value {
    json!([{
        "trajectory_path": format!("/v1/platform/sessions/{child_session_id}/export?format=atif"),
        "session_id": child_session_id,
    }])
}

/// Locator record for an image content part flattened to a `"[image]"`
/// marker: url / file_id / media_type / filename, as present on the part.
/// Never raw bytes — base64 payloads are dropped entirely. `redact` blanks
/// the content-bearing locators (url, filename) while keeping the structural
/// ones (file_id, media_type), mirroring `AtifOptions::redact_content`.
fn omitted_image_ref(part: &ContentPart, redact: bool) -> Option<Value> {
    let redacted = |s: &str| {
        if redact {
            REDACTED.to_string()
        } else {
            s.to_string()
        }
    };
    match part {
        ContentPart::Image(image) => {
            let mut m = Map::new();
            if let Some(url) = &image.url {
                m.insert("url".to_string(), json!(redacted(url)));
            }
            if let Some(media_type) = &image.media_type {
                m.insert("media_type".to_string(), json!(media_type));
            }
            Some(Value::Object(m))
        }
        ContentPart::ImageFile(file) => {
            let mut m = Map::new();
            m.insert("file_id".to_string(), json!(file.image_id.to_string()));
            if let Some(filename) = &file.filename {
                m.insert("filename".to_string(), json!(redacted(filename)));
            }
            Some(Value::Object(m))
        }
        _ => None,
    }
}

/// Append omitted-image locator records to a step's `extra.omitted_images`,
/// creating or extending the array. No-op (and no key) when `omitted` is
/// empty, so image-free steps carry no extra keys.
fn append_omitted_images(extra: &mut Map<String, Value>, omitted: Vec<Value>) {
    if omitted.is_empty() {
        return;
    }
    match extra.get_mut("omitted_images") {
        Some(Value::Array(existing)) => existing.extend(omitted),
        _ => {
            extra.insert("omitted_images".to_string(), Value::Array(omitted));
        }
    }
}

#[cfg(test)]
mod tests;
