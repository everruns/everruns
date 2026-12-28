//! Neutral session-scoped storage, schedule, and resource contracts.

use crate::runtime::error::Result;
use crate::runtime::leased_resource::{LeasedResource, UpsertLeasedResource};
use crate::runtime::session_schedule::SessionSchedule;
use crate::runtime::typed_id::{ScheduleId, SessionId};
use async_trait::async_trait;

/// Info about a stored key (without its value)
#[derive(Debug, Clone)]
pub struct KeyInfo {
    pub key: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

/// Info about a stored secret (without its value)
#[derive(Debug, Clone)]
pub struct SecretInfo {
    pub name: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

/// How a bound secret is put on an outbound request.
///
/// Only the declared header or named, structured form field may carry a value.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SecretAuth {
    /// `Authorization: Bearer <value>`.
    Bearer,
    /// `<name>: <value>`, e.g. `X-Api-Key`.
    Header {
        /// Header name.
        name: String,
    },
    /// One application/x-www-form-urlencoded field, never a body template.
    FormField { name: String },
}

/// Where a bound secret may be sent, and how.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SecretBinding {
    /// `https://host[:port][/path-prefix]` the value may be sent to.
    pub url: String,
    /// How the value is attached.
    pub auth: SecretAuth,
}

impl SecretBinding {
    /// Check the binding is an `https` origin (optionally with a path
    /// prefix) with no credentials, query, or fragment, and a sane header
    /// name. Returns the normalized URL (no trailing slash).
    pub fn validate(&self) -> std::result::Result<String, String> {
        let url = self.url.trim();
        let parsed = url::Url::parse(url).map_err(|e| format!("invalid binding url: {e}"))?;
        if parsed.scheme() != "https" {
            return Err("binding url must use https".to_string());
        }
        if parsed.host_str().is_none_or(str::is_empty) {
            return Err("binding url must name a host".to_string());
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err("binding url must not carry credentials".to_string());
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err("binding url must not have a query or fragment".to_string());
        }
        if let SecretAuth::Header { name } | SecretAuth::FormField { name } = &self.auth {
            let valid = !name.is_empty()
                && name.len() <= 128
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            if !valid {
                return Err("header name must be 1-128 letters, digits, '-' or '_'".to_string());
            }
            if matches!(self.auth, SecretAuth::Header { .. })
                && [
                    "host",
                    "content-length",
                    "transfer-encoding",
                    "connection",
                    "upgrade",
                    "te",
                    "proxy-authorization",
                ]
                .contains(&name.to_ascii_lowercase().as_str())
            {
                return Err("credential header is owned by the transport".into());
            }
        }
        Ok(url.trim_end_matches('/').to_string())
    }
}

/// Where a bound secret is stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SecretScope {
    /// This session only.
    #[default]
    Session,
    /// Every session of the session's agent.
    Agent,
}

/// A bound secret without its value: what the model may know.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BoundSecretInfo {
    /// Env var name the shell sees.
    pub name: String,
    pub binding: SecretBinding,
    pub scope: SecretScope,
}

/// A bound secret with its value, for the shell's credential injection only.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct BoundSecret {
    #[serde(flatten)]
    pub info: BoundSecretInfo,
    pub value: String,
}

impl std::fmt::Debug for BoundSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoundSecret")
            .field("info", &self.info)
            .field("value", &"<redacted>")
            .finish()
    }
}

/// Session key/value prefix the Framework Engine reserves for its own
/// per-session metadata in caller-owned host backends: the workspace binding,
/// Harness requirement and legacy cutover marker (EVE-1298). Tools never read
/// or write these keys; see the session storage capability's reserved list.
pub const FRAMEWORK_SESSION_KV_PREFIX: &str = "framework_session:";

/// Trait for session key/value and secret storage operations
///
/// This trait abstracts storage operations for tools that need to persist
/// data within a session. Implementations can:
/// - Store data in a database (production)
/// - Use in-memory storage for testing
///
/// Storage for session-scoped key/value pairs and secrets.
///
/// Key/value storage is for general data that doesn't need encryption.
/// Secret storage is for sensitive data that is encrypted at rest.
#[async_trait]
pub trait SessionStorageStore: Send + Sync {
    /// The host's shared credential service, independent of session KV/secrets.
    fn credential_service(
        &self,
    ) -> Option<std::sync::Arc<dyn super::credential_services::CredentialService>> {
        None
    }
    // Key/Value operations (plain text)

    /// Set a key/value pair (creates or updates)
    async fn set_value(&self, session_id: SessionId, key: &str, value: &str) -> Result<()>;

    /// Get a value by key
    async fn get_value(&self, session_id: SessionId, key: &str) -> Result<Option<String>>;

    /// Atomically remove and return a value by key.
    ///
    /// Implementations that can be shared between callers must override this
    /// operation atomically. The default preserves compatibility for stores
    /// that are only used by a single caller.
    async fn take_value(&self, session_id: SessionId, key: &str) -> Result<Option<String>> {
        let value = self.get_value(session_id, key).await?;
        if value.is_some() && !self.delete_value(session_id, key).await? {
            return Ok(None);
        }
        Ok(value)
    }

    /// Delete a key/value pair
    async fn delete_value(&self, session_id: SessionId, key: &str) -> Result<bool>;

    /// List all keys in a session
    async fn list_keys(&self, session_id: SessionId) -> Result<Vec<KeyInfo>>;

    // Secret operations (encrypted)

    /// Set a secret (creates or updates, value is encrypted before storage)
    async fn set_secret(&self, session_id: SessionId, name: &str, value: &str) -> Result<()>;

    /// Get a secret by name (value is decrypted before returning)
    async fn get_secret(&self, session_id: SessionId, name: &str) -> Result<Option<String>>;

    /// Delete a secret
    async fn delete_secret(&self, session_id: SessionId, name: &str) -> Result<bool>;

    /// List all secret names in a session (without values)
    async fn list_secrets(&self, session_id: SessionId) -> Result<Vec<SecretInfo>>;

    /// Legacy embedding-only bound metadata. Platform hosts use
    /// `credential_service` with a verified invocation instead.
    async fn list_bound_secrets(&self, session_id: SessionId) -> Result<Vec<BoundSecretInfo>> {
        let _ = session_id;
        Ok(Vec::new())
    }

    /// Legacy embedding-only value adapter. Platform workers refuse this
    /// session-only lookup and resolve through `credential_service`.
    ///
    /// THREAT[TM-BASH-030]: callers must never hand these values to the model;
    /// `get_secret` refuses bound names for the same reason.
    async fn resolve_bound_secrets(&self, session_id: SessionId) -> Result<Vec<BoundSecret>> {
        let _ = session_id;
        Ok(Vec::new())
    }
}

// ============================================================================
// SessionScheduleStore - For session-scoped schedule operations
// ============================================================================

/// Trait for session schedule CRUD operations.
///
/// Used by scheduling tools to create, cancel, and list schedules.
#[async_trait]
pub trait SessionScheduleStore: Send + Sync {
    /// Create a new schedule for a session, with no lifetime or budget.
    async fn create_schedule(
        &self,
        session_id: SessionId,
        description: String,
        cron_expression: Option<String>,
        scheduled_at: Option<chrono::DateTime<chrono::Utc>>,
        timezone: String,
    ) -> Result<SessionSchedule>;

    /// Create a new schedule after enforcing create-time limits in the same
    /// store operation. Backends with shared mutable state must override this
    /// to make the check-and-create sequence atomic. `bounds` is what the agent
    /// asked for. This default validates it against the default
    /// [`crate::runtime::session_schedule::BackgroundLimits`], so the agent
    /// always states what it needs, but it does not persist the bounds: a
    /// backend that enforces lifetime and budget (the server) overrides this,
    /// resolves against the org's limits and stores the result.
    async fn create_schedule_enforcing_limits(
        &self,
        session_id: SessionId,
        description: String,
        cron_expression: Option<String>,
        scheduled_at: Option<chrono::DateTime<chrono::Utc>>,
        timezone: String,
        bounds: crate::runtime::session_schedule::ScheduleBounds,
    ) -> std::result::Result<SessionSchedule, crate::runtime::session_schedule::ScheduleLimitError>
    {
        if bounds.check.is_some() {
            // It would be dropped, and every fire would wake the agent.
            return Err(
                crate::runtime::session_schedule::ScheduleLimitError::Rejected(
                    "Schedules cannot check a script, wake_when or wake_if in this environment."
                        .to_string(),
                ),
            );
        }
        crate::runtime::session_schedule::resolve_agent_schedule_bounds(
            &bounds,
            &crate::runtime::session_schedule::BackgroundLimits::default(),
            cron_expression.is_some(),
            chrono::Utc::now(),
        )
        .map_err(crate::runtime::session_schedule::ScheduleLimitError::Rejected)?;
        let per_session = self
            .count_active_schedules(session_id)
            .await
            .map_err(crate::runtime::session_schedule::ScheduleLimitError::Store)?;
        if per_session >= crate::runtime::session_schedule::MAX_ACTIVE_SCHEDULES_PER_SESSION {
            return Err(
                crate::runtime::session_schedule::ScheduleLimitError::Rejected(format!(
                    "Maximum {} active schedules per session. Cancel an existing schedule first.",
                    crate::runtime::session_schedule::MAX_ACTIVE_SCHEDULES_PER_SESSION
                )),
            );
        }

        let max_per_org = crate::runtime::session_schedule::DEFAULT_MAX_SCHEDULES_PER_ORG;
        let per_org = self
            .count_active_org_schedules()
            .await
            .map_err(crate::runtime::session_schedule::ScheduleLimitError::Store)?;
        if i64::from(per_org) >= max_per_org {
            return Err(
                crate::runtime::session_schedule::ScheduleLimitError::Rejected(format!(
                    "Maximum {max_per_org} active schedules per org reached. Cancel an existing schedule first."
                )),
            );
        }

        if let Some(cron) = cron_expression.as_deref() {
            crate::runtime::session_schedule::validate_cron_min_interval(cron)
                .map_err(crate::runtime::session_schedule::ScheduleLimitError::Rejected)?;
        }

        self.create_schedule(
            session_id,
            description,
            cron_expression,
            scheduled_at,
            timezone,
        )
        .await
        .map_err(crate::runtime::session_schedule::ScheduleLimitError::Store)
    }

    /// Cancel (disable) a schedule.
    async fn cancel_schedule(
        &self,
        session_id: SessionId,
        schedule_id: ScheduleId,
    ) -> Result<SessionSchedule>;

    /// List schedules for a session.
    async fn list_schedules(&self, session_id: SessionId) -> Result<Vec<SessionSchedule>>;

    /// Count active (enabled) schedules for a session.
    async fn count_active_schedules(&self, session_id: SessionId) -> Result<u32>;

    /// Count active (enabled) schedules across the whole org this store is
    /// scoped to. Used to enforce a per-org cap independent of session count:
    /// `count_active_schedules` only bounds one session, so unlimited sessions
    /// would otherwise imply unlimited active schedules per org.
    async fn count_active_org_schedules(&self) -> Result<u32>;
}

// ============================================================================
// SessionResourceRegistry - Generic session-scoped resource registry
// ============================================================================

/// Generic registry of resources active alongside a session.
///
/// Capabilities register resources here (sandboxes, subagents, browser sessions).
/// Agents query it ("what's running?"), infrastructure scans it for cleanup.
#[async_trait]
pub trait SessionResourceRegistry: Send + Sync {
    /// Register a resource (or update if resource_id already exists for this session).
    async fn register(
        &self,
        entry: crate::runtime::session_resource::RegisterSessionResource,
    ) -> Result<crate::runtime::session_resource::SessionResourceEntry>;

    /// Update the status of a registered resource.
    async fn update_status(
        &self,
        session_id: SessionId,
        resource_id: &str,
        status: crate::runtime::session_resource::SessionResourceStatus,
    ) -> Result<Option<crate::runtime::session_resource::SessionResourceEntry>>;

    /// Get a specific resource by ID.
    async fn get(
        &self,
        session_id: SessionId,
        resource_id: &str,
    ) -> Result<Option<crate::runtime::session_resource::SessionResourceEntry>>;

    /// List resources for a session, optionally filtered.
    async fn list(
        &self,
        session_id: SessionId,
        filter: Option<&crate::runtime::session_resource::SessionResourceFilter>,
    ) -> Result<Vec<crate::runtime::session_resource::SessionResourceEntry>>;

    /// Remove a resource from the registry.
    async fn deregister(&self, session_id: SessionId, resource_id: &str) -> Result<bool>;
}

// ============================================================================
// LeasedResourceStore - For lifecycle-managed external resources
// ============================================================================

/// Trait for session-scoped leased resource operations.
///
/// Tools use this store to register or refresh leases when they create or use
/// external provider resources. Cleanup workers operate through control-plane
/// storage APIs directly so they can claim work across organizations.
#[async_trait]
pub trait LeasedResourceStore: Send + Sync {
    /// Create or refresh a leased resource for a session.
    ///
    /// Implementations must treat this as an idempotent upsert keyed by the
    /// provider-specific resource identity so repeated tool usage extends the
    /// same lease instead of creating duplicate rows.
    async fn upsert_resource(&self, input: UpsertLeasedResource) -> Result<LeasedResource>;

    /// Mark a leased resource as explicitly released.
    ///
    /// This is the fast path for explicit user intent such as "close browser"
    /// or "delete sandbox". It should transition the resource to `released`
    /// without waiting for the durable cleanup worker to observe lease expiry.
    async fn release_resource(
        &self,
        session_id: SessionId,
        provider: &str,
        resource_type: &str,
        external_id: &str,
    ) -> Result<Option<LeasedResource>>;

    /// List leased resources currently associated with a session.
    ///
    /// Session surfaces use this for visibility. Released resources remain
    /// visible so operators can inspect cleanup outcomes and failure history.
    async fn list_resources(&self, session_id: SessionId) -> Result<Vec<LeasedResource>>;
}
