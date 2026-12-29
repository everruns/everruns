//! The `repositories` capability's settings: which repositories a session
//! works on, what it may do with each, and which branches it may push to
//! without a pull request. Everything a tool authorizes is decided here, from
//! the config alone. See `repositories.rs` for the decisions behind it.

use everruns_contracts::capability::schemars::JsonSchema;
use everruns_contracts::typed_id::SessionId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::GitHubActsAs;
use super::fix_pull_requests::is_valid_branch;
use super::tools::is_valid_owner_repo;

const DEFAULT_DEPTH: u64 = 200;
pub(super) const MAX_DEPTH: u64 = 10_000;
pub(super) const MAX_REPOSITORIES: usize = 20;
const DEFAULT_BRANCH_PREFIX: &str = "everruns/";
const DEFAULT_COMMIT_NAME: &str = "Everruns Agent";
/// `.invalid` is reserved: the address names no mailbox and no GitHub account.
pub(super) const DEFAULT_COMMIT_EMAIL: &str = "agent@everruns.invalid";

/// What the session may do with a repository.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(crate = "everruns_contracts::capability::schemars")]
pub enum RepositoryAccess {
    /// Clone and fetch.
    #[default]
    Read,
    /// Clone, fetch and push the session's work branch.
    Write,
}

impl RepositoryAccess {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

/// Whether the agent may bring in repositories the config does not list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(crate = "everruns_contracts::capability::schemars")]
pub enum AddRepositories {
    /// Only the listed repositories.
    Off,
    /// The agent may add repositories to read.
    #[default]
    Read,
    /// The agent may add repositories and push its work branch to them.
    Write,
}

/// One repository of the session's set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "everruns_contracts::capability::schemars")]
pub struct RepositoryEntry {
    /// Repository in owner/repo format.
    #[schemars(regex(pattern = super::REPO_PATTERN))]
    pub repo: String,
    /// Branch to start from. The repository's default branch when omitted.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// `read` (default) or `write`. Write lets the agent push its work branch.
    #[serde(default)]
    pub access: RepositoryAccess,
}

/// A branch the agent may push to without a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "everruns_contracts::capability::schemars")]
pub struct DirectPush {
    /// Repository in owner/repo format.
    #[schemars(regex(pattern = super::REPO_PATTERN))]
    pub repo: String,
    /// The branch, such as `main`.
    pub branch: String,
}

/// Settings for the `repositories` capability. An agent sets its usual
/// repositories; a session started with its own `repositories` config works on
/// that set instead.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
#[schemars(crate = "everruns_contracts::capability::schemars")]
pub struct RepositoriesConfig {
    /// Whose GitHub identity clones and pushes. Only a GitHub App installation
    /// can be narrowed to the repositories below, so `agent` (default) is the
    /// setting that works; a person's own sign-in is never handed to a sandbox.
    #[schemars(title = "Act on GitHub as")]
    pub acts_as: GitHubActsAs,
    /// Repositories checked out when the session starts work.
    #[schemars(title = "Repositories")]
    pub repositories: Vec<RepositoryEntry>,
    /// Whether the agent may add other repositories during a session, and what
    /// it may do with them. The agent's GitHub identity still decides which
    /// repositories it can reach at all.
    #[schemars(title = "Repositories the agent adds")]
    pub add_repositories: AddRepositories,
    /// Branches the agent may push to directly, without a pull request. It
    /// adds no access: the repository must be writable too. Nothing reviews
    /// such a push, so list only repositories whose owners work that way.
    #[schemars(title = "Branches pushed directly")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub direct_push: Vec<DirectPush>,
    /// Start of the work branch name. The session's short id is appended, and
    /// the same branch name is used in every repository.
    #[schemars(title = "Work branch prefix")]
    pub branch_prefix: String,
    /// How much history to fetch, in commits.
    #[schemars(title = "History depth", range(min = 1, max = 10000))]
    pub depth: u64,
    /// Author name on the agent's commits, used when the sandbox has no git
    /// identity of its own.
    #[schemars(title = "Commit author name")]
    pub commit_name: String,
    /// Author email on the agent's commits. For commits that show the agent's
    /// GitHub App as author, use the App's
    /// `<id>+<slug>[bot]@users.noreply.github.com` address.
    #[schemars(title = "Commit author email")]
    pub commit_email: String,
}

impl Default for RepositoriesConfig {
    fn default() -> Self {
        Self {
            acts_as: GitHubActsAs::default(),
            repositories: Vec::new(),
            add_repositories: AddRepositories::default(),
            direct_push: Vec::new(),
            branch_prefix: DEFAULT_BRANCH_PREFIX.to_string(),
            depth: DEFAULT_DEPTH,
            commit_name: DEFAULT_COMMIT_NAME.to_string(),
            commit_email: DEFAULT_COMMIT_EMAIL.to_string(),
        }
    }
}

impl RepositoriesConfig {
    /// Whether this configuration lets the agent push anywhere: a writable
    /// repository, or leave to add one. An agent's GitHub App needs the
    /// Contents write permission exactly then.
    pub fn can_push(&self) -> bool {
        self.add_repositories == AddRepositories::Write
            || self
                .repositories
                .iter()
                .any(|entry| entry.access == RepositoryAccess::Write)
    }

    /// [`Self::can_push`] for a stored capability config. A config that does
    /// not parse grants nothing.
    pub fn config_can_push(config: &Value) -> bool {
        Self::parse(config).is_ok_and(|config| config.can_push())
    }

    pub(crate) fn parse(config: &Value) -> Result<Self, String> {
        let parsed: Self = if config.is_null() {
            Self::default()
        } else {
            serde_json::from_value(config.clone())
                .map_err(|e| format!("Invalid repositories config: {e}"))?
        };
        parsed.validate()?;
        Ok(parsed)
    }

    fn validate(&self) -> Result<(), String> {
        if self.repositories.len() > MAX_REPOSITORIES {
            return Err(format!(
                "repositories lists more than {MAX_REPOSITORIES} entries"
            ));
        }
        let mut seen = Vec::new();
        for entry in &self.repositories {
            if !is_valid_owner_repo(&entry.repo) {
                return Err(format!("`{}` is not in owner/repo format", entry.repo));
            }
            if let Some(git_ref) = &entry.git_ref
                && !is_valid_branch(git_ref)
            {
                return Err(format!(
                    "`{git_ref}` is not a valid branch for {}",
                    entry.repo
                ));
            }
            let key = entry.repo.to_ascii_lowercase();
            if seen.contains(&key) {
                return Err(format!("{} is listed twice", entry.repo));
            }
            seen.push(key);
        }
        if self.direct_push.len() > MAX_REPOSITORIES {
            return Err(format!(
                "direct_push lists more than {MAX_REPOSITORIES} entries"
            ));
        }
        let mut seen = Vec::new();
        for entry in &self.direct_push {
            if !is_valid_owner_repo(&entry.repo) {
                return Err(format!("`{}` is not in owner/repo format", entry.repo));
            }
            if !is_valid_branch(&entry.branch) {
                return Err(format!(
                    "`{}` is not a valid branch for {}",
                    entry.branch, entry.repo
                ));
            }
            let key = entry.repo.to_ascii_lowercase();
            if seen.contains(&key) {
                return Err(format!("{} is listed twice in direct_push", entry.repo));
            }
            seen.push(key);
        }
        if !is_valid_branch(&format!("{}00000000", self.branch_prefix)) {
            return Err("branch_prefix does not make a valid branch name".to_string());
        }
        if !(1..=MAX_DEPTH).contains(&self.depth) {
            return Err(format!("depth must be from 1 to {MAX_DEPTH}"));
        }
        for (name, value) in [
            ("commit_name", &self.commit_name),
            ("commit_email", &self.commit_email),
        ] {
            let plain = !value.trim().is_empty()
                && value.len() <= 200
                && !value
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '<' | '>'));
            if !plain {
                return Err(format!(
                    "{name} must be a short line without `<`, `>` or control characters"
                ));
            }
        }
        Ok(())
    }

    pub(super) fn entry(&self, repo: &str) -> Option<&RepositoryEntry> {
        self.repositories
            .iter()
            .find(|entry| entry.repo.eq_ignore_ascii_case(repo))
    }

    /// What the session may do with `repo`: its listed access, else what the
    /// add policy gives a repository the agent brought in.
    pub(super) fn access(&self, repo: &str) -> Option<RepositoryAccess> {
        match self.entry(repo) {
            Some(entry) => Some(entry.access),
            None => match self.add_repositories {
                AddRepositories::Off => None,
                AddRepositories::Read => Some(RepositoryAccess::Read),
                AddRepositories::Write => Some(RepositoryAccess::Write),
            },
        }
    }

    /// The branch of `repo` the agent may push to without a pull request.
    pub(super) fn direct_branch(&self, repo: &str) -> Option<&str> {
        if self.access(repo) != Some(RepositoryAccess::Write) {
            return None;
        }
        self.direct_push
            .iter()
            .find(|entry| entry.repo.eq_ignore_ascii_case(repo))
            .map(|entry| entry.branch.as_str())
    }

    /// The session's work branch: the prefix plus the session's short id.
    pub(super) fn work_branch(&self, session: SessionId) -> String {
        let id = session.uuid().simple().to_string();
        let short = &id[id.len().saturating_sub(8)..];
        format!("{}{short}", self.branch_prefix)
    }
}
