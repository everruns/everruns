//! Per-tool hook pipeline and batch interaction classification for `ActAtom`.
//!
//! `AfterToolHook` (EVE-222) runs after each individual tool execution and can
//! mutate the result (e.g. persist output to VFS, inject metadata). After the
//! batch finishes, [`emit_interactions`] classifies pause conditions (connection
//! setup, URL/form elicitation, hard approvals, client-side tools), sets
//! `waiting_for_tool_results`, and emits `tool.call_requested` events.

use crate::engine::dependency_outage;
use crate::engine::events::{EventContext, EventRequest, ToolCallRequestedData};
use crate::engine::tool_types::{
    ASK_USER_TOOL_NAME, CONFIRM_URL_ELICITATION_TOOL, FORM_ELICITATION_CALL_ID_PREFIX,
    FormElicitationRequired, MCP_ELICITATION_ARGUMENT, ToolApprovalRequired, ToolCall,
    ToolDefinition, ToolResult, UrlElicitationRequired,
};
use crate::engine::{event_emitter::EventEmitter, tool_context::ToolContext};
pub(crate) use crate::tool_hooks::{AfterToolHook, BeforeToolDecision, BeforeToolHook};
use async_trait::async_trait;
use everruns_contracts::error_causes::WithCauses as _;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

use super::ExecutionContext;
use super::act::ActResult;

/// One immutable pipeline shared by the batch, detached tails and nested calls.
/// Synthetic calls from form elicitation and approval must precede client dispatch.
#[derive(Clone, Default)]
pub(super) struct ToolPipeline {
    pub narration: Vec<Arc<dyn crate::engine::capabilities::ToolNarrationHook>>,
    pub before: Vec<Arc<dyn BeforeToolHook>>,
    pub after: Vec<Arc<dyn AfterToolHook>>,
    pub infrastructure: Vec<Arc<dyn AfterToolHook>>,
}

/// THREAT[TM-HOOK-007]: run transforms in declaration order, then authorize
/// the final call exactly once. A gate has no way to replace its arguments.
pub(super) async fn run_before_tool_hooks(
    hooks: &[Arc<dyn BeforeToolHook>],
    mut tool_call: ToolCall,
    tool_def: &ToolDefinition,
    context: &ToolContext,
) -> BeforeToolDecision {
    use crate::tool_hooks::GateDecision;
    let mut gates = Vec::new();
    for hook in hooks {
        if let Some(gate) = hook.policy_gate() {
            gates.push(gate);
        } else {
            tool_call = match hook.before_exec(tool_call, tool_def, context).await {
                BeforeToolDecision::Continue(updated) => updated,
                stop => return stop,
            };
        }
    }
    // The permission gate asks first: its answer covers the call for the
    // gates after it, so a person is asked once.
    gates.sort_by_key(|gate| !gate.decides_permissions());
    if let Some(reason) = unenforced_permission(&gates, &tool_call, tool_def) {
        return BeforeToolDecision::Block {
            tool_call,
            reason,
            user_message: None,
        };
    }
    for gate in gates {
        match gate.authorize(&tool_call, tool_def, context).await {
            GateDecision::Allow => {}
            stop => return stop.apply(tool_call),
        }
    }
    BeforeToolDecision::Continue(tool_call)
}

/// THREAT[TM-AUTHZ]: a tool that needs a yes never runs where nothing can ask
/// for one. Its own default decides, since settings live with the gate.
fn unenforced_permission(
    gates: &[&dyn crate::tool_hooks::ToolPolicyGate],
    tool_call: &ToolCall,
    tool_def: &ToolDefinition,
) -> Option<String> {
    use everruns_contracts::permissions::PermissionMode;
    let needed = tool_def
        .hints()
        .permission
        .as_ref()?
        .for_call(&tool_call.arguments);
    if needed.default == PermissionMode::Allow && !needed.every_call
        || gates.iter().any(|gate| gate.decides_permissions())
    {
        return None;
    }
    Some(format!(
        "`{}` needs permission `{}`, and nothing in this runtime can ask a person for it, so it \
         did not run.",
        tool_call.name, needed.name
    ))
}

impl ToolPipeline {
    /// Run the pre-tool-use chain and turn its decision into what ActAtom needs:
    /// the (possibly transformed) call, plus the result to record instead of
    /// running it when a hook blocked or deferred the call.
    ///
    /// A deferral (hosted tool approval, EVE-1140) carries its own structured
    /// result, so post-act hooks can turn it into a pause and a replayed act
    /// settles to the same outcome.
    pub(super) async fn before_tool(
        &self,
        tool_call: ToolCall,
        tool_def: &ToolDefinition,
        context: &ToolContext,
    ) -> (ToolCall, Option<ToolResult>) {
        if let Some(refused) = outage_refusal(&tool_call, tool_def, context).await {
            return (tool_call, Some(refused));
        }
        if self.before.is_empty() && tool_def.hints().permission.is_none() {
            return (tool_call, None);
        }
        match run_before_tool_hooks(&self.before, tool_call, tool_def, context).await {
            BeforeToolDecision::Continue(updated) => (updated, None),
            BeforeToolDecision::Block {
                tool_call, reason, ..
            } => {
                tracing::warn!(
                    session_id = %context.session_id,
                    tool_call_id = %tool_call.id,
                    tool_name = %tool_call.name,
                    reason = %reason,
                    "ActAtom: pre_tool_use hook blocked execution"
                );
                let result = ToolResult {
                    details: None,
                    tool_call_id: tool_call.id.clone(),
                    result: None,
                    images: None,
                    error: Some(format!("blocked by pre_tool_use hook: {reason}")),
                    connection_required: None,
                    raw_output: None,
                };
                (tool_call, Some(result))
            }
            BeforeToolDecision::Defer {
                tool_call,
                mut result,
            } => {
                tracing::info!(
                    session_id = %context.session_id,
                    tool_call_id = %tool_call.id,
                    tool_name = %tool_call.name,
                    "ActAtom: pre_tool_use hook deferred execution"
                );
                result.tool_call_id = tool_call.id.clone();
                (tool_call, Some(result))
            }
        }
    }

    /// Background artifacts get capability processing only.
    pub(super) async fn after_nested_tool(
        &self,
        tool_call: &ToolCall,
        tool_def: &ToolDefinition,
        result: &mut ToolResult,
        context: &ToolContext,
    ) {
        for hook in &self.after {
            hook.after_exec(tool_call, tool_def, result, context).await;
        }
    }

    /// Model-visible results also get persistence and a mandatory final ceiling.
    pub(super) async fn after_tool(
        &self,
        tool_call: &ToolCall,
        tool_def: &ToolDefinition,
        result: &mut ToolResult,
        context: &ToolContext,
    ) {
        self.after_nested_tool(tool_call, tool_def, result, context)
            .await;
        for hook in &self.infrastructure {
            hook.after_exec(tool_call, tool_def, result, context).await;
        }
        record_outage(tool_call, tool_def, result, context);
        OutputHardLimitHook
            .after_exec(tool_call, tool_def, result, context)
            .await;
    }
}

// ============================================================================
// Dependency outage breaker (crate::engine::dependency_outage)
// ============================================================================

fn outage_key(tool_call: &ToolCall, tool_def: &ToolDefinition) -> (String, String) {
    let attribution = tool_def.capability_attribution();
    let key = dependency_outage::dependency_key(attribution.map(|(id, _)| id), &tool_call.name);
    let label = attribution
        .and_then(|(_, name)| name)
        .map(str::to_string)
        .unwrap_or_else(|| key.clone());
    (key, label)
}

fn outage_org(context: &ToolContext) -> String {
    // Same key as the reason step's internal org id (`organization.rs`).
    context
        .org_id
        .map(|org| {
            everruns_contracts::runtime::organization::org_internal_id_from_public(org).to_string()
        })
        .unwrap_or_else(|| "0".to_string())
}

/// The answer of a call whose dependency's breaker is open, instead of
/// running it. Queues the session's wake check on the way.
async fn outage_refusal(
    tool_call: &ToolCall,
    tool_def: &ToolDefinition,
    context: &ToolContext,
) -> Option<ToolResult> {
    let (key, label) = outage_key(tool_call, tool_def);
    let org = outage_org(context);
    let now = chrono::Utc::now();
    let dependency_outage::Gate::Refuse(outage) =
        dependency_outage::breakers().gate(&org, &key, now)
    else {
        return None;
    };
    let wakes = match context.schedule_store.as_deref() {
        Some(store) => matches!(
            dependency_outage::schedule_check(store, context.session_id, &key, None, now).await,
            dependency_outage::Wait::Scheduled { .. } | dependency_outage::Wait::Queued
        ),
        None => false,
    };
    tracing::info!(
        session_id = %context.session_id,
        tool_name = %tool_call.name,
        dependency = %key,
        wakes,
        "ActAtom: dependency outage breaker refused the call"
    );
    let message = dependency_outage::refusal_message(&label, outage, wakes);
    Some(ToolResult {
        tool_call_id: tool_call.id.clone(),
        result: Some(json!({ "error": &message })),
        error: Some(message),
        ..ToolResult::default()
    })
}

/// Count the call's outcome on its dependency's breaker.
fn record_outage(
    tool_call: &ToolCall,
    tool_def: &ToolDefinition,
    result: &ToolResult,
    context: &ToolContext,
) {
    let (key, _) = outage_key(tool_call, tool_def);
    let org = outage_org(context);
    match result.error.as_deref() {
        None => dependency_outage::breakers().success(&org, &key),
        Some(error) if dependency_outage::counts_as_failure(error) => {
            dependency_outage::breakers().failure(&org, &key, chrono::Utc::now())
        }
        Some(_) => {}
    }
}

// ============================================================================
// OutputHardLimitHook (EVE-225)
// ============================================================================

/// Maximum tool result size in bytes before truncation (64 KiB).
///
/// THREAT[TM-AGENT-012]: large results consume context window, increase cost,
/// and expand the prompt injection surface.
const MAX_TOOL_RESULT_BYTES: usize = 64 * 1024;

const TRUNCATION_SUFFIX: &str =
    " — output exceeded the 64 KiB limit. Try quiet flags, pipes, or redirect to file.";

/// Cumulative ceiling on native image payloads (base64 bytes) per tool result.
///
/// Decision: images get their own budget instead of the 64 KiB text ceiling.
/// They are stored as artifacts and reach the model as image parts, priced by
/// pixels rather than bytes, so a text-sized cap only made every ordinary
/// screenshot (a 1280x800 PNG is ~100-200 KiB) vanish. 5 MiB matches the
/// strictest per-image provider limit (Anthropic) and still bounds storage.
const MAX_TOOL_IMAGE_BYTES: usize = 5 * 1024 * 1024;

/// Infrastructure hook that enforces a hard 64 KiB ceiling on tool result text.
///
/// Always applied by `ToolPipeline::after_tool` and cannot be removed
/// by capabilities. Runs after all capability-contributed hooks so that
/// persistence hooks (EVE-222) can capture full output before truncation.
///
/// Head-and-tail truncation with UTF-8 safety, with an LLM-actionable marker
/// where bytes were dropped.
pub struct OutputHardLimitHook;

impl OutputHardLimitHook {
    /// Truncate `text` to `MAX_TOOL_RESULT_BYTES` with UTF-8-safe cuts,
    /// keeping the head and the tail around an omission marker.
    ///
    /// Head-only truncation dropped what usually matters most at the end of
    /// long output: a command's final lines and errors, a page's last
    /// entries. Three quarters of the room goes to the head, the rest to the
    /// tail.
    fn truncate(text: String) -> String {
        if text.len() <= MAX_TOOL_RESULT_BYTES {
            return text;
        }
        // Room for the marker, whose byte count has at most 20 digits.
        let content_budget = MAX_TOOL_RESULT_BYTES.saturating_sub(TRUNCATION_MARKER_MAX);
        let mut head_end = content_budget / 4 * 3;
        while head_end > 0 && !text.is_char_boundary(head_end) {
            head_end -= 1;
        }
        let mut tail_start = text.len() - (content_budget - head_end);
        while tail_start < text.len() && !text.is_char_boundary(tail_start) {
            tail_start += 1;
        }
        let omitted = tail_start - head_end;
        format!(
            "{}{}{}",
            &text[..head_end],
            truncation_marker(omitted),
            &text[tail_start..]
        )
    }
}

/// Marker between the kept head and tail of a truncated result.
fn truncation_marker(omitted_bytes: usize) -> String {
    format!("\n\n[… {omitted_bytes} bytes omitted{TRUNCATION_SUFFIX}]\n\n")
}

/// Upper bound of `truncation_marker`'s length.
const TRUNCATION_MARKER_MAX: usize = TRUNCATION_SUFFIX.len() + 64;

#[async_trait]
impl AfterToolHook for OutputHardLimitHook {
    async fn after_exec(
        &self,
        tool_call: &ToolCall,
        _tool_def: &ToolDefinition,
        result: &mut ToolResult,
        _context: &ToolContext,
    ) {
        // Truncate the result JSON value if it exceeds the limit.
        if let Some(val) = result.result.take() {
            match val {
                serde_json::Value::String(s) => {
                    let original_len = s.len();
                    let truncated = Self::truncate(s);
                    if truncated.len() < original_len {
                        tracing::warn!(
                            tool_name = %tool_call.name,
                            tool_call_id = %tool_call.id,
                            result_bytes = original_len,
                            limit = MAX_TOOL_RESULT_BYTES,
                            "Tool result exceeded hard limit, truncated"
                        );
                    }
                    result.result = Some(serde_json::Value::String(truncated));
                }
                other => {
                    // Non-string JSON: serialize, check size, convert to
                    // truncated string if over limit.
                    let serialized = serde_json::to_string(&other).unwrap_or_default();
                    if serialized.len() > MAX_TOOL_RESULT_BYTES {
                        tracing::warn!(
                            tool_name = %tool_call.name,
                            tool_call_id = %tool_call.id,
                            result_bytes = serialized.len(),
                            limit = MAX_TOOL_RESULT_BYTES,
                            "Tool result exceeded hard limit, truncated"
                        );
                        let truncated = Self::truncate(serialized);
                        result.result = Some(serde_json::Value::String(truncated));
                    } else {
                        result.result = Some(other);
                    }
                }
            }
        }

        // Also cap error messages (unlikely to be huge, but defense in depth).
        if let Some(err) = result.error.take() {
            if err.len() > MAX_TOOL_RESULT_BYTES {
                tracing::warn!(
                    tool_name = %tool_call.name,
                    tool_call_id = %tool_call.id,
                    result_bytes = err.len(),
                    limit = MAX_TOOL_RESULT_BYTES,
                    "Tool error exceeded hard limit, truncated"
                );
            }
            result.error = Some(Self::truncate(err));
        }

        // Cap native image payloads too. These bypass `result.result` JSON size
        // checks and are appended directly as ContentPart::Image later. Enforce
        // both a per-image ceiling (no single image larger than the budget) and
        // a cumulative budget (many smaller images cannot blow past it either).
        if let Some(images) = result.images.as_mut() {
            let original_count = images.len();
            let mut cumulative = 0usize;
            images.retain(|img| {
                let len = img.base64.len();
                if len > MAX_TOOL_IMAGE_BYTES {
                    return false;
                }
                match cumulative.checked_add(len) {
                    Some(total) if total <= MAX_TOOL_IMAGE_BYTES => {
                        cumulative = total;
                        true
                    }
                    _ => false,
                }
            });
            let dropped = original_count.saturating_sub(images.len());
            if dropped > 0 {
                tracing::warn!(
                    tool_name = %tool_call.name,
                    tool_call_id = %tool_call.id,
                    dropped_images = dropped,
                    kept_images = images.len(),
                    kept_bytes = cumulative,
                    limit = MAX_TOOL_IMAGE_BYTES,
                    "Tool images exceeded hard limit and were dropped"
                );
                // Say so in the result: a silently missing screenshot reads as
                // a tool that returned nothing.
                let note = format!(
                    "[{dropped} image(s) or document(s) dropped: over the {} MiB limit for one tool result.]",
                    MAX_TOOL_IMAGE_BYTES / (1024 * 1024)
                );
                result.result = Some(match result.result.take() {
                    Some(serde_json::Value::String(text)) if text.is_empty() => {
                        serde_json::Value::String(note)
                    }
                    Some(serde_json::Value::String(text)) => {
                        serde_json::Value::String(format!("{text}\n\n{note}"))
                    }
                    Some(serde_json::Value::Object(mut map)) => {
                        map.insert(
                            "images_dropped".to_string(),
                            serde_json::Value::String(note),
                        );
                        serde_json::Value::Object(map)
                    }
                    Some(other) => serde_json::json!({ "result": other, "images_dropped": note }),
                    None => serde_json::Value::String(note),
                });
            }
            if images.is_empty() {
                result.images = None;
            }
        }
    }
}

// ============================================================================
// Batch interaction classification
// ============================================================================

/// Action produced by batch interaction classification.
#[derive(Debug, Clone)]
enum PostActAction {
    /// Emit a `tool.call_requested` event with synthetic client-side tool calls.
    EmitToolCallRequested {
        tool_calls: Vec<ToolCall>,
        tool_definitions: Vec<ToolDefinition>,
    },
}

/// Connections and URL consent each request a separate card.
fn connections(result: &mut ActResult) -> Vec<PostActAction> {
    let connections: Vec<crate::engine::tool_types::ConnectionRequired> = result
        .results
        .iter()
        .filter_map(|r| r.connection_required.clone())
        .collect();
    if connections.is_empty() {
        return vec![];
    }

    result.waiting_for_tool_results = true;

    let tool_calls: Vec<ToolCall> = connections
        .iter()
        .map(|required| {
            let mut arguments = json!({ "provider": required.provider });
            if let Some(subject) = required.subject {
                arguments["subject"] = json!(subject);
            }
            if let Some(setup_url) = required.setup_url.as_deref() {
                arguments["setup_url"] = json!(setup_url);
            }
            ToolCall {
                id: format!("setup_conn_{}", Uuid::now_v7()),
                name: "setup_connection".to_string(),
                arguments,
            }
        })
        .collect();

    vec![PostActAction::EmitToolCallRequested {
        tool_calls,
        tool_definitions: vec![],
    }]
}

/// Declining a URL is terminal. Never prompt again for a refusal.
fn url_consent(result: &mut ActResult) -> Vec<PostActAction> {
    let pending: Vec<UrlElicitationRequired> = result
        .results
        .iter()
        .filter_map(|r| UrlElicitationRequired::from_tool_result(&r.result))
        // A refusal is a finished decision. Asking again in a card would
        // nag the user for something they just said no to.
        .filter(|elicitation| !elicitation.declined)
        .collect();

    if pending.is_empty() {
        return vec![];
    }

    result.waiting_for_tool_results = true;
    result.waiting_for_url_elicitation = true;

    let tool_calls: Vec<ToolCall> = pending
        .iter()
        .map(|elicitation| ToolCall {
            id: format!("url_elicitation_{}", Uuid::now_v7()),
            name: CONFIRM_URL_ELICITATION_TOOL.to_string(),
            // The whole elicitation travels in the arguments so the card can
            // show the server, its reason, and the full URL with the domain
            // highlighted, without re-reading the tool result.
            arguments: json!({
                "server": elicitation.server,
                "tool": elicitation.tool,
                "retry_tool": elicitation.retry_tool,
                "message": elicitation.message,
                "url": elicitation.url,
                "url_host": elicitation.url_host,
                "url_is_punycode": elicitation.url_is_punycode,
            }),
        })
        .collect();

    vec![PostActAction::EmitToolCallRequested {
        tool_calls,
        tool_definitions: vec![],
    }]
}

/// Whether ActAtom executes `call` itself. Client-side tools wait for the
/// client. So does a provider's remote MCP approval request: it has no tool
/// definition, and a person answers it through the same tool-results path.
/// Any other unknown tool goes to the server, which reports it.
pub(super) fn runs_on_server(call: &ToolCall, tool_definitions: &[ToolDefinition]) -> bool {
    match tool_definitions.iter().find(|td| td.name() == call.name) {
        Some(td) => !matches!(td, ToolDefinition::ClientSide(_)),
        None => call.name != everruns_contracts::openai_hosted_tools::OPENAI_MCP_APPROVAL_TOOL,
    }
}

const FORM_ELICITATION_TIMEOUT_SECONDS: i64 = 300;
const FORM_ELICITATION_NUDGE_LEAD_SECONDS: i64 = 60;

/// Form prompts join the ordinary ask_user batch.
fn add_forms(result: &mut ActResult) {
    let pending: Vec<FormElicitationRequired> = result
        .results
        .iter()
        .filter_map(|r| FormElicitationRequired::from_tool_result(&r.result))
        .collect();
    if pending.is_empty() {
        return;
    }

    let asked_at = chrono::Utc::now();
    let expires_at = asked_at + chrono::Duration::seconds(FORM_ELICITATION_TIMEOUT_SECONDS);
    let nudge_at = expires_at - chrono::Duration::seconds(FORM_ELICITATION_NUDGE_LEAD_SECONDS);

    for elicitation in pending {
        result.client_tool_calls.push(ToolCall {
            id: format!("{FORM_ELICITATION_CALL_ID_PREFIX}{}", Uuid::now_v7()),
            name: ASK_USER_TOOL_NAME.to_string(),
            arguments: json!({
                "questions": elicitation.questions,
                "timeout_seconds": FORM_ELICITATION_TIMEOUT_SECONDS,
                "asked_at": asked_at.to_rfc3339(),
                "nudge_at": nudge_at.to_rfc3339(),
                "expires_at": expires_at.to_rfc3339(),
                MCP_ELICITATION_ARGUMENT: {
                    "server": elicitation.server,
                    "tool": elicitation.tool,
                    "retry_tool": elicitation.retry_tool,
                    "message": elicitation.message,
                    "fingerprint": elicitation.fingerprint,
                },
            }),
        });
    }
}

/// A hard approval always pauses, even with no client available.
fn add_approvals(result: &mut ActResult) {
    let pending: Vec<ToolCall> = result
        .results
        .iter()
        .filter_map(|r| ToolApprovalRequired::from_tool_result(&r.result))
        .map(|request| request.request_call())
        .collect();
    for call in pending {
        // A replayed act re-derives the same id; never queue it twice.
        if !result.client_tool_calls.iter().any(|c| c.id == call.id) {
            result.client_tool_calls.push(call);
        }
    }
}

/// True when an act left a hard approval request pending.
pub fn has_pending_tool_approval(client_tool_calls: &[ToolCall]) -> bool {
    client_tool_calls
        .iter()
        .any(|call| call.name == crate::engine::tool_types::APPROVE_TOOL_CALL_TOOL)
}

/// Emit the authorized client calls and synthetic requests together.
fn client_requests(result: &mut ActResult) -> Vec<PostActAction> {
    if result.client_tool_calls.is_empty() {
        return vec![];
    }

    result.waiting_for_tool_results = true;

    vec![PostActAction::EmitToolCallRequested {
        tool_calls: result.client_tool_calls.clone(),
        tool_definitions: result.client_tool_definitions.clone(),
    }]
}

/// Classify batch interactions. Synthetic form and approval calls must be
/// present before the client batch is rendered.
fn classify_interactions(result: &mut ActResult) -> Vec<PostActAction> {
    let mut actions = connections(result);
    actions.extend(url_consent(result));
    add_forms(result);
    add_approvals(result);
    actions.extend(client_requests(result));
    actions
}

/// Classify batch interactions and emit `tool.call_requested` events for any
/// pauses (connection setup, URL/form elicitation, hard approvals, client tools).
pub(super) async fn emit_interactions<E: EventEmitter>(
    context: &ExecutionContext,
    result: &mut ActResult,
    event_emitter: &E,
    render_request: impl Fn(&[ToolCall], &[ToolDefinition]) -> ToolCallRequestedData,
) {
    for action in classify_interactions(result) {
        match action {
            PostActAction::EmitToolCallRequested {
                tool_calls,
                tool_definitions: action_defs,
            } => {
                let event = EventRequest::new(
                    context.session_id,
                    EventContext::from_execution_context(context),
                    render_request(&tool_calls, &action_defs),
                );
                if let Err(e) = event_emitter.emit(event).await {
                    tracing::warn!(
                        error = %e.with_causes(),
                        "ActAtom: failed to emit tool.call_requested event"
                    );
                }
            }
        }
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {

    #[test]
    fn provider_approval_waits_for_the_client_but_other_unknown_tools_do_not() {
        let call = |name: &str| ToolCall {
            id: "c".into(),
            name: name.into(),
            arguments: json!({}),
        };
        let approval = everruns_contracts::openai_hosted_tools::OPENAI_MCP_APPROVAL_TOOL;
        assert!(!runs_on_server(&call(approval), &[]));
        assert!(runs_on_server(&call("missing_tool"), &[]));
    }

    use super::*;
    use crate::engine::execution::act::ToolCallResult;
    use crate::engine::tool_types::{ConnectionRequired, ConnectionRequiredSubject, ToolResult};
    use std::sync::Mutex;

    fn make_tool_call_result(connection_required: Option<&str>) -> ToolCallResult {
        ToolCallResult {
            tool_call: ToolCall {
                id: "call_1".to_string(),
                name: "some_tool".to_string(),
                arguments: json!({}),
            },
            result: ToolResult {
                details: None,
                tool_call_id: "call_1".to_string(),
                result: Some(json!({})),
                images: None,
                error: None,
                connection_required: connection_required.map(ConnectionRequired::provider_only),
                raw_output: None,
            },
            success: true,
            status: "success".to_string(),
            connection_required: connection_required.map(ConnectionRequired::provider_only),
            determinism_fatal: None,
        }
    }

    #[test]
    fn test_connection_setup_hook_no_connections() {
        let mut result = ActResult {
            results: vec![make_tool_call_result(None)],
            completed: true,
            success_count: 1,
            error_count: 0,
            waiting_for_tool_results: false,
            waiting_for_url_elicitation: false,
            blocked: false,
            client_tool_calls: vec![],
            client_tool_definitions: vec![],
        };

        let actions = classify_interactions(&mut result);
        assert!(actions.is_empty());
        assert!(!result.waiting_for_tool_results);
    }

    #[test]
    fn test_connection_setup_hook_with_connection() {
        let mut result = ActResult {
            results: vec![make_tool_call_result(Some("github"))],
            completed: true,
            success_count: 0,
            error_count: 0,
            waiting_for_tool_results: false,
            waiting_for_url_elicitation: false,
            blocked: false,
            client_tool_calls: vec![],
            client_tool_definitions: vec![],
        };

        let actions = classify_interactions(&mut result);
        assert_eq!(actions.len(), 1);
        assert!(result.waiting_for_tool_results);

        match &actions[0] {
            PostActAction::EmitToolCallRequested { tool_calls, .. } => {
                assert_eq!(tool_calls.len(), 1);
                assert_eq!(tool_calls[0].name, "setup_connection");
                assert_eq!(tool_calls[0].arguments["provider"], "github");
            }
        }
    }

    #[test]
    fn connection_setup_hook_preserves_subject_and_setup_url() {
        let required = ConnectionRequired::with_setup(
            "mcp_oauth_linear",
            ConnectionRequiredSubject::Agent,
            "/agents/agent_123?tab=mcp",
        );
        let mut call_result = make_tool_call_result(None);
        call_result.result.connection_required = Some(required.clone());
        call_result.connection_required = Some(required);
        let mut result = ActResult {
            results: vec![call_result],
            completed: true,
            success_count: 0,
            error_count: 0,
            waiting_for_tool_results: false,
            waiting_for_url_elicitation: false,
            blocked: false,
            client_tool_calls: vec![],
            client_tool_definitions: vec![],
        };

        let actions = classify_interactions(&mut result);

        match &actions[0] {
            PostActAction::EmitToolCallRequested { tool_calls, .. } => {
                assert_eq!(
                    tool_calls[0].arguments,
                    json!({
                        "provider": "mcp_oauth_linear",
                        "subject": "agent",
                        "setup_url": "/agents/agent_123?tab=mcp",
                    })
                );
            }
        }
    }

    fn make_elicitation_result(declined: bool) -> ToolCallResult {
        let payload = UrlElicitationRequired {
            code: crate::engine::tool_types::URL_ELICITATION_REQUIRED_CODE.to_string(),
            error: "needs a person".to_string(),
            url: "https://pay.example.com/authorize/42".to_string(),
            url_host: "pay.example.com".to_string(),
            url_is_punycode: false,
            server: "billing".to_string(),
            tool: "charge".to_string(),
            retry_tool: "mcp_billing_charge".to_string(),
            message: "Authorize the charge".to_string(),
            declined,
        };
        ToolCallResult {
            tool_call: ToolCall {
                id: "call_1".to_string(),
                name: "mcp_billing_charge".to_string(),
                arguments: json!({}),
            },
            result: ToolResult {
                details: None,
                tool_call_id: "call_1".to_string(),
                result: Some(serde_json::to_value(&payload).expect("serialize")),
                images: None,
                error: None,
                connection_required: None,
                raw_output: None,
            },
            success: true,
            status: "success".to_string(),
            connection_required: None,
            determinism_fatal: None,
        }
    }

    fn act_result(results: Vec<ToolCallResult>) -> ActResult {
        ActResult {
            results,
            completed: true,
            success_count: 1,
            error_count: 0,
            waiting_for_tool_results: false,
            waiting_for_url_elicitation: false,
            blocked: false,
            client_tool_calls: vec![],
            client_tool_definitions: vec![],
        }
    }

    #[test]
    fn url_elicitation_hook_pauses_and_asks_for_consent() {
        let mut result = act_result(vec![make_elicitation_result(false)]);

        let actions = classify_interactions(&mut result);

        assert!(
            result.waiting_for_tool_results,
            "the turn must hold while a human decides"
        );
        assert_eq!(actions.len(), 1);
        match &actions[0] {
            PostActAction::EmitToolCallRequested { tool_calls, .. } => {
                assert_eq!(tool_calls.len(), 1);
                assert_eq!(tool_calls[0].name, CONFIRM_URL_ELICITATION_TOOL);
                let arguments = &tool_calls[0].arguments;
                // The card needs the full URL and the domain to highlight.
                assert_eq!(arguments["url"], "https://pay.example.com/authorize/42");
                assert_eq!(arguments["url_host"], "pay.example.com");
                assert_eq!(arguments["server"], "billing");
                assert_eq!(arguments["tool"], "charge");
                assert_eq!(arguments["retry_tool"], "mcp_billing_charge");
                assert_eq!(arguments["message"], "Authorize the charge");
                assert_eq!(arguments["url_is_punycode"], false);
            }
        }
    }

    #[test]
    fn url_elicitation_hook_does_not_re_ask_after_a_refusal() {
        let mut result = act_result(vec![make_elicitation_result(true)]);

        let actions = classify_interactions(&mut result);

        assert!(actions.is_empty());
        assert!(
            !result.waiting_for_tool_results,
            "a refusal is a decision; the turn continues"
        );
    }

    #[test]
    fn url_elicitation_hook_ignores_ordinary_results() {
        let mut result = act_result(vec![make_tool_call_result(None)]);

        let actions = classify_interactions(&mut result);

        assert!(actions.is_empty());
        assert!(!result.waiting_for_tool_results);
    }

    fn make_form_elicitation_result() -> ToolCallResult {
        let payload = FormElicitationRequired {
            code: crate::engine::tool_types::FORM_ELICITATION_REQUIRED_CODE.to_string(),
            error: "The server needs answers".to_string(),
            server: "deploys".to_string(),
            tool: "release".to_string(),
            retry_tool: "mcp_deploys_release".to_string(),
            message: "Which environment?".to_string(),
            questions: vec![json!({"kind": "choice", "id": "environment"})],
            fingerprint: "abc123".to_string(),
        };
        let mut result = make_tool_call_result(None);
        result.result.result = Some(serde_json::to_value(&payload).expect("serialize"));
        result
    }

    #[test]
    fn form_elicitation_hook_asks_through_the_ask_user_pause() {
        let mut result = act_result(vec![make_form_elicitation_result()]);

        let actions = classify_interactions(&mut result);
        assert_eq!(result.client_tool_calls.len(), 1);
        let call = &result.client_tool_calls[0];
        assert_eq!(call.name, ASK_USER_TOOL_NAME);
        assert!(call.id.starts_with(FORM_ELICITATION_CALL_ID_PREFIX));
        let elicitation = &call.arguments[MCP_ELICITATION_ARGUMENT];
        assert_eq!(elicitation["server"], "deploys");
        assert_eq!(elicitation["tool"], "release");
        assert_eq!(elicitation["retry_tool"], "mcp_deploys_release");
        assert_eq!(elicitation["fingerprint"], "abc123");
        assert_eq!(call.arguments["questions"][0]["id"], "environment");
        assert!(call.arguments["expires_at"].is_string());

        assert_eq!(actions.len(), 1);
        assert!(result.waiting_for_tool_results);
    }

    #[test]
    fn form_elicitation_hook_ignores_ordinary_results() {
        let mut result = act_result(vec![make_tool_call_result(None)]);

        assert!(classify_interactions(&mut result).is_empty());

        assert!(result.client_tool_calls.is_empty());
    }

    #[test]
    fn test_client_side_tool_hook_no_client_tools() {
        let mut result = ActResult {
            results: vec![],
            completed: true,
            success_count: 0,
            error_count: 0,
            waiting_for_tool_results: false,
            waiting_for_url_elicitation: false,
            blocked: false,
            client_tool_calls: vec![],
            client_tool_definitions: vec![],
        };

        let actions = classify_interactions(&mut result);
        assert!(actions.is_empty());
        assert!(!result.waiting_for_tool_results);
    }

    #[test]
    fn test_client_side_tool_hook_with_client_tools() {
        let client_call = ToolCall {
            id: "call_client".to_string(),
            name: "browser_click".to_string(),
            arguments: json!({"selector": "#btn"}),
        };

        let mut result = ActResult {
            results: vec![],
            completed: true,
            success_count: 0,
            error_count: 0,
            waiting_for_tool_results: false,
            waiting_for_url_elicitation: false,
            blocked: false,
            client_tool_calls: vec![client_call.clone()],
            client_tool_definitions: vec![],
        };

        let actions = classify_interactions(&mut result);
        assert_eq!(actions.len(), 1);
        assert!(result.waiting_for_tool_results);

        match &actions[0] {
            PostActAction::EmitToolCallRequested { tool_calls, .. } => {
                assert_eq!(tool_calls.len(), 1);
                assert_eq!(tool_calls[0].name, "browser_click");
            }
        }
    }

    // ========================================================================
    // OutputHardLimitHook tests (EVE-225)
    // ========================================================================

    use crate::engine::tool_context::ToolContext;
    use crate::engine::typed_id::SessionId;

    fn make_tool_call() -> ToolCall {
        ToolCall {
            id: "call_test".to_string(),
            name: "test_tool".to_string(),
            arguments: json!({}),
        }
    }

    fn make_tool_def() -> ToolDefinition {
        ToolDefinition::Builtin(crate::engine::tool_types::BuiltinTool {
            name: "test_tool".to_string(),
            display_name: None,
            description: "test".to_string(),
            parameters: json!({}),
            policy: crate::engine::tool_types::ToolPolicy::Auto,
            category: None,
            deferrable: crate::engine::tool_types::DeferrablePolicy::Never,
            hints: Default::default(),
            full_parameters: None,
        })
    }

    struct MarkerHook {
        name: &'static str,
        calls: Arc<Mutex<Vec<&'static str>>>,
    }

    #[async_trait]
    impl AfterToolHook for MarkerHook {
        async fn after_exec(
            &self,
            _tool_call: &ToolCall,
            _tool_def: &ToolDefinition,
            result: &mut ToolResult,
            _context: &ToolContext,
        ) {
            self.calls.lock().unwrap().push(self.name);
            let value = result
                .result
                .take()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default();
            result.result = Some(json!(format!("{value}-{}", self.name)));
        }
    }

    #[tokio::test]
    async fn capability_hooks_run_before_runtime_final_hooks() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let capability_hooks: Vec<Arc<dyn AfterToolHook>> = vec![Arc::new(MarkerHook {
            name: "capability",
            calls: Arc::clone(&calls),
        })];
        let final_hooks: Vec<Arc<dyn AfterToolHook>> = vec![Arc::new(MarkerHook {
            name: "final",
            calls: Arc::clone(&calls),
        })];
        let mut result = ToolResult {
            details: None,
            tool_call_id: "call_test".into(),
            result: Some(json!("start")),
            images: None,
            error: None,
            connection_required: None,
            raw_output: None,
        };

        ToolPipeline {
            after: capability_hooks,
            infrastructure: final_hooks,
            ..Default::default()
        }
        .after_tool(
            &make_tool_call(),
            &make_tool_def(),
            &mut result,
            &ToolContext::new(SessionId::new()),
        )
        .await;

        assert_eq!(*calls.lock().unwrap(), ["capability", "final"]);
        assert_eq!(result.result, Some(json!("start-capability-final")));
    }

    #[tokio::test]
    async fn test_output_hard_limit_passthrough_small() {
        let hook = OutputHardLimitHook;
        let tc = make_tool_call();
        let td = make_tool_def();
        let ctx = ToolContext::new(SessionId::new());
        let mut result = ToolResult {
            details: None,
            tool_call_id: "call_test".into(),
            result: Some(json!("hello")),
            images: None,
            error: None,
            connection_required: None,
            raw_output: None,
        };

        hook.after_exec(&tc, &td, &mut result, &ctx).await;
        assert_eq!(result.result, Some(json!("hello")));
    }

    #[tokio::test]
    async fn test_output_hard_limit_truncates_large_string() {
        let hook = OutputHardLimitHook;
        let tc = make_tool_call();
        let td = make_tool_def();
        let ctx = ToolContext::new(SessionId::new());
        let big = "x".repeat(MAX_TOOL_RESULT_BYTES + 1000);
        let mut result = ToolResult {
            details: None,
            tool_call_id: "call_test".into(),
            result: Some(json!(big)),
            images: None,
            error: None,
            connection_required: None,
            raw_output: None,
        };

        hook.after_exec(&tc, &td, &mut result, &ctx).await;

        let text = result.result.unwrap();
        let s = text.as_str().unwrap();
        assert!(s.len() <= MAX_TOOL_RESULT_BYTES);
        assert!(s.contains(TRUNCATION_SUFFIX));
    }

    #[test]
    fn hard_limit_keeps_the_head_and_the_tail() {
        let text = format!(
            "HEAD-START{}é{}TAIL-END",
            "a".repeat(MAX_TOOL_RESULT_BYTES),
            "b".repeat(MAX_TOOL_RESULT_BYTES)
        );
        let original = text.len();
        let truncated = OutputHardLimitHook::truncate(text);
        assert!(truncated.len() <= MAX_TOOL_RESULT_BYTES);
        assert!(truncated.starts_with("HEAD-START"));
        assert!(truncated.ends_with("TAIL-END"));
        let marker = truncated
            .split("[… ")
            .nth(1)
            .and_then(|rest| rest.split(" bytes omitted").next())
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap();
        // Kept text plus the omitted bytes is the whole original.
        assert_eq!(
            truncated.len() - truncation_marker(marker).len() + marker,
            original
        );
    }

    #[tokio::test]
    async fn test_output_hard_limit_at_exact_limit() {
        let hook = OutputHardLimitHook;
        let tc = make_tool_call();
        let td = make_tool_def();
        let ctx = ToolContext::new(SessionId::new());
        let exact = "a".repeat(MAX_TOOL_RESULT_BYTES);
        let mut result = ToolResult {
            details: None,
            tool_call_id: "call_test".into(),
            result: Some(json!(exact)),
            images: None,
            error: None,
            connection_required: None,
            raw_output: None,
        };

        hook.after_exec(&tc, &td, &mut result, &ctx).await;

        let text = result.result.unwrap();
        let s = text.as_str().unwrap();
        // Should NOT be truncated (equal to limit)
        assert_eq!(s.len(), MAX_TOOL_RESULT_BYTES);
        assert!(!s.contains("[Output truncated"));
    }

    #[tokio::test]
    async fn test_output_hard_limit_multibyte_boundary() {
        let hook = OutputHardLimitHook;
        let tc = make_tool_call();
        let td = make_tool_def();
        let ctx = ToolContext::new(SessionId::new());
        let ch = "€"; // 3 bytes
        let count = MAX_TOOL_RESULT_BYTES / ch.len() + 1;
        let big = ch.repeat(count);
        let mut result = ToolResult {
            details: None,
            tool_call_id: "call_test".into(),
            result: Some(json!(big)),
            images: None,
            error: None,
            connection_required: None,
            raw_output: None,
        };

        hook.after_exec(&tc, &td, &mut result, &ctx).await;

        let text = result.result.unwrap();
        let s = text.as_str().unwrap();
        assert!(s.len() <= MAX_TOOL_RESULT_BYTES);
        assert!(s.contains("bytes omitted"));
    }

    #[tokio::test]
    async fn test_output_hard_limit_truncates_error() {
        let hook = OutputHardLimitHook;
        let tc = make_tool_call();
        let td = make_tool_def();
        let ctx = ToolContext::new(SessionId::new());
        let big_err = "e".repeat(MAX_TOOL_RESULT_BYTES + 500);
        let mut result = ToolResult {
            details: None,
            tool_call_id: "call_test".into(),
            result: None,
            images: None,
            error: Some(big_err),
            connection_required: None,
            raw_output: None,
        };

        hook.after_exec(&tc, &td, &mut result, &ctx).await;

        let err = result.error.unwrap();
        assert!(err.len() <= MAX_TOOL_RESULT_BYTES);
        assert!(err.contains(TRUNCATION_SUFFIX));
    }

    #[tokio::test]
    async fn test_output_hard_limit_non_string_json() {
        let hook = OutputHardLimitHook;
        let tc = make_tool_call();
        let td = make_tool_def();
        let ctx = ToolContext::new(SessionId::new());
        // Small JSON object — should pass through
        let mut result = ToolResult {
            details: None,
            tool_call_id: "call_test".into(),
            result: Some(json!({"key": "value", "num": 42})),
            images: None,
            error: None,
            connection_required: None,
            raw_output: None,
        };

        hook.after_exec(&tc, &td, &mut result, &ctx).await;

        // Should remain as-is (small non-string JSON)
        assert_eq!(result.result, Some(json!({"key": "value", "num": 42})));
    }

    #[tokio::test]
    async fn test_output_hard_limit_drops_oversized_images() {
        let hook = OutputHardLimitHook;
        let tc = make_tool_call();
        let td = make_tool_def();
        let ctx = ToolContext::new(SessionId::new());

        let mut result = ToolResult {
            details: None,
            tool_call_id: "call_test".into(),
            result: Some(json!({"ok": true})),
            images: Some(vec![
                everruns_contracts::ToolResultImage {
                    base64: "a".repeat(32),
                    media_type: "image/png".to_string(),
                },
                everruns_contracts::ToolResultImage {
                    base64: "b".repeat(MAX_TOOL_IMAGE_BYTES + 1),
                    media_type: "image/png".to_string(),
                },
            ]),
            error: None,
            connection_required: None,
            raw_output: None,
        };

        hook.after_exec(&tc, &td, &mut result, &ctx).await;

        let images = result.images.unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].base64.len(), 32);
    }

    #[tokio::test]
    async fn test_output_hard_limit_enforces_cumulative_image_budget() {
        let hook = OutputHardLimitHook;
        let tc = make_tool_call();
        let td = make_tool_def();
        let ctx = ToolContext::new(SessionId::new());

        // Each image is half the limit, so the third one tips the cumulative
        // budget past MAX_TOOL_IMAGE_BYTES and must be dropped.
        let half = MAX_TOOL_IMAGE_BYTES / 2;
        let mut result = ToolResult {
            details: None,
            tool_call_id: "call_test".into(),
            result: Some(json!({"ok": true})),
            images: Some(vec![
                everruns_contracts::ToolResultImage {
                    base64: "a".repeat(half),
                    media_type: "image/png".to_string(),
                },
                everruns_contracts::ToolResultImage {
                    base64: "b".repeat(half),
                    media_type: "image/png".to_string(),
                },
                everruns_contracts::ToolResultImage {
                    base64: "c".repeat(half),
                    media_type: "image/png".to_string(),
                },
            ]),
            error: None,
            connection_required: None,
            raw_output: None,
        };

        hook.after_exec(&tc, &td, &mut result, &ctx).await;

        let images = result.images.unwrap();
        assert_eq!(
            images.len(),
            2,
            "third image should be dropped by cumulative budget"
        );
        assert!(images.iter().all(|i| i.base64.len() == half));
    }

    #[tokio::test]
    async fn test_output_hard_limit_normalizes_empty_images_to_none() {
        let hook = OutputHardLimitHook;
        let tc = make_tool_call();
        let td = make_tool_def();
        let ctx = ToolContext::new(SessionId::new());

        let mut result = ToolResult {
            details: None,
            tool_call_id: "call_test".into(),
            result: Some(json!({"ok": true})),
            images: Some(vec![everruns_contracts::ToolResultImage {
                base64: "a".repeat(MAX_TOOL_IMAGE_BYTES + 1),
                media_type: "image/png".to_string(),
            }]),
            error: None,
            connection_required: None,
            raw_output: None,
        };

        hook.after_exec(&tc, &td, &mut result, &ctx).await;

        assert!(
            result.images.is_none(),
            "images vec emptied by retain should normalize to None"
        );
        assert_eq!(
            result
                .result
                .as_ref()
                .and_then(|r| r.get("images_dropped"))
                .and_then(|v| v.as_str()),
            Some("[1 image(s) or document(s) dropped: over the 5 MiB limit for one tool result.]"),
            "the model must be told the image was dropped"
        );
    }

    #[tokio::test]
    async fn test_output_hard_limit_keeps_screenshot_sized_images() {
        // A 1280x800 PNG screenshot is well over the 64 KiB text ceiling; it
        // must still reach the model (regression: screenshots vanished).
        let hook = OutputHardLimitHook;
        let tc = make_tool_call();
        let td = make_tool_def();
        let ctx = ToolContext::new(SessionId::new());

        let mut result = ToolResult {
            details: None,
            tool_call_id: "call_test".into(),
            result: Some(json!("")),
            images: Some(vec![everruns_contracts::ToolResultImage {
                base64: "a".repeat(200 * 1024),
                media_type: "image/png".to_string(),
            }]),
            error: None,
            connection_required: None,
            raw_output: None,
        };

        hook.after_exec(&tc, &td, &mut result, &ctx).await;

        assert_eq!(result.images.map(|images| images.len()), Some(1));
        assert_eq!(result.result, Some(json!("")));
    }
}

#[cfg(test)]
#[path = "act_hooks_policy_gate_tests.rs"]
mod policy_gate_tests;
