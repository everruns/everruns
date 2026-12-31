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
//! - Skills come as a list in the instructions and are read through
//!   `self_setup`, the person's own and their plugins'. Nothing is written to
//!   the workspace, where it would outlive the layer.
//! - A plugin that no longer runs (taken away, or missing a sign-in choice) is
//!   left out with a warning: it must not stop the person from talking.
//! - `session_personal_setups` records whose layer, at which revision and with
//!   which installs of their plugins, a session was last given. A rebuild that fails leaves it unchanged and
//!   fails the message, so nobody's instructions reach someone else.

use super::ControlPlane;
use crate::storage::{PluginInstallRow, StorageBackend};
use everruns_capabilities::capabilities::USER_MCP_CAPABILITY_ID;
use everruns_capabilities::capabilities::personal_browser::PERSONAL_BROWSER_CAPABILITY_ID;
use everruns_capabilities::capabilities::self_setup::{
    PROTECTED_CAPABILITIES, SELF_SETUP_CAPABILITY_ID, SelfSetupLimits,
};
use everruns_contracts::CapabilityRef;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::config_layer::AgentConfigOverlay;
use everruns_contracts::runtime::saved_scripts::SavedScript;
use everruns_contracts::typed_id::{ActorId, AgentId, SessionId};
use everruns_contracts::{is_plugin_capability, parse_plugin_capability_id};
use everruns_core::DeclarativeCapabilityDefinition;
use everruns_integrations::github::{
    GITHUB_CAPABILITY_ID, REPOSITORIES_CAPABILITY_ID, RepositoryEntry,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// How to do one job, as a person taught it to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalSkill {
    pub name: String,
    /// What it does and when to use it: the agent chooses by this.
    pub description: String,
    pub instructions: String,
}

/// A person's additions to one agent.
#[derive(Debug, Clone, Default, PartialEq, sqlx::FromRow)]
pub struct PersonalSetup {
    pub instructions: String,
    /// Capability ids and, for the plugins they added, plugin refs.
    pub capabilities: Vec<String>,
    #[sqlx(json)]
    pub skills: Vec<PersonalSkill>,
    /// Shell scripts they run by name (`tools scripts`), next to the agent's.
    #[sqlx(json)]
    pub scripts: Vec<SavedScript>,
    /// GitHub repositories the agent works on for them, with their sign-in.
    #[sqlx(json)]
    pub repositories: Vec<RepositoryEntry>,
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
        "SELECT instructions, capabilities, skills, scripts, repositories, revision FROM agent_personal_setups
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
        "INSERT INTO agent_personal_setups AS s (org_id, agent_id, actor_id, instructions, capabilities, skills, scripts, repositories, revision)
         SELECT $1, $2, $3, $4, $5, $7, $8, $9, 1
         ON CONFLICT (agent_id, actor_id) DO UPDATE
            SET instructions = EXCLUDED.instructions, capabilities = EXCLUDED.capabilities,
                skills = EXCLUDED.skills, scripts = EXCLUDED.scripts,
                repositories = EXCLUDED.repositories, revision = s.revision + 1, updated_at = now()
          WHERE s.org_id = $1 AND s.revision = $6",
    )
    .bind(org_id)
    .bind(agent)
    .bind(person)
    .bind(&setup.instructions)
    .bind(&setup.capabilities)
    .bind(setup.revision)
    .bind(sqlx::types::Json(&setup.skills))
    .bind(sqlx::types::Json(&setup.scripts))
    .bind(sqlx::types::Json(&setup.repositories))
    .execute(db.database().tx_pool())
    .await?;
    Ok(saved.rows_affected() == 1)
}

/// What a session runs with on top of the agent, as its owner allows it now.
struct Wanted {
    person: ActorId,
    setup: PersonalSetup,
    plugins: Vec<PluginInstallRow>,
}

impl Wanted {
    /// Tells one set of plugin installs from another.
    fn plugin_stamp(&self) -> String {
        let stamps = self.plugins.iter();
        stamps
            .map(|p| format!("{}@{}", p.public_id, p.updated_at.timestamp_micros()))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// The setup `session` should run with, and whose it is.
async fn wanted(
    db: &StorageBackend,
    org_id: i64,
    session: SessionId,
    agent: Uuid,
) -> anyhow::Result<Option<Wanted>> {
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
    if !limits.skills {
        setup.skills.clear();
    }
    if !limits.scripts {
        setup.scripts.clear();
    }
    if !limits.repositories {
        setup.repositories.clear();
    }
    let plugins = match limits.plugins {
        true => plugins(db, org_id, &setup).await?,
        false => Vec::new(),
    };
    setup
        .capabilities
        .retain(|id| limits.capabilities.contains(id));
    Ok(Some(Wanted {
        person,
        setup,
        plugins,
    }))
}

/// The plugins in `setup` the organization still approves.
pub async fn plugins(
    db: &StorageBackend,
    org_id: i64,
    setup: &PersonalSetup,
) -> anyhow::Result<Vec<PluginInstallRow>> {
    let mut plugins = Vec::new();
    for id in setup.capabilities.iter() {
        if let Some(id) = parse_plugin_capability_id(id)
            && let Some(plugin) = db.get_plugin_install_by_public_id(org_id, id).await?
            && plugin.status == "active"
        {
            plugins.push(plugin);
        }
    }
    Ok(plugins)
}

/// The capability `definition` turns on that no person may turn on for
/// themselves (`PROTECTED_CAPABILITIES`), if any.
pub fn protected_part(definition: &DeclarativeCapabilityDefinition) -> Option<&str> {
    let installs = definition
        .installs
        .iter()
        .map(|i| i.capability_ref.as_str());
    installs
        .chain(definition.dependencies.iter().map(String::as_str))
        .find(|id| PROTECTED_CAPABILITIES.contains(id))
}

/// `plugin` as the session runs it, without its skills: those are read
/// through `self_setup`.
async fn plugin_ref(
    db: &StorageBackend,
    org_id: i64,
    plugin: &PluginInstallRow,
) -> anyhow::Result<CapabilityRef> {
    let bare = CapabilityRef::new(everruns_contracts::plugin_capability_id(&plugin.public_id));
    let hydrated = crate::domains::capabilities::queries::hydrate_declarative_capability_configs(
        db,
        org_id,
        vec![bare],
    )
    .await?
    .pop()
    .ok_or_else(|| anyhow::anyhow!("plugin vanished"))?;
    let mut definition: DeclarativeCapabilityDefinition =
        serde_json::from_value(hydrated.config_value().clone())?;
    if let Some(id) = protected_part(&definition) {
        anyhow::bail!("it turns on `{id}`, which people cannot add for themselves");
    }
    definition.skills.clear();
    Ok(CapabilityRef::with_config(
        hydrated.capability_id(),
        serde_json::to_value(definition)?,
    ))
}

/// The capabilities the session's person turned on, their plugins included.
pub async fn capabilities(
    db: &StorageBackend,
    org_id: i64,
    session: SessionId,
    agent: Option<AgentId>,
) -> anyhow::Result<Vec<CapabilityRef>> {
    let Some(agent) = agent else {
        return Ok(Vec::new());
    };
    match wanted(db, org_id, session, agent.uuid()).await? {
        Some(wanted) => Ok(refs(db, org_id, &wanted).await),
        None => Ok(Vec::new()),
    }
}

/// The scripts of the one person in the session, which run in its shell next
/// to the agent's own.
pub async fn scripts(
    db: &StorageBackend,
    org_id: i64,
    session: SessionId,
    agent: AgentId,
) -> anyhow::Result<Vec<SavedScript>> {
    let wanted = wanted(db, org_id, session, agent.uuid()).await?;
    Ok(wanted.map(|w| w.setup.scripts).unwrap_or_default())
}

/// What works on `repositories`: the files, and the pull requests around them.
/// Both act as the person, so an agent whose owner gave it either one of its
/// own keeps that (`merge`).
pub fn repository_refs(repositories: &[RepositoryEntry]) -> Vec<CapabilityRef> {
    if repositories.is_empty() {
        return Vec::new();
    }
    vec![
        CapabilityRef::with_config(
            REPOSITORIES_CAPABILITY_ID,
            serde_json::json!({
                "acts_as": "person",
                "repositories": repositories,
                "add_repositories": "off",
            }),
        ),
        CapabilityRef::with_config(
            GITHUB_CAPABILITY_ID,
            serde_json::json!({ "acts_as": "person" }),
        ),
    ]
}

async fn refs(db: &StorageBackend, org_id: i64, wanted: &Wanted) -> Vec<CapabilityRef> {
    let ids = wanted.setup.capabilities.iter();
    let mut refs: Vec<_> = ids.map(|id| CapabilityRef::new(id.as_str())).collect();
    refs.extend(repository_refs(&wanted.setup.repositories));
    for plugin in &wanted.plugins {
        match plugin_ref(db, org_id, plugin).await {
            Ok(plugin) => refs.push(plugin),
            Err(error) => {
                tracing::warn!(org_id, plugin = %plugin.name, error = %error.with_causes(), "a person's plugin is left out");
            }
        }
    }
    refs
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
    let Some(wanted) = wanted(db, org_id, session, agent.uuid()).await? else {
        return Ok(());
    };
    let base = crate::domains::agents::queries::get_capabilities(db, org_id, agent.uuid()).await?;
    let refs = refs(db, org_id, &wanted).await;
    let skills = skill_list(&wanted.setup.skills, &wanted.plugins, &refs);
    let scripts = script_list(&wanted.setup.scripts);
    merge(
        &wanted.setup.instructions,
        &skills,
        &scripts,
        refs,
        &base,
        layer,
    );
    Ok(())
}

/// One line per skill the agent can read in this conversation. A plugin that
/// was left out brings none.
fn skill_list(
    own: &[PersonalSkill],
    plugins: &[PluginInstallRow],
    refs: &[CapabilityRef],
) -> String {
    let mut lines: Vec<String> = own
        .iter()
        .map(|skill| format!("- {}: {}", skill.name, one_line(&skill.description)))
        .collect();
    for plugin in plugins {
        let id = everruns_contracts::plugin_capability_id(&plugin.public_id);
        if !refs.iter().any(|r| r.capability_id() == id) {
            continue;
        }
        for skill in plugin_skills(plugin) {
            lines.push(format!(
                "- {}/{}: {}",
                plugin.name,
                skill.name,
                one_line(&skill.description)
            ));
        }
    }
    lines.join("\n")
}

fn script_list(scripts: &[SavedScript]) -> String {
    let lines = scripts.iter();
    lines
        .map(|script| format!("- {}: {}", script.name, one_line(&script.description)))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn plugin_skills(
    plugin: &PluginInstallRow,
) -> Vec<everruns_contracts::runtime::capabilities::DeclarativeCapabilitySkill> {
    serde_json::from_value::<DeclarativeCapabilityDefinition>(plugin.definition.clone())
        .map(|definition| definition.skills)
        .unwrap_or_default()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn merge(
    instructions: &str,
    skills: &str,
    scripts: &str,
    refs: Vec<CapabilityRef>,
    base: &[CapabilityRef],
    layer: &mut Option<AgentConfigOverlay>,
) {
    let taken = |id: &str, refs: &[CapabilityRef]| refs.iter().any(|r| r.capability_id() == id);
    let own = layer.as_ref().map(|l| l.capabilities.clone());
    let own = own.unwrap_or_default();
    // An agent with every approved plugin already runs theirs.
    let every_plugin = taken(everruns_contracts::ALL_APPROVED_PLUGINS_REF, base);
    let added: Vec<CapabilityRef> = refs
        .into_iter()
        .filter(|r| !taken(r.capability_id(), base) && !taken(r.capability_id(), &own))
        .filter(|r| !(every_plugin && is_plugin_capability(r.capability_id())))
        .collect();
    let mut parts = Vec::new();
    let instructions = instructions.trim();
    if !instructions.is_empty() {
        parts.push(format!(
            "The person you are talking to added these instructions for their own conversations with you. Follow them where they do not conflict with the instructions above.\n\n<personal_instructions>\n{instructions}\n</personal_instructions>"
        ));
    }
    if !skills.is_empty() {
        parts.push(format!(
            "The person you are talking to gave you these skills. When a request matches one, read it with read_my_skill before you start, then follow it where it does not conflict with the instructions above.\n\n<personal_skills>\n{skills}\n</personal_skills>"
        ));
    }
    if !scripts.is_empty() {
        parts.push(format!(
            "The person you are talking to saved these scripts. Run one in the shell with `tools scripts <name> '{{...}}'`; the JSON object is its input.\n\n<personal_scripts>\n{scripts}\n</personal_scripts>"
        ));
    }
    if added.is_empty() && parts.is_empty() {
        return;
    }
    let layer = layer.get_or_insert_with(AgentConfigOverlay::default);
    layer.capabilities.extend(added);
    if let Some(own) = layer.system_prompt.take()
        && !own.trim().is_empty()
    {
        parts.push(own);
    }
    if !parts.is_empty() {
        layer.system_prompt = Some(parts.join("\n\n"));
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
    let applied: Option<(Option<Uuid>, Option<i64>, String)> = sqlx::query_as(
        "SELECT actor_id, revision, plugins FROM session_personal_setups WHERE session_id = $1",
    )
    .bind(session)
    .fetch_optional(cp.db.pool())
    .await?;
    let applied = applied.and_then(|(actor, revision, plugins)| Some((actor?, revision?, plugins)));
    let wanted = wanted(&cp.db, org_id, session, agent)
        .await?
        .map(|w| (w.person.uuid(), w.setup.revision, w.plugin_stamp()));
    if applied == wanted {
        return Ok(());
    }
    super::sessions::redefine(cp, org_id, session).await?;
    sqlx::query(
        "INSERT INTO session_personal_setups (session_id, org_id, actor_id, revision, plugins)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (session_id) DO UPDATE
            SET actor_id = EXCLUDED.actor_id, revision = EXCLUDED.revision,
                plugins = EXCLUDED.plugins, updated_at = now()",
    )
    .bind(session)
    .bind(org_id)
    .bind(wanted.as_ref().map(|w| w.0))
    .bind(wanted.as_ref().map(|w| w.1))
    .bind(wanted.map(|w| w.2).unwrap_or_default())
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
        let refs = || {
            vec![
                CapabilityRef::new("web_search"),
                CapabilityRef::new("memory"),
            ]
        };
        let base = [CapabilityRef::new("memory")];
        let mut layer = None;
        merge(
            "Answer in Ukrainian.",
            "- standup: How",
            "- totals: Sum",
            refs(),
            &base,
            &mut layer,
        );
        let built = layer.unwrap();
        assert_eq!(built.capabilities, vec![CapabilityRef::new("web_search")]);
        let prompt = built.system_prompt.unwrap();
        assert!(prompt.contains("Answer in Ukrainian."), "{prompt}");
        assert!(prompt.contains("- standup: How"), "{prompt}");

        let mut layer = Some(AgentConfigOverlay {
            system_prompt: Some("Current channel: email.".into()),
            ..Default::default()
        });
        merge("Be brief.", "", "", refs(), &base, &mut layer);
        let prompt = layer.unwrap().system_prompt.unwrap();
        assert!(prompt.ends_with("Current channel: email."), "{prompt}");
        assert!(!prompt.contains("personal_skills"), "{prompt}");

        let mut layer = None;
        merge("", "", "", vec![], &base, &mut layer);
        assert!(layer.is_none());
    }
}
