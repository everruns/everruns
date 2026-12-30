// Agent-triggers domain — commands, queries, types.
//
// Agent triggers are agent-owned, cron-driven durable schedules that wake the
// agent on its own harness. Management is gated by the same policies as agent
// CRUD (see `domains::agents`): `AGENT_VIEW` for reads, `AGENT_MANAGE` for
// mutations and manual fires. See knowledge/foundations/domains.md for the command pattern.

mod channel_target;
pub mod commands;
pub mod deliveries;
pub mod events;
pub mod github;
pub mod limits;
pub mod manual;
pub mod mcp_event;
pub(crate) mod personal;
pub mod queries;
pub mod record;
mod schedule_invocation;
mod scheduled_channel;
mod scheduled_invocation;
pub use scheduled_invocation::invoke_scheduled_agent_trigger;

/// This conversation of one of `agent`'s channels as a schedule's target, when
/// a schedule can speak there.
pub(crate) async fn schedule_target(
    ctx: &crate::domains::common::Ctx,
    agent: &crate::storage::AgentRow,
    channel_id: &str,
    binding_key: &str,
) -> Option<record::ScheduleTriggerTarget> {
    channel_target::validate(
        ctx,
        record::AgentTriggerType::Schedule,
        agent,
        channel_id,
        binding_key,
    )
    .await
    .ok()
}

mod script_target;
pub mod types;
pub mod wake_check;
pub mod webhook;
pub mod webhook_invocation;

pub use commands::*;
pub use deliveries::*;
pub use manual::{ManualFireStatus, ManualTriggerEvent};
pub use mcp_event::McpEventTriggers;
pub use webhook_invocation::{WebhookTriggerInvocationRequest, invoke_webhook_agent_trigger};
