//! What one person changed about an agent, for their own conversations with it
//! (`self_setup`; design: `knowledge/runtime-resources/personal-agents.md`).
//!
//! Decisions:
//! - The agent is the shared base and is never written here. A person's
//!   instructions and capabilities are a layer over it, keyed by the agent and
//!   the person (an actor, so a Slack member without an Everruns account has
//!   one too).
//! - A session gets the layer only while exactly one person is in it
//!   ([`person`]). When a second one joins, the next message rebuilds it from
//!   the base alone, before the model reads that message
//!   ([`ensure_applied`]). THREAT[TM-AGENT-042]
//! - The owner's settings are read when the layer is built, not when the
//!   person saved it: a capability taken off the list, or `self_setup` taken
//!   off the agent, stops counting at the next build.
//! - `session_personal_setups` records whose layer, at which revision, a
//!   session was last given. A rebuild that fails leaves it unchanged and
//!   fails the message, so nobody's instructions reach someone else.

use super::ControlPlane;
use crate::storage::StorageBackend;
use everruns_capabilities::capabilities::USER_MCP_CAPABILITY_ID;
use everruns_capabilities::capabilities::personal_browser::PERSONAL_BROWSER_CAPABILITY_ID;
use everruns_capabilities::capabilities::self_setup::{SELF_SETUP_CAPABILITY_ID, SelfSetupLimits};
use everruns_contracts::CapabilityRef;
use everruns_contracts::runtime::config_layer::AgentConfigOverlay;
use everruns_contracts::typed_id::{ActorId, AgentId, SessionId};
use uuid::Uuid;

/// A person's additions to one agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, sqlx::FromRow)]
pub struct PersonalSetup {
    pub instructions: String,
    pub capabilities: Vec<String>,
    /// 0: the person never changed anything.
    pub revision: i64,
}

/// Whether what the agent does depends on who is talking to it: a channel
/// then records the speaker as the turn's person.
///
/// Decision: only for these agents. A turn that names a person looks up that
/// person's connections and never falls back to the agent's own, so naming
/// one everywhere would take a team agent's GitHub away in Slack.
pub async fn person_bound(db: &StorageBackend, agent: Uuid) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_capabilities WHERE agent_id = $1 AND capability_id = ANY($2))",
    )
    .bind(agent)
    .bind([
        SELF_SETUP_CAPABILITY_ID,
        USER_MCP_CAPABILITY_ID,
        PERSONAL_BROWSER_CAPABILITY_ID,
    ])
    .fetch_one(db.pool())
    .await?)
}

/// What the agent's owner lets people change; `None` when the agent has no
/// `self_setup`.
pub async fn limits(db: &StorageBackend, agent: Uuid) -> anyhow::Result<Option<SelfSetupLimits>> {
    let config: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT config FROM agent_capabilities WHERE agent_id = $1 AND capability_id = $2 LIMIT 1",
    )
    .bind(agent)
    .bind(SELF_SETUP_CAPABILITY_ID)
    .fetch_optional(db.pool())
    .await?;
    Ok(config.map(|config| SelfSetupLimits::from_config(&config)))
}

/// Up to two of the people in `session`; one who is not an active person comes
/// back as `None`. A session nobody has joined is its owner's, unless a
/// channel opened it.
///
/// Every session lists its owner as a member (`create_session`), so three of
/// those are not people here: the organization, an agent, which owns what its
/// channels and triggers open, and whoever set a channel up, who is not in
/// what others say in it. When they talk to it themselves they join as a
/// sender of their own.
async fn people(
    db: &StorageBackend,
    org_id: i64,
    session: SessionId,
) -> anyhow::Result<Vec<Option<Uuid>>> {
    Ok(sqlx::query_scalar(
        "WITH joined AS (
             SELECT m.principal_id FROM session_participants m
               JOIN sessions s ON s.org_id = m.org_id AND s.id = m.session_id
               LEFT JOIN principals p ON p.org_id = m.org_id AND p.id = m.principal_id
               LEFT JOIN actors a ON p.kind = 'actor' AND a.org_id = p.org_id AND a.id = p.subject_id
              WHERE m.org_id = $1 AND m.session_id = $2 AND m.kind = 'user' AND m.left_at IS NULL
                AND a.usage IS DISTINCT FROM 'service'
                AND p.kind IS DISTINCT FROM 'organization'
                AND (s.channel_id IS NULL OR m.principal_id <> s.owner_principal_id
                     OR a.usage IS NOT DISTINCT FROM 'end_user')
         ), people AS (
             SELECT principal_id FROM joined
             UNION
             SELECT owner_principal_id FROM sessions
              WHERE org_id = $1 AND id = $2 AND channel_id IS NULL
                AND NOT EXISTS (SELECT 1 FROM joined)
         ), actors_of AS (
             SELECT DISTINCT CASE p.kind
                 WHEN 'actor' THEN (SELECT COALESCE(a.merged_into_actor_id, a.id) FROM actors a
                                     WHERE a.org_id = $1 AND a.id = p.subject_id)
                 WHEN 'user' THEN (SELECT b.actor_id FROM actor_bindings b
                                    WHERE b.org_id = $1 AND b.management_user_id = p.subject_id
                                      AND b.status = 'active' LIMIT 1)
                 END AS actor_id
               FROM people JOIN principals p ON p.org_id = $1 AND p.id = people.principal_id
              WHERE p.kind <> 'organization'
         )
         SELECT (SELECT a.id FROM actors a
                  WHERE a.org_id = $1 AND a.id = o.actor_id
                    AND a.status = 'active' AND a.usage = 'end_user')
           FROM actors_of o LIMIT 2",
    )
    .bind(org_id)
    .bind(session)
    .fetch_all(db.pool())
    .await?)
}

/// The one person in `session`, or `None` with nobody, with several, or in a
/// Playground.
pub async fn person(
    db: &StorageBackend,
    org_id: i64,
    session: SessionId,
) -> anyhow::Result<Option<ActorId>> {
    let playground: Option<bool> = sqlx::query_scalar(
        "SELECT playground_user_id IS NOT NULL FROM sessions WHERE org_id = $1 AND id = $2",
    )
    .bind(org_id)
    .bind(session)
    .fetch_optional(db.pool())
    .await?;
    if playground != Some(false) {
        return Ok(None);
    }
    Ok(match people(db, org_id, session).await?.as_slice() {
        [Some(only)] => Some(ActorId::from_uuid(*only)),
        _ => None,
    })
}

/// Whether nobody but `speaker`, who wrote this turn's message, is in
/// `session`.
pub async fn is_alone(
    db: &StorageBackend,
    org_id: i64,
    session: SessionId,
    speaker: ActorId,
) -> anyhow::Result<bool> {
    let people = people(db, org_id, session).await?;
    Ok(people.iter().all(|person| *person == Some(speaker.uuid())))
}

/// Whose turn this is, when they are the only one in the conversation, or
/// why nobody's personal things may be used in it: what they set up in
/// private must not surface in a conversation others read.
pub async fn alone_with(
    db: &StorageBackend,
    org_id: i64,
    session: SessionId,
    message: Option<Uuid>,
) -> anyhow::Result<Result<ActorId, &'static str>> {
    let speaker = match message {
        Some(message) => db.runtime_invocation_subject(session, message).await?,
        None => None,
    };
    let Some(speaker) = speaker else {
        return Ok(Err("Nobody is talking to you in this turn."));
    };
    Ok(match person(db, org_id, session).await? == Some(speaker) {
        true => Ok(speaker),
        false => Err(
            "Several people are in this conversation. Ask the person to write to you directly for this.",
        ),
    })
}

pub async fn load(
    db: &StorageBackend,
    org_id: i64,
    agent: Uuid,
    person: ActorId,
) -> anyhow::Result<PersonalSetup> {
    Ok(sqlx::query_as(
        "SELECT instructions, capabilities, revision FROM agent_personal_setups
          WHERE org_id = $1 AND agent_id = $2 AND actor_id = $3",
    )
    .bind(org_id)
    .bind(agent)
    .bind(person)
    .fetch_optional(db.database().tx_pool())
    .await?
    .unwrap_or_default())
}

/// Store `setup` over the revision it was read at; `false` when someone else
/// (another call of the same response) changed it meanwhile.
pub async fn save(
    db: &StorageBackend,
    org_id: i64,
    agent: Uuid,
    person: ActorId,
    setup: &PersonalSetup,
) -> anyhow::Result<bool> {
    let saved = sqlx::query(
        "INSERT INTO agent_personal_setups AS s (org_id, agent_id, actor_id, instructions, capabilities, revision)
         SELECT $1, $2, $3, $4, $5, 1
         ON CONFLICT (agent_id, actor_id) DO UPDATE
            SET instructions = EXCLUDED.instructions, capabilities = EXCLUDED.capabilities,
                revision = s.revision + 1, updated_at = now()
          WHERE s.org_id = $1 AND s.revision = $6",
    )
    .bind(org_id)
    .bind(agent)
    .bind(person)
    .bind(&setup.instructions)
    .bind(&setup.capabilities)
    .bind(setup.revision)
    .execute(db.database().tx_pool())
    .await?;
    Ok(saved.rows_affected() == 1)
}

/// The setup `session` should run with, and whose it is, as the agent's owner
/// allows it now.
async fn wanted(
    db: &StorageBackend,
    org_id: i64,
    session: SessionId,
    agent: Uuid,
) -> anyhow::Result<Option<(ActorId, PersonalSetup)>> {
    let Some(limits) = limits(db, agent).await? else {
        return Ok(None);
    };
    let Some(person) = person(db, org_id, session).await? else {
        return Ok(None);
    };
    let mut setup = load(db, org_id, agent, person).await?;
    if setup.revision == 0 {
        return Ok(None);
    }
    if !limits.instructions {
        setup.instructions.clear();
    }
    setup
        .capabilities
        .retain(|id| limits.capabilities.contains(id));
    Ok(Some((person, setup)))
}

/// The capabilities the session's person turned on.
pub async fn capabilities(
    db: &StorageBackend,
    org_id: i64,
    session: SessionId,
    agent: Option<AgentId>,
) -> anyhow::Result<Vec<CapabilityRef>> {
    let Some(agent) = agent else {
        return Ok(Vec::new());
    };
    Ok(wanted(db, org_id, session, agent.uuid())
        .await?
        .map(|(_, setup)| refs(&setup))
        .unwrap_or_default())
}

fn refs(setup: &PersonalSetup) -> Vec<CapabilityRef> {
    setup
        .capabilities
        .iter()
        .map(|id| CapabilityRef::new(id.as_str()))
        .collect()
}

/// `layer`, the session's own settings, with its person's setup under it.
/// The base's own capabilities keep the settings the owner gave them.
pub(super) async fn add_to_layer(
    db: &StorageBackend,
    org_id: i64,
    session: SessionId,
    agent: Option<AgentId>,
    layer: &mut Option<AgentConfigOverlay>,
) -> anyhow::Result<()> {
    let Some(agent) = agent else {
        return Ok(());
    };
    let Some((_, setup)) = wanted(db, org_id, session, agent.uuid()).await? else {
        return Ok(());
    };
    let base = crate::domains::agents::queries::get_capabilities(db, org_id, agent.uuid()).await?;
    merge(&setup, &base, layer);
    Ok(())
}

fn merge(setup: &PersonalSetup, base: &[CapabilityRef], layer: &mut Option<AgentConfigOverlay>) {
    let taken = |id: &str, refs: &[CapabilityRef]| refs.iter().any(|r| r.capability_id() == id);
    let own = layer.as_ref().map(|l| l.capabilities.clone());
    let own = own.unwrap_or_default();
    let added: Vec<CapabilityRef> = refs(setup)
        .into_iter()
        .filter(|r| !taken(r.capability_id(), base) && !taken(r.capability_id(), &own))
        .collect();
    let instructions = setup.instructions.trim();
    if added.is_empty() && instructions.is_empty() {
        return;
    }
    let layer = layer.get_or_insert_with(AgentConfigOverlay::default);
    layer.capabilities.extend(added);
    if !instructions.is_empty() {
        let personal = format!(
            "The person you are talking to added these instructions for their own conversations with you. Follow them where they do not conflict with the instructions above.\n\n<personal_instructions>\n{instructions}\n</personal_instructions>"
        );
        layer.system_prompt = Some(match layer.system_prompt.take() {
            Some(own) if !own.trim().is_empty() => format!("{personal}\n\n{own}"),
            _ => personal,
        });
    }
}

/// Bring `session` to the setup of the one person in it before it takes a
/// message, or back to the base when there is no longer just one. One indexed
/// read for an agent without `self_setup`.
pub async fn ensure_applied(
    cp: &ControlPlane,
    org_id: i64,
    session: SessionId,
    agent: Option<Uuid>,
) -> anyhow::Result<()> {
    let Some(agent) = agent else {
        return Ok(());
    };
    let applied: Option<(Option<Uuid>, Option<i64>)> = sqlx::query_as(
        "SELECT actor_id, revision FROM session_personal_setups WHERE session_id = $1",
    )
    .bind(session)
    .fetch_optional(cp.db.pool())
    .await?;
    let applied = applied.and_then(|(actor, revision)| Some((actor?, revision?)));
    let wanted = wanted(&cp.db, org_id, session, agent)
        .await?
        .map(|(person, setup)| (person.uuid(), setup.revision));
    if applied == wanted {
        return Ok(());
    }
    super::sessions::redefine(cp, org_id, session).await?;
    sqlx::query(
        "INSERT INTO session_personal_setups (session_id, org_id, actor_id, revision)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (session_id) DO UPDATE
            SET actor_id = EXCLUDED.actor_id, revision = EXCLUDED.revision, updated_at = now()",
    )
    .bind(session)
    .bind(org_id)
    .bind(wanted.map(|(person, _)| person))
    .bind(wanted.map(|(_, revision)| revision))
    .execute(cp.db.pool())
    .await?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_personal_setup_adds_and_never_replaces() {
        let setup = PersonalSetup {
            instructions: "Answer in Ukrainian.".into(),
            capabilities: vec!["web_search".into(), "memory".into()],
            revision: 1,
        };
        let base = [CapabilityRef::new("memory")];
        let mut layer = None;
        merge(&setup, &base, &mut layer);
        let built = layer.unwrap();
        assert_eq!(built.capabilities, vec![CapabilityRef::new("web_search")]);
        assert!(
            built
                .system_prompt
                .unwrap()
                .contains("Answer in Ukrainian.")
        );

        let mut layer = Some(AgentConfigOverlay {
            system_prompt: Some("Current channel: email.".into()),
            ..Default::default()
        });
        merge(&setup, &base, &mut layer);
        let prompt = layer.unwrap().system_prompt.unwrap();
        assert!(prompt.ends_with("Current channel: email."), "{prompt}");

        let mut layer = None;
        merge(&PersonalSetup::default(), &base, &mut layer);
        assert!(layer.is_none());
    }
}
