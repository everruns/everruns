// A hosted capability served as an injected one: the capability's own tools,
// run here for a session on a data plane.
//
// Design: knowledge/execution/injected-capabilities.md
//
// Decisions:
// - The tools are the capability's own, unchanged; only their context is
//   this server's. What a tool asks the control plane runs in process
//   (`data_plane::calls::answer`), as the org's internal caller with the
//   org's feature flags: the same checks and failures a v1 worker gets.
// - A session whose agent lists neither `injected:{name}` nor `{name}`
//   gets no tools, as for Knowledge Base.
// - The handler is bound after the API state exists ([`Calls::bind`]);
//   until then every call fails, which a data plane only sees if it calls
//   during startup.
// - Native tool names: the model keeps calling the tools by their names.

use super::InjectedCapabilities;
use super::knowledge_base::SessionCapabilityConfig;
use crate::domains::data_plane::calls::{Answer, Call};
use anyhow::{Result, anyhow};
use async_trait::async_trait;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::runtime::capabilities::DeclarativeCapabilityDefinition;
use everruns_contracts::runtime::capabilities::injected::{
    InjectedAttach, InjectedCapabilityDefinition, InjectedServer, InjectedToolNames,
    injected_capability_id,
};
use everruns_contracts::typed_id::{OrgId, SessionId};
use everruns_core::capabilities::Capability;
use everruns_core::mcp::injected_server::{InjectedCapabilityService, VerifiedSession};
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::Tool;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

/// Runs one of the injected servers' calls for an org
/// (`data_plane::calls`).
#[async_trait]
pub trait CallRunner: Send + Sync {
    async fn answer(&self, org: OrgId, call: &'static Call, params: Value) -> Result<Answer>;
}

/// The call handler, bound once the API state exists.
#[derive(Clone, Default)]
pub struct Calls(Arc<OnceLock<Arc<dyn CallRunner>>>);

impl Calls {
    pub fn bind(&self, runner: Arc<dyn CallRunner>) {
        let _ = self.0.set(runner);
    }

    /// Run call `name` for `org`.
    pub async fn answer(&self, org: OrgId, name: &str, params: Value) -> Result<Answer> {
        let call = crate::domains::data_plane::calls::by_name(name)
            .ok_or_else(|| anyhow!("no call {name}"))?;
        let runner = self
            .0
            .get()
            .ok_or_else(|| anyhow!("the control plane is starting"))?;
        runner.answer(org, call, params).await
    }
}

/// What a session's tool context gets on top of its org and session; the
/// verified token names the person who opened the turn (`act`), if any.
pub type ContextFor =
    Arc<dyn Fn(ToolContext, &VerifiedSession, OrgId, SessionId) -> ToolContext + Send + Sync>;

pub struct HostedService {
    capability: Arc<dyn Capability>,
    definition: InjectedCapabilityDefinition,
    configs: Arc<dyn SessionCapabilityConfig>,
    context: ContextFor,
}

/// The injected definition of `capability`, served at `base_url`.
pub fn definition_of(capability: &dyn Capability, base_url: &str) -> InjectedCapabilityDefinition {
    InjectedCapabilityDefinition {
        capability: DeclarativeCapabilityDefinition {
            name: capability.id().to_string(),
            display_name: Some(capability.name().to_string()),
            description: capability.description().to_string(),
            icon: capability.icon().map(str::to_string),
            category: capability.category().map(str::to_string),
            system_prompt: capability.system_prompt_addition().map(str::to_string),
            features: capability
                .features()
                .into_iter()
                .map(str::to_string)
                .collect(),
            risk_level: capability.risk_level(),
            ..DeclarativeCapabilityDefinition::default()
        },
        server: InjectedServer {
            url: InjectedCapabilities::url_for(base_url, capability.id()),
            tool_timeout_ms: None,
        },
        attach: InjectedAttach::OnRequest,
        match_labels: BTreeMap::new(),
        tools: InjectedToolNames::Native,
    }
}

impl HostedService {
    pub fn new(
        capability: Arc<dyn Capability>,
        base_url: &str,
        configs: Arc<dyn SessionCapabilityConfig>,
        context: ContextFor,
    ) -> Self {
        Self {
            definition: definition_of(capability.as_ref(), base_url),
            capability,
            configs,
            context,
        }
    }

    /// Tools that wait for something outside: how long a data plane holds one
    /// call open.
    pub(super) fn with_tool_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.definition.server.tool_timeout_ms = Some(timeout.as_millis() as u64);
        self
    }

    pub(super) fn org(session: &VerifiedSession) -> Result<OrgId> {
        session
            .claims
            .grp
            .as_deref()
            .ok_or_else(|| anyhow!("session token has no organization"))?
            .parse()
            .map_err(|_| anyhow!("session token group is not an organization"))
    }
}

#[async_trait]
impl InjectedCapabilityService for HostedService {
    fn definition(&self) -> &InjectedCapabilityDefinition {
        &self.definition
    }

    async fn tools(&self, session: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
        let id = self.capability.id();
        let injected = injected_capability_id(id);
        let config = self
            .configs
            .config(
                Self::org(session)?,
                SessionId::from_uuid(session.session_id),
                &[injected.as_str(), id],
            )
            .await?;
        Ok(match config {
            Some(config) => self.capability.tools_with_config(&config),
            None => Vec::new(),
        })
    }

    async fn tool_context(&self, session: &VerifiedSession) -> Result<ToolContext> {
        let org = Self::org(session)?;
        let id = SessionId::from_uuid(session.session_id);
        let context = ToolContext::new(id).with_org_id(org);
        Ok((self.context)(context, session, org, id))
    }
}

/// Poppy calls made here, with the session owner's keys and Session Tokens
/// that never leave the control plane. Same answers as a shard's.
/// A v1 command's `acting_user` and `input_message_id` from a session
/// token: the turn's person when one opened it, and the turn itself either
/// way.
///
/// Decision (2026-12-03): the turn is bound even when no person opened it
/// (a channel message, a trigger). A v1 worker names its invocation for
/// every turn, and the lookups that act as the agent (an MCP server acting
/// as the service, the agent's GitHub token) find the responder through
/// it; without it Housekeeping's GitHub server on v2 got no token at all.
pub(super) fn bind_turn(
    params: &mut Value,
    actor: Option<&everruns_contracts::runtime::capabilities::injected::SessionActor>,
    turn: Option<&str>,
) {
    if let Some(actor) = actor {
        params["acting_user"] = Value::String(actor.sub.clone());
    }
    if let Some(turn) = turn {
        params["input_message_id"] = Value::String(turn.to_owned());
    }
}

pub mod poppy {
    use super::*;
    use crate::domains::data_plane::calls::POPPY_CALL;
    use everruns_capabilities::capabilities::{
        PoppyCall, PoppyClientCapability, PoppyInvoker, PoppyInvokerExt,
    };

    struct Invoker {
        calls: Calls,
        org: OrgId,
        session: SessionId,
    }

    #[async_trait]
    impl PoppyInvoker for Invoker {
        async fn invoke(&self, call: PoppyCall) -> std::result::Result<Value, String> {
            let params =
                serde_json::json!({ "session_id": self.session.to_string(), "call": call });
            match self.calls.answer(self.org, POPPY_CALL, params).await {
                Ok(Answer::Value(value)) => Ok(value),
                // A company's refusal or an unreachable company: for the model.
                Ok(Answer::Error { kind, message })
                    if everruns_internal_protocol::commands::is_bad_request(
                        &everruns_internal_protocol::proto::CommandError {
                            kind,
                            message: message.clone(),
                        },
                    ) =>
                {
                    Err(message)
                }
                Ok(Answer::Error { message, .. }) => {
                    tracing::warn!(%message, "Poppy call failed");
                    Err("Poppy is unavailable right now.".to_string())
                }
                Err(error) => {
                    tracing::warn!(error = %error.with_causes(), "Poppy call failed");
                    Err("Poppy is unavailable right now.".to_string())
                }
            }
        }
    }

    pub fn service(
        base_url: &str,
        configs: Arc<dyn SessionCapabilityConfig>,
        calls: Calls,
    ) -> HostedService {
        HostedService::new(
            Arc::new(PoppyClientCapability),
            base_url,
            configs,
            Arc::new(move |context, _, org, session| {
                context.with_extension(Arc::new(PoppyInvokerExt(Arc::new(Invoker {
                    calls: calls.clone(),
                    org,
                    session,
                }))))
            }),
        )
    }
}

/// The Plugins tools: the org's approved plugins, loaded into the session's
/// own records here. Same answers as a v1 worker's.
pub mod plugins {
    use super::*;
    use crate::domains::data_plane::calls::PLUGINS_CALL;
    use everruns_capabilities::capabilities::{
        PluginsCall, PluginsCapability, PluginsInvoker, PluginsInvokerExt,
    };

    struct Invoker {
        calls: Calls,
        org: OrgId,
        session: SessionId,
    }

    #[async_trait]
    impl PluginsInvoker for Invoker {
        async fn invoke(&self, call: PluginsCall) -> std::result::Result<Value, String> {
            let params =
                serde_json::json!({ "session_id": self.session.to_string(), "call": call });
            match self.calls.answer(self.org, PLUGINS_CALL, params).await {
                Ok(Answer::Value(value)) => Ok(value),
                Ok(Answer::Error { kind, message })
                    if everruns_internal_protocol::commands::is_bad_request(
                        &everruns_internal_protocol::proto::CommandError {
                            kind,
                            message: message.clone(),
                        },
                    ) =>
                {
                    Err(message)
                }
                Ok(Answer::Error { message, .. }) => {
                    tracing::warn!(%message, "plugins call failed");
                    Err("Plugins are unavailable right now.".to_string())
                }
                Err(error) => {
                    tracing::warn!(error = %error.with_causes(), "plugins call failed");
                    Err("Plugins are unavailable right now.".to_string())
                }
            }
        }
    }

    pub fn service(
        base_url: &str,
        configs: Arc<dyn SessionCapabilityConfig>,
        calls: Calls,
    ) -> HostedService {
        HostedService::new(
            Arc::new(PluginsCapability),
            base_url,
            configs,
            Arc::new(move |context, _, org, session| {
                context.with_extension(Arc::new(PluginsInvokerExt(Arc::new(Invoker {
                    calls: calls.clone(),
                    org,
                    session,
                }))))
            }),
        )
    }
}

/// Knowledge's tools (`search_knowledge`, `browse_knowledge`) over the
/// collections attached to the session, answered here as a v1 worker's
/// `worker_knowledge` command answers them. Its read-only `/knowledge`
/// files reach the data plane through the Memory files server
/// (`data_plane::memory`).
///
/// Decision: automatic context (evidence added to a turn's input) stays
/// off on a data plane: the control plane records each retrieval against
/// the turn's input message, which lives in the shard.
pub mod knowledge {
    use super::*;
    use crate::domains::data_plane::calls::KNOWLEDGE;
    use everruns_capabilities::capabilities::{KNOWLEDGE_PROMPT, KnowledgeCapability};
    use everruns_contracts::knowledge::{
        KnowledgeCatalog, KnowledgeCatalogQuery, KnowledgeQuery, KnowledgeResults,
        KnowledgeRuntime, KnowledgeRuntimeExt,
    };

    struct Runtime {
        calls: Calls,
        org: OrgId,
    }

    impl Runtime {
        async fn call<T: serde::de::DeserializeOwned>(
            &self,
            what: &str,
            params: Value,
        ) -> everruns_contracts::error::Result<T> {
            let failed = |message: String| {
                tracing::warn!(%message, "{what} failed");
                everruns_contracts::error::AgentLoopError::tool(format!(
                    "{what} is unavailable right now"
                ))
            };
            match self.calls.answer(self.org, KNOWLEDGE, params).await {
                Ok(Answer::Value(value)) => {
                    serde_json::from_value(value).map_err(|e| failed(e.to_string()))
                }
                Ok(Answer::Error { message, .. }) => Err(failed(message)),
                Err(error) => Err(failed(error.to_string())),
            }
        }
    }

    #[async_trait]
    impl KnowledgeRuntime for Runtime {
        async fn search(
            &self,
            session: SessionId,
            query: KnowledgeQuery,
        ) -> everruns_contracts::error::Result<KnowledgeResults> {
            self.call(
                "Knowledge search",
                serde_json::json!({"session_id": session, "operation": "search", "query": query}),
            )
            .await
        }

        async fn files(
            &self,
            session: SessionId,
            query: KnowledgeCatalogQuery,
        ) -> everruns_contracts::error::Result<KnowledgeCatalog> {
            self.call(
                "Knowledge browsing",
                serde_json::json!({"session_id": session, "operation": "files", "catalog": query}),
            )
            .await
        }

        async fn automatic_context(
            &self,
            session: SessionId,
            input: everruns_contracts::typed_id::MessageId,
            query: String,
        ) -> everruns_contracts::error::Result<Option<String>> {
            self.call(
                "Knowledge context",
                serde_json::json!({"session_id": session, "operation": "automatic", "input_id": input, "query": {"query": query}}),
            )
            .await
        }
    }

    pub fn service(
        base_url: &str,
        configs: Arc<dyn SessionCapabilityConfig>,
        calls: Calls,
    ) -> HostedService {
        let capability: Arc<dyn Capability> = Arc::new(KnowledgeCapability);
        let mut service = HostedService::new(
            capability.clone(),
            base_url,
            configs,
            Arc::new(move |context, _, org, _| {
                context.with_extension(Arc::new(KnowledgeRuntimeExt(Arc::new(Runtime {
                    calls: calls.clone(),
                    org,
                }))))
            }),
        );
        // Its prompt comes with the session's config on v1; the files it
        // names need the session's file tools.
        let definition = &mut service.definition.capability;
        definition.system_prompt = Some(KNOWLEDGE_PROMPT.to_string());
        definition.dependencies = capability
            .dependencies()
            .into_iter()
            .map(str::to_string)
            .collect();
        service
    }
}

/// Slack's tools, acting as the bot of the endpoint the session came
/// through (its token stays here). Slack's model view stays on the data
/// plane (`SlackModelViewCapability`), added beside it by [`super::attach`].
///
/// Decision: `slack_upload_file` reads the session's file from its shard
/// through the `fs` session command, until the `io.everruns/files`
/// extension lets the server ask the data plane for it. The view is
/// read-only: a Slack tool never writes the session's files.
pub mod slack {
    use super::*;
    use crate::domains::data_plane::calls::SLACK_ACTION;
    use crate::domains::data_plane::session_plane::SessionPlane;
    use everruns_capabilities::capabilities::SlackCapability;
    use everruns_contracts::error::{AgentLoopError, Result as RuntimeResult};
    use everruns_contracts::runtime::session_file::{FileInfo, FileStat, GrepMatch, SessionFile};
    use everruns_contracts::session_commands;
    use everruns_contracts::slack_action::{
        SlackAction, SlackActionError, SlackActionInvoker, SlackActionInvokerExt,
        SlackActionOutcome,
    };
    use everruns_core::SessionFileSystem;

    struct Invoker {
        calls: Calls,
        org: OrgId,
        session: SessionId,
    }

    #[async_trait]
    impl SlackActionInvoker for Invoker {
        async fn invoke(
            &self,
            action: SlackAction,
        ) -> std::result::Result<SlackActionOutcome, SlackActionError> {
            let params =
                serde_json::json!({ "session_id": self.session.to_string(), "action": action });
            let answer = match self.calls.answer(self.org, SLACK_ACTION, params).await {
                Ok(Answer::Value(answer)) => answer,
                Ok(Answer::Error { message, .. }) => {
                    return Err(SlackActionError::Transient(message));
                }
                Err(error) => return Err(SlackActionError::Transient(error.to_string())),
            };
            let transient =
                |error: serde_json::Error| SlackActionError::Transient(error.to_string());
            if let Some(error) = answer.get("error") {
                return Err(serde_json::from_value(error.clone()).map_err(transient)?);
            }
            serde_json::from_value(answer["outcome"].clone()).map_err(transient)
        }
    }

    /// The session's files on its shard, read-only.
    struct ShardFiles {
        db: Arc<crate::storage::StorageBackend>,
        org: OrgId,
    }

    fn read_only<T>() -> RuntimeResult<T> {
        Err(AgentLoopError::tool(
            "the session's files are read-only here",
        ))
    }

    #[async_trait]
    impl SessionFileSystem for ShardFiles {
        fn is_mount_resolver(&self) -> bool {
            false
        }

        async fn read_file(
            &self,
            session_id: SessionId,
            path: &str,
        ) -> RuntimeResult<Option<SessionFile>> {
            let failed = |error: anyhow::Error| AgentLoopError::store(error.to_string());
            let org_id = everruns_core::organization::org_internal_id_from_public(self.org);
            let plane = SessionPlane::of(&self.db, org_id, session_id)
                .await
                .map_err(failed)?
                .ok_or_else(|| AgentLoopError::store("the session is not on a data plane"))?;
            let path = self.resolve_path(path);
            let reply = plane
                .command(
                    &session_commands::FS,
                    &serde_json::json!({ "op": "raw", "path": path }),
                )
                .await
                .map_err(failed)?;
            if reply["result"] != "done" {
                return Ok(None);
            }
            let value = &reply["value"];
            let content = value["content"].as_str().unwrap_or_default().to_string();
            let now = chrono::Utc::now();
            Ok(Some(SessionFile {
                id: uuid::Uuid::nil(),
                session_id: session_id.uuid(),
                name: path.rsplit('/').next().unwrap_or_default().to_string(),
                size_bytes: content.len() as i64,
                path,
                content: Some(content),
                encoding: value["encoding"].as_str().unwrap_or("text").to_string(),
                is_directory: false,
                is_readonly: true,
                created_at: now,
                updated_at: now,
            }))
        }

        async fn write_file(
            &self,
            _: SessionId,
            _: &str,
            _: &str,
            _: &str,
        ) -> RuntimeResult<SessionFile> {
            read_only()
        }

        async fn delete_file(&self, _: SessionId, _: &str, _: bool) -> RuntimeResult<bool> {
            read_only()
        }

        async fn list_directory(&self, _: SessionId, _: &str) -> RuntimeResult<Vec<FileInfo>> {
            read_only()
        }

        async fn stat_file(&self, _: SessionId, _: &str) -> RuntimeResult<Option<FileStat>> {
            read_only()
        }

        async fn grep_files(
            &self,
            _: SessionId,
            _: &str,
            _: Option<&str>,
        ) -> RuntimeResult<Vec<GrepMatch>> {
            read_only()
        }

        async fn create_directory(&self, _: SessionId, _: &str) -> RuntimeResult<FileInfo> {
            read_only()
        }
    }

    /// Slack's own dependencies plus its model view, which stays native on
    /// the data plane: a node that meets a bare `slack` (the runtime catalog
    /// binds it to this server) gets the model view too.
    pub fn dependencies() -> Vec<String> {
        SlackCapability
            .dependencies()
            .into_iter()
            .map(str::to_string)
            .chain([
                everruns_capabilities::capabilities::SLACK_MODEL_VIEW_CAPABILITY_ID.to_string(),
            ])
            .collect()
    }

    pub fn service(
        base_url: &str,
        configs: Arc<dyn SessionCapabilityConfig>,
        calls: Calls,
        db: Arc<crate::storage::StorageBackend>,
    ) -> HostedService {
        let mut service = HostedService::new(
            Arc::new(SlackCapability),
            base_url,
            configs,
            Arc::new(move |mut context: ToolContext, _, org, session| {
                context.file_store = Some(Arc::new(ShardFiles {
                    db: db.clone(),
                    org,
                }));
                context.with_extension(Arc::new(SlackActionInvokerExt(Arc::new(Invoker {
                    calls: calls.clone(),
                    org,
                    session,
                }))))
            }),
        );
        service.definition.capability.dependencies = dependencies();
        service
    }
}

/// The platform commands of a session's native Platform tools and shell
/// `everruns` builtin (`discover`, `query`, `execute`, `run`), run on the
/// command catalog as the person who opened the turn (the token's `act`):
/// the session must resolve `platform`, and the person must still be a
/// member, with their current role.
///
/// Decisions:
/// - The Platform capability stays native on the data plane: its docs
///   mount, skills and shell builtin need the session's own runtime. Only
///   the command catalog, which is the control plane's, is served here, as
///   one tool (`platform_command`) a data plane calls for those tools, never
///   one an agent lists.
/// - A turn no person opened (a channel message, a trigger) runs no
///   platform command, as before: there is no one to act as.
/// - The same tool serves the session's other control plane answers that
///   are no capability of their own: `spend` (what the session and its
///   subagents spent, for `get_session_info`, priced here) and `scripts`
///   (its agent's saved scripts), which act for no one and need no
///   `platform`, and `save_script`, which saves as the token's person and
///   turn under the agent's own checks (`data_plane::agent_scripts`), and
///   `subagent_sandbox`, which records a child the shard is about to start
///   and answers its pinned sandbox (`data_plane::subagents::sandbox`), and
///   `knowledge`, a search or browse for the shell's `knowledge` builtin,
///   and `authorize_session_creation`, whether the token's person may start
///   a detached peer of the session (`data_plane::subagents`).
pub mod platform {
    use super::*;
    use crate::domains::data_plane::calls::{
        AGENT_SCRIPT_SAVE, AGENT_SCRIPTS, KNOWLEDGE, PLATFORM_COMMAND, SESSION_CREATION,
        SESSION_SPEND, SUBAGENT_SANDBOX,
    };
    use everruns_contracts::runtime::capabilities::injected::SessionActor;
    use everruns_contracts::tools::ToolExecutionResult;

    /// Its one tool.
    pub use everruns_contracts::runtime::capabilities::injected::PLATFORM_COMMAND_TOOL as TOOL;
    /// The server's name (`/injected/platform_commands/mcp`).
    pub use everruns_contracts::runtime::capabilities::injected::PLATFORM_COMMANDS as NAME;
    /// The platform commands, which act as the turn's person.
    const OPERATIONS: [&str; 4] = ["discover", "query", "execute", "run"];
    /// The session's own answers (see the module's decisions).
    const SESSION_OPERATIONS: [&str; 6] = [
        "spend",
        "scripts",
        "save_script",
        "subagent_sandbox",
        "knowledge",
        "authorize_session_creation",
    ];

    struct Command {
        calls: Calls,
        org: OrgId,
        session: SessionId,
        actor: Option<SessionActor>,
        turn: Option<String>,
    }

    impl Command {
        /// A session operation: its call and params.
        fn session_call(
            &self,
            operation: &str,
            arguments: &Value,
        ) -> Option<(&'static str, Value)> {
            let session = self.session.to_string();
            Some(match operation {
                "spend" => (
                    SESSION_SPEND,
                    serde_json::json!({
                        "session_id": session,
                        "turn_id": arguments.get("turn_id").cloned().unwrap_or(Value::Null),
                    }),
                ),
                "scripts" => (AGENT_SCRIPTS, serde_json::json!({ "session_id": session })),
                // The shell's `knowledge` builtin: a search or a browse of
                // the session's knowledge, as the Knowledge tools ask it.
                // Automatic context stays off on a data plane (`knowledge`).
                "knowledge" => {
                    let operation = arguments["operation"].as_str().unwrap_or_default();
                    if !matches!(operation, "search" | "files") {
                        return None;
                    }
                    (
                        KNOWLEDGE,
                        serde_json::json!({
                            "session_id": session,
                            "operation": operation,
                            "query": arguments.get("query").cloned().unwrap_or(Value::Null),
                            "catalog": arguments.get("catalog").cloned().unwrap_or(Value::Null),
                        }),
                    )
                }
                // A child of this session, about to start on a shard.
                "subagent_sandbox" => {
                    let mut params = serde_json::json!({ "session_id": session });
                    for key in [
                        "child_id",
                        "agent_id",
                        "harness_id",
                        "title",
                        "locale",
                        "detached",
                    ] {
                        params[key] = arguments.get(key).cloned().unwrap_or(Value::Null);
                    }
                    (SUBAGENT_SANDBOX, params)
                }
                // May the session start a detached peer: decided for the
                // token's person and turn, never for anyone the shard names.
                "authorize_session_creation" => {
                    let mut params = serde_json::json!({
                        "session_id": session,
                        "acting_user": Value::Null,
                        "input_message_id": Value::Null,
                    });
                    bind_turn(&mut params, self.actor.as_ref(), self.turn.as_deref());
                    (SESSION_CREATION, params)
                }
                "save_script" => {
                    let mut params = serde_json::json!({
                        "session_id": session,
                        "acting_user": Value::Null,
                        "input_message_id": Value::Null,
                    });
                    for key in ["name", "description", "input_schema", "body"] {
                        params[key] = arguments.get(key).cloned().unwrap_or(Value::Null);
                    }
                    bind_turn(&mut params, self.actor.as_ref(), self.turn.as_deref());
                    (AGENT_SCRIPT_SAVE, params)
                }
                _ => return None,
            })
        }
    }

    #[async_trait]
    impl Tool for Command {
        fn name(&self) -> &str {
            TOOL
        }

        fn description(&self) -> &str {
            "Run one platform command for the session, as the person who opened its turn."
        }

        fn parameters_schema(&self) -> Value {
            serde_json::json!({
                "type": "object",
                "properties": {
                    "operation": {
                        "type": "string",
                        "enum": OPERATIONS.iter().chain(SESSION_OPERATIONS.iter()).collect::<Vec<_>>(),
                    },
                    "arguments": { "type": "object" },
                },
                "required": ["operation"],
            })
        }

        async fn execute(&self, arguments: Value) -> ToolExecutionResult {
            let operation = arguments["operation"].as_str().unwrap_or_default();
            let inner = arguments
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            if let Some((call, params)) = self.session_call(operation, &inner) {
                // The answer as JSON text; a refusal is the caller's error.
                return match self.calls.answer(self.org, call, params).await {
                    Ok(Answer::Value(value)) => {
                        ToolExecutionResult::success(Value::String(value.to_string()))
                    }
                    Ok(Answer::Error { message, .. }) => ToolExecutionResult::tool_error(message),
                    Err(error) => {
                        tracing::warn!(operation, error = %error.with_causes(), "session operation failed");
                        ToolExecutionResult::tool_error(
                            "The control plane is unavailable right now.",
                        )
                    }
                };
            }
            if !OPERATIONS.contains(&operation) {
                return ToolExecutionResult::tool_error(format!(
                    "unknown platform operation {operation:?}"
                ));
            }
            let Some(actor) = self.actor.as_ref().map(|actor| &actor.sub) else {
                return ToolExecutionResult::tool_error(
                    "Platform commands run only within a turn a person started",
                );
            };
            let params = serde_json::json!({
                "session_id": self.session.to_string(),
                "operation": operation,
                "arguments": inner,
                "acting_user": actor,
            });
            match self.calls.answer(self.org, PLATFORM_COMMAND, params).await {
                Ok(Answer::Value(Value::String(output))) => {
                    ToolExecutionResult::success(Value::String(output))
                }
                Ok(Answer::Value(other)) => {
                    ToolExecutionResult::success(Value::String(other.to_string()))
                }
                Ok(Answer::Error { message, .. }) => ToolExecutionResult::tool_error(message),
                Err(error) => {
                    tracing::warn!(error = %error.with_causes(), "platform command failed");
                    ToolExecutionResult::tool_error("Platform commands are unavailable right now.")
                }
            }
        }
    }

    pub struct PlatformCommands {
        definition: InjectedCapabilityDefinition,
        calls: Calls,
    }

    pub fn service(base_url: &str, calls: Calls) -> PlatformCommands {
        PlatformCommands {
            definition: InjectedCapabilityDefinition {
                capability: DeclarativeCapabilityDefinition {
                    name: NAME.to_string(),
                    display_name: Some("Platform commands".to_string()),
                    description: "The platform commands of a session's Platform tools.".to_string(),
                    ..DeclarativeCapabilityDefinition::default()
                },
                server: InjectedServer {
                    url: InjectedCapabilities::url_for(base_url, NAME),
                    tool_timeout_ms: None,
                },
                attach: InjectedAttach::OnRequest,
                match_labels: BTreeMap::new(),
                tools: InjectedToolNames::Native,
            },
            calls,
        }
    }

    #[async_trait]
    impl InjectedCapabilityService for PlatformCommands {
        fn definition(&self) -> &InjectedCapabilityDefinition {
            &self.definition
        }

        async fn tools(&self, session: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
            Ok(vec![Box::new(Command {
                calls: self.calls.clone(),
                org: HostedService::org(session)?,
                session: SessionId::from_uuid(session.session_id),
                actor: session.claims.act.clone(),
                turn: session.claims.turn().map(str::to_owned),
            })])
        }

        async fn tool_context(&self, session: &VerifiedSession) -> Result<ToolContext> {
            Ok(ToolContext::new(SessionId::from_uuid(session.session_id))
                .with_org_id(HostedService::org(session)?))
        }
    }
}

/// A session's Memory, as the files a data plane mounts
/// (`io.everruns/files`).
///
/// Decisions:
/// - One files server for every session; the token names the session and
///   its org, and the mounts it may reach come from the session's record
///   (`data_plane::memory`). Paths are the control plane's own (`/memory/user/...`).
/// - It is not a capability an agent lists: it has no tools, and its
///   definition's id never matches a hosted capability, so [`super::attach`]
///   leaves packages alone. A data plane gets its URL with each create.
pub mod memory {
    use super::*;
    use crate::domains::data_plane::calls::MEMORY_FILE;

    /// The files server's name (`/injected/memory_files/mcp`).
    pub use everruns_contracts::runtime::capabilities::injected::MEMORY_FILES as NAME;

    pub struct MemoryFiles {
        definition: InjectedCapabilityDefinition,
        calls: Calls,
    }

    pub fn service(base_url: &str, calls: Calls) -> MemoryFiles {
        MemoryFiles {
            definition: InjectedCapabilityDefinition {
                capability: DeclarativeCapabilityDefinition {
                    name: NAME.to_string(),
                    display_name: Some("Memory".to_string()),
                    description: "The session's Memory files.".to_string(),
                    ..DeclarativeCapabilityDefinition::default()
                },
                server: InjectedServer {
                    url: InjectedCapabilities::url_for(base_url, NAME),
                    tool_timeout_ms: None,
                },
                attach: InjectedAttach::OnRequest,
                match_labels: BTreeMap::new(),
                tools: InjectedToolNames::Native,
            },
            calls,
        }
    }

    #[async_trait]
    impl InjectedCapabilityService for MemoryFiles {
        fn definition(&self) -> &InjectedCapabilityDefinition {
            &self.definition
        }

        async fn tools(&self, _session: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
            Ok(Vec::new())
        }

        async fn tool_context(&self, session: &VerifiedSession) -> Result<ToolContext> {
            Ok(ToolContext::new(SessionId::from_uuid(session.session_id))
                .with_org_id(HostedService::org(session)?))
        }

        fn serves_files(&self) -> bool {
            true
        }

        async fn files(
            &self,
            session: &VerifiedSession,
            op: &'static str,
            mut params: Value,
        ) -> Result<Value> {
            let org = HostedService::org(session)?;
            params["session_id"] =
                Value::String(SessionId::from_uuid(session.session_id).to_string());
            params["op"] = Value::String(op.to_string());
            match self.calls.answer(org, MEMORY_FILE, params).await? {
                Answer::Value(answer) => match answer.get("error").and_then(Value::as_str) {
                    Some(error) => Err(anyhow!("{error}")),
                    None => Ok(answer.get("ok").cloned().unwrap_or(Value::Null)),
                },
                Answer::Error { message, .. } => Err(anyhow!("{message}")),
            }
        }
    }
}

/// The turn's person's own MCP servers (`user_mcp`) for a session's native
/// `user_mcp` tools and turn servers, as the token's `act`.
///
/// Decisions:
/// - Two tools, one per answer the shard needs: the manage tools' store
///   (`person_mcp_store`) and the servers the turn adds
///   (`person_mcp_servers`, the person's servers only when asked for).
///   Each runs its `user_mcp` handler (`data_plane::user_mcp`), with the
///   person and the turn's input message from the token's `act`
///   (THREAT[TM-AGENT-017]): the tool's arguments name neither, and the
///   handler records the turn's invocation for that person first.
/// - The answer is the handler's own `{"ok"}`/`{"error"}` object, as text:
///   a store refusal is the model's to read, not a failed call. The
///   servers' answer carries the person's keys as literal headers; it goes
///   straight back to the node that asked, over TLS.
/// - A turn no person opened has no store (refused here) and only the
///   session's own MCP records as servers, which need no person.
pub mod person_mcp {
    use super::*;
    use crate::domains::data_plane::calls::{USER_MCP_SERVERS, USER_MCP_STORE};
    use everruns_contracts::runtime::capabilities::injected::SessionActor;
    use everruns_contracts::tools::ToolExecutionResult;

    /// The server's name (`/injected/person_mcp/mcp`).
    pub use everruns_contracts::runtime::capabilities::injected::PERSON_MCP as NAME;
    pub use everruns_contracts::runtime::capabilities::injected::{
        PERSON_MCP_SERVERS_TOOL as SERVERS_TOOL, PERSON_MCP_STORE_TOOL as STORE_TOOL,
    };

    #[derive(Clone, Copy)]
    enum Kind {
        Store,
        Servers,
    }

    struct PersonTool {
        kind: Kind,
        calls: Calls,
        org: OrgId,
        session: SessionId,
        actor: Option<SessionActor>,
        /// The turn's input message, also named when nobody with a console
        /// account opened it (a Slack member, a schedule).
        turn: Option<String>,
    }

    impl PersonTool {
        fn params(&self, arguments: &Value) -> std::result::Result<Value, Value> {
            let mut params = serde_json::json!({ "session_id": self.session.to_string() });
            bind_turn(&mut params, self.actor.as_ref(), self.turn.as_deref());
            match self.kind {
                Kind::Store => {
                    if params.get("input_message_id").is_none() {
                        let refused = everruns_core::mcp::UserMcpStoreError::Unavailable(
                            "Your MCP servers can be changed only in a turn a person started"
                                .into(),
                        );
                        return Err(serde_json::json!({ "error": refused }));
                    }
                    params["call"] = arguments.get("call").cloned().unwrap_or(Value::Null);
                }
                Kind::Servers => {
                    // The person's servers only when the shard asks for them
                    // (its agent uses them); the records need no person.
                    if arguments["person"].as_bool() != Some(true) {
                        params.as_object_mut().map(|p| p.remove("input_message_id"));
                    }
                    params["session_servers"] =
                        Value::Bool(arguments["session_servers"].as_bool() == Some(true));
                }
            }
            Ok(params)
        }
    }

    #[async_trait]
    impl Tool for PersonTool {
        fn name(&self) -> &str {
            match self.kind {
                Kind::Store => STORE_TOOL,
                Kind::Servers => SERVERS_TOOL,
            }
        }

        fn description(&self) -> &str {
            match self.kind {
                Kind::Store => {
                    "One call of the user_mcp manage tools' store, as the turn's person."
                }
                Kind::Servers => {
                    "The MCP servers the session's turn adds: its person's and the session's own."
                }
            }
        }

        fn parameters_schema(&self) -> Value {
            match self.kind {
                Kind::Store => serde_json::json!({
                    "type": "object",
                    "properties": { "call": { "type": "object" } },
                    "required": ["call"],
                }),
                Kind::Servers => serde_json::json!({
                    "type": "object",
                    "properties": {
                        "person": { "type": "boolean" },
                        "session_servers": { "type": "boolean" },
                    },
                }),
            }
        }

        async fn execute(&self, arguments: Value) -> ToolExecutionResult {
            let params = match self.params(&arguments) {
                Ok(params) => params,
                Err(answer) => {
                    return ToolExecutionResult::success(Value::String(answer.to_string()));
                }
            };
            let call = match self.kind {
                Kind::Store => USER_MCP_STORE,
                Kind::Servers => USER_MCP_SERVERS,
            };
            match self.calls.answer(self.org, call, params).await {
                Ok(Answer::Value(answer)) => {
                    ToolExecutionResult::success(Value::String(answer.to_string()))
                }
                Ok(Answer::Error { message, .. }) => ToolExecutionResult::tool_error(message),
                Err(error) => {
                    tracing::warn!(call = call, error = %error.with_causes(), "person's MCP call failed");
                    ToolExecutionResult::tool_error(
                        "The person's MCP servers are unavailable right now.",
                    )
                }
            }
        }
    }

    pub struct PersonMcp {
        definition: InjectedCapabilityDefinition,
        calls: Calls,
    }

    pub fn service(base_url: &str, calls: Calls) -> PersonMcp {
        PersonMcp {
            definition: InjectedCapabilityDefinition {
                capability: DeclarativeCapabilityDefinition {
                    name: NAME.to_string(),
                    display_name: Some("Person's MCP servers".to_string()),
                    description: "The turn's person's own MCP servers (user_mcp).".to_string(),
                    ..DeclarativeCapabilityDefinition::default()
                },
                server: InjectedServer {
                    url: InjectedCapabilities::url_for(base_url, NAME),
                    tool_timeout_ms: None,
                },
                attach: InjectedAttach::OnRequest,
                match_labels: BTreeMap::new(),
                tools: InjectedToolNames::Native,
            },
            calls,
        }
    }

    #[async_trait]
    impl InjectedCapabilityService for PersonMcp {
        fn definition(&self) -> &InjectedCapabilityDefinition {
            &self.definition
        }

        async fn tools(&self, session: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
            let org = HostedService::org(session)?;
            let tool = |kind| -> Box<dyn Tool> {
                Box::new(PersonTool {
                    kind,
                    calls: self.calls.clone(),
                    org,
                    session: SessionId::from_uuid(session.session_id),
                    actor: session.claims.act.clone(),
                    turn: session.claims.turn().map(str::to_owned),
                })
            };
            Ok(vec![tool(Kind::Store), tool(Kind::Servers)])
        }

        async fn tool_context(&self, session: &VerifiedSession) -> Result<ToolContext> {
            Ok(ToolContext::new(SessionId::from_uuid(session.session_id))
                .with_org_id(HostedService::org(session)?))
        }
    }
}

/// The credentials a session's native integrations use (provider
/// connections, MCP sign-ins, GitHub, service keys), as the token's `act`.
///
/// Decisions:
/// - One tool for the typed credential operations (`CREDENTIAL_CALLS`), each run by the
///   handler its call names (`data_plane::calls`), with the v1 params, except that the
///   session, the person and the turn's input message come from the token:
///   the person whose message the shard's record says opened the turn the
///   caller names (THREAT[TM-AGENT-017]). A token with no `act` looks up as
///   no one (the agent's own credentials).
/// - Refusals keep their kind (`{"error": {"kind", "message"}}`): a
///   resolver tells a missing connection from a failed lookup by it.
/// - Credentials go straight back to the node that asked, over TLS.
pub mod credentials {
    use super::*;
    use everruns_contracts::runtime::capabilities::injected::{CREDENTIAL_CALLS, SessionActor};
    use everruns_contracts::tools::ToolExecutionResult;

    /// Its one tool.
    pub use everruns_contracts::runtime::capabilities::injected::CREDENTIAL_TOOL as TOOL;
    /// The server's name (`/injected/credentials/mcp`).
    pub use everruns_contracts::runtime::capabilities::injected::CREDENTIALS as NAME;

    struct Lookup {
        calls: Calls,
        org: OrgId,
        session: SessionId,
        actor: Option<SessionActor>,
        turn: Option<String>,
    }

    fn text(answer: Value) -> ToolExecutionResult {
        ToolExecutionResult::success(Value::String(answer.to_string()))
    }

    #[async_trait]
    impl Tool for Lookup {
        fn name(&self) -> &str {
            TOOL
        }

        fn description(&self) -> &str {
            "One credential lookup for the session, as the person who opened the turn."
        }

        fn parameters_schema(&self) -> Value {
            serde_json::json!({
                "type": "object",
                "properties": {
                    "call": { "type": "string", "enum": CREDENTIAL_CALLS },
                    "params": { "type": "object" },
                },
                "required": ["call"],
            })
        }

        async fn execute(&self, arguments: Value) -> ToolExecutionResult {
            let call = arguments["call"].as_str().unwrap_or_default();
            if !CREDENTIAL_CALLS.contains(&call) {
                return ToolExecutionResult::tool_error(format!("unknown credential {call:?}"));
            }
            let mut params = match arguments.get("params") {
                Some(Value::Object(params)) => Value::Object(params.clone()),
                _ => serde_json::json!({}),
            };
            params["session_id"] = Value::String(self.session.to_string());
            params["acting_user"] = Value::Null;
            params["input_message_id"] = Value::Null;
            bind_turn(&mut params, self.actor.as_ref(), self.turn.as_deref());
            match self.calls.answer(self.org, call, params).await {
                Ok(Answer::Value(value)) => text(serde_json::json!({ "ok": value })),
                Ok(Answer::Error { kind, message }) => {
                    text(serde_json::json!({ "error": { "kind": kind, "message": message } }))
                }
                Err(error) => {
                    tracing::warn!(call, error = %error.with_causes(), "credential lookup failed");
                    ToolExecutionResult::tool_error("Credentials are unavailable right now.")
                }
            }
        }
    }

    pub struct Credentials {
        definition: InjectedCapabilityDefinition,
        calls: Calls,
    }

    pub fn service(base_url: &str, calls: Calls) -> Credentials {
        Credentials {
            definition: InjectedCapabilityDefinition {
                capability: DeclarativeCapabilityDefinition {
                    name: NAME.to_string(),
                    display_name: Some("Credentials".to_string()),
                    description: "The credentials of a session's native integrations.".to_string(),
                    ..DeclarativeCapabilityDefinition::default()
                },
                server: InjectedServer {
                    url: InjectedCapabilities::url_for(base_url, NAME),
                    tool_timeout_ms: None,
                },
                attach: InjectedAttach::OnRequest,
                match_labels: BTreeMap::new(),
                tools: InjectedToolNames::Native,
            },
            calls,
        }
    }

    #[async_trait]
    impl InjectedCapabilityService for Credentials {
        fn definition(&self) -> &InjectedCapabilityDefinition {
            &self.definition
        }

        async fn tools(&self, session: &VerifiedSession) -> Result<Vec<Box<dyn Tool>>> {
            Ok(vec![Box::new(Lookup {
                calls: self.calls.clone(),
                org: HostedService::org(session)?,
                session: SessionId::from_uuid(session.session_id),
                actor: session.claims.act.clone(),
                turn: session.claims.turn().map(str::to_owned),
            })])
        }

        async fn tool_context(&self, session: &VerifiedSession) -> Result<ToolContext> {
            Ok(ToolContext::new(SessionId::from_uuid(session.session_id))
                .with_org_id(HostedService::org(session)?))
        }
    }
}

/// The URLs of the servers data planes call for sessions' native
/// capabilities (`injected::CONTROLLER_SERVERS`), by name, once this
/// control plane serves them to data planes; empty before.
pub fn controller_servers() -> BTreeMap<String, String> {
    super::served()
        .into_iter()
        .filter(|definition| {
            everruns_contracts::runtime::capabilities::injected::CONTROLLER_SERVERS
                .contains(&definition.capability.name.as_str())
        })
        .map(|definition| (definition.capability.name.clone(), definition.server.url))
        .collect()
}
