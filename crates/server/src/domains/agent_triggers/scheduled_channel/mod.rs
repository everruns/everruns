//! Durable channel-trigger preparation: commit intent and the conversation
//! before another journal can admit the input. No credentials are retained.
use std::collections::HashMap;
use std::sync::Arc;

use everruns_contracts::runtime::channel::DeliveryTarget;
use everruns_contracts::runtime::message_retriever::InputMessage;
use everruns_contracts::typed_id::{ActorId, AgentChannelId, MessageId};
use everruns_core::channel_runtime::{ChannelStore, ResolvedChannel, SendOutcome};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::commands::{AgentTriggerInvocationResult, parse_agent_id};
use crate::channels::host::{
    PgChannelStore, ServerChannelScope, ServerChannels, channel_command_error,
};
use crate::channels::slack::scheduled::{scheduled_delivery, target_problem};
use crate::domains::agent_channels::ingress::{IngressChannel, IngressContext};
use crate::domains::common::CommandError;
use crate::storage::{AgentRow, AgentTriggerRow, EncryptionService, StorageBackend};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Prepared {
    channel_id: AgentChannelId,
    channel_internal_id: Uuid,
    binding_key: String,
    message_id: MessageId,
    text: String,
    metadata: HashMap<String, Value>,
    target: DeliveryTarget,
    provenance: Value,
    team_id: Option<String>,
    result: Option<AgentTriggerInvocationResult>,
}

pub(super) fn decode(value: Value) -> Result<Prepared, CommandError> {
    serde_json::from_value(value).map_err(|error| CommandError::internal(error.into()))
}

pub(super) fn receipt(prepared: &Prepared) -> Value {
    // Deliberately omit the legacy result's required top-level fields. An
    // older CP cannot mistake preparation for completed work during a roll.
    json!({"_channel_dispatch": prepared})
}

#[allow(clippy::too_many_arguments)]
async fn resolve(
    db: &Arc<StorageBackend>,
    channels: &ServerChannels,
    encryption: Option<&Arc<EncryptionService>>,
    agent: &AgentRow,
    channel_id: AgentChannelId,
    key: &str,
    input: MessageId,
    owner: Option<ActorId>,
) -> Result<(IngressContext, IngressChannel, ResolvedChannel), CommandError> {
    let (context, channel) =
        super::channel_target::own_slack_channel(db, encryption, agent.org_id, agent, channel_id)
            .await?;
    let conversation = super::channel_target::conversation(key)?;
    let config = channel
        .slack_config()
        .ok_or_else(|| CommandError::bad_request("Invalid Slack channel configuration"))?;
    if let Some(problem) = target_problem(&config, &conversation) {
        return Err(CommandError::bad_request(problem));
    }
    let resolved = channels
        .resolver
        .channel_for(ServerChannelScope {
            stable_input_id: Some(input),
            unattended: owner.is_some(),
            runtime_subject: super::personal::principal(db, agent.org_id, owner).await?,
            ..ServerChannelScope::new(context.clone(), channel.clone())
        })
        .ok_or_else(|| {
            CommandError::internal(anyhow::anyhow!("Slack channels are not running here"))
        })?;
    Ok((context, channel, resolved))
}

/// Reserve only the affected v2 channel path; v1 and ordinary trigger sessions
/// keep their existing all-in-one transaction and rollback semantics.
#[allow(clippy::too_many_arguments)]
pub(super) async fn reserve(
    db: &Arc<StorageBackend>,
    channels: Option<&ServerChannels>,
    encryption: Option<&Arc<EncryptionService>>,
    trigger: &AgentTriggerRow,
    agent: &AgentRow,
    task: Uuid,
    outer_transaction: bool,
) -> Result<Option<Prepared>, CommandError> {
    let public =
        super::queries::row_to_trigger(trigger.clone(), parse_agent_id(&agent.public_id)?, None);
    let config = public
        .schedule_config()
        .map_err(|_| CommandError::bad_request("Invalid schedule trigger configuration"))?;
    let Some(target) = config.target.as_ref() else {
        return Ok(None);
    };
    // A checked occurrence runs in a session of the trigger's own first
    // (`wake_check`), like any trigger without a conversation.
    if config.script.is_some() || config.wake_if.is_some() {
        return Ok(None);
    }
    let cp = crate::domains::data_plane::ControlPlane::from_env(db.clone());
    if !crate::domains::data_plane::sessions::on_data_plane(&cp, agent.org_id).await?
        || crate::domains::data_plane::sessions::runs_on_custom_worker(db, Some(agent.id)).await?
    {
        return Ok(None);
    }
    if outer_transaction {
        return Err(CommandError::internal(anyhow::anyhow!(
            "a durable channel task must own its preparation transaction"
        )));
    }
    let channels = channels.ok_or_else(|| {
        CommandError::internal(anyhow::anyhow!(
            "channel host unavailable for a channel-targeted trigger"
        ))
    })?;
    let message_id = MessageId::from_uuid(task);
    let (context, channel, _) = resolve(
        db,
        channels,
        encryption,
        agent,
        target.channel_id,
        &target.binding_key,
        message_id,
        trigger.owner_actor_id,
    )
    .await?;
    let conversation = super::channel_target::conversation(&target.binding_key)?;
    let slack = channel
        .slack_config()
        .ok_or_else(|| CommandError::bad_request("Invalid Slack channel configuration"))?;
    let bound = PgChannelStore::new(db.clone())
        .session_for(&channel.internal_id.to_string(), &target.binding_key)
        .await
        .map_err(channel_command_error)?
        .and_then(|id| id.parse().ok());
    let mut delivery =
        scheduled_delivery(db, &context, &channel, &slack, &conversation, bound).await;
    delivery.target.extra.insert(
        PgChannelStore::SCHEDULED_TASK_TARGET_KEY.into(),
        task.to_string(),
    );
    let mut template = super::schedule_invocation::event_context(trigger, agent);
    template["event"] = json!({"source":"schedule","id":null,"type":null,"subject":null});
    let text = crate::domains::agent_channels::invocation::render_message_template(
        &config.message,
        &template,
    );
    if text.trim().is_empty() {
        return Err(CommandError::bad_request(
            "Rendered invocation message is empty",
        ));
    }
    let mut metadata = delivery.metadata;
    metadata.insert("source".into(), json!("agent_trigger"));
    metadata.insert("agent_trigger_id".into(), json!(trigger.id));
    Ok(Some(Prepared {
        channel_id: target.channel_id,
        channel_internal_id: channel.internal_id,
        binding_key: target.binding_key.clone(),
        message_id,
        text,
        metadata,
        target: delivery.target,
        provenance: crate::execution_metadata::channel_message_metadata(
            context.public_id,
            context.owner_principal_id,
            context.actor_id,
        ),
        team_id: slack.team_id,
        result: None,
    }))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn resume(
    db: &Arc<StorageBackend>,
    channels: Option<&ServerChannels>,
    encryption: Option<&Arc<EncryptionService>>,
    org: i64,
    agent_id: &str,
    trigger_id: &str,
    task: Uuid,
    mut prepared: Prepared,
) -> Result<AgentTriggerInvocationResult, CommandError> {
    if crate::storage::transaction::in_transaction() {
        return Err(CommandError::internal(anyhow::anyhow!(
            "channel admission cannot run in a preparation transaction"
        )));
    }
    let (trigger, agent) =
        super::commands::active_invocation(db, org, agent_id, trigger_id).await?;
    let current_trigger =
        super::queries::row_to_trigger(trigger.clone(), parse_agent_id(&agent.public_id)?, None);
    let current_target = current_trigger
        .schedule_config()
        .map_err(|_| CommandError::bad_request("Invalid schedule trigger configuration"))?
        .target;
    if current_target.as_ref().is_none_or(|target| {
        target.channel_id != prepared.channel_id || target.binding_key != prepared.binding_key
    }) {
        return Err(CommandError::forbidden(
            "The prepared trigger target changed; the occurrence cannot be rebound",
        ));
    }
    let channels = channels.ok_or_else(|| {
        CommandError::internal(anyhow::anyhow!(
            "channel host unavailable for a channel-targeted trigger"
        ))
    })?;
    let (context, channel, resolved) = resolve(
        db,
        channels,
        encryption,
        &agent,
        prepared.channel_id,
        &prepared.binding_key,
        prepared.message_id,
        trigger.owner_actor_id,
    )
    .await?;
    let current = crate::execution_metadata::channel_message_metadata(
        context.public_id,
        context.owner_principal_id,
        context.actor_id,
    );
    let slack = channel
        .slack_config()
        .ok_or_else(|| CommandError::bad_request("Invalid Slack channel configuration"))?;
    if task != prepared.message_id.uuid()
        || channel.internal_id != prepared.channel_internal_id
        || current != prepared.provenance
        || slack.team_id != prepared.team_id
    {
        return Err(CommandError::forbidden(
            "The prepared channel authority changed; the occurrence cannot be rebound".to_string(),
        ));
    }
    if prepared.result.is_none() {
        // No outer transaction: the port's create and the binding are committed
        // before its independent provenance receipt can reference this session.
        let conversation = channels
            .host
            .prepare_conversation(&resolved, &prepared.binding_key, &prepared.text)
            .await
            .map_err(channel_command_error)?;
        let session = conversation.session_id.parse().map_err(|e| {
            CommandError::internal(
                anyhow::Error::new(e).context("channel host returned a bad session id"),
            )
        })?;
        let candidate = AgentTriggerInvocationResult {
            input_message_id: Some(prepared.message_id),
            session_id: session,
            created_session: conversation.created,
        };
        prepared = crate::storage::transaction::scope(
            db,
            async {
                db.lock_scheduled_trigger_invocation(task).await?;
                let latest = db
                    .scheduled_channel_preparation(task, org, trigger.id)
                    .await?
                    .ok_or_else(|| {
                        CommandError::internal(anyhow::anyhow!("channel preparation disappeared"))
                    })?;
                let mut latest = decode(latest)?;
                if latest.result.is_none() {
                    latest.result = Some(candidate);
                    db.update_scheduled_channel_preparation(
                        task,
                        serde_json::to_value(&latest)
                            .map_err(|error| CommandError::internal(error.into()))?,
                    )
                    .await?;
                }
                Ok::<_, CommandError>(latest)
            },
            CommandError::internal,
        )
        .await?;
    }
    let result = prepared
        .result
        .as_ref()
        .ok_or_else(|| {
            CommandError::internal(anyhow::anyhow!("channel preparation has no session"))
        })?
        .clone();
    if let Some(completed) = db
        .scheduled_trigger_invocation(task, org, trigger.id)
        .await?
    {
        return serde_json::from_value(completed)
            .map_err(|error| CommandError::internal(error.into()));
    }
    let bound = PgChannelStore::new(db.clone())
        .session_for(&channel.internal_id.to_string(), &prepared.binding_key)
        .await
        .map_err(channel_command_error)?;
    if bound.as_deref() != Some(result.session_id.to_string().as_str()) {
        return Err(CommandError::forbidden(
            "The prepared channel binding changed; the occurrence cannot be rebound".to_string(),
        ));
    }
    let mut message = InputMessage::user(&prepared.text);
    message.metadata = Some(prepared.metadata.clone());
    let outcome = channels
        .host
        .send(
            &resolved,
            &result.session_id.to_string(),
            message,
            prepared.target.clone(),
        )
        .await
        .map_err(channel_command_error)?;
    if matches!(outcome, SendOutcome::Steered) || !resolved.config.delivery.replies {
        crate::storage::transaction::scope(
            db,
            async {
                match db
                    .lock_scheduled_channel_handoff(
                        prepared.message_id,
                        result.session_id,
                        channel.internal_id,
                    )
                    .await?
                {
                    Some(false) => {
                        db.finish_scheduled_channel_handoff(prepared.message_id, result.session_id)
                            .await?;
                    }
                    Some(true) => {}
                    None => {
                        return Err(CommandError::internal(anyhow::anyhow!(
                            "prepared channel producer receipt disappeared"
                        )));
                    }
                }
                Ok::<_, CommandError>(())
            },
            CommandError::internal,
        )
        .await?;
    }
    // Reply-bearing sends already committed receipt, audit and pending delivery
    // together. Do not add a fallible audit after host delivery has started.
    // Retention remains best-effort, just as on the ordinary event path.
    super::events::prune(db, &trigger).await;
    Ok(result)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
