//! Hosted product capabilities.
//!
//! These implementations require product services, persisted state, or hosted
//! orchestration. Server and worker presets register them explicitly; the
//! standalone Framework registry does not advertise them.

#[cfg(feature = "a2a")]
pub mod a2a_delegation;
#[cfg(feature = "ag-ui")]
pub mod ag_ui_delegation;
pub mod agent_handoff;
pub mod automatic_session_titles;
pub mod background_execution;
pub mod citation_retrieval;
pub mod citation_verification;
pub mod citation_web;
pub mod data_knowledge;
pub mod delegation_result;
mod environment_file_tools;
mod environment_keep_tool;
mod environment_tools;
pub mod knowledge;
pub mod knowledge_base;
pub mod knowledge_index;
pub mod monitors;
pub mod platform;
mod platform_docs;
pub mod platform_management;
pub mod platform_native;
mod platform_skills;
pub mod plugins;
pub mod poppy_client;
pub mod published_views;
pub mod reactions;
pub mod sandbox_desktop;
mod sandbox_workspace;
pub mod session_sandbox;
pub mod session_schedule;
pub mod session_sql_database;
pub mod session_tasks;
pub mod sibling_communication;
pub mod slack;
pub mod spawn_agents;
mod subagent_helper_models;
mod subagent_spawn_args;
pub mod subagents;
pub mod threads;
pub mod user_hooks;
pub mod user_mcp;
pub mod util;

pub use everruns_core::capabilities::{
    A2A_AGENT_DELEGATION_CAPABILITY_ID, AG_UI_DELEGATION_CAPABILITY_ID, AGENT_RUN_KEY_PREFIX,
    DelegationTargetProvider, SPAWN_AGENT_CONCURRENCY_CLASS,
};
pub(crate) use everruns_core::capabilities::{
    Capability, CapabilityLocalization, CapabilityStatus, RiskLevel, SpawnMode, SystemPromptContext,
};
pub use sandbox_workspace::{ManagedSandboxWorkspace, install_sandbox_workspace};

#[cfg(feature = "a2a")]
pub use a2a_delegation::{A2aAgentDelegationCapability, SpawnAgentTool};
#[cfg(feature = "ag-ui")]
pub use ag_ui_delegation::{AgUiAgentTaskExecutor, AgUiDelegationCapability, SpawnAgUiAgentTool};
pub use agent_handoff::{
    AGENT_HANDOFF_CAPABILITY_ID, AgentHandoffCapability, SpawnAgentHandoffTool,
};
pub use background_execution::{BACKGROUND_EXECUTION_CAPABILITY_ID, BackgroundExecutionCapability};
pub use citation_retrieval::{
    CITATION_RETRIEVAL_CAPABILITY_ID, CitationRetrievalCapability, CitationRetrievalConfig,
};
pub use citation_verification::{
    CITATION_VERIFICATION_CAPABILITY_ID, CitationVerificationCapability,
    CitationVerificationConfig, VerificationMode,
};
pub use citation_web::{CITATION_WEB_CAPABILITY_ID, CitationWebCapability};
pub use data_knowledge::{DATA_KNOWLEDGE_CAPABILITY_ID, DataKnowledgeCapability};
pub use delegation_result::{
    ReportResultTool, ReportTaskProgressTool, finish_tool_for_child_session,
    report_progress_tool_for_child_session,
};
pub use everruns_contracts::capability::delegation::{
    COORDINATOR_CAPABILITY_ID, PARENT_COMMUNICATION_CAPABILITY_ID, SPAWN_AGENTS_CAPABILITY_ID,
};
pub use everruns_core::host::session_services::capabilities::session::{
    GetSessionInfoTool, SESSION_CAPABILITY_ID, SessionCapability, SessionCapabilityConfig,
    SessionTitleMutation, WriteSessionTitleTool, session_title_updated_event,
    update_session_title_with_event,
};
pub use everruns_core::host::session_services::capabilities::session_storage::{
    KvStoreTool, SESSION_STORAGE_CAPABILITY_ID, SecretStoreTool, SessionStorageCapability,
    is_internal_session_kv_key, is_internal_session_secret_name,
};
pub use knowledge_base::{
    KNOWLEDGE_BASE_CAPABILITY_ID, KnowledgeBaseCapability, KnowledgeBaseConfig,
    validate_knowledge_base_config,
};
pub use knowledge_index::{
    KNOWLEDGE_INDEX_CAPABILITY_ID, KnowledgeIndexCapability, KnowledgeIndexConfig,
    validate_knowledge_index_config,
};
pub use platform::{
    DISCOVER_DESCRIPTION as PLATFORM_DISCOVER_DESCRIPTION,
    EXECUTE_DESCRIPTION as PLATFORM_EXECUTE_DESCRIPTION, PLATFORM_CAPABILITY_ID,
    PlatformCapability, QUERY_DESCRIPTION as PLATFORM_QUERY_DESCRIPTION, discover_input_schema,
    execute_input_schema, query_input_schema,
};
pub use platform_management::{PLATFORM_MANAGEMENT_CAPABILITY_ID, PlatformManagementCapability};
pub use plugins::{
    PLUGINS_CAPABILITY_ID, PluginsCall, PluginsCapability, PluginsInvoker, PluginsInvokerExt,
};
#[cfg(feature = "poppy-client")]
pub use poppy_client::{
    ConversationState, InMemoryPoppyStore, PoppyAccount, PoppyClient, PoppyError, PoppyKey,
    PoppyPersonalAgent, PoppyStore, StoredConversation,
};
pub use poppy_client::{
    POPPY_CLIENT_CAPABILITY_ID, PoppyCall, PoppyClientCapability, PoppyInvoker, PoppyInvokerExt,
};
pub use sandbox_desktop::{SANDBOX_DESKTOP_CAPABILITY_ID, SandboxDesktopCapability};
pub use session_sandbox::{
    SESSION_SANDBOX_CAPABILITY_ID, SandboxExecTool, SandboxManageTool, SandboxReadFileTool,
    SandboxStatusTool, SandboxWriteFileTool, SessionSandboxCapability,
};
pub use session_schedule::{
    CancelScheduleTool, CreateScheduleTool, ListSchedulesTool, SESSION_SCHEDULE_CAPABILITY_ID,
    SessionScheduleCapability,
};
pub use session_sql_database::{
    SESSION_SQL_DATABASE_CAPABILITY_ID, SessionSqlDatabaseCapability, SqlExecuteTool, SqlQueryTool,
    SqlSchemaTool,
};
pub use session_tasks::{SESSION_TASKS_CAPABILITY_ID, SessionTasksCapability};
pub use sibling_communication::{
    SIBLING_COMMUNICATION_CAPABILITY_ID, SiblingCommunicationCapability,
};
pub use slack::{
    SLACK_CAPABILITY_ID, SLACK_MODEL_VIEW_CAPABILITY_ID, SlackAddReactionTool, SlackCapability,
    SlackLookupUserTool, SlackModelViewCapability, SlackUpdateMessageTool, SlackUploadFileTool,
};
pub use spawn_agents::SpawnAgentsCapability;
pub use subagents::{
    SUBAGENTS_CAPABILITY_ID, SpawnLifetime, SpawnSubagentAsAgentTool, SubagentCapability,
};
pub use threads::{
    AssignmentTaskExecutor, COORDINATOR_SYSTEM_PROMPT, CoordinatorCapability,
    THREAD_RESOLVED_DETAIL, THREADS_CAPABILITY_ID, ThreadsCapability,
};
pub use user_hooks::{USER_HOOKS_CAPABILITY_ID, UserHooksCapability};
pub use user_mcp::{
    ForwardingUserMcpStore, McpLoginPrompterExt, USER_MCP_APPROVAL_TOOLS, USER_MCP_CAPABILITY_ID,
    UserMcpCallInvoker, UserMcpCapability, UserMcpStoreExt, install_user_mcp_store,
    user_mcp_connect_enabled, user_mcp_custom_urls_allowed, user_mcp_manage_enabled,
    user_mcp_use_enabled,
};

/// Register environment-backed capabilities compiled into the hosted product.
#[cfg(feature = "environment-capabilities")]
pub fn register_environment_capabilities(
    registry: &mut everruns_core::capabilities::CapabilityRegistry,
    grade: everruns_core::DeploymentGrade,
) {
    registry.register(everruns_integrations::filesystem::FileSystemCapability);
    registry.register(everruns_integrations::bashkit::BashkitShellCapability);
    #[cfg(feature = "monty")]
    registry.register(everruns_integrations::monty::PythonCodeModeCapability::default());
    registry.register(everruns_integrations::web_fetch::WebFetchCapability::new());
    // Hosted search reads Brave keys from the session only, never the
    // process environment.
    registry.register(everruns_integrations::web_search::WebSearchCapability::default());
    registry.register(everruns_integrations::openrouter::OpenRouterServerToolsCapability);
    registry.register(everruns_core::builtins::OpenAiServerToolsCapability);

    #[cfg(not(feature = "lua"))]
    let _ = grade;
    #[cfg(feature = "lua")]
    if everruns_core::InternalFeatureFlags::for_deployment(grade).lua {
        registry.register(everruns_integrations::lua::LuaCapability);
        registry.register(everruns_integrations::lua::LuaCodeModeCapability);
    }
}

#[cfg(not(feature = "environment-capabilities"))]
fn register_environment_capabilities(
    _registry: &mut everruns_core::capabilities::CapabilityRegistry,
    _grade: everruns_core::DeploymentGrade,
) {
}

/// Register the capabilities for agents that start other agents: Spawn
/// agents, Threads, Coordinator and Sibling communication, plus
/// `a2a_agent_delegation` (Cargo feature `a2a`) and `ag_ui_delegation`
/// (Cargo feature `ag-ui`).
///
/// No feature-flag check: the opt-in is the Cargo feature plus an explicit
/// capability ref on the agent. [`register_hosted_capabilities`] calls this
/// unconditionally, and an embedder (the `everruns` framework facade) calls it
/// directly.
pub fn register_agent_delegation_capabilities(
    registry: &mut everruns_core::capabilities::CapabilityRegistry,
) {
    registry.register(SpawnAgentsCapability);
    registry.register(ThreadsCapability);
    registry.register(CoordinatorCapability);
    registry.register(SiblingCommunicationCapability);
    #[cfg(feature = "a2a")]
    registry.register(A2aAgentDelegationCapability);
    #[cfg(feature = "ag-ui")]
    registry.register(AgUiDelegationCapability);
}

/// Register every hosted product capability while preserving stable IDs,
/// configuration schemas, feature gates, and task-executor registrations:
/// [`register_node_capabilities`] plus [`register_control_plane_capabilities`].
pub fn register_hosted_capabilities(
    registry: &mut everruns_core::capabilities::CapabilityRegistry,
    grade: everruns_core::DeploymentGrade,
) {
    register_node_capabilities(registry, grade);
    register_control_plane_capabilities(registry);
}

/// Register the capabilities that run on a data plane node alone: each needs
/// only the session's own services (store, key/value and secrets, SQL
/// database, sandbox provider), the node's egress, or a key the session
/// holds. Plain agentd registers these too.
///
/// Decision (2026-12-21, agentd placement cleanup): the split between this
/// set and [`register_control_plane_capabilities`] decides what the generic
/// agentd binary can serve. A capability that reads control-plane data
/// belongs in the other set, where the control plane injects it.
pub fn register_node_capabilities(
    registry: &mut everruns_core::capabilities::CapabilityRegistry,
    grade: everruns_core::DeploymentGrade,
) {
    // Session-service capabilities (EVE-886): every one needs a host service —
    // a session store, session key/value + secret storage, a SQL database, or a
    // sandbox provider — so they are composed here rather than shipped by the
    // kernel.
    registry.register(SessionCapability);
    // Slack's model view renders the session's own Slack history for the
    // model: node-local, unlike Slack's actions, which the server serves.
    registry.register(SlackModelViewCapability);
    registry.register(automatic_session_titles::AutomaticSessionTitlesCapability);
    // No flag: adding the capability is the opt-in (react tool + setting).
    registry.register(reactions::ReactionsCapability);
    registry.register(SessionStorageCapability);
    registry.register(SessionSqlDatabaseCapability);
    // The provider-neutral Environment profile selects this capability. Keep
    // it registered even when no managed provider is configured so authored
    // profiles get an honest availability error instead of a missing-capability
    // failure. Concrete providers remain deployment-owned plugins.
    registry.register(SessionSandboxCapability);
    registry.register(sandbox_desktop::SandboxDesktopCapability);
    registry.register(BackgroundExecutionCapability);
    registry.register(SessionScheduleCapability);
    registry.register(SessionTasksCapability);
    // Spawn agents, Threads, Coordinator: no feature flag; adding the
    // capability to an agent is the opt-in. Platform Chat (main and side
    // chats) always has Threads and Coordinator.
    register_agent_delegation_capabilities(registry);
    // The hard approval gate (EVE-1140). Opt-in per agent like every guardrail;
    // decisions live in session storage, so a parked turn resumes on whichever
    // worker picks it up after a person answers.
    #[cfg(feature = "portable-builtins")]
    // `auto` mode's reviewer reads the decision service and utility model
    // from each call's context, so it is inert where neither is configured
    // and the gate then asks a person.
    registry.register(
        everruns_core::builtins::ToolApprovalCapability::new(std::sync::Arc::new(
            everruns_core::builtins::DurableToolApprover,
        ))
        .with_reviewer(std::sync::Arc::new(
            everruns_core::builtins::ModelToolReviewer,
        )),
    );
    registry.register(UserHooksCapability);
    // Inert unless the org flag lets it through to the worker snapshot.
    register_environment_capabilities(registry, grade);
    #[cfg(feature = "container-sandbox")]
    {
        let decisions = everruns_core::ExecutionFeatureDecisions::from_env(grade);
        registry.register_plugins(
            crate::container_sandbox::CAPABILITY_PLUGINS.iter(),
            |plugin| {
                plugin
                    .feature_flag
                    .is_none_or(|flag| decisions.is_enabled(flag))
            },
        );
    }
}

/// Register the capabilities that read control-plane data (org settings,
/// Knowledge, Slack installs, approved plugins, the chatting person's MCP
/// servers, published views, the model catalog). The control plane keeps
/// them all for validation and its catalog; a data plane gets only
/// [`register_control_plane_native_capabilities`], because the server serves
/// the rest over MCP.
pub fn register_control_plane_capabilities(
    registry: &mut everruns_core::capabilities::CapabilityRegistry,
) {
    register_served_capabilities(registry);
    register_control_plane_native_capabilities(registry);
}

/// The control-plane capabilities the server serves whole over MCP
/// (`injected:{id}`, native tool names). The server rewrites every agent it
/// sends a data plane to the served copy, and its runtime catalog does the
/// same for anything a node builds itself, so a data plane never runs this
/// code. Decision (2026-12-22): kept out of the data-plane registry so a
/// node needs no Everruns product code for them.
pub fn register_served_capabilities(
    registry: &mut everruns_core::capabilities::CapabilityRegistry,
) {
    // First channel adapter to implement `Capability::tools()` (EVE-1024). It
    // is inert outside a Slack-originated session: the invoker seam resolves
    // the session's Slack endpoint and fails closed when there is none.
    registry.register(SlackCapability);
    // The control plane resolves the chatting person's servers per turn.
    registry.register(UserMcpCapability);
    // The control plane's Poppy client holds the keys and runs the protocol
    // (knowledge/integrations/poppy-personal-agent.md).
    registry.register(PoppyClientCapability);
    // The control plane holds the organization's approved plugins
    // (knowledge/integrations/plugins.md).
    registry.register(PluginsCapability);
    registry.register(knowledge::KnowledgeCapability);
    registry.register(PlatformCapability);
}

/// The control-plane capabilities a data plane still runs natively: their
/// tools ask the control plane for data per call (platform commands,
/// knowledge queries) until the server serves them whole.
pub fn register_control_plane_native_capabilities(
    registry: &mut everruns_core::capabilities::CapabilityRegistry,
) {
    registry.register(DataKnowledgeCapability);
    registry.register(CitationRetrievalCapability);
    registry.register(CitationWebCapability);
    registry.register(CitationVerificationCapability);
    #[cfg(feature = "environment-capabilities")]
    {
        // The model catalog and the org's OpenRouter workspace live on the
        // control plane.
        registry.register(everruns_integrations::openrouter::ModelScoutCapability);
        registry.register(everruns_integrations::openrouter::OpenRouterWorkspaceCapability);
    }
    registry.register(PlatformManagementCapability);
    registry.register(published_views::PublishedViews);
}

/// The portable built-in capabilities every hosted registry starts from.
///
/// Split out so a composer that also registers integrations can interleave
/// them in the documented order: builtins, then integrations, then hosted
/// capabilities, so a hosted capability wins a canonical-id collision.
pub fn portable_capability_registry() -> everruns_core::capabilities::CapabilityRegistry {
    #[allow(unused_mut)]
    let mut registry = everruns_core::capabilities::CapabilityRegistry::new();
    #[cfg(feature = "portable-builtins")]
    if let Err(err) = everruns_core::builtins::register_portable_capabilities(&mut registry) {
        panic!("portable built-in catalog must have unique capability IDs: {err}");
    }
    registry
}

/// Portable builtins plus the hosted product catalog for a deployment grade.
///
/// Integration crates are not included. Enable `hosted-integration-catalog` and use
/// `integrations_catalog::oss_capability_registry_for_grade` for hosted composition.
pub fn hosted_capability_registry_for_grade(
    grade: everruns_core::DeploymentGrade,
) -> everruns_core::capabilities::CapabilityRegistry {
    let mut registry = portable_capability_registry();
    register_hosted_capabilities(&mut registry, grade);
    registry
}

/// [`hosted_capability_registry_for_grade`] using the environment grade.
pub fn hosted_capability_registry() -> everruns_core::capabilities::CapabilityRegistry {
    hosted_capability_registry_for_grade(everruns_core::DeploymentGrade::from_env())
}

/// Unified collection retrieval and browsing capability.
pub use knowledge::{KNOWLEDGE_PROMPT, KnowledgeCapability};

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(feature = "environment-capabilities", feature = "lua"))]
    #[test]
    fn lua_registration_uses_the_requested_deployment_grade() {
        const CHILD: &str = "EVERRUNS_LUA_REGISTRATION_GRADE_TEST";
        if std::env::var_os(CHILD).is_some() {
            for (deployment, expected) in [
                (everruns_core::DeploymentGrade::Dev, true),
                (everruns_core::DeploymentGrade::Prod, false),
            ] {
                let registry = hosted_capability_registry_for_grade(deployment);
                assert_eq!(registry.has("lua"), expected);
                assert_eq!(registry.has("lua_code_mode"), expected);
            }
            return;
        }
        assert!(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "capabilities::tests::lua_registration_uses_the_requested_deployment_grade",
                    "--nocapture"
                ])
                .env(CHILD, "1")
                .env("FEATURE_LUA", "dev")
                .env("DEPLOYMENT_GRADE", "prod")
                .status()
                .unwrap()
                .success()
        );
    }

    #[cfg(feature = "portable-builtins")]
    #[test]
    fn hosted_registry_has_the_hard_tool_approval_gate() {
        let registry = hosted_capability_registry_for_grade(everruns_core::DeploymentGrade::Prod);
        let capability = registry
            .get(everruns_core::builtins::TOOL_APPROVAL_CAPABILITY_ID)
            .expect("hosted registry registers tool_approval");
        assert!(
            !capability
                .before_tool_hooks(&serde_json::Value::Null)
                .is_empty()
        );
    }

    // The `a2a` and `ag-ui` Cargo features are the only things that put outbound
    // A2A / AG-UI delegation in the registry; without them the build carries no
    // client for that protocol at all.
    #[test]
    fn external_delegation_registration_follows_the_cargo_features() {
        let registry = hosted_capability_registry_for_grade(everruns_core::DeploymentGrade::Prod);
        assert!(registry.has(SPAWN_AGENTS_CAPABILITY_ID));
        assert!(registry.has(THREADS_CAPABILITY_ID));
        assert_eq!(
            registry.has(everruns_core::capabilities::A2A_AGENT_DELEGATION_CAPABILITY_ID),
            cfg!(feature = "a2a"),
        );
        assert_eq!(
            registry.has(everruns_core::capabilities::AG_UI_DELEGATION_CAPABILITY_ID),
            cfg!(feature = "ag-ui"),
        );
    }

    #[cfg(not(feature = "environment-capabilities"))]
    #[test]
    fn platform_default_does_not_link_environment_capabilities() {
        let registry = hosted_capability_registry_for_grade(everruns_core::DeploymentGrade::Prod);
        for capability_id in [
            "session_file_system",
            "bashkit_shell",
            "web_fetch",
            "model_scout",
            "openrouter_workspace",
        ] {
            assert!(!registry.has(capability_id));
        }
    }
}
