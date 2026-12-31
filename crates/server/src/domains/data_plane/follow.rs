//! Sessions follow their agent's harness and sandbox.
//!
//! Decision (owner, 2026-12-18): when an agent changes its harness or drops
//! its sandbox, the sessions already running it follow from their next
//! turn, unless a session chose its own. Before this a session kept the
//! harness and sandbox it was created with for life: Housekeeping's main
//! Slack session, created on 2026-11-26 with the Coding harness and a large
//! Daytona box, kept restoring that box every turn for weeks after the agent
//! moved to the worker harness without one (2026-12-03).
//!
//! Whether a session chose its own setup is `sessions.own_setup`, written at
//! create. A session older than that column is judged once, here, from the
//! agent revision it started on: a harness other than that revision's, or a
//! managed sandbox that revision did not set, was the session's own choice.
//! With no such revision on record it follows.
//!
//! What follows: the harness (any change), and the sandbox when the agent
//! dropped it (released, the provider box reclaimed by its lease) or set one
//! where the session has none. A session keeps a sandbox the agent changed
//! to another one: its files live there.

use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::{AgentId, HarnessId, SessionId};

use super::ControlPlane;
use crate::domains::sandbox_templates::record::SandboxTargetKind;
use crate::storage::{AgentRow, SessionRow};

/// The harness `agent` runs now. There is no organization default harness
/// (2026-12-18): an agent always names its own.
pub async fn agent_harness(
    _cp: &ControlPlane,
    _org_id: i64,
    agent: &AgentRow,
) -> anyhow::Result<HarnessId> {
    Ok(agent.harness_id)
}

/// Whether `session` follows its agent's setup: recorded at create, or
/// judged once for a session older than the record.
pub async fn follows(cp: &ControlPlane, org_id: i64, session: &SessionRow) -> anyhow::Result<bool> {
    if session.agent_id.is_none() {
        return Ok(false);
    }
    if let Some(own) = cp.db.session_own_setup(org_id, session.id).await? {
        return Ok(!own);
    }
    let own = judged_own(cp, org_id, session).await?;
    cp.db.set_session_own_setup(org_id, session.id, own).await?;
    Ok(!own)
}

/// Whether an older `session` chose its own harness or sandbox, by the
/// agent revision it started on.
async fn judged_own(cp: &ControlPlane, org_id: i64, session: &SessionRow) -> anyhow::Result<bool> {
    let (Some(agent_id), Some(revision)) = (session.agent_id, session.agent_revision) else {
        return Ok(false);
    };
    let Some(agent) = cp.db.get_agent(org_id, agent_id).await? else {
        return Ok(false);
    };
    let started_on = cp
        .db
        .get_entity_revision(&crate::storage::entity_changes::EntityRevisionKey {
            org_id,
            entity_kind: crate::domains::change_history::EntityKind::Agent
                .as_str()
                .to_owned(),
            entity_ref: agent.public_id.clone(),
            revision: Some(revision),
        })
        .await?
        .and_then(|row| row.snapshot);
    let Some(started_on) = started_on else {
        return Ok(false);
    };
    let pinned = cp.db.get_primary_sandbox(session.id).await?;
    Ok(chose_own(
        &started_on,
        session.harness_id,
        pinned.map(|pin| pin.spec.target.kind),
    ))
}

/// The judgement of [`judged_own`] on the agent's snapshot at the session's
/// start, the session's harness, and the kind of its pinned sandbox.
pub(crate) fn chose_own(
    started_on: &serde_json::Value,
    harness: Option<HarnessId>,
    pinned: Option<SandboxTargetKind>,
) -> bool {
    let agent_harness = started_on["harness_id"]
        .as_str()
        .and_then(|id| HarnessId::parse(id).ok());
    let own_harness = matches!((agent_harness, harness), (Some(a), Some(s)) if a != s);
    // A harness's own Bashkit default is not a choice; a managed box the
    // agent did not ask for is.
    let agent_sandbox = !started_on["sandbox_policy"].is_null();
    let own_sandbox = !agent_sandbox && pinned == Some(SandboxTargetKind::Managed);
    own_harness || own_sandbox
}

/// Move the sessions of `agent_id` that run another harness than the agent
/// does now, and follow it, onto the agent's harness, and send each what it
/// runs now. How many moved.
///
/// Boxed: publishing an agent starts this, and a redefinition publishes
/// the agent it reads, so an unboxed future would contain itself (as
/// [`super::sessions::redefine_agent_sessions`]).
pub fn agent_harness_changed(
    cp: ControlPlane,
    org_id: i64,
    agent_id: AgentId,
) -> futures::future::BoxFuture<'static, anyhow::Result<usize>> {
    Box::pin(async move {
        let cp = &cp;
        let Some(agent) = cp.db.get_agent(org_id, agent_id).await? else {
            return Ok(0);
        };
        let harness = agent_harness(cp, org_id, &agent).await?;
        let mut moved = 0;
        for id in cp
            .db
            .sessions_behind_agent_harness(org_id, agent_id, harness)
            .await?
        {
            match follow_harness(cp, org_id, id, harness).await {
                Ok(true) => moved += 1,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(org_id, %id, error = %error.with_causes(), "a session did not follow its agent's harness");
                }
            }
        }
        Ok(moved)
    })
}

async fn follow_harness(
    cp: &ControlPlane,
    org_id: i64,
    id: SessionId,
    harness: HarnessId,
) -> anyhow::Result<bool> {
    let Some(row) = cp.db.get_session(org_id, id).await? else {
        return Ok(false);
    };
    if !follows(cp, org_id, &row).await? {
        return Ok(false);
    }
    if !cp.db.set_session_harness(org_id, id, harness).await? {
        return Ok(false);
    }
    tracing::info!(org_id, %id, %harness, "session follows its agent's harness");
    super::sessions::redefine(cp, org_id, id).await?;
    Ok(true)
}

/// What [`follow_sandbox`] did with a session's primary sandbox, so
/// `follow-agents` can say why a box stayed (prod 2026-12-18: Housekeeping's
/// main session kept its Daytona box after two runs, with nothing in the
/// output to tell which rule kept it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxFollow {
    /// No agent or harness on the session, or either is gone.
    NoAgent,
    /// The session chose its own setup.
    OwnSetup,
    /// The agent's sandbox does not resolve; the session keeps its own.
    Unresolved(String),
    /// Released the sandbox the agent dropped.
    Released,
    /// Pinned the sandbox the agent set.
    Pinned,
    /// Released a sandbox of another kind than the agent's now and pinned
    /// the agent's (prod 2026-12-19: Housekeeping kept its Daytona box on
    /// the Worker harness, whose shell resolves to managed Bashkit).
    Replaced,
    /// Already in line: both without one, or both on the same kind of
    /// sandbox (a session keeps its box when only the agent's template
    /// revision changed, so its workspace survives).
    InLine { has_sandbox: bool },
}

/// Bring `session`'s primary sandbox in line with its agent before it is
/// redefined: release one the agent dropped, pin one the agent set where
/// the session has none. A session that chose its own is left alone.
pub async fn follow_sandbox(
    cp: &ControlPlane,
    org_id: i64,
    session: &SessionRow,
) -> anyhow::Result<SandboxFollow> {
    let (Some(agent_id), Some(harness_id)) = (session.agent_id, session.harness_id) else {
        return Ok(SandboxFollow::NoAgent);
    };
    if !follows(cp, org_id, session).await? {
        return Ok(SandboxFollow::OwnSetup);
    }
    let Some(agent) = cp.db.get_agent(org_id, agent_id).await? else {
        return Ok(SandboxFollow::NoAgent);
    };
    let Some(harness) =
        crate::harness_chain::resolve_effective_harness(cp.db.as_ref(), org_id, harness_id.uuid())
            .await?
    else {
        return Ok(SandboxFollow::NoAgent);
    };
    let wanted = match crate::domains::sessions::service::resolve_primary_sandbox(
        &cp.db,
        org_id,
        harness_id.uuid(),
        &harness,
        Some(&agent),
        None,
        session.resolved_owner_user_id,
    )
    .await
    {
        Ok(wanted) => wanted,
        Err(error) => {
            tracing::warn!(org_id, session = %session.id, error = %error.with_causes(), "the agent's sandbox does not resolve; the session keeps its own");
            return Ok(SandboxFollow::Unresolved(error.to_string()));
        }
    };
    let pinned = cp.db.get_primary_sandbox(session.id).await?;
    Ok(match (pinned, wanted) {
        (Some(_), None) => {
            if cp.db.release_primary_sandbox(session.id).await? {
                tracing::info!(org_id, session = %session.id, "session released the sandbox its agent dropped");
                SandboxFollow::Released
            } else {
                SandboxFollow::InLine { has_sandbox: false }
            }
        }
        (None, Some(wanted)) => {
            cp.db
                .pin_primary_sandbox(session.id, &wanted.name, &wanted.spec)
                .await?;
            tracing::info!(org_id, session = %session.id, "session took the sandbox its agent set");
            SandboxFollow::Pinned
        }
        (Some(pinned), Some(wanted)) if !same_kind(&pinned.spec, &wanted.spec) => {
            cp.db.release_primary_sandbox(session.id).await?;
            cp.db
                .pin_primary_sandbox(session.id, &wanted.name, &wanted.spec)
                .await?;
            tracing::info!(
                org_id,
                session = %session.id,
                from = %pinned.provider,
                "session replaced its sandbox with the kind its agent runs now"
            );
            SandboxFollow::Replaced
        }
        (pinned, _) => SandboxFollow::InLine {
            has_sandbox: pinned.is_some(),
        },
    })
}

/// Whether two sandbox specifications run on the same kind of box: target
/// kind and provider. Decision: only a change of kind replaces a session's
/// box. A new template revision of the same kind keeps it, because replacing
/// loses the workspace and every revision bump would wipe every session.
fn same_kind(
    pinned: &crate::domains::sandbox_templates::record::ResolvedSandboxSpec,
    wanted: &crate::domains::sandbox_templates::record::ResolvedSandboxSpec,
) -> bool {
    pinned.target.kind == wanted.target.kind && pinned.target.provider == wanted.target.provider
}

/// What [`follow_org`] did.
#[derive(Debug, Default)]
pub struct Followed {
    /// Sessions moved onto their agent's harness.
    pub moved: usize,
    /// Sessions sent what they run now (their sandbox followed, if it had
    /// to).
    pub redefined: usize,
    /// Sessions that still run a sandbox after following, and why: what
    /// an operator reads when a box they expected gone stayed.
    pub kept_sandbox: Vec<(SessionId, SandboxFollow)>,
}

/// Bring every session of `org_id` in line with its agent's current harness
/// and sandbox: the one-off for sessions older than this rule, and a repair
/// for an edit whose follow-up was lost. Idempotent.
pub async fn follow_org(cp: &ControlPlane, org_id: i64) -> anyhow::Result<Followed> {
    let keys = cp.db.engine_agent_keys_for_edit(org_id, None).await?;
    let agents: std::collections::BTreeSet<uuid::Uuid> =
        keys.iter().filter_map(|key| key.agent_id).collect();
    let mut followed = Followed::default();
    for &agent_id in &agents {
        followed.moved +=
            agent_harness_changed(cp.clone(), org_id, AgentId::from_uuid(agent_id)).await?;
    }
    for key in keys.iter().filter(|key| key.agent_id.is_some()) {
        followed.redefined +=
            super::sessions::redefine_agent_sessions(cp.clone(), org_id, key.agent_key.clone())
                .await?;
    }
    for agent_id in &agents {
        for session in cp
            .db
            .agent_sessions_with_primary_sandbox(org_id, AgentId::from_uuid(*agent_id))
            .await?
        {
            let Some(row) = cp.db.get_session(org_id, session).await? else {
                continue;
            };
            let outcome = follow_sandbox(cp, org_id, &row).await?;
            if cp.db.get_primary_sandbox(session).await?.is_some() {
                followed.kept_sandbox.push((session, outcome));
            }
        }
    }
    Ok(followed)
}
