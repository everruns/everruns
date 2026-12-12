//! Runs one claimed durable task's activity: leased-resource cleanup and
//! scheduled channel and agent-trigger invocations. The server's cluster job
//! pool claims, heartbeats and settles the task (`background::worker_jobs`).
//!
//! Decision: the activity bodies take no cancellation. They are short
//! control-plane calls, so a reclaimed or cancelled task finishes its call and
//! its completion is refused (`TaskNotOwned`), rather than being cut off
//! mid-write.

use anyhow::Result;

use crate::worker_runtime::activities::{
    ScheduledAgentTriggerInput, ScheduledChannelInput, activity_types,
};
use crate::worker_runtime::durable::ClaimedTask;
use crate::worker_runtime::worker_adapters::WorkerAdapters;

/// Run `task`'s activity on `adapters`: the server's cluster job pool runs
/// the control plane activities (`activities::CONTROL_PLANE`) through this,
/// over its direct adapters.
///
/// # Errors
///
/// Returns the activity's error; the caller records the failure.
pub async fn run_activity<A: WorkerAdapters>(
    adapters: &A,
    task: &ClaimedTask,
) -> Result<serde_json::Value> {
    fn input<T: serde::de::DeserializeOwned>(task: &ClaimedTask) -> Result<T> {
        serde_json::from_value(task.input.clone())
            .map_err(|e| anyhow::anyhow!("Failed to parse {} input: {}", task.activity_type, e))
    }
    match task.activity_type.as_str() {
        activity_types::LEASED_RESOURCE_CLEANUP => {
            crate::worker_runtime::leased_resource_cleanup::execute_cleanup_activity(
                adapters,
                &input(task)?,
            )
            .await
        }
        activity_types::INVOKE_SCHEDULED_CHANNEL => {
            let input: ScheduledChannelInput = input(task)?;
            adapters
                .invoke_scheduled_channel(input.org_id, &input.channel_id)
                .await
                .map_err(anyhow::Error::from)
        }
        activity_types::INVOKE_AGENT_TRIGGER => {
            let input: ScheduledAgentTriggerInput = input(task)?;
            adapters
                .invoke_agent_trigger(input.org_id, &input.agent_id, &input.trigger_id, task.id)
                .await
                .map_err(anyhow::Error::from)
        }
        other => Err(anyhow::anyhow!("Unknown activity type: {other}")),
    }
}
