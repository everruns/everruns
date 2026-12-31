//! The in-process worker's side of `crate::worker_runtime::internal_commands`.
//!
//! A gRPC worker reaches an internal command through `ExecuteCommand`; the
//! in-process worker dispatches the same command here, as the same caller
//! (`Caller::internal`), with the same org feature flags and the same failure
//! mapping (`command_error_to_proto`). The stores built on top are the
//! worker crate's, so the two transports share every line above this one.

use super::DirectWorkerAdapters;
use crate::kernel_imports::Caller;
use crate::worker_runtime::internal_commands::{
    CommandConnectionResolver, CommandLeasedResourceStore, CommandPoppyInvoker,
    CommandSessionResourceRegistry, CommandSessionScheduleStore, CommandSessionStorageStore,
    CommandSessionTaskRegistry, InternalCommandTransport,
};
use async_trait::async_trait;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_core::connection_services::UserConnectionResolver;
use everruns_core::permissions::PermissionResolver;
use everruns_core::session_services::{
    LeasedResourceStore, SessionResourceRegistry, SessionScheduleStore, SessionStorageStore,
};
use everruns_core::session_task::SessionTaskRegistry;
use everruns_internal_protocol::proto;
use serde_json::Value;
use std::sync::Arc;

pub(super) struct DirectInternalCommands {
    db: Arc<crate::storage::StorageBackend>,
    permission_resolver: Arc<dyn PermissionResolver>,
    org_id: i64,
    // What the session-task commands' registry needs: events and wakes (a gRPC
    // worker's `ExecuteCommand` context carries both) and egress for task
    // webhooks, which the in-process worker has always delivered.
    event_service: Arc<crate::services::EventService>,
    runner: Option<Arc<dyn everruns_core::host::TurnBackend>>,
    egress_service: Option<Arc<dyn crate::kernel_imports::EgressService>>,
    // What the secret and connection commands need, as a gRPC worker's
    // context carries them: the key that encrypts session secrets, the
    // resolver that decrypts and refreshes grants, and the platform's
    // capability registry the MCP grant check resolves attachments with.
    encryption: Option<Arc<crate::storage::EncryptionService>>,
    connection_resolver: Option<Arc<dyn UserConnectionResolver>>,
    capability_registry: everruns_core::capabilities::CapabilityRegistry,
}

impl DirectWorkerAdapters {
    /// `get_session_info`'s spend, through the same internal commands.
    pub(super) fn session_spend(&self, org_id: i64) -> SpendReader {
        Some(Arc::new(
            crate::worker_runtime::internal_commands::CommandSessionSpendReader::new(
                self.internal_commands(org_id),
            ),
        ))
    }

    pub(super) fn internal_commands(&self, org_id: i64) -> DirectInternalCommands {
        DirectInternalCommands {
            db: self.db.clone(),
            permission_resolver: self.permission_resolver.clone(),
            org_id,
            event_service: self.event_service.clone(),
            runner: self.runner.clone(),
            egress_service: self.egress_service.clone(),
            encryption: self.encryption.clone(),
            connection_resolver: self.connection_resolver.clone(),
            capability_registry: self.capability_registry.clone(),
        }
    }

    pub(super) fn command_schedule_store(&self, org_id: i64) -> Arc<dyn SessionScheduleStore> {
        Arc::new(CommandSessionScheduleStore::new(
            self.internal_commands(org_id),
        ))
    }

    pub(super) fn command_session_resource_registry(
        &self,
        org_id: i64,
    ) -> Arc<dyn SessionResourceRegistry> {
        Arc::new(CommandSessionResourceRegistry::new(
            self.internal_commands(org_id),
        ))
    }

    pub(super) fn command_leased_resource_store(
        &self,
        org_id: i64,
    ) -> Arc<dyn LeasedResourceStore> {
        Arc::new(CommandLeasedResourceStore::new(
            self.internal_commands(org_id),
        ))
    }

    pub(super) fn command_session_task_registry(
        &self,
        org_id: i64,
    ) -> Arc<dyn SessionTaskRegistry> {
        Arc::new(CommandSessionTaskRegistry::new(
            self.internal_commands(org_id),
        ))
    }

    pub(super) fn command_storage_store(&self, org_id: i64) -> Arc<dyn SessionStorageStore> {
        Arc::new(CommandSessionStorageStore::new(
            self.internal_commands(org_id),
        ))
    }

    pub(super) fn command_poppy_invoker(
        &self,
        org_id: i64,
        session_id: everruns_contracts::typed_id::SessionId,
    ) -> Arc<dyn everruns_capabilities::capabilities::PoppyInvoker> {
        Arc::new(CommandPoppyInvoker::new(
            self.internal_commands(org_id),
            session_id,
        ))
    }

    pub(super) fn command_plugins_invoker(
        &self,
        org_id: i64,
        session_id: everruns_contracts::typed_id::SessionId,
    ) -> Arc<dyn everruns_capabilities::capabilities::PluginsInvoker> {
        Arc::new(
            crate::worker_runtime::internal_commands::CommandPluginsInvoker::new(
                self.internal_commands(org_id),
                session_id,
            ),
        )
    }

    pub(super) fn command_connection_resolver(
        &self,
        org_id: i64,
    ) -> Arc<dyn UserConnectionResolver> {
        Arc::new(CommandConnectionResolver::new(
            self.internal_commands(org_id),
        ))
    }
}

#[async_trait]
impl InternalCommandTransport for DirectInternalCommands {
    async fn execute_internal_command(
        &self,
        name: &str,
        params: Value,
    ) -> Result<std::result::Result<Value, proto::CommandError>> {
        let feature_flags = crate::services::org_feature_flags::resolve_org_feature_flags(
            &self.db,
            self.org_id,
            &crate::records::FeatureFlagPolicy::current(),
        )
        .await
        .map_err(|error| {
            tracing::error!(error = %error.with_causes(), org_id = self.org_id, "Failed to resolve command feature flags");
            AgentLoopError::store("Failed to resolve organization feature flags")
        })?;
        let capability_service = Arc::new(crate::services::CapabilityService::with_registry(
            self.db.clone(),
            self.encryption.clone(),
            self.capability_registry.clone(),
        ));
        let mut ctx = crate::domains::common::Ctx::new(
            Caller::internal(self.org_id),
            self.db.clone(),
            capability_service,
            self.encryption.clone(),
            self.permission_resolver.clone(),
        )
        .with_feature_flags(feature_flags)
        .with_event_service(self.event_service.clone())
        .with_connection_resolver(self.connection_resolver.clone());
        if let Some(runner) = &self.runner {
            ctx = ctx.with_runner(runner.clone());
        }
        if let Some(egress) = &self.egress_service {
            ctx = ctx.with_egress_service(egress.clone());
        }
        Ok(
            match crate::domains::common::dispatch(name, params, &ctx).await {
                Ok(json) => Ok(serde_json::from_str(&json).map_err(|error| {
                    AgentLoopError::store(format!("Failed to decode command response: {error}"))
                })?),
                Err(error) => Err(crate::worker_link::grpc::command_error_to_proto(error)),
            },
        )
    }
}

/// The spend reader a direct worker hands its sessions.
pub(super) type SpendReader =
    Option<Arc<dyn everruns_contracts::runtime::session_spend::SessionSpendReader>>;

// Helper to create store errors
pub(crate) fn store_error(msg: impl Into<String>) -> AgentLoopError {
    AgentLoopError::store(msg)
}
