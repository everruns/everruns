// Inputs and type names of the control plane's durable activities.
//
// Turns are not queued activities: they run on a data plane. The queue
// carries only the activities below; `task_driver` runs them.

use serde::{Deserialize, Serialize};

/// Durable schedule target input for an agent channel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledChannelInput {
    pub org_id: i64,
    pub channel_id: String,
}

/// Durable schedule target input for an agent-owned schedule trigger (EVE-757).
/// Mirrors [`ScheduledChannelInput`], re-homed on the agent + trigger.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledAgentTriggerInput {
    pub org_id: i64,
    pub agent_id: String,
    pub trigger_id: String,
}

// ============================================================================
// Activity Type Constants
// ============================================================================

/// Activity types. Every value is persisted in schedule targets and task
/// rows: keep them stable.
pub mod activity_types {
    pub const LEASED_RESOURCE_CLEANUP: &str = "leased_resource_cleanup";
    /// Persisted schedule targets are converted to this name by the contract migration.
    pub const INVOKE_SCHEDULED_CHANNEL: &str = "invoke_scheduled_channel";
    pub const INVOKE_AGENT_TRIGGER: &str = "invoke_agent_trigger";
}

/// Activities the server's cluster job pool claims.
///
/// Decision: these only ever called back into the control plane (the trigger
/// and channel bodies are server code; the lease sweep claims and settles
/// leases through it), so they moved off the v1 workers before those were
/// retired. Their names stay, since schedule and task rows store them.
pub const CONTROL_PLANE: [&str; 3] = [
    activity_types::LEASED_RESOURCE_CLEANUP,
    activity_types::INVOKE_SCHEDULED_CHANNEL,
    activity_types::INVOKE_AGENT_TRIGGER,
];
