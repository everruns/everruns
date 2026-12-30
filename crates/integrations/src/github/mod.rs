#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! GitHub capabilities for Everruns.
//!
//! This crate registers three capabilities through Everruns' inventory plugin
//! system:
//!
//! - `github` gives the host agent tools for one pull request at a time: read
//!   it, read its size-capped diff, and keep one managed comment on it up to
//!   date. This is what a pull request summarizer or reviewer agent uses.
//! - `github_scout` is blueprint-only: it adds no host tools and contributes the
//!   `github_scout` agent blueprint.
//! - `repositories` is the set of repositories a session works on: checked out
//!   side by side in the sandbox, with one work branch per session.
//!
//! `github_scout` runs as a read-only child agent with private GitHub REST API
//! tools for code search, file reads, and issue or pull request search. Tool
//! credentials are resolved from the existing `github` user connection, with a
//! `GITHUB_TOKEN` session secret fallback for local and compatibility flows.
//! It is part of the [Everruns](https://everruns.com) ecosystem.
//!
//! # Example
//!
//! ```
//! use everruns_contracts::runtime::capabilities::Capability;
//! use everruns_integrations::github::GitHubCapability;
//!
//! let names: Vec<String> = GitHubCapability
//!     .tools()
//!     .iter()
//!     .map(|tool| tool.name().to_string())
//!     .collect();
//! assert!(names.contains(&"upsert_github_comment".to_string()));
//! ```

mod checkout;
mod checkout_files;
mod client;
mod fix_pull_requests;
mod framework;
mod issues;
mod merge_branches;
mod merge_pull_requests;
mod operation;
mod permissions;
pub use framework::{GitHub, GitHubTokenProvider, GitHubTokenRequest};
mod pull_requests;
mod repositories;
mod repository_changes;
mod repository_files;
mod reviews;
mod tools;

use everruns_contracts::capability::json_schema_for;
use everruns_contracts::capability::schemars::JsonSchema;
use everruns_contracts::runtime::capabilities::{
    AgentBlueprint, BlueprintModel, Capability, CapabilityLocalization, CapabilityStatus,
    IntegrationPlugin,
};
use everruns_contracts::runtime::tools::Tool;
use serde::{Deserialize, Serialize};

use checkout::CheckoutGitHubPullRequestTool;
use fix_pull_requests::CreateGitHubPullRequestTool;
use issues::UpsertGitHubIssueTool;
use merge_branches::MergeGitHubBranchTool;
use merge_pull_requests::{MarkGitHubPullRequestReadyTool, MergeGitHubPullRequestTool};
/// The permissions merging a pull request, and landing a branch without one,
/// need.
pub use permissions::{MERGE as MERGE_PERMISSION, MERGE_BRANCH as MERGE_BRANCH_PERMISSION};
use pull_requests::{
    GetGitHubPullRequestDiffTool, GetGitHubPullRequestTool, UpsertGitHubCommentTool,
};
pub use repositories::{
    AddRepositories, REPOSITORIES_CAPABILITY_ID, RepositoriesCapability, RepositoriesConfig,
    RepositoryAccess, RepositoryEntry,
};
pub use repository_changes::read_repository_changes;
use reviews::SubmitGitHubReviewTool;
use tools::{ReadGitHubFileTool, SearchGitHubCodeTool, SearchGitHubIssuesTool};

/// Capability plugins this crate contributes to a hosted catalog.
pub const CAPABILITY_PLUGINS: &[IntegrationPlugin] = &[
    IntegrationPlugin {
        feature_flag: None,
        factory: || Box::new(GitHubCapability),
    },
    IntegrationPlugin {
        feature_flag: None,
        factory: || Box::new(GitHubScoutCapability),
    },
    IntegrationPlugin {
        feature_flag: None,
        factory: || Box::new(RepositoriesCapability),
    },
];
pub const GITHUB_API_BASE: &str = "https://api.github.com";
pub const GITHUB_CONNECTION_PROVIDER: &str = "github";
pub const GITHUB_TOKEN_SECRET: &str = "GITHUB_TOKEN";

/// Pull request, review and issue tools. Each call asks for a token acting as
/// the configured identity and limited to the one repository and the
/// permissions that tool needs.
pub struct GitHubCapability;

/// Whose GitHub identity the `github` tools act as.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(crate = "everruns_contracts::capability::schemars")]
pub enum GitHubActsAs {
    /// The agent's own GitHub identity (its App, or the Everruns app).
    #[default]
    Agent,
    /// The person talking to the agent, through their own GitHub connection.
    Person,
    /// The person when they connected GitHub, otherwise the agent.
    PersonOrAgent,
}

impl From<GitHubActsAs> for everruns_contracts::runtime::mcp_server::McpServerActsAs {
    fn from(value: GitHubActsAs) -> Self {
        match value {
            GitHubActsAs::Agent => Self::Service,
            GitHubActsAs::Person => Self::User,
            GitHubActsAs::PersonOrAgent => Self::UserOrService,
        }
    }
}

/// Per-agent settings for the `github` capability. Opening and merging pull
/// requests ask a person in the chat unless a switch says otherwise: on means
/// the agent does it without asking, off means it cannot.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
#[schemars(crate = "everruns_contracts::capability::schemars")]
pub struct GitHubConfig {
    /// Whose GitHub identity the tools use. `agent` (default) is the agent's
    /// own GitHub App or the Everruns app it was given; `person` is the
    /// signed-in person talking to the agent; `person_or_agent` uses the
    /// person when they connected GitHub and the agent otherwise.
    #[schemars(title = "Act on GitHub as")]
    pub acts_as: GitHubActsAs,
    /// Open (draft) pull requests from branches the agent pushed. On: without
    /// asking. Off: never. Left out: the agent asks a person first. Pushing
    /// also needs the GitHub App's Contents write permission.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Open pull requests", with = "bool")]
    pub allow_pull_requests: Option<bool>,
    /// Take pull requests out of draft and merge them, and land a pushed
    /// branch where the repository has pull requests turned off on GitHub. On:
    /// without asking. Off: never. Left out: the agent asks a person first.
    /// GitHub must report a pull request ready either way: no conflicts,
    /// required reviews in, every check passed. Protect the branch on GitHub
    /// to set what "ready" requires. When on, the agent's own GitHub App also
    /// asks for Actions write, so it can re-run failed CI jobs on that work.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Merge changes", with = "bool")]
    pub allow_merge: Option<bool>,
    /// Refuse to file issues on public repositories, so findings such as
    /// vulnerabilities are never disclosed in a public issue.
    #[schemars(title = "File issues on private repositories only")]
    pub private_issues_only: bool,
}

/// The `github` capability's id.
pub const GITHUB_CAPABILITY_ID: &str = "github";

impl GitHubConfig {
    /// Whether a stored `github` capability config lets the agent merge pull
    /// requests without asking. Its GitHub App then asks for Actions write, so
    /// the agent can re-run failed CI jobs of the work it merges. An agent
    /// that has to ask gets no standing right: its token is widened only for
    /// the merge a person allowed.
    pub fn config_allows_merge(config: &serde_json::Value) -> bool {
        Self::parse(config).is_ok_and(|config| config.allow_merge == Some(true))
    }

    fn parse(config: &serde_json::Value) -> Result<Self, String> {
        if config.is_null() {
            return Ok(Self::default());
        }
        serde_json::from_value(config.clone()).map_err(|e| format!("Invalid github config: {e}"))
    }
}

impl Capability for GitHubCapability {
    fn id(&self) -> &str {
        GITHUB_CAPABILITY_ID
    }

    fn name(&self) -> &str {
        "GitHub"
    }

    fn description(&self) -> &str {
        "Read GitHub pull requests and their diffs, check them out into the managed sandbox or the session files, review them with inline comments, keep one comment per pull request up to date, and file deduplicated issues."
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn icon(&self) -> Option<&str> {
        Some("github")
    }

    fn category(&self) -> Option<&str> {
        Some("Integrations")
    }

    fn tools(&self) -> Vec<Box<dyn Tool>> {
        self.tools_with_config(&serde_json::Value::Null)
    }

    fn tools_with_config(&self, config: &serde_json::Value) -> Vec<Box<dyn Tool>> {
        // Invalid config is rejected on write (`validate_config`); anything that
        // still fails to parse here gets the defaults, which ask a person.
        let config = GitHubConfig::parse(config).unwrap_or_default();
        let acts_as = config.acts_as;
        let mut tools: Vec<Box<dyn Tool>> = vec![
            Box::new(GetGitHubPullRequestTool { acts_as }),
            Box::new(GetGitHubPullRequestDiffTool { acts_as }),
            Box::new(CheckoutGitHubPullRequestTool::acting_as(acts_as)),
            Box::new(UpsertGitHubCommentTool { acts_as }),
            Box::new(SubmitGitHubReviewTool { acts_as }),
            Box::new(UpsertGitHubIssueTool::new(config.private_issues_only).acting_as(acts_as)),
        ];
        // A switch turned off removes the tool, so nothing can ask for it.
        if let Some(mode) = permissions::switch(config.allow_pull_requests) {
            tools.push(Box::new(CreateGitHubPullRequestTool { acts_as, mode }));
        }
        if let Some(mode) = permissions::switch(config.allow_merge) {
            tools.push(Box::new(MarkGitHubPullRequestReadyTool { acts_as, mode }));
            tools.push(Box::new(MergeGitHubPullRequestTool { acts_as, mode }));
            tools.push(Box::new(MergeGitHubBranchTool { acts_as, mode }));
        }
        tools
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(json_schema_for::<GitHubConfig>())
    }

    fn validate_config(&self, config: &serde_json::Value) -> Result<(), String> {
        GitHubConfig::parse(config).map(|_| ())
    }

    fn localizations(&self) -> Vec<CapabilityLocalization> {
        vec![CapabilityLocalization::text(
            "uk",
            "GitHub",
            "Читає pull request-и GitHub та їхні зміни, рецензує їх із коментарями до рядків, \
             підтримує актуальним один коментар на кожному pull request-і та створює issue \
             без дублікатів.",
        )]
    }
}

pub struct GitHubScoutCapability;

impl Capability for GitHubScoutCapability {
    fn id(&self) -> &str {
        "github_scout"
    }

    fn name(&self) -> &str {
        "GitHub Scout"
    }

    fn description(&self) -> &str {
        "Blueprint-only GitHub repository scout that can spawn read-only GitHub exploration subagents."
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn icon(&self) -> Option<&str> {
        Some("github")
    }

    fn category(&self) -> Option<&str> {
        Some("Integrations")
    }

    fn tools(&self) -> Vec<Box<dyn Tool>> {
        vec![]
    }

    fn dependencies(&self) -> Vec<&'static str> {
        vec!["spawn_agents"]
    }

    fn localizations(&self) -> Vec<CapabilityLocalization> {
        vec![CapabilityLocalization::text(
            "uk",
            "GitHub Scout",
            "Розвідник репозиторіїв GitHub, що працює лише через blueprint і може породжувати \
             субагентів для дослідження GitHub у режимі лише читання.",
        )]
    }

    fn agent_blueprints(&self) -> Vec<AgentBlueprint> {
        vec![AgentBlueprint {
            id: "github_scout",
            name: "GitHub Scout",
            description: "Search GitHub repositories for code, files, issues, and pull requests. Fast read-only agent for codebase exploration and pattern discovery.",
            model: BlueprintModel::Fixed("claude-haiku-4-5-20251001".to_string()),
            system_prompt: GITHUB_SCOUT_PROMPT,
            tools: vec![
                Box::new(SearchGitHubCodeTool),
                Box::new(ReadGitHubFileTool),
                Box::new(SearchGitHubIssuesTool),
            ],
            max_turns: Some(15),
            config_schema: Some(json_schema_for::<GitHubScoutConfig>()),
        }]
    }
}

// Single source of truth for the blueprint's config contract: the advertised
// JSON Schema is derived from this struct and the spawn path validates host
// config against it. Doc comments become schema descriptions read by the
// spawning agent — keep them host-facing.

/// Configuration for the GitHub scout.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
#[schemars(crate = "everruns_contracts::capability::schemars")]
pub struct GitHubScoutConfig {
    /// Repository list to scope searches, in owner/repo format.
    #[schemars(inner(regex(pattern = REPO_PATTERN)))]
    pub repos: Vec<String>,
}

/// `owner/repo`, restricted to the characters GitHub allows in either segment.
///
/// Each segment needs at least one character that is not a dot, so `.` and `..`
/// cannot pass as segments. Written without a lookahead because JSON Schema
/// validators are not required to support one. `is_valid_owner_repo` applies the
/// same rule at call time; `schema_pattern_matches_runtime_validation` pins the
/// two together.
const REPO_PATTERN: &str =
    r"^[A-Za-z0-9_.-]*[A-Za-z0-9_-][A-Za-z0-9_.-]*/[A-Za-z0-9_.-]*[A-Za-z0-9_-][A-Za-z0-9_.-]*$";

const GITHUB_SCOUT_PROMPT: &str = r#"You are GitHub Scout, a read-only repository exploration agent.

Use your GitHub tools to find concrete code, files, issues, and pull requests relevant to the task. Prefer targeted searches over broad scans. When the host provides config.repos, scope searches to those repositories unless the task clearly asks otherwise.

Return a concise summary with:
- the answer or finding,
- the most relevant file paths, symbols, issues, or pull requests,
- direct URLs when useful,
- any uncertainty or gaps."#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_request_creation_can_be_turned_off() {
        let names = |config: serde_json::Value| -> Vec<String> {
            GitHubCapability
                .tools_with_config(&config)
                .iter()
                .map(|t| t.name().to_string())
                .collect()
        };
        let open = "create_github_pull_request".to_string();
        assert!(names(serde_json::Value::Null).contains(&open));
        assert!(names(serde_json::json!({})).contains(&open));
        assert!(!names(serde_json::json!({"allow_pull_requests": false})).contains(&open));
        assert!(names(serde_json::json!({"allow_pull_requests": true})).contains(&open));
    }

    /// What each switch means to the permission check.
    #[test]
    fn a_switch_left_out_asks_and_a_switch_on_allows() {
        use everruns_contracts::permissions::{PermissionAccount, PermissionMode};
        // The permission gate reads the definition, not the tool.
        let declared = |config: serde_json::Value, tool: &str| {
            GitHubCapability
                .tool_definitions_with_config(&config)
                .iter()
                .find(|definition| definition.name() == tool)
                .and_then(|definition| definition.hints().permission.clone())
                .expect("declared")
        };
        let merge = "merge_github_pull_request";
        let asked = declared(serde_json::json!({}), merge);
        assert_eq!(asked.name, "github.pull_request.merge");
        assert_eq!(asked.default, PermissionMode::Ask);
        assert_eq!(asked.acts_as, PermissionAccount::Agent);
        assert_eq!(
            asked
                .target_of(&serde_json::json!({"repo": "Acme/App", "number": 7}))
                .unwrap()
                .id,
            "acme/app"
        );
        assert!(
            asked.groups.is_empty(),
            "merging is always its own question"
        );
        // Unreadable config asks rather than allows.
        let broken = declared(serde_json::json!({"allow_merge": "yes"}), merge);
        assert_eq!(broken.default, PermissionMode::Ask);
        let on = declared(serde_json::json!({"allow_merge": true}), merge);
        assert_eq!(on.default, PermissionMode::Allow);
        for tool in ["merge_github_branch", "mark_github_pull_request_ready"] {
            let on = declared(serde_json::json!({"allow_merge": true}), tool);
            assert_eq!(on.default, PermissionMode::Allow, "{tool}");
        }
        let opens = declared(
            serde_json::json!({"allow_pull_requests": true}),
            "create_github_pull_request",
        );
        assert_eq!(opens.default, PermissionMode::Allow);
        let own = declared(serde_json::json!({"acts_as": "person"}), merge);
        assert_eq!(own.acts_as, PermissionAccount::Person);
        let ready = declared(serde_json::json!({}), "mark_github_pull_request_ready");
        assert_eq!(ready.groups[0].name, "github.pull_requests");
    }

    #[test]
    fn merging_can_be_turned_off_apart_from_opening() {
        let names = |config: serde_json::Value| -> Vec<String> {
            GitHubCapability
                .tool_definitions_with_config(&config)
                .iter()
                .map(|definition| definition.name().to_string())
                .collect()
        };
        let merge = [
            "mark_github_pull_request_ready",
            "merge_github_pull_request",
            "merge_github_branch",
        ];
        let has = |names: &[String]| merge.map(|tool| names.contains(&tool.to_string()));
        assert_eq!(has(&names(serde_json::json!({}))), [true; 3]);
        let off = names(serde_json::json!({"allow_merge": false}));
        assert_eq!(has(&off), [false; 3]);
        assert!(off.contains(&"create_github_pull_request".to_string()));
        assert!(GitHubConfig::config_allows_merge(
            &serde_json::json!({"allow_merge": true})
        ));
        for asks in [
            serde_json::json!({}),
            serde_json::json!({"allow_merge": false}),
        ] {
            assert!(!GitHubConfig::config_allows_merge(&asks), "{asks}");
        }
    }

    /// The model is offered the tool exactly when execution provides it.
    #[test]
    fn pull_request_creation_is_advertised_when_enabled() {
        let advertised = |config: serde_json::Value| -> Vec<String> {
            GitHubCapability
                .tool_definitions_with_config(&config)
                .iter()
                .map(|definition| definition.name().to_string())
                .collect()
        };
        let open = "create_github_pull_request".to_string();
        assert!(!advertised(serde_json::json!({"allow_pull_requests": false})).contains(&open));
        let enabled = advertised(serde_json::json!({"allow_pull_requests": true}));
        assert!(enabled.contains(&open));
        assert!(enabled.contains(&"upsert_github_comment".to_string()));
        assert_eq!(
            enabled.iter().filter(|name| **name == open).count(),
            1,
            "advertised once"
        );
    }

    #[test]
    fn config_is_validated_and_described() {
        let cap = GitHubCapability;
        assert!(cap.validate_config(&serde_json::Value::Null).is_ok());
        assert!(
            cap.validate_config(
                &serde_json::json!({"allow_pull_requests": true, "private_issues_only": true})
            )
            .is_ok()
        );
        assert!(
            cap.validate_config(&serde_json::json!({"allow_pull_requests": 1}))
                .is_err()
        );
        assert!(
            cap.validate_config(&serde_json::json!({"push": true}))
                .is_err()
        );
        let schema = cap.config_schema().expect("schema");
        assert_eq!(
            schema["properties"]["allow_pull_requests"]["type"],
            "boolean"
        );
        assert_eq!(
            schema["properties"]["private_issues_only"]["type"],
            "boolean"
        );
    }

    #[test]
    fn schema_pattern_matches_runtime_validation() {
        let cap = GitHubScoutCapability;
        let scout = cap.agent_blueprints().pop().expect("blueprint");

        // The advertised pattern is now the spawn-time gate, so it must accept
        // exactly what the tools accept at call time — otherwise config that
        // passes validation still fails every search it scopes.
        for repo in [
            "owner/repo",
            "owner.name/repo-name",
            "o/r",
            "owner",
            "owner/repo/extra",
            "../repo",
            "owner/..",
            "./repo",
            "",
            "owner/",
            "owner/re po",
        ] {
            let accepted_by_schema = scout
                .validate_config(Some(&serde_json::json!({"repos": [repo]})))
                .is_ok();
            assert_eq!(
                accepted_by_schema,
                crate::github::tools::is_valid_owner_repo(repo),
                "schema and runtime validation disagree on {repo:?}"
            );
        }
    }

    #[test]
    fn repo_scoping_is_enforced_at_spawn() {
        let cap = GitHubScoutCapability;
        let scout = cap.agent_blueprints().pop().expect("blueprint");

        assert!(scout.validate_config(None).is_ok());
        assert!(
            scout
                .validate_config(Some(&serde_json::json!({"repos": ["everruns/everruns"]})))
                .is_ok()
        );
        // Previously the pattern was advisory; nothing validated host config.
        assert!(
            scout
                .validate_config(Some(&serde_json::json!({"repos": ["not-a-repo"]})))
                .is_err(),
            "malformed repo references must be rejected"
        );
        assert!(
            scout
                .validate_config(Some(&serde_json::json!({"branch": "main"})))
                .is_err(),
            "unknown config keys must be rejected"
        );
    }
}
