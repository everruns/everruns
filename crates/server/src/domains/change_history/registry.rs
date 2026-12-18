// What each mutating command changes.
//
// Decision: one table, keyed by wire name, instead of a `change()` override in
// each of ~170 command impls. The question "which entity does this mutation
// touch, and how" is answered for every command in one reviewable place, the
// guard test below fails on any mutating command missing from it, and a new
// command author meets the table the first time `cargo test` runs.
// `Command::change()` reads it, so a command can still override when the table
// cannot express it.
//
// `Exempt` is for mutations that are not entity changes: conversation traffic
// (messages, tool results, tasks, session files), runs and their scores,
// syncs, previews, one-off triggers. The reason string says why, so the
// exemption is reviewed rather than assumed. See the Coverage table in
// knowledge/execution/change-reasons-and-manager-context.md.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::kernel_imports::Policy;

/// The kinds of entity whose changes are recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Organization,
    OrganizationNetwork,
    OrganizationDecision,
    UserProfile,
    OrganizationAccount,
    TracingPolicy,
    TracingDestination,
    SandboxTemplate,
    Agent,
    Harness,
    Skill,
    Capability,
    CheckRule,
    /// An agent channel: how an agent is exposed (an endpoint).
    AgentChannel,
    AgentTrigger,
    /// A saved shell script an agent owns.
    AgentScript,
    Schedule,
    KnowledgeBase,
    KnowledgeEntry,
    KnowledgeIndex,
    Knowledge,
    KnowledgeIndexer,
    Memory,
    Application,
    Provider,
    Model,
    McpServer,
    Plugin,
    PluginMarketplace,
    Workspace,
    /// Recorded before the actor rename as `virtual_user`.
    #[serde(alias = "virtual_user")]
    Actor,
    /// A role set: roles actors and agents hold.
    RoleSet,
    Observer,
    ModelPreset,
    Budget,
    Eval,
    EvalCase,
    Session,
}

impl EntityKind {
    pub const ALL: &'static [EntityKind] = &[
        Self::Organization,
        Self::OrganizationNetwork,
        Self::OrganizationDecision,
        Self::UserProfile,
        Self::OrganizationAccount,
        Self::TracingPolicy,
        Self::TracingDestination,
        Self::SandboxTemplate,
        Self::Agent,
        Self::Harness,
        Self::Skill,
        Self::Capability,
        Self::CheckRule,
        Self::AgentChannel,
        Self::AgentTrigger,
        Self::AgentScript,
        Self::Schedule,
        Self::KnowledgeBase,
        Self::KnowledgeEntry,
        Self::KnowledgeIndex,
        Self::Knowledge,
        Self::KnowledgeIndexer,
        Self::Memory,
        Self::Application,
        Self::Provider,
        Self::Model,
        Self::McpServer,
        Self::Plugin,
        Self::PluginMarketplace,
        Self::Workspace,
        Self::Actor,
        Self::RoleSet,
        Self::Observer,
        Self::ModelPreset,
        Self::Budget,
        Self::Eval,
        Self::EvalCase,
        Self::Session,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Organization => "organization",
            Self::OrganizationNetwork => "organization_network",
            Self::OrganizationDecision => "organization_decision",
            Self::UserProfile => "user_profile",
            Self::OrganizationAccount => "organization_account",
            Self::TracingPolicy => "tracing_policy",
            Self::TracingDestination => "tracing_destination",
            Self::SandboxTemplate => "sandbox_template",
            Self::Agent => "agent",
            Self::Harness => "harness",
            Self::Skill => "skill",
            Self::Capability => "capability",
            Self::CheckRule => "check_rule",
            Self::AgentChannel => "agent_channel",
            Self::AgentTrigger => "agent_trigger",
            Self::AgentScript => "agent_script",
            Self::Schedule => "schedule",
            Self::KnowledgeBase => "knowledge_base",
            Self::KnowledgeEntry => "knowledge_entry",
            Self::KnowledgeIndex => "knowledge_index",
            Self::Knowledge => "knowledge",
            Self::KnowledgeIndexer => "knowledge_indexer",
            Self::Memory => "memory",
            Self::Application => "application",
            Self::Provider => "provider",
            Self::Model => "model",
            Self::McpServer => "mcp_server",
            Self::Plugin => "plugin",
            Self::PluginMarketplace => "plugin_marketplace",
            Self::Workspace => "workspace",
            Self::Actor => "actor",
            Self::RoleSet => "role_set",
            Self::Observer => "observer",
            Self::ModelPreset => "model_preset",
            Self::Budget => "budget",
            Self::Eval => "eval",
            Self::EvalCase => "eval_case",
            Self::Session => "session",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|kind| kind.as_str() == value)
    }

    /// The public id prefix of this kind, when it has one. Kinds addressed by
    /// a bare UUID (schedules, saved reports, check rules) have none and need
    /// an explicit `--kind`.
    pub fn id_prefix(self) -> Option<&'static str> {
        Some(match self {
            Self::Organization => "org",
            Self::OrganizationNetwork | Self::OrganizationDecision => return None,
            Self::UserProfile
            | Self::OrganizationAccount
            | Self::TracingPolicy
            | Self::TracingDestination => return None,
            Self::SandboxTemplate => "sbxtpl",
            Self::Agent => "agent",
            Self::Harness => "harness",
            Self::Skill => "skill",
            Self::Capability => "cap",
            Self::AgentChannel => "appchan",
            Self::AgentTrigger => "trg",
            Self::AgentScript => "scr",
            Self::KnowledgeBase => "kb",
            Self::KnowledgeEntry => "kbe",
            Self::KnowledgeIndex => "kidx",
            Self::Knowledge => "kn",
            Self::KnowledgeIndexer => return None,
            Self::Memory => "mem",
            Self::Application => "application",
            Self::Provider => "provider",
            Self::Model => "model",
            Self::McpServer => "mcp",
            Self::Plugin => "plugin",
            Self::PluginMarketplace => "plgmkt",
            Self::Workspace => "wsp",
            Self::Actor => "identity",
            Self::RoleSet => "roleset",
            Self::Observer => "observer",
            Self::ModelPreset => return None,
            Self::Budget => "bdgt",
            Self::Eval => "eval",
            Self::EvalCase => "evalcase",
            Self::Session => "session",
            Self::CheckRule | Self::Schedule => return None,
        })
    }

    /// The kind a prefixed public id names, if any.
    pub fn from_ref(entity_ref: &str) -> Option<Self> {
        let (prefix, _) = entity_ref.split_once('_')?;
        Self::ALL
            .iter()
            .copied()
            .find(|kind| kind.id_prefix() == Some(prefix))
    }

    /// Policy that may read this kind's history: the kind's own view policy,
    /// so history is visible exactly where the entity is.
    pub fn view_policy(self) -> &'static Policy {
        use crate::domains::*;
        match self {
            Self::Organization => &organizations::settings::ORGANIZATION_VIEW,
            Self::OrganizationNetwork => {
                &organizations::egress_allowlist::ORG_EGRESS_ALLOWLIST_VIEW
            }
            Self::OrganizationDecision => &models::LLM_MODEL_VIEW,
            Self::OrganizationAccount => {
                &organizations::provider_accounts::ORG_PROVIDER_ACCOUNTS_VIEW
            }
            Self::TracingPolicy | Self::TracingDestination => {
                &trace_exports::commands::TRACING_MANAGE
            }
            Self::SandboxTemplate => &harnesses::HARNESS_VIEW,
            Self::UserProfile => &users::profile::OWN_PROFILE,
            Self::Agent
            | Self::CheckRule
            | Self::AgentChannel
            | Self::AgentTrigger
            | Self::AgentScript => &agents::AGENT_VIEW,
            Self::Harness => &harnesses::HARNESS_VIEW,
            Self::Skill => &skills::SKILL_VIEW,
            Self::Capability => &capabilities::CAPABILITY_VIEW,
            Self::Schedule => &schedules::SCHEDULE_VIEW,
            Self::KnowledgeBase | Self::KnowledgeEntry => &knowledge_bases::KNOWLEDGE_BASE_VIEW,
            Self::KnowledgeIndex => &knowledge_indexes::KNOWLEDGE_INDEX_VIEW,
            Self::Knowledge | Self::KnowledgeIndexer => &knowledge::VIEW,
            Self::Memory => &memory::MEMORY_VIEW,
            Self::Application => &applications::APPLICATION_VIEW,
            Self::Provider => &providers::LLM_PROVIDER_VIEW,
            Self::Model => &models::LLM_MODEL_VIEW,
            Self::McpServer => &mcp_servers::MCP_SERVER_VIEW,
            Self::Plugin | Self::PluginMarketplace => &plugins::PLUGIN_VIEW,
            Self::Workspace => &workspaces::WORKSPACE_VIEW,
            Self::Actor => &actors::ACTOR_VIEW,
            Self::RoleSet => &roles::ROLE_VIEW,
            Self::Observer => &observers::service::OBSERVER_VIEW,
            Self::ModelPreset => &models::LLM_MODEL_VIEW,
            Self::Budget => &budgets::BUDGET_VIEW,
            Self::Eval | Self::EvalCase => &evals::service::EVAL_VIEW,
            // Session metadata is private to its participants, which a role
            // policy cannot express; `history list` also checks the session.
            Self::Session => &sessions::service::SESSION_VIEW,
        }
    }

    /// Policy of the people who manage this kind: who may read and write its
    /// manager context. The kind's own manage policy, so notes addressed to
    /// managers reach exactly the people who can act on them.
    pub fn manage_policy(self) -> &'static Policy {
        use crate::domains::*;
        match self {
            Self::Organization => &organizations::settings::ORGANIZATION_MANAGE,
            Self::TracingPolicy | Self::TracingDestination => {
                &trace_exports::commands::TRACING_MANAGE
            }
            Self::OrganizationNetwork => {
                &organizations::egress_allowlist::ORG_EGRESS_ALLOWLIST_MANAGE
            }
            Self::OrganizationDecision => &models::LLM_MODEL_MANAGE,
            Self::OrganizationAccount => {
                &organizations::provider_accounts::ORG_PROVIDER_ACCOUNTS_VIEW
            }
            Self::SandboxTemplate => &harnesses::HARNESS_MANAGE,
            Self::UserProfile => &users::profile::OWN_PROFILE,
            Self::Agent | Self::AgentChannel | Self::AgentTrigger | Self::AgentScript => {
                &agents::AGENT_MANAGE
            }
            Self::CheckRule => &agents::check_rules::AGENT_CHECKS_MANAGE,
            Self::Harness => &harnesses::HARNESS_MANAGE,
            Self::Skill => &skills::SKILL_MANAGE,
            Self::Capability => &capabilities::CAPABILITY_MANAGE,
            Self::Schedule => &schedules::SCHEDULE_MANAGE,
            Self::KnowledgeBase | Self::KnowledgeEntry => &knowledge_bases::KNOWLEDGE_BASE_MANAGE,
            Self::KnowledgeIndex => &knowledge_indexes::KNOWLEDGE_INDEX_MANAGE,
            Self::Knowledge | Self::KnowledgeIndexer => &knowledge::MANAGE,
            Self::Memory => &memory::MEMORY_MANAGE,
            Self::Application => &applications::APPLICATION_MANAGE,
            Self::Provider => &providers::LLM_PROVIDER_MANAGE,
            Self::Model => &models::LLM_MODEL_MANAGE,
            Self::McpServer => &mcp_servers::MCP_SERVER_MANAGE,
            Self::Plugin | Self::PluginMarketplace => &plugins::PLUGIN_MANAGE,
            Self::Workspace => &workspaces::WORKSPACE_MANAGE,
            Self::Actor => &actors::ACTOR_MANAGE,
            Self::RoleSet => &roles::ROLE_MANAGE,
            Self::Observer => &observers::service::OBSERVER_MANAGE,
            Self::ModelPreset => &models::LLM_MODEL_MANAGE,
            Self::Budget => &budgets::BUDGET_MANAGE,
            Self::Eval | Self::EvalCase => &evals::service::EVAL_MANAGE,
            Self::Session => &sessions::service::SESSION_MANAGE,
        }
    }

    /// Whether this kind carries manager context. Knowledge base entries and
    /// eval cases are content, not things a manager configures: notes about
    /// them belong on the parent. Sessions have their own lifecycle and are not
    /// managed in this sense.
    pub fn has_manager_context(self) -> bool {
        !matches!(
            self,
            Self::KnowledgeEntry
                | Self::KnowledgeIndexer
                | Self::EvalCase
                | Self::Session
                | Self::UserProfile
        )
    }

    /// The read command that fetches one entity of this kind by its ref alone,
    /// and that command's id param. Used to confirm an entity exists, and is
    /// visible to the caller, before anything is written about it. Kinds whose
    /// read needs a parent id (channels, triggers, check rules) have none.
    pub fn lookup(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Self::Organization => ("get_org", "org"),
            Self::OrganizationNetwork => ("get_org_egress_allowlist", "org"),
            Self::OrganizationDecision => ("get_org_decision_settings", "org"),
            Self::UserProfile => ("get_account_profile", "id"),
            Self::OrganizationAccount => ("get_organization_account", "id"),
            Self::TracingPolicy => ("get_tracing_policy", "id"),
            Self::TracingDestination => ("get_tracing_destination_metadata", "id"),
            Self::SandboxTemplate => ("get_sandbox_template_metadata", "id"),
            Self::Agent => ("get_agent", "id"),
            Self::Harness => ("get_harness", "id"),
            Self::Skill => ("get_skill", "id"),
            Self::Capability => ("get_declarative_capability", "id"),
            Self::Schedule => ("get_schedule", "schedule_id"),
            Self::KnowledgeBase => ("get_knowledge_base", "kb_id"),
            Self::KnowledgeIndex => ("get_knowledge_index", "index_id"),
            Self::Knowledge => ("get_knowledge", "collection_id"),
            Self::Memory => ("get_memory", "memory_id"),
            Self::Application => ("get_application", "application_id"),
            Self::Provider => ("get_provider", "id"),
            Self::Model => ("get_model", "id"),
            Self::McpServer => ("get_mcp_server", "id"),
            Self::Plugin => ("get_plugin", "id"),
            Self::PluginMarketplace => ("get_plugin_marketplace", "id"),
            Self::Workspace => ("get_workspace", "workspace_id"),
            Self::Actor => ("get_actor", "id"),
            Self::RoleSet => ("get_role_set", "id"),
            Self::Observer => ("get_observer", "observer_id"),
            Self::ModelPreset => ("get_model_preset", "id"),
            Self::Budget => ("get_budget", "budget_id"),
            Self::Eval => ("get_eval", "eval_id"),
            Self::Session => ("get_session", "session_id"),
            Self::CheckRule
            | Self::AgentChannel
            | Self::AgentTrigger
            | Self::AgentScript
            | Self::KnowledgeEntry
            | Self::KnowledgeIndexer
            | Self::EvalCase => return None,
        })
    }
}

/// What a recorded change did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangeAction {
    Baseline,
    Created,
    Updated,
    Deleted,
    Restored,
    Forked,
    Imported,
    ContextUpdated,
    Attached,
    Detached,
    Archived,
    Unarchived,
    Published,
    Unpublished,
    Suspended,
    Resumed,
    Paused,
    Disabled,
}

impl ChangeAction {
    pub const ALL: &'static [ChangeAction] = &[
        Self::Baseline,
        Self::Created,
        Self::Updated,
        Self::Deleted,
        Self::Restored,
        Self::Forked,
        Self::Imported,
        Self::ContextUpdated,
        Self::Attached,
        Self::Detached,
        Self::Archived,
        Self::Unarchived,
        Self::Published,
        Self::Unpublished,
        Self::Suspended,
        Self::Resumed,
        Self::Paused,
        Self::Disabled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Baseline => "baseline",
            Self::Created => "created",
            Self::Updated => "updated",
            Self::Deleted => "deleted",
            Self::Restored => "restored",
            Self::Forked => "forked",
            Self::Imported => "imported",
            Self::ContextUpdated => "context_updated",
            Self::Attached => "attached",
            Self::Detached => "detached",
            Self::Archived => "archived",
            Self::Unarchived => "unarchived",
            Self::Published => "published",
            Self::Unpublished => "unpublished",
            Self::Suspended => "suspended",
            Self::Resumed => "resumed",
            Self::Paused => "paused",
            Self::Disabled => "disabled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|action| action.as_str() == value)
    }
}

/// Where the changed entity's id is found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectId {
    CallerOrg,
    /// A top-level field of the params (update, delete: the id is an input).
    Param(&'static str),
    /// A top-level field of the output (create: the id exists only after).
    Output(&'static str),
}

/// What a command changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Read-only.
    None,
    /// A mutating command nobody has classified yet. The guard rejects it.
    Undeclared,
    /// A mutation that is not an entity change, and why.
    Exempt(&'static str),
    /// A change to one entity.
    Subject {
        kind: EntityKind,
        action: ChangeAction,
        id: SubjectId,
    },
}

/// `Command::change()`'s default: reads change nothing, writes are looked up.
pub fn default_for(read_only: bool, name: &str) -> Change {
    if read_only {
        Change::None
    } else {
        declared(name)
    }
}

/// The declaration for a mutating command, by wire name.
pub fn declared(name: &str) -> Change {
    use ChangeAction::*;
    use EntityKind as K;
    use SubjectId::{Output, Param};

    const fn on(kind: EntityKind, action: ChangeAction, id: SubjectId) -> Change {
        Change::Subject { kind, action, id }
    }
    const ID: SubjectId = Output("id");

    match name {
        // Agents and what hangs off them.
        "create_agent" | "copy_agent" | "adopt_agent_example" => on(K::Agent, Created, ID),
        "import_agent" | "adopt_agent_source" => on(K::Agent, Imported, ID),
        "save_agent_setup" => on(K::Agent, Updated, Param("agent_id")),
        "start_agent_setup" => on(K::Agent, Resumed, Param("agent_id")),
        "connect_agent_source" => on(K::Agent, Attached, Param("agent_id")),
        "disconnect_agent_source" => on(K::Agent, Detached, Param("agent_id")),
        "sync_agent_source" => {
            Change::Exempt("queues reconciliation; the import records the actual change")
        }
        "update_agent" | "upsert_agent" => on(K::Agent, Updated, ID),
        "replace_agent_view" => {
            Change::Exempt("view settings have their own revision-checked lifecycle")
        }
        "set_session_agent_view_preference" => Change::Exempt("private viewer preference"),
        "delete_agent" | "destroy_agent" => on(K::Agent, Deleted, Param("id")),
        "pause_agent" => on(K::Agent, Suspended, ID),
        "resume_agent" => on(K::Agent, Resumed, ID),
        "set_agent_avatar" | "generate_agent_avatar" => on(K::Agent, Updated, Param("agent_id")),
        "create_agent_credential_binding" => on(K::Agent, Attached, Param("agent_id")),
        "disconnect_agent_github" => on(K::Agent, Detached, Param("agent_id")),
        "revoke_agent_mcp_connection" => on(K::Agent, Detached, Param("id")),
        "use_agent_everruns_app" => on(K::Agent, Attached, Param("agent_id")),
        "set_agent_github_as_helper" => on(K::Agent, Updated, Param("agent_id")),
        "set_agent_helper_connection" => on(K::Agent, Updated, Param("agent_id")),
        "connect_agent_github" => {
            Change::Exempt("starts GitHub's install flow; GitHub's callback records the connection")
        }
        "upsert_agent_check_rule" => on(K::CheckRule, Updated, Param("rule_id")),
        "delete_agent_check_rule" => on(K::CheckRule, Deleted, Param("rule_id")),
        "analyze_agent"
        | "draft_agent"
        | "plan_agent_costs"
        | "preview_agent"
        | "diff_agent_package"
        | "validate_agent_package" => {
            Change::Exempt("advisory: computes a result without changing anything")
        }
        "trigger_agent_health_check" => Change::Exempt("a health-check run, not a change"),
        "export_agent" => Change::Exempt("an export reads the agent"),

        "create_agent_channel" => on(K::AgentChannel, Created, ID),
        "update_agent_channel" => on(K::AgentChannel, Updated, ID),
        "publish_agent_channel" => on(K::AgentChannel, Published, ID),
        "unpublish_agent_channel" => on(K::AgentChannel, Unpublished, ID),
        "delete_agent_channel" => on(K::AgentChannel, Deleted, Param("channel_id")),
        "trigger_agent_channel" => Change::Exempt("a manual fire, not a change"),
        // Agent keys are recorded on the channel they open; the secret never is.
        "create_agent_key" => on(K::AgentChannel, Attached, Param("channel_id")),
        "rotate_agent_key" => on(K::AgentChannel, Updated, Param("channel_id")),
        "revoke_agent_key" => on(K::AgentChannel, Detached, Param("channel_id")),

        "create_agent_trigger" => on(K::AgentTrigger, Created, ID),
        "update_agent_trigger" => on(K::AgentTrigger, Updated, ID),
        "delete_agent_trigger" => on(K::AgentTrigger, Deleted, Param("trigger_id")),
        "trigger_agent_trigger" => Change::Exempt("a manual fire, not a change"),

        "create_agent_script" => on(K::AgentScript, Created, ID),
        "update_agent_script" => on(K::AgentScript, Updated, ID),
        "delete_agent_script" => on(K::AgentScript, Deleted, Param("script_id")),

        "create_schedule" => on(K::Schedule, Created, ID),
        "update_schedule" => on(K::Schedule, Updated, Param("schedule_id")),
        "pause_schedule" => on(K::Schedule, Paused, Param("schedule_id")),
        "resume_schedule" => on(K::Schedule, Resumed, Param("schedule_id")),
        "delete_schedule" => on(K::Schedule, Deleted, Param("schedule_id")),
        "trigger_schedule" => Change::Exempt("a manual fire, not a change"),

        // Agent definition building blocks.
        "create_harness" | "copy_harness" | "adopt_harness_example" => on(K::Harness, Created, ID),
        "update_harness" => on(K::Harness, Updated, ID),
        "delete_harness" | "destroy_harness" => on(K::Harness, Deleted, Param("id")),
        "preview_harness" => {
            Change::Exempt("advisory: computes a result without changing anything")
        }

        "create_skill" => on(K::Skill, Created, ID),
        "update_skill" => on(K::Skill, Updated, ID),
        "delete_skill" | "destroy_skill" => on(K::Skill, Deleted, Param("id")),

        "create_declarative_capability" => on(K::Capability, Created, ID),
        "update_declarative_capability" => on(K::Capability, Updated, ID),
        "delete_declarative_capability" | "destroy_declarative_capability" => {
            on(K::Capability, Deleted, Param("id"))
        }
        "dry_run_guardrails" => {
            Change::Exempt("advisory: computes a result without changing anything")
        }

        // Knowledge.
        "create_knowledge_base" => on(K::KnowledgeBase, Created, ID),
        "update_knowledge_base" => on(K::KnowledgeBase, Updated, ID),
        "delete_knowledge_base" => on(K::KnowledgeBase, Deleted, Param("kb_id")),
        "import_okf_bundle" => on(K::KnowledgeBase, Imported, Param("kb_id")),
        "create_knowledge_entry" => on(K::KnowledgeEntry, Created, ID),
        "update_knowledge_entry" => on(K::KnowledgeEntry, Updated, ID),
        "delete_knowledge_entry" => on(K::KnowledgeEntry, Deleted, Param("entry_id")),

        "create_knowledge_index" => on(K::KnowledgeIndex, Created, ID),
        "update_knowledge_index" => on(K::KnowledgeIndex, Updated, ID),
        "delete_knowledge_index" => on(K::KnowledgeIndex, Deleted, Param("index_id")),
        "sync_knowledge_index" => Change::Exempt("a sync run refreshes content, not configuration"),

        "create_knowledge" => on(K::Knowledge, Created, ID),
        "update_knowledge" | "add_knowledge_source" => {
            on(K::Knowledge, Updated, Param("collection_id"))
        }
        "archive_knowledge" => on(K::Knowledge, Deleted, Param("collection_id")),
        "create_knowledge_indexer" => on(K::KnowledgeIndexer, Created, ID),
        "sync_knowledge" => {
            Change::Exempt("queues source refresh and derived indexing, not configuration")
        }
        "write_knowledge_file" | "delete_knowledge_file" | "update_knowledge_file_metadata" => {
            Change::Exempt(
                "file content and metadata use immutable versions; file lifecycle uses catalog state",
            )
        }

        "create_application" => on(K::Application, Created, ID),
        "update_application" | "set_application_status" | "create_application_resource" => {
            on(K::Application, Updated, Param("application_id"))
        }
        "create_memory" => on(K::Memory, Created, ID),
        "update_memory" => on(K::Memory, Updated, ID),
        "delete_memory" => on(K::Memory, Deleted, Param("memory_id")),
        "sync_memory_now" => Change::Exempt("a sync run refreshes content, not configuration"),

        // Connections.
        "create_provider" => on(K::Provider, Created, ID),
        "update_provider" => on(K::Provider, Updated, ID),
        "delete_provider" => on(K::Provider, Deleted, Param("id")),
        "check_provider_credentials" => Change::Exempt("a credential check, not a change"),
        "sync_provider_models" => Change::Exempt("a sync run refreshes the model list"),
        "review_provider_models" => {
            Change::Exempt("marks discovered models as seen, not a configuration change")
        }

        "create_model" => on(K::Model, Created, ID),
        "update_model" => on(K::Model, Updated, ID),
        "delete_model" => on(K::Model, Deleted, Param("id")),
        "set_org_egress_allowlist" => on(K::OrganizationNetwork, Updated, Param("org")),
        "set_org_egress_allowlist_grant" => {
            Change::Exempt("an organization setting, recorded in the management audit log")
        }
        "set_default_decision_model" => on(K::OrganizationDecision, Updated, SubjectId::CallerOrg),
        // Not versioned yet: it would need its own entity kind and snapshot reader.
        "set_default_image_model" => {
            Change::Exempt("an organization default, read back through images-default")
        }

        "create_mcp_server" => on(K::McpServer, Created, ID),
        "update_mcp_server" => on(K::McpServer, Updated, ID),
        "delete_mcp_server" | "destroy_mcp_server" => on(K::McpServer, Deleted, Param("id")),
        "check_mcp_server_connection" => Change::Exempt("a reachability check, not a change"),
        // A tool's risk label is part of the server's configuration.
        "set_mcp_tool_label" => on(K::McpServer, Updated, Param("id")),
        "suggest_mcp_tool_labels" => {
            Change::Exempt("advisory: stores suggestions a person must confirm")
        }

        "install_plugin" => on(K::Plugin, Created, ID),
        "patch_installed_plugin" | "update_plugin" => on(K::Plugin, Updated, ID),
        "uninstall_plugin" => on(K::Plugin, Deleted, Param("id")),
        "create_plugin_marketplace" => on(K::PluginMarketplace, Created, ID),
        "update_plugin_marketplace" => on(K::PluginMarketplace, Updated, ID),
        "delete_plugin_marketplace" => on(K::PluginMarketplace, Deleted, Param("id")),
        "sync_plugin_marketplace" => Change::Exempt("a sync run refreshes the catalog"),

        "apply_model_selection" | "undo_model_selection" => Change::Exempt(
            "Each model update records its own revision in the shared batch transaction",
        ),
        // Organization.
        "update_org" => on(K::Organization, Updated, Param("org")),
        "update_sandbox_template_metadata" => on(K::SandboxTemplate, Updated, Param("id")),
        "start_sandbox_template_build"
        | "cancel_sandbox_template_build"
        | "discard_sandbox_template_build" => {
            Change::Exempt("build attempts and provider artifact cleanup are operational state")
        }
        "apply_sandbox_template_build" => Change::Exempt(
            "records its resolved parent template through RestChange with the original caller and context",
        ),
        "update_tracing_destination_metadata" => on(K::TracingDestination, Updated, Param("id")),
        "update_tracing_policy" => on(K::TracingPolicy, Updated, Param("id")),
        "update_organization_account_name" => on(K::OrganizationAccount, Updated, Param("id")),
        "update_account_profile" => on(K::UserProfile, Updated, Param("id")),
        "update_workspace" => on(K::Workspace, Updated, ID),
        "delete_workspace" => on(K::Workspace, Deleted, Param("workspace_id")),

        "create_actor" => on(K::Actor, Created, ID),
        "create_role_set" => on(K::RoleSet, Created, ID),
        "update_role_set" | "assign_role" | "remove_role" => on(K::RoleSet, Updated, Param("id")),
        "delete_role_set" => on(K::RoleSet, Deleted, Param("id")),
        "update_actor" | "update_own_actor_profile" => on(K::Actor, Updated, ID),
        "delete_actor" | "destroy_actor" => on(K::Actor, Deleted, Param("id")),

        "create_observer" => on(K::Observer, Created, ID),
        "update_observer" => on(K::Observer, Updated, ID),
        "delete_observer" => on(K::Observer, Deleted, Param("observer_id")),
        "create_model_preset" => on(K::ModelPreset, Created, ID),
        "update_model_preset" => on(K::ModelPreset, Updated, ID),
        "delete_model_preset" => on(K::ModelPreset, Deleted, Param("id")),
        "apply_model_preset" => Change::Exempt(
            "copies models into the organization defaults; update_org records that change",
        ),
        "review_observer_score" | "review_org_quality_monitoring_score" => {
            Change::Exempt("a review annotates one derived score, not the observer")
        }
        "backfill_observer" => {
            Change::Exempt("a backfill queues scores, the observer is unchanged")
        }

        "create_budget" => on(K::Budget, Created, ID),
        "update_budget" => on(K::Budget, Updated, ID),
        "delete_budget" => on(K::Budget, Deleted, Param("budget_id")),
        "top_up_budget" => Change::Exempt("a balance movement, recorded in the budget ledger"),
        "resume_session_budgets" => Change::Exempt("resumes sessions a budget paused"),
        "create_cost_rate" | "retire_cost_rate" => Change::Exempt(
            "the price list is append-only; each row keeps its own reason and author",
        ),
        "update_cost_settings" => {
            Change::Exempt("an organization setting with no entity history of its own")
        }

        // Evaluation.
        "create_eval" => on(K::Eval, Created, ID),
        "update_eval" => on(K::Eval, Updated, ID),
        "delete_eval" => on(K::Eval, Deleted, Param("eval_id")),
        "import_atif_trajectories" | "import_eval_samples" => {
            on(K::Eval, Imported, Param("eval_id"))
        }
        "create_eval_case" | "accept_eval_proposal" => on(K::EvalCase, Created, ID),
        "propose_eval_cases" | "dismiss_eval_proposal" => Change::Exempt(
            "Eval Builder suggestions are not configuration until accepted as a case",
        ),
        "update_finding_fix" | "reject_finding_fix" => {
            Change::Exempt("a suggested fix is not configuration until it is applied")
        }
        "apply_finding_fix" => {
            Change::Exempt("applies through update_agent, which records the agent's new revision")
        }
        "update_eval_case" => on(K::EvalCase, Updated, ID),
        "delete_eval_case" => on(K::EvalCase, Deleted, Param("case_id")),
        "create_eval_run"
        | "cancel_eval_run"
        | "import_eval_run"
        | "create_eval_experiment"
        | "check_finding_fix" => Change::Exempt("eval runs are results, not configuration"),
        "bulk_update_eval_run_scores" | "update_eval_result_scores" => {
            Change::Exempt("scores are results, not configuration")
        }
        "create_eval_run_share" | "revoke_eval_run_share" | "export_eval_run_dataset" => {
            Change::Exempt("sharing or exporting a run's results")
        }

        // Sessions: their metadata is recorded, their contents are not.
        "create_session" => on(K::Session, Created, ID),
        "fork_session" => on(K::Session, Forked, ID),
        "update_session" | "pin_session" | "unpin_session" => {
            on(K::Session, Updated, Param("session_id"))
        }
        "archive_session" => on(K::Session, Archived, Param("session_id")),
        "unarchive_session" => on(K::Session, Unarchived, Param("session_id")),
        "delete_session" => on(K::Session, Deleted, Param("session_id")),
        "add_session_participant" => on(K::Session, Attached, Param("session_id")),
        "leave_session_participant" => on(K::Session, Detached, Param("session_id")),
        "ensure_platform_chat" => Change::Exempt("finds or opens the caller's own Platform Chat"),
        "cancel_session" => Change::Exempt("turn control, not a change to the session"),
        "create_message" | "submit_tool_results" => {
            Change::Exempt("conversation traffic, kept in the session's events")
        }
        "set_message_feedback" => {
            Change::Exempt("a person's rating of a reply, not a change to the session")
        }
        "add_message_reaction" | "remove_message_reaction" => {
            Change::Exempt("conversation traffic, kept in the session's events")
        }
        "cancel_session_task"
        | "post_session_task_message"
        | "create_task_push_config"
        | "delete_task_push_config" => Change::Exempt("task traffic inside a session"),
        "create_workspace_file"
        | "update_workspace_file"
        | "delete_workspace_file"
        | "copy_workspace_file"
        | "move_workspace_file"
        | "grep_workspace_files"
        | "search_workspace_files"
        | "stat_workspace_file" => Change::Exempt("session files are the session's working state"),
        "worker_roles" => Change::Exempt(
            "a turn's role lookup; a change made in conversation keeps who made it on the assignment row",
        ),
        "worker_create_session_schedule" | "worker_cancel_session_schedule" => {
            Change::Exempt("the agent's own schedules are the session's working state")
        }
        "register_external_agent" | "disable_external_agent" => Change::Exempt(
            "external execution credentials are not authored Agent configuration; sanitized management audit records the change",
        ),
        "worker_register_session_resource"
        | "worker_update_session_resource_status"
        | "worker_deregister_session_resource" => {
            Change::Exempt("the runtime's resource registry is the session's working state")
        }
        "worker_upsert_leased_resource" | "worker_release_leased_resource" => {
            Change::Exempt("the runtime's leased resources are the session's working state")
        }
        "worker_set_session_storage_value"
        | "worker_take_session_storage_value"
        | "worker_delete_session_storage_value"
        | "worker_set_session_secret"
        | "worker_delete_session_secret" => {
            Change::Exempt("the runtime's session storage is the session's working state")
        }
        // POST only because the answer carries plaintext; it reads, never writes.
        "worker_resolve_bound_secrets" => {
            Change::Exempt("reads bound secrets for the shell's HTTP layer; changes nothing")
        }
        // Never `Subject`: a recorded change captures the params, and these
        // carry credential material (TM-AUTHZ-023).
        "worker_invalidate_mcp_connection" => {
            Change::Exempt("drops a grant the remote server rejected; credential state")
        }
        "worker_code_execution" => Change::Exempt(
            "private interpreter snapshots and effect records must not enter public history",
        ),
        "worker_dreaming_state" => Change::Exempt(
            "private runtime maintenance and reservations; payload-free activity is recorded separately",
        ),
        "worker_create_session_task"
        | "worker_update_session_task"
        | "worker_request_cancel_session_task"
        | "worker_record_session_task_message" => {
            Change::Exempt("the runtime's own tasks are the session's working state")
        }
        // Never `Subject`: the agent's Poppy traffic to a company, with keys
        // and tokens the params must not carry into history.
        "worker_poppy_call" => {
            Change::Exempt("the agent's own conversation with a company, not configuration")
        }
        "set_my_plugin_choice" => Change::Exempt(
            "a person's own plugin preference, like a profile setting, not shared configuration",
        ),
        "worker_plugins_call" => Change::Exempt(
            "a plugin loaded into one chat is the session's working state, not configuration",
        ),
        "create_session_database"
        | "delete_session_database"
        | "manage_session_sandbox"
        | "batch_set_session_secrets"
        | "delete_session_secret"
        | "set_session_approval_mode"
        | "remove_session_mcp_server" => {
            Change::Exempt("session resources are the session's working state")
        }

        "create_application_agent_grant"
        | "create_application_participant_grant"
        | "revoke_application_agent_grant"
        | "update_application_participant" => Change::Exempt(
            "Application authority has atomic payload-free application_access_audit entries; installation secrets never enter entity history",
        ),
        "create_scoped_credential"
        | "revoke_scoped_credential"
        | "grant_resource_access"
        | "revoke_resource_grant" => Change::Exempt(
            "credential ownership and grants have atomic payload-free resource_access_audit entries",
        ),
        "worker_credentials" => Change::Exempt(
            "runtime credential operations are write-only and use payload-free resource audit",
        ),
        "mark_notification_viewed" => Change::Exempt("read state of the caller's own inbox"),
        // Rooms keep their own ordered change feed (`room_events`), which
        // records every one of these with who did it.
        "create_room" | "update_room" | "archive_room" | "add_room_member"
        | "update_room_member" | "remove_room_member" => {
            Change::Exempt("rooms record their own changes in the room's event feed")
        }
        "post_room_message"
        | "edit_room_message"
        | "delete_room_message"
        | "react_to_room_message"
        | "pin_room_message" => Change::Exempt("room conversation traffic, not configuration"),
        // Room files keep every version, with its author, in `room_file_versions`.
        "write_room_file" | "edit_room_file" | "move_room_file" | "delete_room_file"
        | "restore_room_file" => {
            Change::Exempt("room files keep their own version history with authors")
        }
        // Room memory keeps every entry (nothing is purged) and records each
        // write in the room's event feed.
        "remember_room_fact"
        | "forget_room_memory_entry"
        | "ingest_room_note"
        | "publish_session_to_room" => {
            Change::Exempt("room memory keeps every entry and records writes in the room's feed")
        }
        "mark_room_read" | "read_room_unread" => {
            Change::Exempt("read state of the caller's own room position")
        }
        "check_health_issue" | "snooze_health_issue" | "dismiss_health_issue" => {
            Change::Exempt("triage state of a health issue, not configuration")
        }
        "take_finding_action" | "undo_finding_action" => Change::Exempt(
            "pauses or resumes a schedule; recorded on the finding as a finding action",
        ),
        "run_health_issue_fixer" => Change::Exempt(
            "repairs an integration or pauses a schedule; recorded on the issue as a finding action",
        ),

        _ => Change::Undeclared,
    }
}

/// Whether `Command::run` holds a command's mutation, its history entry and
/// its idempotency record in one transaction
/// (`crate::storage::transaction`): every recorded entity change does, except
/// the commands below, whose `execute` does long or external work that must
/// not hold a database connection and row locks open, or writes through a
/// second store a rollback could not undo. Those keep committing as they go
/// and record history after, as before.
pub fn transactional(read_only: bool, name: &str, change: Change) -> bool {
    if read_only || !matches!(change, Change::Subject { .. }) {
        return false;
    }
    !matches!(
        name,
        // Inline model discovery against the provider's API.
        "create_provider" | "update_provider"
        // OAuth catalog presets: discovery and client registration against the
        // server, recorded by a task on its own connection after the save.
        | "create_mcp_server" | "update_mcp_server"
        // Git or URL fetches through egress.
        | "install_plugin" | "update_plugin"
        | "create_plugin_marketplace" | "update_plugin_marketplace"
        // The durable schedule store writes on its own connection.
        | "create_schedule" | "update_schedule" | "pause_schedule" | "resume_schedule"
        | "delete_schedule"
        | "create_agent_trigger" | "update_agent_trigger" | "delete_agent_trigger"
        // Session lifecycle: workflows, sandboxes and starter turns.
        | "create_session" | "fork_session" | "delete_session"
        // Uninstalls the agent's GitHub App through GitHub's API.
        | "disconnect_agent_github"
        // Composes channel and trigger creation from a package.
        | "import_agent"
        | "connect_agent_source"
        // Decodes and resizes an image (CPU) before the write.
        | "set_agent_avatar"
        // Calls the image provider (up to a minute) before the write.
        | "generate_agent_avatar"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_actions_round_trip_through_their_names() {
        for kind in EntityKind::ALL {
            assert_eq!(EntityKind::parse(kind.as_str()), Some(*kind));
            let json = serde_json::to_value(kind).unwrap();
            assert_eq!(json, kind.as_str());
        }
        for action in ChangeAction::ALL {
            assert_eq!(ChangeAction::parse(action.as_str()), Some(*action));
            assert_eq!(serde_json::to_value(action).unwrap(), action.as_str());
        }
    }

    #[test]
    fn a_prefixed_ref_names_its_kind() {
        assert_eq!(
            EntityKind::from_ref("agent_01933b5a000070008000000000000001"),
            Some(EntityKind::Agent)
        );
        assert_eq!(
            EntityKind::from_ref("kbe_01933b5a000070008000000000000001"),
            Some(EntityKind::KnowledgeEntry)
        );
        assert_eq!(
            EntityKind::from_ref("01933b5a-0000-7000-8000-000000000001"),
            None
        );
        assert_eq!(EntityKind::from_ref("support-agent"), None);
    }

    #[test]
    fn id_prefixes_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for kind in EntityKind::ALL {
            if let Some(prefix) = kind.id_prefix() {
                assert!(seen.insert(prefix), "{prefix} is claimed twice");
            }
        }
    }
}
