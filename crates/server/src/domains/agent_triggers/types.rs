// Agent-triggers domain types — request shapes for the HTTP/MCP surface.
//
// Storage row types are re-exported from `crate::storage`. The stored `config`
// column is a JSONB blob parsed through its trigger-specific config type; the
// request DTOs below are the flat shape callers send, which commands normalize.

use crate::domains::agent_triggers::record::{AgentTriggerType, TriggerEventFilter};
use chrono::{DateTime, Utc};
use everruns_contracts::runtime::saved_scripts::ScriptRun;
use everruns_contracts::runtime::wake_check::WakeIf;
use everruns_core::channel::SessionBinding;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

pub use crate::storage::{AgentTriggerRow, CreateAgentTriggerRow, UpdateAgentTrigger};

/// One recent durable execution of an agent schedule trigger.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentTriggerRun {
    /// Non-secret trigger kind, cron, timezone and session mode at dispatch.
    pub configuration: Option<Value>,
    /// Stable input message admitted by this execution, when recorded.
    pub input_message_id: Option<everruns_contracts::typed_id::MessageId>,
    /// What fired it: manual, schedule, or unknown for old records.
    pub source: Option<String>,
    /// Authenticated user who fired it, when recorded.
    pub requested_by: Option<uuid::Uuid>,
    /// Number of task attempts observed; absent when unavailable.
    pub attempts: Option<u32>,
    /// Resulting session's prefixed public identifier, when available.
    #[schema(example = "session_550e8400e29b41d4a716446655440000")]
    pub session_id: Option<String>,
    /// Trigger configuration revision observed at dispatch.
    pub trigger_revision: Option<DateTime<Utc>>,
    /// Durable execution identifier.
    pub id: String,
    /// Outcome of the run's task: completed, failed, skipped, cancelled, or queued, running or retrying while it is outstanding.
    pub status: String,
    /// Time the execution was scheduled.
    pub scheduled_at: DateTime<Utc>,
    /// Time the execution completed, when terminal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<DateTime<Utc>>,
    /// Failure message for an unsuccessful execution.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Request to create a trigger on an agent.
#[derive(Debug, Clone, Deserialize, ToSchema, serde::Serialize)]
pub struct CreateAgentTriggerRequest {
    /// Name within the agent's package (lowercase letters, digits and
    /// hyphens). GitHub source sync uses it as the trigger's key.
    #[serde(default)]
    #[schema(example = "daily-report")]
    pub name: Option<String>,
    /// Trigger kind. Omitted values retain the schedule API default.
    #[serde(default)]
    pub trigger_type: AgentTriggerType,
    /// Cron expression that drives the durable schedule. Accepts 5-field
    /// (min hour day month weekday) or 7-field (sec … year) form.
    #[schema(example = "0 9 * * *")]
    #[serde(default)]
    pub cron_expression: Option<String>,
    /// IANA timezone identifier for cron evaluation (default `UTC`).
    #[serde(default = "default_timezone")]
    #[schema(example = "UTC")]
    pub timezone: String,
    /// Whether invocations reuse a stable session or create a new one.
    #[serde(default)]
    pub session_mode: SessionBinding,
    /// Message content or `{{template}}` sent when the trigger fires.
    #[schema(example = "Run the daily digest")]
    pub message: String,
    /// Schedule, webhook and GitHub only: a saved script the trigger runs
    /// instead of asking the model. The run is recorded under `message`. With
    /// a target conversation the script is a check: it must set
    /// `wake_agent_on_output` or `wake_agent_on_failure`, or come with `wake_if`.
    #[serde(default)]
    pub script: Option<ScriptRun>,
    /// Yes/no question a decision model answers about each event, after the
    /// filter and the script. The agent wakes only when the probability of
    /// yes reaches the threshold; a check that breaks wakes it.
    #[serde(default)]
    pub wake_if: Option<WakeIf>,
    /// Schedule and GitHub only: the agent's channel whose conversation each run speaks
    /// in, instead of a session of the trigger's own. Needs
    /// `target_binding_key`.
    #[serde(default)]
    #[schema(example = "appchan_01933b5a000070008000000000000001")]
    pub target_channel_id: Option<String>,
    /// Schedule and GitHub only: the conversation on `target_channel_id`, keyed the way
    /// the channel binds sessions: `slack:user:{user_id}` (a direct message)
    /// or `slack:channel:{channel_id}` (top-level posts).
    #[serde(default)]
    #[schema(example = "slack:user:U0123ABCD")]
    pub target_binding_key: Option<String>,
    /// Shared secret for webhook triggers.
    #[serde(default)]
    pub token: Option<String>,
    /// Optional per-ingress, per-IP webhook request limit.
    #[serde(default)]
    #[schema(example = 60)]
    pub rate_limit_per_minute: Option<u32>,
    /// Webhook only: template for the delivery idempotency key.
    #[serde(default)]
    #[schema(example = "{{webhook.headers.x-github-delivery}}")]
    pub event_id_template: Option<String>,
    /// Webhook and MCP event: template for the event subject. Required for
    /// `session_mode: per_thread`, which keeps one session per subject.
    #[serde(default)]
    #[schema(example = "{{webhook.json.action}}")]
    pub subject_template: Option<String>,
    /// Webhook, GitHub and MCP event: conditions an event must meet to start a run.
    #[serde(default)]
    pub filter: Option<TriggerEventFilter>,
    /// GitHub only: subscribed events (`pull_request` or
    /// `pull_request.opened`). Defaults to pull request open/update events.
    #[serde(default)]
    #[schema(example = json!(["pull_request.opened"]))]
    pub github_events: Option<Vec<String>>,
    /// GitHub only: repositories (`owner/name`) to accept; empty accepts all.
    #[serde(default)]
    #[schema(example = json!(["everruns/everruns"]))]
    pub repositories: Option<Vec<String>>,
    /// MCP event only: name of the agent's MCP server attachment to subscribe to.
    #[serde(default)]
    #[schema(example = "tracker")]
    pub mcp_server: Option<String>,
    /// MCP event only: event name from the server's `events/list`.
    #[serde(default)]
    #[schema(example = "issue.created")]
    pub mcp_event: Option<String>,
    /// MCP event only: subscription arguments object (the event's `inputSchema`).
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub mcp_event_arguments: Option<Value>,
    /// Shared endpoint auth is not supported by webhook triggers.
    #[serde(default)]
    pub auth: Option<Value>,
    /// Whether the trigger is active on creation (default `true`).
    #[serde(default = "default_enabled")]
    #[schema(example = true)]
    pub enabled: bool,
}

/// Request to update a trigger. Only provided fields change; the rest are
/// preserved from the stored config.
#[derive(Debug, Clone, Default, Deserialize, ToSchema, serde::Serialize)]
pub struct UpdateAgentTriggerRequest {
    /// Replacement name within the agent's package.
    #[serde(default)]
    #[schema(example = "daily-report")]
    pub name: Option<String>,
    /// Replacement cron expression.
    #[serde(default)]
    #[schema(example = "0 9 * * 1-5")]
    pub cron_expression: Option<String>,
    /// Replacement IANA timezone identifier.
    #[serde(default)]
    #[schema(example = "UTC")]
    pub timezone: Option<String>,
    /// Replacement session reuse strategy.
    #[serde(default)]
    pub session_mode: Option<SessionBinding>,
    /// Replacement message sent when the trigger fires.
    #[serde(default)]
    #[schema(example = "Run the daily digest")]
    pub message: Option<String>,
    /// Replacement saved script. An empty script name removes it, so the
    /// trigger asks the model again.
    #[serde(default)]
    pub script: Option<ScriptRun>,
    /// Replacement wake question. An empty question removes it.
    #[serde(default)]
    pub wake_if: Option<WakeIf>,
    /// Replacement target channel. An empty string removes the target, so
    /// runs use a session of the trigger's own again.
    #[serde(default)]
    #[schema(example = "appchan_01933b5a000070008000000000000001")]
    pub target_channel_id: Option<String>,
    /// Replacement target conversation; given with `target_channel_id`.
    #[serde(default)]
    #[schema(example = "slack:user:U0123ABCD")]
    pub target_binding_key: Option<String>,
    /// Replacement webhook token.
    #[serde(default)]
    pub token: Option<String>,
    /// Replacement per-ingress, per-IP webhook request limit.
    #[serde(default)]
    #[schema(example = 60)]
    pub rate_limit_per_minute: Option<u32>,
    /// Replacement idempotency-key template. An empty string removes it.
    #[serde(default)]
    #[schema(example = "{{webhook.headers.x-github-delivery}}")]
    pub event_id_template: Option<String>,
    /// Replacement subject template. An empty string removes it.
    #[serde(default)]
    #[schema(example = "{{webhook.json.action}}")]
    pub subject_template: Option<String>,
    /// Replacement filter. A filter with no conditions removes it.
    #[serde(default)]
    pub filter: Option<TriggerEventFilter>,
    /// Replacement GitHub event subscriptions.
    #[serde(default)]
    #[schema(example = json!(["pull_request.opened"]))]
    pub github_events: Option<Vec<String>>,
    /// Replacement GitHub repository scope. An empty list accepts all.
    #[serde(default)]
    #[schema(example = json!(["everruns/everruns"]))]
    pub repositories: Option<Vec<String>>,
    /// Replacement MCP server attachment name.
    #[serde(default)]
    #[schema(example = "tracker")]
    pub mcp_server: Option<String>,
    /// Replacement MCP event name.
    #[serde(default)]
    #[schema(example = "issue.created")]
    pub mcp_event: Option<String>,
    /// Replacement MCP event subscription arguments.
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub mcp_event_arguments: Option<Value>,
    /// Shared endpoint auth is not supported by webhook triggers.
    #[serde(default)]
    pub auth: Option<Value>,
    /// Replacement enabled state.
    #[serde(default)]
    #[schema(example = true)]
    pub enabled: Option<bool>,
}

fn default_timezone() -> String {
    "UTC".to_string()
}

fn default_enabled() -> bool {
    true
}
