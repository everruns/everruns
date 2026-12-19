// A coordinated Slack channel turns on the agent's Threads and memory.
//
// Decisions (design "Channel conversations: one coordinator, many work
// threads", 2026-12-18):
// - "One agent, with threads" needs `start_thread` (Threads, the agent
//   running its own threads) and shared memory between the coordinator and
//   its threads (Agent memory). An agent without them still answers in a
//   coordinated channel, every message going to the coordinator, so the
//   channel adds them, the way the first Slack channel adds Reactions
//   (`slack_reactions`): an ordinary `update_agent` in the agent's history
//   that the author can undo.
// - Only when the channel is coordinated, and only what is missing from the
//   agent and its harness. An existing Threads config (Housekeeping's list of
//   agents) is never replaced.
// - Package-owned channels are skipped: the package is authoritative.

use crate::domains::agents::{UpdateAgentCmd, types::UpdateAgentRequest};
use crate::domains::common::*;
use crate::kernel_imports::AgentCapabilityConfig;
use crate::storage::AgentRow;
use everruns_contracts::capability::delegation::THREADS_CAPABILITY_ID;
use everruns_core::builtins::agent_memory::AGENT_MEMORY_CAPABILITY_ID;
use serde_json::Value;

/// Capabilities a coordinated channel's agent needs.
const NEEDED: [&str; 2] = [THREADS_CAPABILITY_ID, AGENT_MEMORY_CAPABILITY_ID];

/// Whether a validated Slack channel config is coordinated.
pub(super) fn is_coordinated(channel_config: &Value) -> bool {
    channel_config
        .get("session_strategy")
        .and_then(Value::as_str)
        == Some("coordinated")
}

/// Add Threads and Agent memory to `agent` when its Slack channel is
/// coordinated and they are missing.
pub(super) async fn ensure_threads(
    ctx: &Ctx,
    agent: &AgentRow,
    channel_config: &Value,
) -> Result<(), CommandError> {
    if !is_coordinated(channel_config) || channel_config.get("package_name").is_some() {
        return Ok(());
    }
    let mut capabilities =
        crate::domains::agents::queries::get_capabilities(&ctx.db, ctx.org_id(), agent.id.uuid())
            .await?;
    let harness = crate::domains::harnesses::queries::get_capabilities(
        &ctx.db,
        ctx.org_id(),
        agent.harness_id.uuid(),
    )
    .await?;
    let missing: Vec<&str> = NEEDED
        .into_iter()
        .filter(|id| {
            !capabilities
                .iter()
                .chain(harness.iter())
                .any(|capability| capability.capability_id() == *id)
        })
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    capabilities.extend(missing.into_iter().map(AgentCapabilityConfig::new));
    UpdateAgentCmd {
        id: agent.public_id.clone(),
        req: UpdateAgentRequest {
            capabilities: Some(capabilities),
            ..Default::default()
        },
    }
    .run(ctx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_coordinated;
    use serde_json::json;

    #[test]
    fn only_a_coordinated_config_counts() {
        assert!(is_coordinated(&json!({"session_strategy": "coordinated"})));
        assert!(!is_coordinated(&json!({"session_strategy": "per_channel"})));
        assert!(!is_coordinated(&json!({})));
    }
}
