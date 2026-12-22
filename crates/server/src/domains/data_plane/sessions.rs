//! A v2 org's sessions (data plane v2, step 8): the control plane keeps
//! the session's record and the data plane runs it.
//!
//! Decisions:
//! - `POST /v1/platform/sessions` stays the control plane's: it writes the record
//!   (owner, title, tags, budgets) as for any org, then creates the session
//!   on the org's data plane under the same id, so the record and the
//!   running session are one session and the edge finds it by id.
//! - The session runs its agent's Engine key at the current revision. The
//!   key's revision is put in the org's config and delivered before the
//!   create, so the data plane never misses the agent it is asked to run.
//! - A create the data plane refuses fails the request: a record with no
//!   running session would take messages nothing answers. The data plane's
//!   create is idempotent, so a retry is safe.
//! - A session created with its own settings (a prompt, client tools, MCP
//!   servers, network access, iteration controls, capabilities) runs its
//!   own declaration: the agent's layers with the session's settings
//!   folded on top (`agent_definitions::PlatformLayers::session`), sent
//!   with the create rather than published as config, so an org's config
//!   does not grow with its sessions and every node does not hold every
//!   session's agent. A v2 session keeps the definition it was created
//!   with, as every v2 session does (parity gap 4), except its model: a
//!   model changed on the session afterwards (`PATCH /v1/sessions/{id}`)
//!   is sent to its shard as the `model` command ([`model_changed`]),
//!   which selects it live, as v1 reads the session's model every turn. Its credentials are
//!   bound under the session's own key (`{agent key}:{session}`), never
//!   shared with the agent's.
//! - Its own starter files are taken (step 11.1): the data plane writes
//!   them into the session's workspace with the create, only where absent,
//!   so a retried create never puts back a file the agent changed.
//! - Its pinned managed sandbox goes with the create (step 11.3,
//!   `sandboxes.rs`), so the record is pinned before the create.

use everruns_contracts::session_commands;
use everruns_contracts::typed_id::{AgentId, HarnessId, MessageId, SessionId};

use crate::domains::common::CommandError;
use everruns_core::session_file::InitialFile;

use super::{ControlPlane, agent_published, for_org, org_public, outbox};
use crate::domains::agent_definitions::key_for;
use crate::storage::DpSessionSummary;
use everruns_contracts::runtime::config_layer::AgentConfigOverlay;

/// The summary version of a session being created on its data plane
/// ([`created`]): below the create's own (0) and every feed summary's.
const CREATING_VERSION: i64 = -1;

/// Tries at the data plane before the create fails.
const TRIES: u32 = 3;

/// Whether `org_id` runs on a data plane.
pub async fn on_data_plane(cp: &ControlPlane, org_id: i64) -> anyhow::Result<bool> {
    Ok(cp.db.dp_org(org_id).await?.is_some())
}

/// Whether `agent` runs on a customer-hosted worker (a pull worker or an
/// HTTPS endpoint, `custom_workers`). Decision (2026-12-09): its sessions
/// stay on the control plane in every org. The control plane owns their
/// intake, leases and events (`knowledge/operations/custom-workers.md`) and
/// the customer's code runs the turn; on a data plane nothing would hand
/// it the turn, and the worker would wait for sessions that never come.
pub async fn runs_on_custom_worker(
    db: &crate::storage::StorageBackend,
    agent: Option<AgentId>,
) -> anyhow::Result<bool> {
    let Some(agent) = agent else {
        return Ok(false);
    };
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM custom_workers WHERE agent_id = $1 AND enabled)",
    )
    .bind(agent.uuid())
    .fetch_one(db.database().tx_pool())
    .await?)
}

/// A session's own settings as a layer over its agent, or `None` when it
/// has none. `capabilities` are the ones its creator named, not the
/// resolved set the record stores; starter files go with the create
/// separately ([`created`]).
pub fn session_layer(
    request: &crate::domains::sessions::types::CreateSessionRequest,
) -> Option<AgentConfigOverlay> {
    let layer = AgentConfigOverlay {
        system_prompt: request
            .system_prompt
            .clone()
            .filter(|prompt| !prompt.trim().is_empty()),
        // Rooms require explicit sends, including when their sessions run on v2.
        communication: request
            .hints
            .as_ref()
            .and_then(|hints| {
                hints.get(everruns_contracts::runtime::config_layer::COMMUNICATION_HINT)
            })
            .and_then(|value| serde_json::from_value(value.clone()).ok()),
        capabilities: request.capabilities.clone(),
        tools: request.tools.clone(),
        mcp_servers: request.mcp_servers.clone(),
        network_access: request.network_access.clone(),
        max_iterations: request.max_iterations,
        parallel_tool_calls: request.parallel_tool_calls,
        // A model the session chose itself (v2 parity S1: it ran its
        // agent's model instead).
        default_model_id: request.model_id,
        ..AgentConfigOverlay::default()
    };
    let empty = layer.system_prompt.is_none()
        && layer.capabilities.is_empty()
        && layer.tools.is_empty()
        && layer.mcp_servers.is_empty()
        && layer.network_access.is_none()
        && layer.max_iterations.is_none()
        && layer.parallel_tool_calls.is_none()
        && layer.communication.is_none()
        && layer.default_model_id.is_none();
    (!empty).then_some(layer)
}

/// The session's own declaration: its agent's layers with `layer` on top,
/// its MCP servers bound under the session's own key.
async fn session_definition(
    cp: &ControlPlane,
    org_id: i64,
    agent_key: &str,
    session: SessionId,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
    layer: AgentConfigOverlay,
) -> anyhow::Result<serde_json::Value> {
    // The session's own model is a stored id: it picks the declaration's
    // model by name here and goes no further (compile never writes it).
    let mut layers = crate::domains::agent_definitions::resolve_with_model(
        &cp.db,
        org_id,
        harness_id,
        agent_id,
        layer.default_model_id,
    )
    .await?;
    layers.session = Some(layer);
    let declaration = crate::domains::agent_definitions::compile(&layers)?;
    let mut package = declaration.agent;
    let binding_key = format!("{agent_key}:{session}");
    super::mcp::prepare_layers(cp, org_id, &binding_key, &layers, &mut package).await?;
    super::sandboxes::strip(&mut package);
    crate::injected::attach_for_data_plane(cp, org_id, &mut package).await?;
    Ok(package)
}

/// What `session` runs, as its agent's key and, when it has settings of
/// its own (`layer`), its own declaration; the agent's current revision is
/// published first. Shared by a create and a redefinition ([`redefine`]),
/// so both send the same thing.
async fn declaration(
    cp: &ControlPlane,
    org_id: i64,
    session: SessionId,
    record: Option<&crate::storage::SessionRow>,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
    mut layer: Option<AgentConfigOverlay>,
) -> anyhow::Result<(String, Option<serde_json::Value>)> {
    // Only the persisted, server-owned source can attach email tools. A
    // caller-supplied capability still goes through normal write validation.
    // Attach after that validation, before the controller replaces the ref
    // with its own trusted MCP definition and session-token audience.
    if record.is_some_and(|row| row.source == "email") {
        layer
            .get_or_insert_with(AgentConfigOverlay::default)
            .capabilities
            .push(everruns_contracts::CapabilityRef::new("injected:email"));
    }
    let (key, revision) = key_for(&cp.db, org_id, harness_id, agent_id).await?;
    agent_published(cp, &key, org_id, &revision).await?;
    let definition = match layer {
        Some(layer) => {
            Some(session_definition(cp, org_id, &key, session, harness_id, agent_id, layer).await?)
        }
        None => None,
    };
    Ok((key, definition))
}

/// `org_id`'s config delivered to its data plane: a no-op when the
/// dispatcher already did, so the data plane holds the agent revision a
/// session is about to run.
async fn delivered(cp: &ControlPlane, org_id: i64) -> anyhow::Result<()> {
    let org = cp
        .db
        .dp_org(org_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("org {org_id} left its data plane"))?;
    if org.delivered_version < org.version || !org.enabled {
        let epoch = cp.db.dp_epoch().await?;
        outbox::deliver(cp, &org, epoch).await?;
    }
    Ok(())
}

/// Send `session` what it runs now, after its agent, a harness or an org
/// default was edited: v1 read its agent afresh every turn, so a v2
/// session runs the edit from its next turn (the data plane's `definition`
/// command; a turn under way finishes on what it started with). Its own
/// settings are read back from its record, as a move reads them. Whether
/// its next turn runs something new; a session not on a data plane, or
/// gone, is left alone, except that its sandbox still follows its agent.
pub async fn redefine(cp: &ControlPlane, org_id: i64, session: SessionId) -> anyhow::Result<bool> {
    let Some(row) = cp.db.get_session(org_id, session).await? else {
        return Ok(false);
    };
    // Its sandbox follows the agent's too, unless the session chose its own.
    // Decision (2026-12-18): before the plane check. The pin is the control
    // plane's record, and the plane check reads the feed's session summary:
    // with the feed stalled after the agentd switch, `follow-agents` moved
    // Housekeeping's sessions onto the worker harness but skipped their
    // sandbox, so the main session kept its Daytona box.
    if let Err(error) = super::follow::follow_sandbox(cp, org_id, &row).await {
        tracing::warn!(org_id, %session, %error, "session did not follow its agent's sandbox");
    }
    let Some(plane) = super::session_plane::SessionPlane::with(cp, org_id, session).await? else {
        return Ok(false);
    };
    let harness_id = match row.harness_id {
        Some(harness_id) => harness_id,
        None => crate::setup::org_init::base_harness_id(&cp.db, org_id).await?,
    };
    let layer = super::moves::layer(&row);
    let (key, definition) = declaration(
        cp,
        org_id,
        session,
        Some(&row),
        harness_id,
        row.agent_id,
        layer,
    )
    .await?;
    let sandbox = super::sandboxes::pinned(cp, org_id, session).await?;
    delivered(cp, org_id).await?;
    let mut body = serde_json::json!({ "agent_id": key });
    if let Some(definition) = definition {
        body["agent"] = definition;
    }
    if let Some(sandbox) = sandbox {
        body["sandbox"] = sandbox;
    }
    let reply = plane.command(&session_commands::DEFINITION, &body).await?;
    Ok(reply["next_turn"].as_bool().unwrap_or(false))
}

/// [`redefine`] every session of `org_id` running agent key `agent_key`, a
/// few at a time; how many run something new from their next turn. One
/// that fails is logged and keeps what it runs until the next edit.
///
/// Boxed: publishing an agent starts this, and a redefinition publishes
/// the agent it reads, so an unboxed future would contain itself.
pub fn redefine_agent_sessions(
    cp: ControlPlane,
    org_id: i64,
    agent_key: String,
) -> futures::future::BoxFuture<'static, anyhow::Result<usize>> {
    use futures::StreamExt as _;
    Box::pin(async move {
        let cp = &cp;
        let sessions = cp.db.dp_agent_sessions(org_id, &agent_key).await?;
        let changed = futures::stream::iter(sessions)
            .map(|session| async move {
                let Ok(id) = session.parse::<SessionId>() else {
                    return false;
                };
                match redefine(cp, org_id, id).await {
                    Ok(changed) => changed,
                    Err(error) => {
                        tracing::warn!(org_id, %session, %error, "an edited agent did not reach a v2 session");
                        false
                    }
                }
            })
            .buffer_unordered(8)
            .filter(|changed| std::future::ready(*changed))
            .count()
            .await;
        Ok(changed)
    })
}

/// Create the record `session`'s running session on `org_id`'s data plane.
/// A v1 org is left alone.
pub async fn created(
    cp: &ControlPlane,
    org_id: i64,
    session: SessionId,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
    initial_files: &[InitialFile],
    layer: Option<AgentConfigOverlay>,
) -> anyhow::Result<()> {
    if !on_data_plane(cp, org_id).await? {
        return Ok(());
    }
    // Decision (2026-12-05): the session is marked as the data plane's
    // before the data plane is asked to create it. Its record is already
    // visible, and a create takes about half a second, so a concurrent
    // caller that finds it (four GitHub deliveries of one trigger in 0.4 s,
    // prod 2026-12-05 02:22Z) saw no mark, sent its message to the
    // platform's workers, and the same work ran on v1 and v2. With the mark
    // first, that message goes to the data plane, which waits out the
    // create ([`SESSION_CREATING_RETRIES_MS`](super::SESSION_CREATING_RETRIES_MS)).
    // The mark's version is below the create's (0), so the summary below
    // replaces it.
    let now = chrono::Utc::now();
    let planned = cp
        .db
        .dp_org(org_id)
        .await?
        .map(|row| row.data_plane_id)
        .unwrap_or_default();
    cp.db
        .dp_upsert_session_summary(DpSessionSummary {
            session_id: &session.to_string(),
            org_id,
            data_plane_id: &planned,
            agent_id: "",
            session_version: CREATING_VERSION,
            title: "",
            status: "creating",
            turns: 0,
            cost_micros: 0,
            created_at: now,
            last_activity_at: now,
        })
        .await?;
    let created = create_on_plane(
        cp,
        org_id,
        session,
        harness_id,
        agent_id,
        Joining {
            initial_files,
            layer,
            importing: false,
            check: false,
        },
    )
    .await;
    let (key, data_plane) = match created {
        Ok(created) => created,
        Err(error) => {
            // The caller removes the record; the mark says why it is gone.
            cp.db
                .dp_mark_session_not_created(&session.to_string())
                .await?;
            return Err(error);
        }
    };
    // Marks the session as the data plane's: its messages go there, never
    // to the platform's workers. The feed's summaries (version 1 and up)
    // update it.
    let now = chrono::Utc::now();
    cp.db
        .dp_upsert_session_summary(DpSessionSummary {
            session_id: &session.to_string(),
            org_id,
            data_plane_id: &data_plane,
            agent_id: &key,
            session_version: 0,
            title: "",
            status: "started",
            turns: 0,
            cost_micros: 0,
            created_at: now,
            last_activity_at: now,
        })
        .await?;
    Ok(())
}

/// What a session starts with on its data plane, beyond its agent.
pub(crate) struct Joining<'a> {
    /// Its own starter files.
    pub initial_files: &'a [InitialFile],
    /// Its own settings, as a layer over its agent.
    pub layer: Option<AgentConfigOverlay>,
    /// A moved v1 session: closed to messages until the move activates it
    /// (`moves.rs`).
    pub importing: bool,
    /// Only ask whether the data plane would take the create: everything
    /// before it runs as for the create (the agent's revision published, the
    /// sandbox key sealed, as the org's next session would), and the session
    /// itself is neither created nor marked (`moves::check_session`).
    pub check: bool,
}

/// Create `session` on `org_id`'s data plane, its agent delivered first
/// (retry-safe: the same id is the same session); its agent's key and the
/// data plane's id. Whether its messages go there is the caller's
/// ([`created`], `moves.rs`).
pub(crate) async fn create_on_plane(
    cp: &ControlPlane,
    org_id: i64,
    session: SessionId,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
    joining: Joining<'_>,
) -> anyhow::Result<(String, String)> {
    let Joining {
        initial_files,
        layer,
        importing,
        check,
    } = joining;
    let record = cp.db.get_session(org_id, session).await?;
    let (key, definition) = declaration(
        cp,
        org_id,
        session,
        record.as_ref(),
        harness_id,
        agent_id,
        layer,
    )
    .await?;
    // Sealed before the config is delivered below, so the data plane holds
    // the sandbox's key when the session first calls it.
    let sandbox = super::sandboxes::pinned(cp, org_id, session).await?;
    let memory = super::memory::mounts(cp, session).await?;
    let owner = record.and_then(|row| row.resolved_owner_user_id);
    let plane = for_org(cp, org_id).await?;
    let public = org_public(org_id);
    let mut last = None;
    for attempt in 0..TRIES {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(200 * u64::from(attempt))).await;
        }
        if let Err(error) = delivered(cp, org_id).await {
            last = Some(error);
            continue;
        }
        let new = super::NewSession {
            id: session,
            agent_key: &key,
            definition: definition.as_ref(),
            initial_files,
            sandbox: sandbox.as_ref(),
            memory: &memory,
            importing,
            owner,
        };
        if check {
            // A refusal is the answer, not a reason to ask again.
            plane.check_session(&public, &new).await?;
            let data_plane = plane.id().unwrap_or_default().to_owned();
            return Ok((key, data_plane));
        }
        match plane.create_session(&public, &new).await {
            Ok(()) => {
                let data_plane = plane.id().unwrap_or_default().to_owned();
                return Ok((key, data_plane));
            }
            Err(error) => last = Some(error),
        }
    }
    Err(last
        .unwrap_or_else(|| anyhow::anyhow!("no attempt made"))
        .context("the data plane did not create the session"))
}

/// Whether `session` of `org_id` runs on a data plane (created there by
/// [`created`]). Decision: a message send is a hot path, so whether the
/// org has a data plane at all is cached for a few seconds; only a v2
/// org's sends pay for the session lookup. An org leaving its data plane
/// keeps its sessions there, which the session lookup still answers.
pub async fn runs_on_data_plane(
    cp: &ControlPlane,
    org_id: i64,
    session: SessionId,
) -> anyhow::Result<bool> {
    static ORGS: std::sync::OnceLock<moka::future::Cache<i64, bool>> = std::sync::OnceLock::new();
    let orgs = ORGS.get_or_init(|| {
        moka::future::Cache::builder()
            .max_capacity(100_000)
            .time_to_live(std::time::Duration::from_secs(5))
            .build()
    });
    let v2 = match orgs.get(&org_id).await {
        Some(v2) => v2,
        None => {
            let v2 = cp.db.dp_org_ever(org_id).await?;
            orgs.insert(org_id, v2).await;
            v2
        }
    };
    if !v2 {
        return Ok(false);
    }
    cp.db.dp_session_on_data_plane(&session.to_string()).await
}

/// A person changed `session`'s model (`model_id`, `None` for its agent's
/// own again) after it started. On a data plane, the shard selects the
/// binding the control plane resolves for it, as the create does
/// ([`session_definition`]), before the record changes: a model the
/// session cannot reach is refused and the record keeps the old one.
/// A session not on a data plane, or with no model to resolve, is left
/// alone; v1 reads the record every turn.
pub async fn model_changed(
    cp: &ControlPlane,
    org_id: i64,
    session: SessionId,
    harness_id: HarnessId,
    agent_id: Option<AgentId>,
    model_id: Option<everruns_contracts::typed_id::ModelId>,
) -> anyhow::Result<()> {
    let Some(plane) = super::session_plane::SessionPlane::with(cp, org_id, session).await? else {
        return Ok(());
    };
    let layers = crate::domains::agent_definitions::resolve_with_model(
        &cp.db, org_id, harness_id, agent_id, model_id,
    )
    .await?;
    let Some(model) = layers.model else {
        return Ok(());
    };
    plane
        .command(
            &session_commands::MODEL,
            &serde_json::json!({ "model": model }),
        )
        .await?;
    Ok(())
}

/// An agent trigger's run, when its session may be on a data plane.
pub struct TriggerRun<'a> {
    pub org_id: i64,
    pub session: SessionId,
    /// Identifies the dispatch: a retry with the same key admits once.
    pub key: Option<String>,
    pub text: &'a str,
    pub origin: &'a everruns_core::message::MessageOrigin,
    /// The saved script the run runs instead of the model (Shell Code Mode
    /// D9), carried as the message's reserved script-run metadata; the
    /// shard's turn runs it as a worker's does.
    pub script: Option<&'a everruns_contracts::runtime::saved_scripts::ScriptRun>,
}

/// A session schedule's fire into `session`, when its org's data plane runs
/// it; `false` for a session the platform's workers run, which the
/// scheduler starts itself.
///
/// Decision (2026-12-05): a v1 session moved to a data plane keeps its
/// schedules in the control plane's table, and the control plane's
/// scheduler kept emitting their fires into v1 (prod: a moved Slack
/// session's 07:00 schedule ran on the platform's workers every day after
/// its move). The fire now goes to the data plane as the session's message,
/// under the id the scheduler recorded for it, so metering and the
/// schedule's budget still find it.
pub async fn scheduled_fire(
    cp: &ControlPlane,
    org_id: i64,
    session: SessionId,
    message: MessageId,
    text: &str,
    origin: &everruns_core::message::MessageOrigin,
    metadata: serde_json::Value,
) -> anyhow::Result<bool> {
    if !runs_on_data_plane(cp, org_id, session).await? {
        return Ok(false);
    }
    let body = serde_json::json!({
        "id": message, "text": text, "origin": origin, "metadata": metadata,
    });
    for_org(cp, org_id)
        .await?
        .session_command(
            &org_public(org_id),
            session,
            &session_commands::MESSAGES,
            &body,
        )
        .await
        .map_err(|error| error.context("the data plane did not take the scheduled message"))?;
    Ok(true)
}

impl TriggerRun<'_> {
    /// Admit the run into its session on the org's data plane (step 11.4);
    /// `false` for a session the platform's workers run, which takes the
    /// message the ordinary way.
    pub async fn admit(&self, cp: &ControlPlane) -> Result<bool, CommandError> {
        Ok(self.admit_message(cp).await?.is_some())
    }

    /// The admitted input's identity, for causal links in trigger history.
    pub async fn admit_message(
        &self,
        cp: &ControlPlane,
    ) -> Result<Option<MessageId>, CommandError> {
        if !runs_on_data_plane(cp, self.org_id, self.session).await? {
            return Ok(None);
        }
        let message = match &self.key {
            Some(key) => MessageId::from_uuid(uuid::Uuid::new_v5(
                &uuid::Uuid::NAMESPACE_OID,
                format!("agent_trigger:{key}").as_bytes(),
            )),
            None => MessageId::new(),
        };
        let mut body =
            serde_json::json!({ "id": message, "text": self.text, "origin": self.origin });
        if let Some(run) = self.script {
            body["metadata"] = serde_json::json!({
                everruns_contracts::runtime::saved_scripts::SCRIPT_RUN_METADATA_KEY:
                    serde_json::to_value(run).map_err(anyhow::Error::from)?,
            });
        }
        for_org(cp, self.org_id)
            .await?
            .session_command(
                &org_public(self.org_id),
                self.session,
                &session_commands::MESSAGES,
                &body,
            )
            .await
            .map_err(|error| error.context("the data plane did not take the message"))?;
        Ok(Some(message))
    }
}
