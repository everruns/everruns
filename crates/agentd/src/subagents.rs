//! Agents using agents on the data plane (data plane v2, step 11.4): a
//! session's subagents run as sessions of their own, placed by the gateway
//! on whichever shard takes them, and its tasks live in its own shard state
//! (`tasks.rs`).
//!
//! Decisions:
//! - A child of the parent's own agent runs that agent's current revision
//!   (the key the control plane created the parent with,
//!   `Platform::agent_ref`), never the parent's own definition, which may
//!   carry the parent session's own settings (parity gap 4); it keeps the
//!   parent's pinned sandbox. A parent with no such key (a session made
//!   without a control plane) gives its children its own definition.
//! - Another agent is found in the org's catalog (parity gap 9): the
//!   control plane pushes one card per agent, naming it by the platform's
//!   ids, which coordination, handoff and teams carry in their
//!   configuration. The child runs that agent on its own harness. The
//!   catalog is the org's; a tool's own allow list (coordination's workers,
//!   handoff targets) still bounds which agents it starts.
//! - Reads of the parent's own agent and harness name them by the Engine's
//!   session-local ids, and answer from the parent's card.
//! - Billed to the parent's org.
//! - A child of an org's session is reported on the feed
//!   (`Record::Subagent`); the control plane gives it a session record under
//!   the child's id, owned as its parent is. The shard never waits for it.
//! - A detached child records its lineage only (`forked_from_session_id`
//!   with a fresh seed), and is reported as a peer (`SubagentOrigin::
//!   detached`): the control plane records it with no parent, its budget
//!   root the spawner's. It does not reach its spawner's tasks. Its spawn is
//!   authorized first by the control plane, for the turn's person
//!   ([`ShardSessionCreation`]). Seeded children (a fork, a workspace copy)
//!   and blueprints are not on the data plane yet.
//! - The store reaches only sessions this parent created: the children this
//!   activation made, and any child a task of the parent links to (which
//!   outlives the activation). Anything else reads as missing.
//! - The child is created and driven through the gateway's own calls, from
//!   a node (its gateway) or an executor (one it keeps), so a child on
//!   another shard is the same as one on this shard.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use everruns_capabilities::{
    PlatformCreateSessionRequest, PlatformHostBackendsExt, PlatformMessage, PlatformStore,
};
use everruns_contracts::dataplane::SubagentOrigin;
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::typed_id::{
    AgentId, HarnessId, MessageId, SessionId, SessionParticipantId,
};
use everruns_core::events::Event;
use everruns_core::host::{HostBackends, SessionBuilder};
use everruns_core::session::ExecutionSession;
use everruns_core::{AgentDefinition, HarnessDefinition};

use everruns_contracts::runtime::saved_scripts::SavedScripts;

use crate::api::{Lookup, SessionView};
use crate::gateway::Gateway;
use crate::hosting::Port;
use crate::tasks::ShardTasks;

/// How long a child's turn may run before `wait_for_idle` gives up on its
/// own (the tool passes its own limit too).
const LONGEST_WAIT: Duration = Duration::from_secs(30 * 60);

/// Give `session`'s activation its task registry and, when the gateway is
/// reachable, the platform store its subagents run through.
pub(crate) async fn attach(session: SessionId, backends: HostBackends, port: Port) -> HostBackends {
    // A child reaches its parent's tasks (a thread's assignment) wherever
    // the parent runs.
    // A detached peer has no parent: its spawner is lineage only.
    let parent = port
        .read(session, |s| {
            s.platform
                .origin
                .as_ref()
                .filter(|origin| !origin.detached)
                .and_then(|origin| origin.parent_session_id.parse().ok())
        })
        .await
        .ok()
        .flatten();
    let reach = crate::tasks::Reach::default();
    let backends = backends.with_session_task_registry(Arc::new(
        ShardTasks::new(port.clone())
            .with_parent(parent)
            .with_reach(reach.clone()),
    ));
    let Some(gateway) = port.gateway() else {
        return backends;
    };
    let lookups = crate::lookups::org_lookups(port.material(), session);
    // The control plane's commands server: its linked control plane's
    // well-known address, else the one the create sent.
    let linked = port
        .material()
        .and_then(std::sync::Weak::upgrade)
        .and_then(|m| {
            m.controller_url(
                session,
                everruns_contracts::runtime::capabilities::injected::PLATFORM_COMMANDS,
            )
        });
    let commands = port
        .read(session, |s| {
            s.platform
                .servers
                .get(everruns_contracts::runtime::capabilities::injected::PLATFORM_COMMANDS)
                .cloned()
        })
        .await
        .ok()
        .flatten();
    let commands = linked.or(commands);
    let calls = commands.as_ref().map(|url| {
        crate::platform_calls::PlatformCalls::new(crate::mcp::ControllerServer::for_session(
            port.material(),
            session,
            everruns_contracts::runtime::capabilities::injected::PLATFORM_COMMANDS,
            url,
        ))
    });
    // The shell's saved scripts (`saved_scripts.rs`). A save is allowed here
    // and decided by the control plane, which reads the agent's shell
    // settings and the turn's person.
    let scripts = commands
        .zip(port.material().cloned())
        .map(|(url, material)| SavedScripts {
            store: Arc::new(crate::saved_scripts::ShardSavedScripts::new(
                material, session, url,
            )),
            can_save: true,
        });
    let bind = calls.is_some();
    // Detached peers: authorized by the control plane, for the turn's
    // person. Without its commands server (a standalone shard) there is no
    // one to authorize them, and the spawn is refused, as before.
    let authority = calls
        .as_ref()
        .map(|calls| Arc::new(ShardSessionCreation::new(session, calls.clone(), reach)));
    let store: Arc<dyn PlatformStore> = Arc::new(ShardPlatformStore {
        parent: session,
        port,
        gateway,
        children: Default::default(),
        calls,
        lookups,
    });
    let mut backends = backends.with_platform_store_factory({
        let store = store.clone();
        Arc::new(move |_org, _session| store.clone())
    });
    if let Some(authority) = authority {
        backends.extensions.authorities.session_creation = Some(authority);
    }
    // The platform tools' calls run as the person of each turn's input
    // message (`platform_calls.rs`): bind the store to it.
    if bind {
        let binding = Arc::new(crate::platform_calls::binding(store, scripts.clone()));
        let inner = backends.tool_context_extensions_factory.take();
        backends.tool_context_extensions_factory = Some(Arc::new(move |org, session| {
            let mut extensions = inner
                .as_ref()
                .map(|factory| factory(org, session))
                .unwrap_or_default();
            extensions.insert(binding.clone());
            if let Some(scripts) = &scripts {
                extensions.insert(Arc::new(scripts.clone()));
            }
            extensions
        }));
    }
    backends
}

fn api(error: (axum::http::StatusCode, String)) -> AgentLoopError {
    AgentLoopError::store(format!("gateway: {} {}", error.0, error.1))
}

fn unsupported(op: &str) -> AgentLoopError {
    AgentLoopError::tool(format!(
        "'{op}' is not available to agents on the data plane"
    ))
}

/// The platform store of one parent session on a shard.
struct ShardPlatformStore {
    parent: SessionId,
    port: Port,
    gateway: Arc<Gateway>,
    /// Children made by this activation, shared with its bound copies.
    children: Arc<parking_lot::Mutex<HashMap<SessionId, ExecutionSession>>>,
    /// The platform tools' calls, when the control plane serves them.
    calls: Option<crate::platform_calls::PlatformCalls>,
    /// The org's pushed settings, for a child's helper model.
    lookups: Option<crate::lookups::OrgLookups>,
}

impl ShardPlatformStore {
    /// Whether `child` is one of the parent's: made here, or linked from
    /// one of its tasks.
    async fn owns(&self, child: SessionId) -> Result<bool> {
        if self.children.lock().contains_key(&child) {
            return Ok(true);
        }
        let wanted = child.to_string();
        self.port
            .read(self.parent, move |s| {
                s.platform
                    .tasks
                    .values()
                    .any(|task| task["links"]["child_session_id"] == wanted.as_str())
            })
            .await
    }

    async fn own(&self, child: SessionId) -> Result<()> {
        if self.owns(child).await? {
            Ok(())
        } else {
            Err(AgentLoopError::session_not_found(child))
        }
    }

    async fn view(&self, session: SessionId) -> Result<SessionView> {
        let gateway = self.gateway.clone();
        self.gateway
            .with_shard(session, move |shard| {
                let gateway = gateway.clone();
                async move {
                    gateway
                        .call::<Lookup<SessionView>>(
                            shard,
                            &format!("/shard/sessions/{session}"),
                            None,
                        )
                        .await
                }
            })
            .await
            .map_err(api)
    }
}

/// What a parent's children and reads need from it.
struct Parent {
    definition: Arc<serde_json::Value>,
    /// Its org, when the control plane created it.
    org: Option<String>,
    agent_ref: Option<String>,
    /// The Engine's session-local ids of its agent and harness.
    agent: Option<AgentId>,
    harness: Option<HarnessId>,
    /// Its Memory mounts and servers, which its children inherit.
    memory: Vec<String>,
    servers: crate::platform::Servers,
    /// The person who owns it, whom its children belong to.
    owner: Option<String>,
}

fn decode<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T> {
    serde_json::from_value(value).map_err(|error| AgentLoopError::store(error.to_string()))
}

impl ShardPlatformStore {
    async fn parent(&self) -> Result<Parent> {
        let (definition, org, agent_ref, record, memory, servers, owner) = self
            .port
            .read(self.parent, |s| {
                (
                    s.definition.clone(),
                    s.tenant.clone(),
                    s.platform.agent_ref.clone(),
                    s.authority.execution.clone(),
                    s.platform.memory.clone(),
                    s.platform.servers.clone(),
                    s.platform.owner.clone(),
                )
            })
            .await?;
        let record = record.and_then(|r| serde_json::from_value::<ExecutionSession>(r).ok());
        Ok(Parent {
            definition,
            org,
            agent_ref,
            agent: record.as_ref().and_then(|r| r.agent_id),
            harness: record.map(|r| r.harness_id),
            memory,
            servers,
            owner,
        })
    }

    /// The org's agent the platform names `id`, from its catalog.
    async fn catalog(
        &self,
        parent: &Parent,
        id: AgentId,
    ) -> Result<Option<crate::dp::AgentDefinition>> {
        match &parent.org {
            Some(org) => self
                .gateway
                .catalog_agent(org, &id.to_string())
                .await
                .map_err(api),
            None => Ok(None),
        }
    }

    /// The parent's own agent at its current revision, when the control
    /// plane created the parent.
    async fn parent_revision(&self, parent: &Parent) -> Result<Option<crate::dp::AgentDefinition>> {
        let (Some(org), Some(agent_ref)) = (&parent.org, &parent.agent_ref) else {
            return Ok(None);
        };
        self.gateway
            .agent_revision(org, agent_ref)
            .await
            .map(Some)
            .map_err(api)
    }

    async fn parent_card(&self, parent: &Parent) -> Result<Option<crate::dp::AgentCard>> {
        Ok(self
            .parent_revision(parent)
            .await?
            .and_then(|revision| revision.card))
    }

    /// The `model` a child's definition takes for its helper key: the
    /// parent's own for `same` (the session's model rides in its
    /// definition), else what the key resolves to in the org's helper
    /// catalog, pushed with its config (`dataplane::HELPER_MODEL_SETTING`),
    /// with the control plane's own resolver. `None` keeps the child's
    /// agent model, also on a shard with no catalog (standalone).
    async fn helper_model(
        &self,
        parent: &Parent,
        helper: &everruns_core::helper_models::SpawnHelperModel,
    ) -> Result<Option<serde_json::Value>> {
        use everruns_contracts::runtime::helper_models::{HelperCatalog, resolve_helper_binding};
        use everruns_core::helper_models::HelperModelTarget;
        if helper.target == HelperModelTarget::Same {
            return Ok(parent.definition.get("model").cloned());
        }
        let Some(lookups) = &self.lookups else {
            return Ok(None);
        };
        let Some(catalog) = lookups
            .setting::<HelperCatalog>(everruns_contracts::dataplane::HELPER_MODEL_SETTING)
            .await
        else {
            tracing::warn!("no helper model catalog yet; keeping the agent model");
            return Ok(None);
        };
        let preset = self
            .parent_card(parent)
            .await?
            .and_then(|card| card.model_preset);
        // The provider the parent runs on, for `other_provider`.
        let provider = parent.definition["model"]["provider"].as_str();
        let provider_type = catalog
            .models
            .iter()
            .find(|model| Some(model.provider.as_str()) == provider)
            .map(|model| model.provider_type.clone());
        resolve_helper_binding(
            &catalog,
            &helper.target,
            preset.as_deref(),
            provider_type.as_deref(),
        )
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| AgentLoopError::config(format!("Invalid helper model binding: {error}")))
    }

    /// The sandbox a child of another agent gets: the control plane records
    /// the child now and answers the sandbox it pinned for it, its key
    /// sealed for the org, as a v1 subagent's create pins one. Without it
    /// the child's repository and shell tools have no sandbox (2026-12-03:
    /// every Developer run housekeeping started on v2). `None`: its agent
    /// has no managed sandbox, or there is no control plane (standalone).
    /// A child of the parent's own agent keeps the parent's entry
    /// ([`Self::parent_agent`]).
    async fn child_sandbox(
        &self,
        child: SessionId,
        request: ChildRequest<'_>,
    ) -> Result<Option<serde_json::Value>> {
        let Some(calls) = &self.calls else {
            return Ok(None);
        };
        let arguments = serde_json::json!({
            "child_id": child.to_string(),
            "agent_id": request.agent_id,
            "harness_id": request.harness_id,
            "title": request.title,
            "locale": request.locale,
            "detached": request.detached,
        });
        let Some(answer) = calls.session_operation("subagent_sandbox", arguments).await else {
            return Ok(None);
        };
        let text = answer.map_err(|error| {
            AgentLoopError::tool(format!(
                "The subagent's sandbox could not be prepared: {error}"
            ))
        })?;
        let answer: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| AgentLoopError::store("the subagent sandbox answer did not parse"))?;
        Ok(answer
            .get("sandbox")
            .filter(|entry| crate::sandbox::capability_entry(entry).is_some())
            .cloned())
    }

    /// What a child of the parent's own agent runs, and its agent key.
    async fn parent_agent(&self, parent: &Parent) -> Result<(serde_json::Value, Option<String>)> {
        let Some(revision) = self.parent_revision(parent).await? else {
            return Ok(((*parent.definition).clone(), None));
        };
        let mut package = revision.package;
        let sandbox = parent.definition["capabilities"]
            .as_array()
            .and_then(|capabilities| {
                capabilities
                    .iter()
                    .find(|c| crate::sandbox::capability_entry(c).is_some())
            })
            .cloned();
        if let Some(entry) = sandbox {
            crate::gateway_dp::with_capability(&mut package, entry);
        }
        Ok((package, Some(revision.agent_id)))
    }
}

/// What the control plane needs to record a child ([`ShardPlatformStore::child_sandbox`]).
struct ChildRequest<'a> {
    agent_id: Option<String>,
    harness_id: String,
    title: Option<&'a str>,
    locale: Option<&'a str>,
    detached: bool,
}

fn id_of(request: &PlatformCreateSessionRequest) -> ChildRequest<'_> {
    ChildRequest {
        agent_id: request.agent_id.map(|id| id.to_string()),
        harness_id: request.harness_id.to_string(),
        title: request.title.as_deref(),
        locale: request.locale.as_deref(),
        detached: detached(request),
    }
}

/// Whether `request` starts a detached peer: no parent, only lineage.
fn detached(request: &PlatformCreateSessionRequest) -> bool {
    request.parent_session_id.is_none() && request.forked_from_session_id.is_some()
}

/// The session creation authority of an activation: whether the turn's
/// person may start a detached peer, asked of the control plane's commands
/// server (`authorize_session_creation`), which reads the person from the
/// call's token and checks `session.manage` with their current role, as a
/// v1 worker's `AuthorizeSessionCreation` does. The budget root it answers
/// becomes reachable to the activation's task registry (`tasks::Reach`),
/// so the detached caps can count the root's tree on any shard.
pub(crate) struct ShardSessionCreation {
    session: SessionId,
    calls: crate::platform_calls::PlatformCalls,
    reach: crate::tasks::Reach,
}

impl ShardSessionCreation {
    pub(crate) fn new(
        session: SessionId,
        calls: crate::platform_calls::PlatformCalls,
        reach: crate::tasks::Reach,
    ) -> Self {
        Self {
            session,
            calls,
            reach,
        }
    }
}

#[async_trait]
impl everruns_contracts::runtime::delegation_services::SessionCreationAuthority
    for ShardSessionCreation
{
    fn for_execution(
        &self,
        input_message_id: uuid::Uuid,
    ) -> Option<Arc<dyn everruns_contracts::runtime::delegation_services::SessionCreationAuthority>>
    {
        Some(Arc::new(Self {
            session: self.session,
            calls: self.calls.bound(MessageId::from_uuid(input_message_id)),
            reach: self.reach.clone(),
        }))
    }

    async fn authorize_session_creation(&self, session_id: SessionId) -> Result<SessionId> {
        if session_id != self.session {
            return Err(AgentLoopError::tool(
                "session-creation authority is scoped to the current session",
            ));
        }
        let text = self
            .calls
            .turn_operation("authorize_session_creation", serde_json::json!({}))
            .await?;
        let answer: serde_json::Value = serde_json::from_str(&text)
            .map_err(|_| AgentLoopError::store("the session creation answer did not parse"))?;
        let root: SessionId = answer["budget_root_session_id"]
            .as_str()
            .and_then(|id| id.parse().ok())
            .ok_or_else(|| AgentLoopError::store("the session creation answer has no root"))?;
        self.reach.add(root);
        Ok(root)
    }
}

/// The text of the message an event carries, when it has any.
fn text_of(event: &Event) -> Option<String> {
    let data = serde_json::to_value(&event.data).ok()?;
    let parts = data["message"]["content"].as_array()?;
    let text: Vec<&str> = parts
        .iter()
        .filter_map(|p| p["text"].as_str())
        .filter(|t| !t.is_empty())
        .collect();
    (!text.is_empty()).then(|| text.join("\n"))
}

/// Retain recent messages without retaining the shard's full event history.
fn collect_messages(messages: &mut VecDeque<PlatformMessage>, page: Vec<Event>, limit: usize) {
    for event in page {
        let role = match event.event_type.as_str() {
            "input.message" => "user",
            "output.message.completed" => "agent",
            _ => continue,
        };
        let Some(content) = text_of(&event) else {
            continue;
        };
        messages.push_back(PlatformMessage {
            role: role.to_owned(),
            content,
            created_at: event.ts,
        });
        if messages.len() > limit {
            messages.pop_front();
        }
    }
}

/// The outcome of the latest finished turn, as the platform store contract
/// reports it; `None` while one runs or before any finished.
fn outcome(mut status: Option<&'static str>, events: &[Event]) -> Option<&'static str> {
    for event in events {
        status = match event.event_type.as_str() {
            everruns_core::TURN_STARTED => None,
            everruns_core::TURN_COMPLETED => Some("completed"),
            everruns_core::TURN_FAILED => Some("failed"),
            everruns_core::TURN_CANCELLED => Some("cancelled"),
            everruns_core::TURN_SEALED => Some("sealed"),
            _ => continue,
        };
    }
    status
}

impl ShardPlatformStore {
    async fn platform(&self, operation: &str, arguments: serde_json::Value) -> Result<String> {
        match &self.calls {
            Some(calls) => calls.call(operation, arguments).await,
            None => Err(unsupported("platform commands without a control plane")),
        }
    }
}

#[async_trait]
impl PlatformStore for ShardPlatformStore {
    fn for_execution(&self, input_message_id: uuid::Uuid) -> Option<Arc<dyn PlatformStore>> {
        let calls = self.calls.as_ref()?;
        Some(Arc::new(Self {
            parent: self.parent,
            port: self.port.clone(),
            gateway: self.gateway.clone(),
            children: self.children.clone(),
            calls: Some(calls.bound(MessageId::from_uuid(input_message_id))),
            lookups: self.lookups.clone(),
        }))
    }

    async fn platform_discover(&self, arguments: serde_json::Value) -> Result<String> {
        self.platform("discover", arguments).await
    }

    async fn platform_query(&self, arguments: serde_json::Value) -> Result<String> {
        self.platform("query", arguments).await
    }

    async fn platform_execute(&self, arguments: serde_json::Value) -> Result<String> {
        self.platform("execute", arguments).await
    }

    async fn platform_run(&self, command: &str, params: serde_json::Value) -> Result<String> {
        self.platform(
            "run",
            serde_json::json!({ "command": command, "params": params }),
        )
        .await
    }

    async fn get_harness(&self, id: HarnessId) -> Result<Option<HarnessDefinition>> {
        let parent = self.parent().await?;
        let card = if parent.harness == Some(id) {
            self.parent_card(&parent).await?.map(|card| card.harness)
        } else {
            match &parent.org {
                Some(org) => self
                    .gateway
                    .catalog_harness(org, &id.to_string())
                    .await
                    .map_err(api)?,
                None => None,
            }
        };
        card.map(decode).transpose()
    }

    async fn get_agent_by_id(&self, id: AgentId) -> Result<Option<AgentDefinition>> {
        let parent = self.parent().await?;
        let card = if parent.agent == Some(id) {
            self.parent_card(&parent).await?
        } else {
            self.catalog(&parent, id)
                .await?
                .and_then(|found| found.card)
        };
        card.map(|card| decode(card.agent)).transpose()
    }

    async fn get_agent_harness_id(&self, id: AgentId) -> Result<Option<HarnessId>> {
        let parent = self.parent().await?;
        if parent.agent == Some(id) {
            return Ok(parent.harness);
        }
        let Some(card) = self
            .catalog(&parent, id)
            .await?
            .and_then(|found| found.card)
        else {
            return Ok(None);
        };
        card.harness_id
            .parse()
            .map(Some)
            .map_err(|_| AgentLoopError::store(format!("catalog harness id {}", card.harness_id)))
    }

    async fn create_session_with_options(
        &self,
        request: PlatformCreateSessionRequest,
    ) -> Result<ExecutionSession> {
        if request.blueprint_id.is_some() {
            return Err(unsupported("blueprint subagents"));
        }
        if request.seed != everruns_core::session::SessionSeedMode::Fresh {
            return Err(unsupported("forked and workspace-seeded subagents"));
        }
        let parent = self.parent().await?;
        let child = SessionId::new();
        let (definition, agent_ref) = match request.agent_id {
            Some(id) if parent.agent != Some(id) => {
                let found = self
                    .catalog(&parent, id)
                    .await?
                    .ok_or_else(|| AgentLoopError::tool(format!("Agent {id} was not found.")))?;
                let own = found
                    .card
                    .as_ref()
                    .is_some_and(|card| card.harness_id == request.harness_id.to_string());
                if !own && parent.harness != Some(request.harness_id) {
                    return Err(AgentLoopError::tool(format!(
                        "on the data plane agent {id} runs on its own harness"
                    )));
                }
                let mut package = found.package;
                if let Some(entry) = self.child_sandbox(child, id_of(&request)).await? {
                    crate::gateway_dp::with_capability(&mut package, entry);
                }
                (package, Some(found.agent_id))
            }
            _ => self.parent_agent(&parent).await?,
        };
        let id = child;
        let mut definition = definition;
        if let Some(helper) = &request.helper_model
            && let Some(model) = self.helper_model(&parent, helper).await?
        {
            definition["model"] = model;
        }
        // Decision: a child runs under an id minted here, with its parent's
        // Memory mounts and servers. Its create reports it on the feed
        // (`Record::Subagent`), where the control plane gives it a session
        // record under that id, as a v1 subagent has; nothing waits on the
        // control plane. A session no org owns (standalone) reports nothing,
        // but still records its parent, which its parent tools need.
        let subagent = Some(SubagentOrigin {
            parent_session_id: self.parent.to_string(),
            detached: detached(&request),
            harness_id: request.harness_id.to_string(),
            agent_id: request.agent_id.map(|id| id.to_string()),
            title: request.title.clone(),
            locale: request.locale.clone(),
        });
        self.gateway
            .create_running(
                definition,
                None,
                Some(id),
                parent.org.clone(),
                agent_ref,
                crate::gateway::Joining {
                    memory: parent.memory.clone(),
                    servers: parent.servers.clone(),
                    importing: false,
                    subagent,
                    owner: parent.owner.clone(),
                    ..Default::default()
                },
            )
            .await
            .map_err(api)?;
        let mut child = SessionBuilder::new(request.harness_id)
            .id(id)
            .title(request.title.unwrap_or_else(|| "Subagent".into()))
            .build();
        child.agent_id = request.agent_id;
        child.goal = request.goal;
        child.locale = request.locale;
        child.parent_session_id = request.parent_session_id;
        child.forked_from_session_id = request.forked_from_session_id;
        self.children.lock().insert(id, child.clone());
        Ok(child)
    }

    async fn get_session_by_id(&self, id: SessionId) -> Result<Option<ExecutionSession>> {
        if id == self.parent {
            // The parent itself (handoffs read it for its harness, agent,
            // locale and whether it is a child): the record the control
            // plane gave it, or a bare one.
            let record = self
                .port
                .read(self.parent, |s| s.authority.execution.clone())
                .await?;
            let session = record
                .and_then(|r| serde_json::from_value::<ExecutionSession>(r).ok())
                .unwrap_or_else(|| SessionBuilder::new(HarnessId::new()).id(id).build());
            return Ok(Some(session));
        }
        if let Some(child) = self.children.lock().get(&id) {
            return Ok(Some(child.clone()));
        }
        if !self.owns(id).await? {
            return Ok(None);
        }
        // A child from an earlier activation: what its task knows.
        let mut child = SessionBuilder::new(HarnessId::new()).id(id).build();
        child.parent_session_id = Some(self.parent);
        Ok(Some(child))
    }

    async fn add_agent_session_participant(
        &self,
        _session_id: SessionId,
        _agent_id: AgentId,
        _reason: &str,
    ) -> Result<SessionParticipantId> {
        Err(unsupported("add_agent_session_participant"))
    }

    async fn send_message(&self, session_id: SessionId, content: &str) -> Result<()> {
        self.own(session_id).await?;
        // The child's turn acts as the person behind this session's turn
        // (`senders.rs`), as v1's `create_message` does: a thread's
        // platform tools otherwise refuse every call.
        let sender = self
            .port
            .read(self.parent, |s| {
                s.platform
                    .senders
                    .relayed(s.turn_input())
                    .map(str::to_owned)
            })
            .await
            .ok()
            .flatten();
        self.gateway
            .admit_from(
                session_id,
                content.to_owned(),
                Vec::new(),
                Some(MessageId::new()),
                sender,
            )
            .await
            .map(|_| ())
            .map_err(api)
    }

    async fn get_messages(
        &self,
        session_id: SessionId,
        limit: Option<usize>,
    ) -> Result<Vec<PlatformMessage>> {
        self.own(session_id).await?;
        // The platform-store contract defaults to ten. Keep only the newest
        // requested messages while the shard serves bounded event pages.
        const MAX_MESSAGES: usize = 100;
        let limit = limit.unwrap_or(10).min(MAX_MESSAGES);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut messages = VecDeque::new();
        crate::gateway_v1::each_event_page(&self.gateway, session_id, 0, i32::MAX, |page| {
            collect_messages(&mut messages, page, limit);
            true
        })
        .await
        .map_err(api)?;
        // Most recent first, as the platform store contract reads them.
        Ok(messages.into_iter().rev().collect())
    }

    async fn wait_for_idle(
        &self,
        session_id: SessionId,
        timeout_secs: Option<u64>,
    ) -> Result<String> {
        self.own(session_id).await?;
        let limit = timeout_secs
            .map(Duration::from_secs)
            .unwrap_or(LONGEST_WAIT)
            .min(LONGEST_WAIT);
        let deadline = Instant::now() + limit;
        let mut after = 0;
        let mut status = None;
        loop {
            let view = self.view(session_id).await?;
            // Idle: nothing holds it, nothing waits, no call is out.
            if view.active.is_none() && view.inbox == 0 && view.detached == 0 {
                crate::gateway_v1::each_event_page(
                    &self.gateway,
                    session_id,
                    after,
                    view.last_sequence,
                    |page| {
                        if let Some(last) = page.last().and_then(|event| event.sequence) {
                            after = last;
                        }
                        status = outcome(status, &page);
                        true
                    },
                )
                .await
                .map_err(api)?;
                // Admitted but not started yet reads as running.
                if let Some(outcome) = status {
                    return Ok(outcome.to_owned());
                }
                if view.turns_completed > 0 {
                    return Ok("idle".to_owned());
                }
            }
            if Instant::now() >= deadline {
                return Ok("timeout".to_owned());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

#[cfg(test)]
#[path = "subagents_tests.rs"]
mod tests;
