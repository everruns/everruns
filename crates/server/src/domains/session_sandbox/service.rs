// Session-owned managed sandbox lifecycle service.
//
// Design:
// - Server owns auto-start and idle-pause orchestration; providers stay focused
//   on sandbox operations.
// - The idle-pause timer is in-process and best-effort; the cluster-once
//   `background::sandbox_idle_sweep` pauses whatever a lost timer leaves running.
// - Capability config is resolved through the Sandbox Template domain, which owns
//   the effective harness + agent + session merge.

use crate::domains::sandbox_templates::record::{DEFAULT_DELETE_AFTER_SECONDS, SandboxIdleAction};
use crate::domains::sandboxes::events::{
    NewSandboxEvent, action, actor, event, outcome, pause_outcome, reason, short_error,
};
use crate::services::EventService;
use crate::storage::{DbLeasedResourceStore, DbSessionResourceRegistry, StorageBackend};
use async_trait::async_trait;
use everruns_capabilities::session_sandbox::{
    SessionSandboxConfig, ensure_session_sandbox_running, pause_session_sandbox,
    session_sandbox_config_from_capabilities,
};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::SessionId;
use everruns_core::{
    EgressScope, EgressService, Event, EventData, EventListener, ScopedEgressService,
    connection_services::UserConnectionResolver, session_services::LeasedResourceStore,
    session_services::SessionResourceRegistry, session_services::SessionStorageStore,
    tool_context::ToolContext,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, Weak};
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct SessionSandboxService {
    pub(super) db: Arc<StorageBackend>,
    storage_store: Arc<dyn SessionStorageStore>,
    leased_resource_store: Arc<dyn LeasedResourceStore>,
    session_resource_registry: Arc<dyn SessionResourceRegistry>,
    connection_resolver: Option<Arc<dyn UserConnectionResolver>>,
    /// Runtime egress, for the sandbox proxy credential a provider hands a
    /// sandbox it starts or resumes here (E2B `network.egressProxy`).
    egress: Option<Arc<dyn EgressService>>,
    idle_tasks: Arc<Mutex<HashMap<SessionId, tokio::task::JoinHandle<()>>>>,
    pub(super) recordings_in_flight: Arc<Mutex<HashSet<SessionId>>>,
    /// Bound after construction: the event service is built from the listener
    /// list this service's listener is part of.
    events: Arc<OnceLock<Weak<EventService>>>,
}

impl SessionSandboxService {
    pub fn new(
        db: Arc<StorageBackend>,
        storage_store: Arc<dyn SessionStorageStore>,
        connection_resolver: Option<Arc<dyn UserConnectionResolver>>,
    ) -> Self {
        let session_resource_registry: Arc<dyn SessionResourceRegistry> =
            Arc::new(DbSessionResourceRegistry::new(db.clone()));
        let leased_resource_store: Arc<dyn LeasedResourceStore> = Arc::new(
            DbLeasedResourceStore::new(db.clone()).with_registry(session_resource_registry.clone()),
        );

        Self {
            db,
            storage_store,
            leased_resource_store,
            session_resource_registry,
            connection_resolver,
            egress: None,
            idle_tasks: Arc::new(Mutex::new(HashMap::new())),
            recordings_in_flight: Arc::new(Mutex::new(HashSet::new())),
            events: Arc::new(OnceLock::new()),
        }
    }

    /// Decision: sandboxes this service starts (auto-start, resume) must be
    /// routed like the ones a tool starts. Without the host's egress service
    /// the provider sees no proxy credential and the sandbox would leave
    /// directly, so the host passes the same runtime egress the worker uses.
    pub fn with_egress(mut self, egress: Arc<dyn EgressService>) -> Self {
        self.egress = Some(egress);
        self
    }

    pub(crate) fn bind_events(&self, events: &Arc<EventService>) {
        let _ = self.events.set(Arc::downgrade(events));
    }

    pub(super) fn events(&self) -> Option<Arc<EventService>> {
        self.events.get().and_then(Weak::upgrade)
    }

    pub async fn auto_start_for_capabilities(
        &self,
        session_id: SessionId,
        effective_capabilities: &[everruns_contracts::CapabilityRef],
    ) {
        let config = match session_sandbox_config_from_capabilities(effective_capabilities) {
            Ok(Some(config)) if config.auto_start => config,
            Ok(_) => return,
            Err(err) => {
                tracing::warn!(session_id = %session_id, error = %err.with_causes(), "Invalid session_sandbox config");
                return;
            }
        };

        if let Err(err) = self.ensure_started(session_id, &config).await {
            log_auto_start_failure(session_id, &err);
        }
    }

    pub async fn ensure_started_for_session(&self, session_id: SessionId) {
        let Some(config) = self.config_for_session(session_id).await.ok().flatten() else {
            return;
        };
        if !config.auto_start {
            return;
        }
        if let Err(err) = self.ensure_started(session_id, &config).await {
            log_auto_start_failure(session_id, &err);
        }
    }

    pub async fn cancel_idle_pause(&self, session_id: SessionId) {
        if let Some(handle) = self.idle_tasks.lock().await.remove(&session_id) {
            handle.abort();
        }
    }

    pub async fn schedule_idle_pause(&self, session_id: SessionId) {
        self.cancel_idle_pause(session_id).await;

        let Some(config) = self.config_for_session(session_id).await.ok().flatten() else {
            return;
        };
        if !config.idle_pause_enabled {
            self.record(
                session_id,
                event(
                    actor::IDLE_TIMER,
                    outcome::SKIPPED,
                    reason::IDLE_PAUSE_OFF,
                    "The session went idle, but idle pause is off in this sandbox's pinned configuration, so no idle timer was armed.",
                ),
            )
            .await;
            return;
        }

        let timeout = config.idle_pause_after_seconds;
        let service = self.clone();
        let handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(timeout)).await;
            // The activation that cancels this timer may have been handled by
            // another server replica; a session running a turn keeps its
            // sandbox, and goes idle (and arms a timer) again later.
            if service.session_is_active(session_id).await {
                service.record(session_id, event(
                    actor::IDLE_TIMER,
                    outcome::SKIPPED,
                    reason::SESSION_ACTIVE,
                    format!("The idle timer fired after {timeout}s, but the session was running a turn; the timer is armed again when it goes idle."),
                ))
                .await;
                service.idle_tasks.lock().await.remove(&session_id);
                return;
            }
            let result = service.pause_for_session(session_id, &config).await;
            if let Err(err) = &result {
                tracing::warn!(
                    session_id = %session_id,
                    error = %err.with_causes(),
                    "Failed to auto-pause session sandbox"
                );
            }
            service
                .record(
                    session_id,
                    pause_outcome(
                        actor::IDLE_TIMER,
                        reason::IDLE_LIMIT,
                        format!("Paused after {timeout}s without activity."),
                        &result,
                    )
                    .with_detail(serde_json::json!({ "idle_after_seconds": timeout })),
                )
                .await;
            service.idle_tasks.lock().await.remove(&session_id);
        });
        self.idle_tasks.lock().await.insert(session_id, handle);
    }

    async fn session_is_active(&self, session_id: SessionId) -> bool {
        match self.db.get_session_unscoped(session_id).await {
            Ok(Some(session)) => session.status == "active",
            // Unknown: pause as before; a live turn's next sandbox call resumes it.
            _ => false,
        }
    }

    /// Pause an idle session's sandbox now, if its config asks for idle pause.
    /// The backstop for a lost in-process timer (`background::sandbox_idle_sweep`).
    /// Returns whether a pause was requested.
    pub async fn pause_if_idle_pause_enabled(&self, session_id: SessionId) -> anyhow::Result<bool> {
        let Some(config) = self.config_for_session(session_id).await? else {
            return Ok(false);
        };
        if !config.idle_pause_enabled {
            self.record(
                session_id,
                event(
                    actor::IDLE_SWEEP,
                    outcome::SKIPPED,
                    reason::IDLE_PAUSE_OFF,
                    "Past its idle limit, but idle pause is off in this sandbox's pinned configuration.",
                ),
            )
            .await;
            return Ok(false);
        }
        self.cancel_idle_pause(session_id).await;
        // The sweep only picks an `active` session's sandbox once it has gone
        // unused for the stale-turn limit.
        let (why, message) = if self.session_is_active(session_id).await {
            (
                reason::STALE_TURN,
                "Paused: its session still claims a running turn, but the sandbox went unused for 6 hours (a worker likely stopped mid-turn).",
            )
        } else {
            (
                reason::IDLE_LIMIT,
                "Paused past its idle limit by the sweep (the in-process idle timer did not act).",
            )
        };
        let result = self.pause_for_session(session_id, &config).await;
        self.record(
            session_id,
            pause_outcome(actor::IDLE_SWEEP, why, message.to_string(), &result).with_detail(
                serde_json::json!({ "idle_after_seconds": config.idle_pause_after_seconds }),
            ),
        )
        .await;
        result.map_err(|err| anyhow::anyhow!("{err:?}"))?;
        Ok(true)
    }

    /// Delete a session's paused sandbox that has outlived its template's
    /// `delete_after_seconds` (`background::sandbox_idle_sweep`). Returns
    /// whether a sandbox was deleted.
    pub async fn delete_expired(&self, session_id: SessionId) -> anyhow::Result<bool> {
        let Some(config) = self.config_for_session(session_id).await? else {
            return Ok(false);
        };
        self.cancel_idle_pause(session_id).await;
        let lifecycle = self
            .db
            .get_primary_sandbox(session_id)
            .await
            .ok()
            .flatten()
            .map(|sandbox| sandbox.spec.lifecycle);
        let (why, message) = match &lifecycle {
            Some(l) if l.idle_action == SandboxIdleAction::Delete => (
                reason::IDLE_ACTION_DELETE,
                "Deleted after its idle pause: the pinned idle action is delete. The record stays."
                    .to_string(),
            ),
            Some(l) => (
                reason::RETENTION,
                format!(
                    "Deleted: paused longer than its retention ({}s since last activity). The record stays.",
                    l.delete_after_seconds
                        .unwrap_or(DEFAULT_DELETE_AFTER_SECONDS)
                ),
            ),
            None => (
                reason::RETENTION,
                "Deleted: paused longer than its retention. The record stays.".to_string(),
            ),
        };
        let context = self.tool_context(session_id).await;
        let result =
            everruns_capabilities::session_sandbox::delete_session_sandbox(&context, &config).await;
        let recorded = match &result {
            Ok(false) => None,
            Ok(true) => Some(NewSandboxEvent::new(
                actor::RETENTION_SWEEP,
                action::DELETE,
                outcome::DONE,
                why,
                message,
            )),
            Err(err) => Some(NewSandboxEvent::new(
                actor::RETENTION_SWEEP,
                action::DELETE,
                outcome::FAILED,
                reason::PROVIDER_ERROR,
                format!("Retention delete failed: {}", short_error(err)),
            )),
        };
        if let Some(recorded) = recorded {
            self.record(session_id, recorded).await;
        }
        result.map_err(|err| anyhow::anyhow!("{err:?}"))
    }

    pub(crate) async fn record(&self, session_id: SessionId, event: NewSandboxEvent) {
        crate::domains::sandboxes::events::record(&self.db, session_id, event).await;
    }

    async fn ensure_started(
        &self,
        session_id: SessionId,
        config: &SessionSandboxConfig,
    ) -> Result<(), everruns_core::ToolExecutionResult> {
        let context = self.tool_context(session_id).await;
        ensure_session_sandbox_running(&context, config).await?;
        Ok(())
    }

    async fn pause_for_session(
        &self,
        session_id: SessionId,
        config: &SessionSandboxConfig,
    ) -> Result<(), everruns_core::ToolExecutionResult> {
        let context = self.tool_context(session_id).await;
        pause_session_sandbox(&context, config).await?;
        Ok(())
    }

    pub(crate) async fn config_for_session(
        &self,
        session_id: SessionId,
    ) -> anyhow::Result<Option<SessionSandboxConfig>> {
        // Effective capabilities are the Sandbox Template domain's answer; sharing it
        // keeps "what is this session actually configured with" in one place.
        let Some(capabilities) =
            crate::domains::sandbox_templates::queries::effective_session_capabilities(
                &self.db, session_id,
            )
            .await?
        else {
            return Ok(None);
        };
        session_sandbox_config_from_capabilities(&capabilities).map_err(|err| anyhow::anyhow!(err))
    }

    /// [`Self::tool_context`] for a session on a data plane: its storage is
    /// the session's shard (`plane.rs`), and no hosted state store or
    /// resource lease is installed, since the shard keeps the sandbox's state.
    pub(crate) async fn plane_tool_context(
        &self,
        session_id: SessionId,
        storage: Arc<dyn SessionStorageStore>,
    ) -> ToolContext {
        let mut context = ToolContext::new(session_id);
        context.egress_service = self.session_egress(session_id).await;
        context.storage_store = Some(storage);
        context.connection_resolver = self.connection_resolver.clone();
        context
    }

    pub(crate) async fn tool_context(&self, session_id: SessionId) -> ToolContext {
        let mut context = ToolContext::new(session_id);
        context.egress_service = self.session_egress(session_id).await;
        context.storage_store = Some(self.storage_store.clone());
        context.leased_resource_store = Some(self.leased_resource_store.clone());
        context.session_resource_registry = Some(self.session_resource_registry.clone());
        context.connection_resolver = self.connection_resolver.clone();
        let store = Arc::new(crate::storage::PgSandboxCheckpointStore::new(
            self.db.pool().clone(),
        ));
        context.extensions.insert(Arc::new(
            everruns_capabilities::sandbox_state::SandboxStateStoreExt(store.clone()),
        ));
        context.extensions.insert(Arc::new(
            everruns_capabilities::sandbox_checkpoint::SandboxCheckpointStoreExt(store),
        ));
        context
    }

    /// The runtime egress scoped to the session and its org, which is what a
    /// sandbox proxy credential names. Without an org the scope stays empty,
    /// so a routed host refuses the credential and the sandbox does not start
    /// with direct egress instead.
    async fn session_egress(&self, session_id: SessionId) -> Option<Arc<dyn EgressService>> {
        let egress = self.egress.clone()?;
        let org_id = match self.db.get_session_organization_id(session_id).await {
            Ok(org_id) => org_id,
            Err(err) => {
                tracing::warn!(%session_id, error = %err.with_causes(), "session org lookup failed");
                None
            }
        };
        let scope = EgressScope {
            org_id: org_id
                .and_then(|id| everruns_core::org_public_id_from_internal(id).parse().ok()),
            session_id: Some(session_id),
        };
        Some(Arc::new(ScopedEgressService::new(egress, scope)))
    }
}

pub struct SessionSandboxEventListener {
    service: Arc<SessionSandboxService>,
}

impl SessionSandboxEventListener {
    pub fn new(service: Arc<SessionSandboxService>) -> Self {
        Self { service }
    }
}

#[async_trait]
impl EventListener for SessionSandboxEventListener {
    async fn on_event(&self, event: &Event) {
        match &event.data {
            EventData::SessionActivated(_) => {
                self.service.cancel_idle_pause(event.session_id).await;
            }
            EventData::SessionIdled(_) => {
                self.service.schedule_idle_pause(event.session_id).await;
                let service = self.service.clone();
                let session_id = event.session_id;
                tokio::spawn(async move { service.collect_recordings(session_id).await });
            }
            _ => {}
        }
    }

    fn event_types(&self) -> Option<Vec<&'static str>> {
        Some(vec![
            everruns_core::SESSION_ACTIVATED,
            everruns_core::SESSION_IDLED,
        ])
    }

    fn name(&self) -> &'static str {
        "SessionSandboxEventListener"
    }
}

/// Auto-start is best effort: the session still opens and the sandbox tools report the
/// failure on first use. A missing provider connection is the user's setup state, not a
/// server fault, so it stays below `warn` and out of error reporting (EVERRUNS-2C).
fn log_auto_start_failure(session_id: SessionId, err: &everruns_core::ToolExecutionResult) {
    if is_expected_auto_start_failure(err) {
        tracing::info!(
            session_id = %session_id,
            error = %err.with_causes(),
            "Session sandbox auto-start skipped: provider connection required"
        );
    } else {
        tracing::warn!(
            session_id = %session_id,
            error = %err.with_causes(),
            "Failed to auto-start session sandbox"
        );
    }
}

fn is_expected_auto_start_failure(err: &everruns_core::ToolExecutionResult) -> bool {
    matches!(
        err,
        everruns_core::ToolExecutionResult::ConnectionRequired { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{CreateHarnessRow, CreateSessionRow, StorageBackend};
    use everruns_capabilities::session_sandbox::{
        SessionSandboxExecRequest, SessionSandboxExecResponse, SessionSandboxInstance,
        SessionSandboxProvider, SessionSandboxReadFileResponse, SessionSandboxState,
        SessionSandboxStatus, SessionSandboxStatusResponse, SessionSandboxWriteFileResponse,
        load_session_sandbox_state,
    };
    use everruns_core::{
        DEFAULT_ORG_ID, InitialFile, connection_services::UserConnectionResolver,
        session_services::SessionStorageStore,
    };
    use serde_json::json;

    struct TestSessionSandboxProvider;

    inventory::submit! {
        everruns_capabilities::session_sandbox::SessionSandboxProviderPlugin {
            factory: || Box::new(TestSessionSandboxProvider),
        }
    }

    /// Recordings the test provider was asked to delete from its sandbox.
    static REMOVED_RECORDINGS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    fn test_recording(
        name: &str,
        size_bytes: u64,
        body: Option<Vec<Result<Vec<u8>, String>>>,
    ) -> everruns_contracts::session_sandbox::DesktopRecording {
        use futures::{FutureExt, StreamExt};
        let removed = name.to_string();
        everruns_contracts::session_sandbox::DesktopRecording {
            file_name: format!("{name}.mp4"),
            duration_seconds: None,
            size_bytes,
            body: body.map(|chunks| futures::stream::iter(chunks).boxed()),
            remove: async move {
                REMOVED_RECORDINGS.lock().unwrap().push(removed);
                Ok(())
            }
            .boxed(),
        }
    }

    #[async_trait]
    impl SessionSandboxProvider for TestSessionSandboxProvider {
        fn id(&self) -> &str {
            "service-test-session-sandbox"
        }

        async fn collect_desktop_recordings(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            _instance: &SessionSandboxInstance,
        ) -> Result<
            Vec<everruns_contracts::session_sandbox::DesktopRecording>,
            everruns_core::ToolExecutionResult,
        > {
            Ok(vec![
                test_recording(
                    "kept",
                    4,
                    Some(vec![Ok(b"ab".to_vec()), Ok(b"cd".to_vec())]),
                ),
                test_recording("huge", u64::MAX, None),
                test_recording("broken", 4, Some(vec![Err("connection reset".into())])),
            ])
        }

        async fn create(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
        ) -> Result<SessionSandboxInstance, everruns_core::ToolExecutionResult> {
            Ok(SessionSandboxInstance {
                external_id: "sb_test".to_string(),
                display_name: Some("Test Sandbox".to_string()),
                workspace_path: Some("/workspace".to_string()),
                provider_state: json!({}),
                metadata: json!({}),
            })
        }

        async fn resume(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            instance: &SessionSandboxInstance,
        ) -> Result<SessionSandboxInstance, everruns_core::ToolExecutionResult> {
            Ok(instance.clone())
        }

        async fn pause(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            instance: &SessionSandboxInstance,
        ) -> Result<SessionSandboxInstance, everruns_core::ToolExecutionResult> {
            Ok(instance.clone())
        }

        async fn delete(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            _instance: &SessionSandboxInstance,
        ) -> Result<(), everruns_core::ToolExecutionResult> {
            Ok(())
        }

        async fn exec(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            _instance: &SessionSandboxInstance,
            _request: &SessionSandboxExecRequest,
        ) -> Result<SessionSandboxExecResponse, everruns_core::ToolExecutionResult> {
            Ok(SessionSandboxExecResponse {
                exit_code: 0,
                stdout: "ok".to_string(),
                stderr: String::new(),
                success: true,
                truncated: false,
                total_lines: 1,
                raw_output: Some("ok".to_string()),
                hint: None,
            })
        }

        async fn read_file(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            _instance: &SessionSandboxInstance,
            path: &str,
        ) -> Result<SessionSandboxReadFileResponse, everruns_core::ToolExecutionResult> {
            Ok(SessionSandboxReadFileResponse {
                path: path.to_string(),
                content: "data".to_string(),
                encoding: "text".to_string(),
            })
        }

        async fn write_file(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            _instance: &SessionSandboxInstance,
            path: &str,
            content: &[u8],
        ) -> Result<SessionSandboxWriteFileResponse, everruns_core::ToolExecutionResult> {
            Ok(SessionSandboxWriteFileResponse {
                path: path.to_string(),
                bytes_written: content.len(),
            })
        }

        async fn status(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            state: &SessionSandboxState,
        ) -> Result<SessionSandboxStatusResponse, everruns_core::ToolExecutionResult> {
            Ok(SessionSandboxStatusResponse {
                provider: state.provider.clone(),
                session_status: state.status,
                external_id: state.instance.external_id.clone(),
                display_name: state.instance.display_name.clone(),
                workspace_path: state.instance.workspace_path.clone(),
                metadata: json!({}),
            })
        }
    }

    struct ResolverRequiredSessionSandboxProvider;

    inventory::submit! {
        everruns_capabilities::session_sandbox::SessionSandboxProviderPlugin {
            factory: || Box::new(ResolverRequiredSessionSandboxProvider),
        }
    }

    #[async_trait]
    impl SessionSandboxProvider for ResolverRequiredSessionSandboxProvider {
        fn id(&self) -> &str {
            "resolver-required-session-sandbox"
        }

        async fn create(
            &self,
            context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
        ) -> Result<SessionSandboxInstance, everruns_core::ToolExecutionResult> {
            let token = context.connection_token("daytona").await?;
            if token.as_deref() != Some("resolver-token") {
                return Err(everruns_core::ToolExecutionResult::tool_error(
                    "resolver token missing",
                ));
            }

            Ok(SessionSandboxInstance {
                external_id: "sb_resolver".to_string(),
                display_name: Some("Resolver Sandbox".to_string()),
                workspace_path: Some("/workspace".to_string()),
                provider_state: json!({}),
                metadata: json!({}),
            })
        }

        async fn resume(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            instance: &SessionSandboxInstance,
        ) -> Result<SessionSandboxInstance, everruns_core::ToolExecutionResult> {
            Ok(instance.clone())
        }

        async fn pause(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            instance: &SessionSandboxInstance,
        ) -> Result<SessionSandboxInstance, everruns_core::ToolExecutionResult> {
            Ok(instance.clone())
        }

        async fn delete(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            _instance: &SessionSandboxInstance,
        ) -> Result<(), everruns_core::ToolExecutionResult> {
            Ok(())
        }

        async fn exec(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            _instance: &SessionSandboxInstance,
            _request: &SessionSandboxExecRequest,
        ) -> Result<SessionSandboxExecResponse, everruns_core::ToolExecutionResult> {
            Ok(SessionSandboxExecResponse {
                exit_code: 0,
                stdout: "ok".to_string(),
                stderr: String::new(),
                success: true,
                truncated: false,
                total_lines: 1,
                raw_output: Some("ok".to_string()),
                hint: None,
            })
        }

        async fn read_file(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            _instance: &SessionSandboxInstance,
            path: &str,
        ) -> Result<SessionSandboxReadFileResponse, everruns_core::ToolExecutionResult> {
            Ok(SessionSandboxReadFileResponse {
                path: path.to_string(),
                content: "data".to_string(),
                encoding: "text".to_string(),
            })
        }

        async fn write_file(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            _instance: &SessionSandboxInstance,
            path: &str,
            content: &[u8],
        ) -> Result<SessionSandboxWriteFileResponse, everruns_core::ToolExecutionResult> {
            Ok(SessionSandboxWriteFileResponse {
                path: path.to_string(),
                bytes_written: content.len(),
            })
        }

        async fn status(
            &self,
            _context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            _config: &SessionSandboxConfig,
            state: &SessionSandboxState,
        ) -> Result<SessionSandboxStatusResponse, everruns_core::ToolExecutionResult> {
            Ok(SessionSandboxStatusResponse {
                provider: state.provider.clone(),
                session_status: state.status,
                external_id: state.instance.external_id.clone(),
                display_name: state.instance.display_name.clone(),
                workspace_path: state.instance.workspace_path.clone(),
                metadata: json!({}),
            })
        }
    }

    /// Starts only when handed a sandbox proxy credential for its org, the
    /// way a routed E2B sandbox does.
    struct ProxyRequiredSessionSandboxProvider;

    inventory::submit! {
        everruns_capabilities::session_sandbox::SessionSandboxProviderPlugin {
            factory: || Box::new(ProxyRequiredSessionSandboxProvider),
        }
    }

    #[async_trait]
    impl SessionSandboxProvider for ProxyRequiredSessionSandboxProvider {
        fn id(&self) -> &str {
            "proxy-required-session-sandbox"
        }

        async fn create(
            &self,
            context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            config: &SessionSandboxConfig,
        ) -> Result<SessionSandboxInstance, everruns_core::ToolExecutionResult> {
            let credential = context
                .sandbox_proxy_credential(std::time::Duration::from_secs(60))?
                .ok_or_else(|| {
                    everruns_core::ToolExecutionResult::tool_error("no proxy credential")
                })?;
            let org = everruns_core::org_public_id_from_internal(DEFAULT_ORG_ID);
            if !credential.password.starts_with(&format!("s1.{org}.")) {
                return Err(everruns_core::ToolExecutionResult::tool_error(
                    "credential names another org",
                ));
            }
            TestSessionSandboxProvider.create(context, config).await
        }

        async fn resume(
            &self,
            context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            config: &SessionSandboxConfig,
            instance: &SessionSandboxInstance,
        ) -> Result<SessionSandboxInstance, everruns_core::ToolExecutionResult> {
            TestSessionSandboxProvider
                .resume(context, config, instance)
                .await
        }

        async fn pause(
            &self,
            context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            config: &SessionSandboxConfig,
            instance: &SessionSandboxInstance,
        ) -> Result<SessionSandboxInstance, everruns_core::ToolExecutionResult> {
            TestSessionSandboxProvider
                .pause(context, config, instance)
                .await
        }

        async fn delete(
            &self,
            context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            config: &SessionSandboxConfig,
            instance: &SessionSandboxInstance,
        ) -> Result<(), everruns_core::ToolExecutionResult> {
            TestSessionSandboxProvider
                .delete(context, config, instance)
                .await
        }

        async fn exec(
            &self,
            context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            config: &SessionSandboxConfig,
            instance: &SessionSandboxInstance,
            request: &SessionSandboxExecRequest,
        ) -> Result<SessionSandboxExecResponse, everruns_core::ToolExecutionResult> {
            TestSessionSandboxProvider
                .exec(context, config, instance, request)
                .await
        }

        async fn read_file(
            &self,
            context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            config: &SessionSandboxConfig,
            instance: &SessionSandboxInstance,
            path: &str,
        ) -> Result<SessionSandboxReadFileResponse, everruns_core::ToolExecutionResult> {
            TestSessionSandboxProvider
                .read_file(context, config, instance, path)
                .await
        }

        async fn write_file(
            &self,
            context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            config: &SessionSandboxConfig,
            instance: &SessionSandboxInstance,
            path: &str,
            content: &[u8],
        ) -> Result<SessionSandboxWriteFileResponse, everruns_core::ToolExecutionResult> {
            TestSessionSandboxProvider
                .write_file(context, config, instance, path, content)
                .await
        }

        async fn status(
            &self,
            context: &dyn everruns_contracts::session_sandbox::SessionSandboxContext,
            config: &SessionSandboxConfig,
            state: &SessionSandboxState,
        ) -> Result<SessionSandboxStatusResponse, everruns_core::ToolExecutionResult> {
            TestSessionSandboxProvider
                .status(context, config, state)
                .await
        }
    }

    struct TestConnectionResolver;

    #[async_trait]
    impl UserConnectionResolver for TestConnectionResolver {
        async fn get_connection_token(
            &self,
            _session_id: SessionId,
            provider: &str,
        ) -> everruns_contracts::error::Result<Option<String>> {
            if provider == "daytona" {
                Ok(Some("resolver-token".to_string()))
            } else {
                Ok(None)
            }
        }
    }

    fn test_storage_store(db: &Arc<StorageBackend>) -> Arc<dyn SessionStorageStore> {
        // Sandbox state carries secrets, so the store must encrypt.
        let encryption = crate::storage::EncryptionService::new(
            "kek-v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            &[],
        )
        .expect("test encryption key");
        Arc::new(crate::storage::DbSessionStorageStore::new(
            db.database().clone(),
            encryption,
        ))
    }

    async fn create_test_session(
        db: &StorageBackend,
        harness_id: everruns_contracts::typed_id::HarnessId,
    ) -> crate::storage::SessionRow {
        db.create_session(CreateSessionRow {
            helper_model_binding: None,
            mcp_creator: None,
            playground_user_id: None,
            source: crate::domains::sessions::record::SessionSource::Api,
            workspace_id: None,
            org_id: DEFAULT_ORG_ID,

            channel_id: None,
            trigger_id: None,
            harness_id: Some(harness_id),
            agent_id: None,
            agent_revision: None,
            actor_id: None,
            owner_principal_id: everruns_contracts::typed_id::PrincipalId::from_seed(1),
            resolved_owner_user_id: None,
            title: Some("test".to_string()),
            locale: None,
            tags: vec![],
            model_id: None,
            capabilities: json!([]),
            tools: json!([]),
            mcp_servers: serde_json::json!({}),
            system_prompt: None,
            initial_files: json!([]),
            hints: None,
            network_access: None,
            max_iterations: None,
            parallel_tool_calls: None,
            blueprint_id: None,
            blueprint_config: None,
            parent_session_id: None,
            budget_root_session_id: None,
        })
        .await
        .unwrap()
    }

    async fn create_test_harness(db: &StorageBackend) -> everruns_contracts::typed_id::HarnessId {
        db.create_harness(
            DEFAULT_ORG_ID,
            CreateHarnessRow {
                localizations: Default::default(),
                name: "sandbox-harness".to_string(),
                display_name: Some("Sandbox Harness".to_string()),
                icon: None,
                description: Some("test".to_string()),
                intro_markdown: None,
                short_description: None,
                starters: serde_json::json!([]),
                system_prompt: Some("test".to_string()),
                parent_harness_id: None,
                default_model_id: None,
                tags: vec![],
                initial_files: serde_json::to_value(Vec::<InitialFile>::new()).unwrap(),
                mcp_servers: serde_json::json!({}),
                network_access: None,
                embedder_metadata: serde_json::json!({}),
                is_built_in: false,
            },
        )
        .await
        .unwrap()
        .id
    }

    #[tokio::test]
    async fn auto_start_creates_session_sandbox_state() {
        let db = Arc::new(StorageBackend::test_database());
        let harness_id = create_test_harness(db.as_ref()).await;
        db.set_harness_capabilities(
            harness_id.uuid(),
            vec![(
                "session_sandbox".to_string(),
                0,
                json!({
                    "provider": "service-test-session-sandbox",
                    "auto_start": true,
                    "idle_pause_after_seconds": 1
                }),
            )],
        )
        .await
        .unwrap();

        let session = db
            .create_session(CreateSessionRow {
                helper_model_binding: None,
                mcp_creator: None,
                playground_user_id: None,
                source: crate::domains::sessions::record::SessionSource::Api,
                workspace_id: None,
                org_id: DEFAULT_ORG_ID,

                channel_id: None,
                trigger_id: None,
                harness_id: Some(harness_id),
                agent_id: None,
                agent_revision: None,
                actor_id: None,
                owner_principal_id: everruns_contracts::typed_id::PrincipalId::from_seed(1),
                resolved_owner_user_id: None,
                title: Some("test".to_string()),
                locale: None,
                tags: vec![],
                model_id: None,
                capabilities: json!([]),
                tools: json!([]),
                mcp_servers: serde_json::json!({}),
                system_prompt: None,
                initial_files: json!([]),
                hints: None,
                network_access: None,
                max_iterations: None,
                parallel_tool_calls: None,
                blueprint_id: None,
                blueprint_config: None,
                parent_session_id: None,
                budget_root_session_id: None,
            })
            .await
            .unwrap();

        let service = SessionSandboxService::new(db.clone(), test_storage_store(&db), None);
        service.ensure_started_for_session(session.id).await;

        let state = load_session_sandbox_state(&service.tool_context(session.id).await)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.provider, "service-test-session-sandbox");
        assert_eq!(state.status, SessionSandboxStatus::Running);
    }

    #[tokio::test]
    async fn recordings_stream_into_session_files_and_leave_the_sandbox_once_stored() {
        let db = Arc::new(StorageBackend::test_database());
        let harness_id = create_test_harness(db.as_ref()).await;
        db.set_harness_capabilities(
            harness_id.uuid(),
            vec![(
                "session_sandbox".to_string(),
                0,
                json!({
                    "provider": "service-test-session-sandbox",
                    "auto_start": true,
                    "provider_config": {"desktop": {"display_width": 1280, "display_height": 800}}
                }),
            )],
        )
        .await
        .unwrap();
        let session = create_test_session(db.as_ref(), harness_id).await;
        let service = SessionSandboxService::new(db.clone(), test_storage_store(&db), None);
        service.ensure_started_for_session(session.id).await;

        service.collect_recordings(session.id).await;

        let key = crate::domains::session_files::queries::workspace_key_unscoped(&db, session.id)
            .await
            .unwrap()
            .unwrap();
        let files = crate::domains::session_files::service::WorkspaceFileService::new(db.clone());
        let kept = files
            .read_file(key, "/recordings/kept.mp4")
            .await
            .unwrap()
            .expect("the streamed recording is stored");
        assert_eq!(
            everruns_contracts::runtime::session_file::SessionFile::decode_content(
                kept.content.as_deref().unwrap_or_default(),
                &kept.encoding
            )
            .unwrap(),
            b"abcd"
        );
        assert!(kept.is_readonly);
        assert!(
            files
                .read_file(key, "/recordings/broken.mp4")
                .await
                .unwrap()
                .is_none()
        );
        // Stored and too-large recordings leave the sandbox; the one whose
        // store failed stays for the next collection.
        assert_eq!(*REMOVED_RECORDINGS.lock().unwrap(), ["kept", "huge"]);
    }

    /// A session whose sandbox idle-pauses after one second.
    async fn idle_pause_session(db: &Arc<StorageBackend>) -> crate::storage::SessionRow {
        let harness_id = create_test_harness(db.as_ref()).await;
        db.set_harness_capabilities(
            harness_id.uuid(),
            vec![(
                "session_sandbox".to_string(),
                0,
                json!({
                    "provider": "service-test-session-sandbox",
                    "auto_start": true,
                    "idle_pause_after_seconds": 1
                }),
            )],
        )
        .await
        .unwrap();
        db.create_session(CreateSessionRow {
            helper_model_binding: None,
            mcp_creator: None,
            playground_user_id: None,
            source: crate::domains::sessions::record::SessionSource::Api,
            workspace_id: None,
            org_id: DEFAULT_ORG_ID,

            channel_id: None,
            trigger_id: None,
            harness_id: Some(harness_id),
            agent_id: None,
            agent_revision: None,
            actor_id: None,
            owner_principal_id: everruns_contracts::typed_id::PrincipalId::from_seed(1),
            resolved_owner_user_id: None,
            title: Some("test".to_string()),
            locale: None,
            tags: vec![],
            model_id: None,
            capabilities: json!([]),
            tools: json!([]),
            mcp_servers: serde_json::json!({}),
            system_prompt: None,
            initial_files: json!([]),
            hints: None,
            network_access: None,
            max_iterations: None,
            parallel_tool_calls: None,
            blueprint_id: None,
            blueprint_config: None,
            parent_session_id: None,
            budget_root_session_id: None,
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn idle_pause_marks_state_paused() {
        let db = Arc::new(StorageBackend::test_database());
        let session = idle_pause_session(&db).await;

        let service = SessionSandboxService::new(db.clone(), test_storage_store(&db), None);
        service.ensure_started_for_session(session.id).await;
        service.schedule_idle_pause(session.id).await;
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;

        let state = load_session_sandbox_state(&service.tool_context(session.id).await)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.status, SessionSandboxStatus::Paused);
    }

    /// The activation that cancels the timer can land on another server
    /// replica; the timer then finds the session running and keeps the sandbox.
    #[tokio::test]
    async fn idle_pause_skips_a_session_that_became_active_elsewhere() {
        let db = Arc::new(StorageBackend::test_database());
        let session = idle_pause_session(&db).await;

        let service = SessionSandboxService::new(db.clone(), test_storage_store(&db), None);
        service.ensure_started_for_session(session.id).await;
        service.schedule_idle_pause(session.id).await;
        db.update_session(
            DEFAULT_ORG_ID,
            session.id,
            crate::storage::UpdateSession {
                status: Some("active".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;

        let state = load_session_sandbox_state(&service.tool_context(session.id).await)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(state.status, SessionSandboxStatus::Paused);
    }

    #[tokio::test]
    async fn sweep_pause_needs_no_timer_and_respects_disabled_idle_pause() {
        let db = Arc::new(StorageBackend::test_database());
        let harness_id = create_test_harness(db.as_ref()).await;
        db.set_harness_capabilities(
            harness_id.uuid(),
            vec![(
                "session_sandbox".to_string(),
                0,
                json!({
                    "provider": "service-test-session-sandbox",
                    "auto_start": true,
                    "idle_pause_after_seconds": 1
                }),
            )],
        )
        .await
        .unwrap();
        let session = db
            .create_session(CreateSessionRow {
                helper_model_binding: None,
                mcp_creator: None,
                playground_user_id: None,
                source: crate::domains::sessions::record::SessionSource::Api,
                workspace_id: None,
                org_id: DEFAULT_ORG_ID,

                channel_id: None,
                trigger_id: None,
                harness_id: Some(harness_id),
                agent_id: None,
                agent_revision: None,
                actor_id: None,
                owner_principal_id: everruns_contracts::typed_id::PrincipalId::from_seed(1),
                resolved_owner_user_id: None,
                title: Some("test".to_string()),
                locale: None,
                tags: vec![],
                model_id: None,
                capabilities: json!([]),
                tools: json!([]),
                mcp_servers: serde_json::json!({}),
                system_prompt: None,
                initial_files: json!([]),
                hints: None,
                network_access: None,
                max_iterations: None,
                parallel_tool_calls: None,
                blueprint_id: None,
                blueprint_config: None,
                parent_session_id: None,
                budget_root_session_id: None,
            })
            .await
            .unwrap();

        let service = SessionSandboxService::new(db.clone(), test_storage_store(&db), None);
        service.ensure_started_for_session(session.id).await;

        // The sweep honours a config that turns idle pause off.
        db.set_harness_capabilities(
            harness_id.uuid(),
            vec![(
                "session_sandbox".to_string(),
                0,
                json!({
                    "provider": "service-test-session-sandbox",
                    "auto_start": true,
                    "idle_pause_enabled": false
                }),
            )],
        )
        .await
        .unwrap();
        assert!(
            !service
                .pause_if_idle_pause_enabled(session.id)
                .await
                .unwrap()
        );
        let state = load_session_sandbox_state(&service.tool_context(session.id).await)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.status, SessionSandboxStatus::Running);

        // With idle pause on, the sweep pauses at once, no timer armed.
        db.set_harness_capabilities(
            harness_id.uuid(),
            vec![(
                "session_sandbox".to_string(),
                0,
                json!({ "provider": "service-test-session-sandbox", "auto_start": true }),
            )],
        )
        .await
        .unwrap();
        assert!(
            service
                .pause_if_idle_pause_enabled(session.id)
                .await
                .unwrap()
        );

        let state = load_session_sandbox_state(&service.tool_context(session.id).await)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.status, SessionSandboxStatus::Paused);
    }

    #[tokio::test]
    async fn auto_start_can_use_connection_resolver_when_service_provides_one() {
        let db = Arc::new(StorageBackend::test_database());
        let harness_id = create_test_harness(db.as_ref()).await;
        db.set_harness_capabilities(
            harness_id.uuid(),
            vec![(
                "session_sandbox".to_string(),
                0,
                json!({
                    "provider": "resolver-required-session-sandbox",
                    "auto_start": true,
                    "idle_pause_after_seconds": 1
                }),
            )],
        )
        .await
        .unwrap();

        let session = db
            .create_session(CreateSessionRow {
                helper_model_binding: None,
                mcp_creator: None,
                playground_user_id: None,
                source: crate::domains::sessions::record::SessionSource::Api,
                workspace_id: None,
                org_id: DEFAULT_ORG_ID,

                channel_id: None,
                trigger_id: None,
                harness_id: Some(harness_id),
                agent_id: None,
                agent_revision: None,
                actor_id: None,
                owner_principal_id: everruns_contracts::typed_id::PrincipalId::from_seed(1),
                resolved_owner_user_id: None,
                title: Some("test".to_string()),
                locale: None,
                tags: vec![],
                model_id: None,
                capabilities: json!([]),
                tools: json!([]),
                mcp_servers: serde_json::json!({}),
                system_prompt: None,
                initial_files: json!([]),
                hints: None,
                network_access: None,
                max_iterations: None,
                parallel_tool_calls: None,
                blueprint_id: None,
                blueprint_config: None,
                parent_session_id: None,
                budget_root_session_id: None,
            })
            .await
            .unwrap();

        let service = SessionSandboxService::new(
            db.clone(),
            test_storage_store(&db),
            Some(Arc::new(TestConnectionResolver)),
        );
        service.ensure_started_for_session(session.id).await;

        let state = load_session_sandbox_state(&service.tool_context(session.id).await)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(state.provider, "resolver-required-session-sandbox");
        assert_eq!(state.instance.external_id, "sb_resolver");
    }

    async fn proxy_required_session(db: &Arc<StorageBackend>) -> SessionId {
        let harness_id = create_test_harness(db.as_ref()).await;
        db.set_harness_capabilities(
            harness_id.uuid(),
            vec![(
                "session_sandbox".to_string(),
                0,
                json!({ "provider": "proxy-required-session-sandbox", "auto_start": true }),
            )],
        )
        .await
        .unwrap();
        db.create_session(CreateSessionRow {
            helper_model_binding: None,
            mcp_creator: None,
            playground_user_id: None,
            source: crate::domains::sessions::record::SessionSource::Api,
            workspace_id: None,
            org_id: DEFAULT_ORG_ID,

            channel_id: None,
            trigger_id: None,
            harness_id: Some(harness_id),
            agent_id: None,
            agent_revision: None,
            actor_id: None,
            owner_principal_id: everruns_contracts::typed_id::PrincipalId::from_seed(1),
            resolved_owner_user_id: None,
            title: Some("test".to_string()),
            locale: None,
            tags: vec![],
            model_id: None,
            capabilities: json!([]),
            tools: json!([]),
            mcp_servers: serde_json::json!({}),
            system_prompt: None,
            initial_files: json!([]),
            hints: None,
            network_access: None,
            max_iterations: None,
            parallel_tool_calls: None,
            blueprint_id: None,
            blueprint_config: None,
            parent_session_id: None,
            budget_root_session_id: None,
        })
        .await
        .unwrap()
        .id
    }

    // Regression: sandboxes the server starts (auto-start, resume) got no
    // proxy credential, so a routed E2B sandbox left from E2B's own address.
    #[tokio::test]
    async fn auto_started_sandbox_gets_a_proxy_credential_for_its_org() {
        let db = Arc::new(StorageBackend::test_database());
        let session_id = proxy_required_session(&db).await;
        let egress = everruns_core::host::DirectEgressService::new().with_sandbox_proxy(
            Some("egress.example.com:443"),
            true,
            vec![7; 32],
        );
        let service = SessionSandboxService::new(db.clone(), test_storage_store(&db), None)
            .with_egress(Arc::new(egress));
        service.ensure_started_for_session(session_id).await;

        let state = load_session_sandbox_state(&service.tool_context(session_id).await)
            .await
            .unwrap()
            .expect("sandbox started with a proxy credential");
        assert_eq!(state.provider, "proxy-required-session-sandbox");
    }

    #[tokio::test]
    async fn without_host_egress_the_server_offers_no_proxy_credential() {
        let db = Arc::new(StorageBackend::test_database());
        let session_id = proxy_required_session(&db).await;
        let service = SessionSandboxService::new(db.clone(), test_storage_store(&db), None);
        service.ensure_started_for_session(session_id).await;

        let state = load_session_sandbox_state(&service.tool_context(session_id).await)
            .await
            .unwrap();
        assert!(
            state.is_none(),
            "provider must not start without a credential"
        );
    }

    #[test]
    fn missing_provider_connection_is_an_expected_auto_start_failure() {
        assert!(is_expected_auto_start_failure(
            &everruns_core::ToolExecutionResult::ConnectionRequired {
                provider: "daytona".to_string(),
                subject: None,
                setup_url: None,
            }
        ));
        assert!(!is_expected_auto_start_failure(
            &everruns_core::ToolExecutionResult::ToolError("boom".to_string())
        ));
    }
}
