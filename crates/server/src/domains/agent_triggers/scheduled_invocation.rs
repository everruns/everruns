//! Exactly one committed dispatch per durable schedule task, including retries.
//!
//! Local dispatch keeps its single transaction. A v2 channel occurrence first
//! commits its frozen intent, then its conversation, before remote admission.
//! Its completed receipt and successful delivery audit commit with reply custody.
//! A retry may retain owned preparation; it never invents another input.

use super::{AgentTriggerInvocationResult, invoke_agent_trigger};
use crate::domains::agent_triggers::record::TriggerDeliveryStatus;
use crate::domains::{common::CommandError, messages::MessageService, sessions::SessionService};
use crate::storage::agent_trigger_deliveries::CreateAgentTriggerDeliveryRow;
use crate::storage::{EncryptionService, StorageBackend};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::TriggerId;
use std::sync::Arc;
use uuid::Uuid;

enum Dispatch {
    Complete(AgentTriggerInvocationResult),
    Channel(Box<super::scheduled_channel::Prepared>),
}

#[allow(clippy::too_many_arguments)]
pub async fn invoke_scheduled_agent_trigger(
    db: &Arc<StorageBackend>,
    session_service: &SessionService,
    message_service: &MessageService,
    channels: Option<&crate::channels::host::ServerChannels>,
    encryption: Option<&Arc<EncryptionService>>,
    org_id: i64,
    agent_id: &str,
    trigger_id: &str,
    invocation_id: Uuid,
) -> Result<AgentTriggerInvocationResult, CommandError> {
    let trigger: TriggerId = trigger_id
        .parse()
        .map_err(|_| CommandError::bad_request("Invalid trigger id"))?;
    let outer_transaction = crate::storage::transaction::in_transaction();
    let result = crate::storage::transaction::scope(
        db,
        Box::pin(async {
            // Serialize retries before reading the receipt. The lock is released
            // by rollback on cancellation/crash, never by an expiring lease.
            db.lock_scheduled_trigger_invocation(invocation_id).await?;
            if !db
                .scheduled_trigger_task_matches(invocation_id, org_id, agent_id, trigger_id)
                .await?
            {
                return Err(CommandError::bad_request(
                    "Scheduled invocation does not match its durable task",
                ));
            }
            if let Some(result) = db
                .scheduled_trigger_invocation(invocation_id, org_id, trigger)
                .await?
            {
                return serde_json::from_value(result)
                    .map(Dispatch::Complete)
                    .map_err(|error| CommandError::internal(error.into()));
            }
            let (trigger_row, agent) =
                super::commands::active_invocation(db, org_id, agent_id, trigger_id).await?;
            if let Some(prepared) = db
                .scheduled_channel_preparation(invocation_id, org_id, trigger)
                .await?
            {
                return super::scheduled_channel::decode(prepared)
                    .map(|prepared| Dispatch::Channel(Box::new(prepared)));
            }
            db.database()
                .record_scheduled_trigger_run(org_id, trigger, invocation_id)
                .await?;
            if let Some(prepared) = super::scheduled_channel::reserve(
                db,
                channels,
                encryption,
                &trigger_row,
                &agent,
                invocation_id,
                outer_transaction,
            )
            .await?
            {
                db.record_scheduled_trigger_invocation(
                    invocation_id,
                    org_id,
                    trigger,
                    super::scheduled_channel::receipt(&prepared),
                )
                .await?;
                return Ok(Dispatch::Channel(Box::new(prepared)));
            }
            let result = invoke_agent_trigger(
                db,
                session_service,
                message_service,
                channels,
                encryption,
                org_id,
                agent_id,
                trigger_id,
            )
            .await?;
            db.record_scheduled_trigger_invocation(
                invocation_id,
                org_id,
                trigger,
                serde_json::to_value(&result)
                    .map_err(|error| CommandError::internal(error.into()))?,
            )
            .await?;
            Ok(Dispatch::Complete(result))
        }),
        CommandError::internal,
    )
    .await;
    let result = match result {
        Ok(Dispatch::Complete(result)) => Ok(result),
        Ok(Dispatch::Channel(prepared)) => {
            super::scheduled_channel::resume(
                db,
                channels,
                encryption,
                org_id,
                agent_id,
                trigger_id,
                invocation_id,
                *prepared,
            )
            .await
        }
        Err(error) => Err(error),
    };
    if let Err(error) = &result
        && let Some(completed) =
            record_failed_attempt(db, org_id, trigger, agent_id, invocation_id, error).await
    {
        return Ok(completed);
    }
    result
}

/// A stale worker must not append a failure after another worker handed off
/// the occurrence. The task receipt and failure audit share the task lock.
pub(super) async fn record_failed_attempt(
    db: &Arc<StorageBackend>,
    org_id: i64,
    trigger_id: TriggerId,
    agent_id: &str,
    task: Uuid,
    error: &CommandError,
) -> Option<AgentTriggerInvocationResult> {
    let recorded = crate::storage::transaction::scope(
        db,
        async {
            db.lock_scheduled_trigger_invocation(task).await?;
            if !db
                .scheduled_trigger_task_matches(task, org_id, agent_id, &trigger_id.to_string())
                .await?
            {
                return Ok(None);
            }
            if let Some(result) = db
                .scheduled_trigger_invocation(task, org_id, trigger_id)
                .await?
            {
                return serde_json::from_value(result)
                    .map(Some)
                    .map_err(|error| CommandError::internal(error.into()));
            }
            if db.get_agent_trigger(org_id, trigger_id).await?.is_none() {
                return Ok(None);
            }
            tracing::warn!(error = %error.with_causes(), %trigger_id, "scheduled agent trigger attempt failed");
            db.record_agent_trigger_delivery(CreateAgentTriggerDeliveryRow {
                requested_by: None,
                org_id,
                trigger_id,
                source: "schedule".to_string(),
                event_id: None,
                event_type: None,
                subject: None,
                status: TriggerDeliveryStatus::Failed.as_str().to_string(),
                reason: Some(super::events::failure_reason(error, trigger_id)),
                sender_actor_id: None,
                sender_association: None,
            })
            .await?;
            Ok(None)
        },
        CommandError::internal,
    )
    .await;
    match recorded {
        Ok(completed) => completed,
        Err(record_error) => {
            tracing::warn!(error = %record_error.with_causes(), %trigger_id, "failed to record scheduled trigger failure");
            None
        }
    }
}
