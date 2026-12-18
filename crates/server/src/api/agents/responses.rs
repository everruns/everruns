use crate::api::common::{AllowedAction, ApiResultExt, ErrorResponse, ResourceUrlable};
use crate::domains::agent_channels::record::{ChannelStatus, ChannelType};
use crate::domains::agents::record::Agent;
use crate::storage::StorageBackend;
use axum::{Json, http::StatusCode};
use everruns_contracts::typed_id::{AgentId, HarnessId};
use futures::future::try_join_all;
use serde::Serialize;
use std::collections::HashMap;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentHarnessStatus {
    Active,
    Archived,
    Deleted,
    Unresolved,
}

/// Harness preset a newly created session for this agent runs on.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentHarnessSummary {
    /// Locale-keyed display names and descriptions.
    pub localizations: everruns_contracts::runtime::localization::EntityLocalizations,
    /// Preset name: `base`, `conversation`, `worker` or `coding`.
    #[schema(example = "worker")]
    pub name: Option<String>,
    /// Preset name as shown in the console.
    #[schema(example = "Worker")]
    pub display_name: Option<String>,
    /// Whether the agent's harness is still usable.
    pub status: AgentHarnessStatus,
}

/// Non-secret metadata for an agent's inbound channels. Schedules are triggers.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentChannelSummary {
    /// Channel ID.
    #[schema(example = "channel_01933b5a000070008000000000000001")]
    pub id: String,
    /// Where the channel receives messages from.
    pub channel_type: ChannelType,
    /// Whether the channel accepts messages.
    #[schema(example = true)]
    pub enabled: bool,
    /// Health of the channel's connection.
    pub status: ChannelStatus,
}

/// Agent list/detail payload with relationship counts and resolved harness metadata.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentWithCounts {
    pub session_count: u64,
    pub effective_harness: AgentHarnessSummary,
    pub channels: Vec<AgentChannelSummary>,
    #[serde(flatten)]
    pub inner: Agent,
}

impl ResourceUrlable for AgentWithCounts {
    fn api_path() -> &'static str {
        Agent::api_path()
    }

    fn ui_path() -> &'static str {
        Agent::ui_path()
    }

    fn resource_id(&self) -> String {
        self.inner.resource_id()
    }

    fn allowed_actions(&self, api_base: &str) -> Vec<AllowedAction> {
        self.inner.allowed_actions(api_base)
    }
}

fn harness_status(value: &str) -> AgentHarnessStatus {
    match value {
        "active" => AgentHarnessStatus::Active,
        "archived" => AgentHarnessStatus::Archived,
        "deleted" => AgentHarnessStatus::Deleted,
        _ => AgentHarnessStatus::Unresolved,
    }
}

async fn resolve_agent_harnesses(
    db: &StorageBackend,
    org_id: i64,
    agents: &[Agent],
    _fallback_harness_name: Option<&str>,
) -> Result<HashMap<uuid::Uuid, AgentHarnessSummary>, (StatusCode, Json<ErrorResponse>)> {
    let ids: Vec<HarnessId> = agents.iter().map(|agent| agent.harness_id).collect();
    let harnesses = if ids.is_empty() {
        Vec::new()
    } else {
        db.get_harness_ancestry_by_ids(org_id, &ids)
            .await
            .log_internal_error_json("load agent harnesses")?
    };
    let harnesses_by_id: HashMap<HarnessId, _> = harnesses
        .into_iter()
        .map(|harness| (harness.id, harness))
        .collect();
    Ok(agents
        .iter()
        .map(|agent| {
            let summary = harnesses_by_id
                .get(&agent.harness_id)
                .map(|harness| AgentHarnessSummary {
                    localizations: harness.localizations.clone(),
                    name: Some(harness.name.clone()),
                    display_name: harness.display_name.clone(),
                    status: harness_status(&harness.status),
                })
                .unwrap_or(AgentHarnessSummary {
                    localizations: Default::default(),
                    name: None,
                    display_name: None,
                    status: AgentHarnessStatus::Unresolved,
                });
            (agent.internal_id, summary)
        })
        .collect())
}

async fn add_agent_counts(
    db: &StorageBackend,
    org_id: i64,
    agent: Agent,
    effective_harness: AgentHarnessSummary,
    channels: Vec<AgentChannelSummary>,
) -> Result<AgentWithCounts, (StatusCode, Json<ErrorResponse>)> {
    let agent_id = AgentId::from_uuid(agent.internal_id);
    let session_count = async {
        db.count_sessions_for_agent(org_id, agent_id)
            .await
            .log_internal_error_json("count agent sessions")
    };
    let session_count = session_count.await?;

    Ok(AgentWithCounts {
        session_count,
        effective_harness,
        channels,
        inner: agent,
    })
}

pub(super) async fn add_agents_counts(
    db: &StorageBackend,
    org_id: i64,
    agents: Vec<Agent>,
    fallback_harness_name: Option<&str>,
) -> Result<Vec<AgentWithCounts>, (StatusCode, Json<ErrorResponse>)> {
    let mut harnesses = resolve_agent_harnesses(db, org_id, &agents, fallback_harness_name).await?;
    let mut channels: HashMap<_, Vec<AgentChannelSummary>> = HashMap::new();
    if !agents.is_empty() {
        let ids: Vec<_> = agents.iter().map(|agent| agent.internal_id).collect();
        for row in db
            .list_agent_channel_summaries(org_id, &ids)
            .await
            .log_internal_error_json("list agent channels")?
        {
            let channel_type = ChannelType::from_str_opt(&row.channel_type)
                .ok_or_else(ErrorResponse::internal_error)?;
            channels
                .entry(row.agent_id)
                .or_default()
                .push(AgentChannelSummary {
                    id: row.public_id,
                    channel_type,
                    enabled: row.enabled,
                    status: ChannelStatus::from(row.status.as_str()),
                });
        }
    }
    try_join_all(agents.into_iter().map(|agent| {
        let effective_harness =
            harnesses
                .remove(&agent.internal_id)
                .unwrap_or(AgentHarnessSummary {
                    localizations: Default::default(),
                    name: None,
                    display_name: None,
                    status: AgentHarnessStatus::Unresolved,
                });
        let agent_channels = channels.remove(&agent.internal_id).unwrap_or_default();
        add_agent_counts(db, org_id, agent, effective_harness, agent_channels)
    }))
    .await
}
