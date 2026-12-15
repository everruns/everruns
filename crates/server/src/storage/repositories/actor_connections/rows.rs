// Actor (agent identity) and organization connection rows.

use crate::kernel_imports::contracts::typed_id::ActorId;
use chrono::{DateTime, Utc};
use sqlx::FromRow;
use uuid::Uuid;

/// Agent identity connection row from database
#[derive(Debug, Clone, FromRow, everruns_server_macros::Columns)]
pub struct ActorConnectionRow {
    pub id: Uuid,
    pub actor_id: ActorId,
    pub provider: String,
    pub owner_scope: String,
    pub name: Option<String>,
    pub connection_type: String,
    pub provider_user_id: Option<String>,
    pub provider_username: Option<String>,
    pub access_token_encrypted: Option<Vec<u8>>,
    pub refresh_token_encrypted: Option<Vec<u8>>,
    pub scopes: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub installation_id: Option<i64>,
    /// Provider-specific metadata (e.g. provider org slug for personal tokens)
    pub provider_metadata: Option<sqlx::types::JsonValue>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Input for creating an actor connection
#[derive(Debug, Clone)]
pub struct CreateActorConnectionRow {
    pub actor_id: ActorId,
    pub provider: String,
    pub connection_type: String,
    pub provider_user_id: Option<String>,
    pub provider_username: Option<String>,
    pub access_token_encrypted: Option<Vec<u8>>,
    pub refresh_token_encrypted: Option<Vec<u8>>,
    pub scopes: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub installation_id: Option<i64>,
    /// Provider-specific metadata (e.g. provider org slug for personal tokens)
    pub provider_metadata: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default)]
pub struct CreateOrganizationConnectionRow {
    pub org_id: i64,
    pub name: String,
    pub provider: String,
    /// `None` stores `api_key`, the sandbox and search accounts' type. The
    /// shared GitHub App's link is `everruns_app`.
    pub connection_type: Option<String>,
    /// Absent for an installation-backed row: its tokens are minted on demand.
    pub access_token_encrypted: Option<Vec<u8>>,
    pub provider_user_id: Option<String>,
    pub provider_username: Option<String>,
    pub scopes: Option<String>,
    pub installation_id: Option<i64>,
    pub provider_metadata: Option<serde_json::Value>,
}

/// One provider account that managed Sandboxes used, as the orphaned managed
/// sandbox scan lists it (`background/sandbox_orphan_scan.rs`).
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct SandboxOrphanScanAccount {
    pub org_id: i64,
    pub provider: String,
    pub actor_id: Uuid,
    pub connection_id: Uuid,
}
