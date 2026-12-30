//! Schedules that belong to a person using the agent, not to the agent
//! (`self_setup`; design: `knowledge/runtime-resources/personal-agents.md`).
//!
//! Decisions:
//! - Kept as agent triggers with an `owner_actor_id`, so firing, retries and
//!   the pause switch are the ones the agent's own schedules have.
//! - Written here, not through the trigger commands: those need the right to
//!   manage the agent, and this person changes nothing of the agent's. For the
//!   same reason the commands never show or touch these rows.
//! - A run is the person's: it uses what they connected, in a conversation
//!   only they are in. It is recorded as unattended, so it cannot change their
//!   setup. A person who left the organization has no more runs.

use super::commands::{
    build_schedule_config_value, remove_agent_trigger_binding, sync_agent_trigger_binding,
    validate_schedule_config,
};
use super::record::{ScheduleTriggerConfig, ScheduleTriggerTarget};
use crate::domains::common::{CommandError, Ctx};
use crate::storage::{
    AgentRow, AgentTriggerRow, CreateAgentTriggerRow, StorageBackend, UpdateAgentTrigger,
};
use everruns_contracts::typed_id::{ActorId, PrincipalId, TriggerId};
use everruns_core::channel::SessionBinding;
use std::sync::Arc;

/// Live schedules one person may have on one agent.
pub(crate) const MAX_PER_PERSON: usize = 20;

/// What a person asks their schedule to be.
pub(crate) struct Wanted {
    pub name: String,
    pub cron: String,
    pub timezone: String,
    pub message: String,
    pub enabled: bool,
}

/// The principal `owner` acts as; `None` without an owner. A person who is no
/// longer active is refused, so their schedule runs as nobody else.
pub(crate) async fn principal(
    db: &Arc<StorageBackend>,
    org_id: i64,
    owner: Option<ActorId>,
) -> Result<Option<PrincipalId>, CommandError> {
    let Some(owner) = owner else {
        return Ok(None);
    };
    db.get_actor(org_id, owner)
        .await?
        .filter(|actor| actor.status == "active" && actor.usage == "end_user")
        .ok_or_else(|| {
            CommandError::forbidden("The person this schedule belongs to is no longer active")
        })?;
    Ok(
        crate::domains::agent_channels::api_sessions::end_user_principal(
            db, org_id, owner, "active",
        )
        .await?
        .map(|person| person.principal_id),
    )
}

pub(crate) async fn list(
    ctx: &Ctx,
    agent: &AgentRow,
    person: ActorId,
) -> Result<Vec<AgentTriggerRow>, CommandError> {
    Ok(ctx
        .db
        .list_personal_schedules(ctx.org_id(), agent.id, person)
        .await?)
}

/// The schedule's settings, for showing it back.
pub(crate) fn config(row: &AgentTriggerRow) -> Option<ScheduleTriggerConfig> {
    serde_json::from_value(row.config.clone()).ok()
}

/// Create the person's schedule, or change the one with that name. `target` is
/// where a new one speaks; a schedule that exists stays where it is.
pub(crate) async fn save(
    ctx: &Ctx,
    agent: &AgentRow,
    person: ActorId,
    wanted: Wanted,
    target: Option<ScheduleTriggerTarget>,
) -> Result<AgentTriggerRow, CommandError> {
    if !everruns_core::agent_package::valid_name(&wanted.name) {
        return Err(CommandError::bad_request(
            "`name` must use lowercase letters, digits and hyphens",
        ));
    }
    let cron_expression =
        validate_schedule_config(&wanted.cron, &wanted.timezone, &wanted.message)?;
    let current = list(ctx, agent, person).await?;
    let existing = current
        .iter()
        .find(|row| row.package_name.as_deref() == Some(&wanted.name));
    let target = match existing {
        Some(row) => config(row).and_then(|config| config.target),
        None => target,
    };
    let config = build_schedule_config_value(&ScheduleTriggerConfig {
        cron_expression,
        timezone: wanted.timezone,
        session_mode: SessionBinding::Shared,
        message: wanted.message,
        script: None,
        wake_if: None,
        target,
    })?;
    let row = match existing {
        Some(row) => ctx
            .db
            .update_agent_trigger(
                ctx.org_id(),
                row.id,
                UpdateAgentTrigger {
                    config: Some(config),
                    enabled: Some(wanted.enabled),
                    ..Default::default()
                },
            )
            .await?
            .ok_or_else(|| CommandError::not_found("Schedule"))?,
        None => {
            if current.len() >= MAX_PER_PERSON {
                return Err(CommandError::conflict(format!(
                    "You already have {MAX_PER_PERSON} schedules here. Delete one first."
                )));
            }
            ctx.db
                .create_agent_trigger(CreateAgentTriggerRow {
                    org_id: ctx.org_id(),
                    id: TriggerId::new(),
                    agent_id: agent.id,
                    trigger_type: "schedule".into(),
                    ingress_id: None,
                    config,
                    config_encrypted: None,
                    enabled: wanted.enabled,
                    durable_schedule_id: None,
                    execution_harness_id: None,
                    execution_owner_principal_id: None,
                    execution_resolved_owner_user_id: None,
                    execution_actor_id: None,
                    owner_actor_id: Some(person),
                    package_name: Some(wanted.name),
                })
                .await?
        }
    };
    if row.enabled {
        sync_agent_trigger_binding(ctx, &row).await?;
    } else {
        remove_agent_trigger_binding(ctx, &row).await?;
    }
    Ok(row)
}

/// Archive the person's schedule named `name`; `false` when there is none.
pub(crate) async fn delete(
    ctx: &Ctx,
    agent: &AgentRow,
    person: ActorId,
    name: &str,
) -> Result<bool, CommandError> {
    let Some(row) = list(ctx, agent, person)
        .await?
        .into_iter()
        .find(|row| row.package_name.as_deref() == Some(name))
    else {
        return Ok(false);
    };
    // The binding goes first, so a fire cannot race the archive.
    remove_agent_trigger_binding(ctx, &row).await?;
    Ok(ctx.db.delete_agent_trigger(ctx.org_id(), row.id).await?)
}
