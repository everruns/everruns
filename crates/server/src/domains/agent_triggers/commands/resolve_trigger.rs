use super::*;

/// Resolve a trigger and confirm it belongs to the named agent (org-scoped).
pub(in crate::domains::agent_triggers) async fn resolve_trigger_for_agent(
    ctx: &Ctx,
    agent_id: &str,
    trigger_id: &str,
) -> Result<(AgentRow, AgentTriggerRow), CommandError> {
    let agent_public = parse_agent_id(agent_id)?;
    let agent = q::require_active_agent(&ctx.db, ctx.org_id(), &agent_public).await?;
    let trigger_id = parse_trigger_id(trigger_id)?;
    let trigger = q::get_by_id(&ctx.db, ctx.org_id(), trigger_id)
        .await?
        .filter(|row| row.status != "deleted")
        .ok_or_else(|| CommandError::not_found("Agent trigger"))?;
    // A person's own schedule is managed only by them, in their conversation
    // with the agent (`personal`), whoever runs the agent.
    if trigger.agent_id != agent.id || trigger.owner_actor_id.is_some() {
        return Err(CommandError::not_found("Agent trigger"));
    }
    Ok((agent, trigger))
}

#[derive(Debug, Clone)]
pub(in crate::domains::agent_triggers) struct TriggerExecutionContext {
    pub(in crate::domains::agent_triggers) harness_id: everruns_contracts::typed_id::HarnessId,
    pub(in crate::domains::agent_triggers) owner_principal_id:
        everruns_contracts::typed_id::PrincipalId,
    pub(super) resolved_owner_user_id: Option<Uuid>,
    pub(super) actor_id: Option<everruns_contracts::typed_id::ActorId>,
}

/// Resolve the execution context (harness, owner principal, identity) that
/// a trigger fire runs under.
///
/// Every fire is owned by the agent's own identity principal: identities are
/// created with the agent and never change, so nothing about who acts is
/// snapshotted on the trigger. Migrated schedules keep only their persisted
/// harness (`execution_harness_id`), so the migration that retargeted them to
/// agent triggers does not silently change their capabilities.
pub(in crate::domains::agent_triggers) async fn resolve_trigger_execution_context(
    db: &Arc<StorageBackend>,
    org_id: i64,
    agent: &AgentRow,
    trigger: &AgentTriggerRow,
) -> Result<TriggerExecutionContext, CommandError> {
    let (actor_id, owner) = ensure_identity_for_agent(db, org_id, agent).await?;
    let harness_id = trigger.execution_harness_id.unwrap_or(agent.harness_id);
    // A person's own schedule keeps its session with them, never with the
    // agent, so nobody else's runs land in it.
    if let Some(person) =
        crate::domains::agent_triggers::personal::principal(db, org_id, trigger.owner_actor_id)
            .await?
    {
        return Ok(TriggerExecutionContext {
            harness_id,
            owner_principal_id: person,
            resolved_owner_user_id: None,
            actor_id: None,
        });
    }

    Ok(TriggerExecutionContext {
        harness_id,
        owner_principal_id: owner.id,
        resolved_owner_user_id: owner.resolved_user_id,
        actor_id: Some(actor_id),
    })
}
