// Rows the agent triggers repository reads and writes (agent-owned invocation triggers).

use crate::kernel_imports::contracts::typed_id::{
    ActorId, AgentId, HarnessId, PrincipalId, TriggerId,
};
use crate::storage::UpdateField;
use chrono::{DateTime, Utc};
use everruns_server_macros::Columns;
use sqlx::FromRow;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow, Columns)]
pub struct AgentTriggerRow {
    pub id: TriggerId,
    pub org_id: i64,
    pub agent_id: AgentId,
    pub trigger_type: String,
    pub ingress_id: Option<String>,
    pub config: serde_json::Value,
    pub config_encrypted: Option<Vec<u8>>,
    pub enabled: bool,
    pub durable_schedule_id: Option<Uuid>,
    pub execution_harness_id: Option<HarnessId>,
    pub execution_owner_principal_id: Option<PrincipalId>,
    pub execution_resolved_owner_user_id: Option<Uuid>,
    pub execution_actor_id: Option<ActorId>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    /// The trigger's name in its agent's package; None when never named.
    pub package_name: Option<String>,
    /// The person whose own schedule this is; None for the agent's own.
    pub owner_actor_id: Option<ActorId>,
}

#[derive(Debug, Clone)]
pub struct CreateAgentTriggerRow {
    pub org_id: i64,
    pub id: TriggerId,
    pub agent_id: AgentId,
    pub trigger_type: String,
    pub ingress_id: Option<String>,
    pub config: serde_json::Value,
    pub config_encrypted: Option<Vec<u8>>,
    pub enabled: bool,
    pub durable_schedule_id: Option<Uuid>,
    pub execution_harness_id: Option<HarnessId>,
    pub execution_owner_principal_id: Option<PrincipalId>,
    pub execution_resolved_owner_user_id: Option<Uuid>,
    pub execution_actor_id: Option<ActorId>,
    pub owner_actor_id: Option<ActorId>,
    /// A personal schedule's name, stored with the row: its unique index
    /// covers unnamed rows of nobody.
    pub package_name: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateAgentTrigger {
    pub trigger_type: Option<String>,
    pub config: Option<serde_json::Value>,
    pub config_encrypted: Option<Vec<u8>>,
    pub enabled: Option<bool>,
    pub durable_schedule_id: UpdateField<Uuid>,
    pub status: Option<String>,
}
