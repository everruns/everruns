//! Construct and invoke scoped platform delegation services.
use super::*;
impl DirectPlatformStore {
    pub(super) fn new(
        org_id: i64,
        session_id: SessionId,
        db: Arc<StorageBackend>,
        deps: DirectPlatformStoreDeps,
    ) -> Self {
        let mut capability_service = crate::services::CapabilityService::with_registry(
            db.clone(),
            deps.encryption.clone(),
            deps.capability_registry.clone(),
        );
        if let Some(egress) = &deps.egress_service {
            capability_service = capability_service.with_mcp_egress_service(egress.clone());
        }
        let capability_service = Arc::new(capability_service);
        let session_service = Arc::new(SessionService::with_registry(
            db.clone(),
            deps.capability_registry.clone(),
        ));
        let message_service = deps.runner.as_ref().map(|runner| {
            Arc::new(MessageService::new(
                db.clone(),
                runner.clone(),
                deps.event_service.event_delivery().clone(),
            ))
        });
        Self {
            input_message_id: None,
            org_id,
            session_id,
            db,
            runner: deps.runner,
            capability_service,
            session_service,
            message_service,
            event_service: deps.event_service,
            encryption: deps.encryption,
            workflow_store: deps.workflow_store,
            slack_provisioner: deps.slack_provisioner,
            permission_resolver: deps.permission_resolver,
            connector_registry: deps.connector_registry,
            provider_services: deps.provider_services,
        }
    }

    pub(super) fn base_url_from_env() -> String {
        everruns_core::config::env_string_any(
            &["PUBLIC_APP_URL", "FRONTEND_URL", "APP_URL"],
            "http://localhost:9300",
        )
    }

    pub(super) async fn resolve_caller(&self) -> everruns_contracts::error::Result<Caller> {
        let message = self
            .input_message_id
            .ok_or_else(|| AgentLoopError::refused(crate::worker_link::NO_PERSON_REFUSAL))?;
        let user = self
            .db
            .runtime_invocation_management_user(self.session_id, message)
            .await
            .map_err(|e| store_error(e.to_string()))?
            .ok_or_else(|| AgentLoopError::refused(crate::worker_link::NO_PERSON_REFUSAL))?;
        crate::auth::caller_resolution::caller_for_user(&self.db, self.org_id, user)
            .await
            .map_err(|e| store_error(e.to_string()))
    }

    pub(super) async fn execute_domain_command<T>(
        &self,
        name: &str,
        params: serde_json::Value,
    ) -> everruns_contracts::error::Result<T>
    where
        T: serde::de::DeserializeOwned,
    {
        if matches!(name, "create_message" | "list_messages")
            && let Some(message) = self.input_message_id
            && let Some(output) = crate::worker_link::consumer_delegation::dispatch(
                &self.db,
                &self.session_service,
                self.encryption.as_ref(),
                self.message_service.as_deref(),
                self.org_id,
                self.session_id,
                message,
                name,
                &params,
            )
            .await
            .map_err(|e| command_error(name, e))?
        {
            return serde_json::from_str(&output).map_err(|e| store_error(e.to_string()));
        }
        let ctx = self.command_ctx().await?;
        let json = crate::domains::common::dispatch(name, params, &ctx)
            .await
            .map_err(|e| command_error(name, e))?;
        serde_json::from_str(&json)
            .map_err(|e| store_error(format!("Failed to decode {name} response: {e}")))
    }

    pub(super) async fn execute_runtime_lookup<T>(
        &self,
        name: &str,
        params: serde_json::Value,
    ) -> everruns_contracts::error::Result<Option<T>>
    where
        T: serde::de::DeserializeOwned,
    {
        if let Some(message) = self.input_message_id
            && let Some(output) = crate::worker_link::consumer_delegation::dispatch(
                &self.db,
                &self.session_service,
                self.encryption.as_ref(),
                self.message_service.as_deref(),
                self.org_id,
                self.session_id,
                message,
                name,
                &params,
            )
            .await
            .map_err(|e| command_error(name, e))?
        {
            return serde_json::from_str(&output)
                .map(Some)
                .map_err(|e| store_error(e.to_string()));
        }
        let ctx = self.command_ctx().await?;
        match super::super::runtime_command_view::dispatch_runtime_view(name, params, &ctx).await {
            Ok(json) => serde_json::from_str(&json)
                .map(Some)
                .map_err(|e| store_error(format!("Failed to decode {name} response: {e}"))),
            Err(crate::domains::common::CommandError {
                kind: crate::domains::common::CommandErrorKind::NotFound(_),
                ..
            }) => Ok(None),
            Err(error) => Err(command_error(name, error)),
        }
    }

    pub(super) async fn invoke_platform_command_surface(
        &self,
        operation: super::super::platform_command_surface::Operation,
        arguments: serde_json::Value,
    ) -> everruns_contracts::error::Result<String> {
        let (base_url, ctx) = (Self::base_url_from_env(), self.command_ctx().await?);
        let context = crate::services::command_catalog::catalog::CatalogContext {
            domain_ctx: crate::domains::change_history::on_platform(ctx, self.session_id).await,
            link_builder: crate::resource_links::UrlBuilder::new(&base_url, &base_url),
        };
        super::super::platform_command_surface::invoke(operation, &arguments, context)
            .await
            .map_err(AgentLoopError::tool)
    }
}

/// A refused command stays a refusal the agent reads (`AgentLoopError::Refused`,
/// the same as a gRPC worker gets); anything else is a fault kept internal.
fn command_error(name: &str, error: crate::domains::common::CommandError) -> AgentLoopError {
    match &error.kind {
        crate::domains::common::CommandErrorKind::Forbidden(message) => {
            AgentLoopError::refused(message.clone())
        }
        _ => store_error(format!("Command {name} failed: {error}")),
    }
}

impl DirectWorkerAdapters {
    /// Create new direct adapters with access to storage and services
    pub fn new(
        db: Arc<StorageBackend>,
        event_service: Arc<EventService>,
        provider_resolver: Arc<ProviderResolverService>,
        mcp_server_service: Arc<McpServerService>,
        capability_registry: CapabilityRegistry,
        driver_registry: DriverRegistry,
        sqldb_store: std::sync::Arc<dyn everruns_contracts::session_sqldb::SessionSqlDbStore>,
    ) -> Self {
        Self {
            input_message_id: None,
            data_plane_maintenance: false,
            maintenance_before_sequence: None,
            db,
            event_service,
            budget_service: None,
            provider_resolver,
            mcp_server_service,
            capability_registry,
            connector_registry: everruns_contracts::connector::ConnectorRegistry::new(),
            driver_registry,
            utility_llm_service: None,
            decisions: None,
            egress_service: None,
            sqldb_store,
            storage_store: None,
            connection_resolver: None,
            vector_store: None,
            runner: None,
            encryption: None,
            in_memory_compaction_checkpoint_store: None,
            proactive_compaction_attempts: Arc::default(),
            workflow_store: None,
            slack_provisioner: None,
            channels: None,
            permission_resolver: Arc::new(everruns_core::DefaultPermissionResolver),
            virtual_registry: None,
            org_rate_limiter: None,
            provider_services: None,
            quota: crate::domains::session_files::limits::QuotaLimits::from_env(),
            engine_routes: crate::worker_runtime::engine_sessions::EngineRoutes::new(),
        }
    }
}
