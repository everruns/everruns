//! The permissions GitHub tools need.
//!
//! Decision: merging stands alone. Opening a pull request and marking it ready
//! can be allowed together, since neither changes a protected branch; merging
//! does, so a person is always asked about it by name.

use everruns_contracts::permissions::{
    PermissionAccount, PermissionGroup, PermissionMode, ToolPermission,
};

use super::GitHubActsAs;

/// The permission `merge_github_pull_request` needs.
pub const MERGE: &str = "github.pull_request.merge";
/// The permission `merge_github_branch` needs. Its own name: nobody else sees
/// that change before it lands, so a yes to merging pull requests is not one.
pub const MERGE_BRANCH: &str = "github.branch.merge";
const CREATE: &str = "github.pull_request.create";
const READY: &str = "github.pull_request.ready";

/// What a capability switch means: on allows, left out asks, off (`None`)
/// takes the tool away.
pub(super) fn switch(allow: Option<bool>) -> Option<PermissionMode> {
    match allow {
        Some(true) => Some(PermissionMode::Allow),
        Some(false) => None,
        None => Some(PermissionMode::Ask),
    }
}

fn on_repository(name: &str, title: &str, acts_as: GitHubActsAs) -> ToolPermission {
    ToolPermission::new(name)
        .title(title)
        .target("github_repository", "{repo}")
        .ignore_target_case()
        .acts_as(match acts_as {
            GitHubActsAs::Agent => PermissionAccount::Agent,
            // The person's own account may answer, so only they can allow it.
            GitHubActsAs::Person | GitHubActsAs::PersonOrAgent => PermissionAccount::Person,
        })
}

fn work_on_pull_requests() -> PermissionGroup {
    PermissionGroup::new("github.pull_requests")
        .title("Work on pull requests")
        .includes([CREATE, READY])
}

pub(super) fn create(acts_as: GitHubActsAs, mode: PermissionMode) -> ToolPermission {
    on_repository(CREATE, "Open pull requests", acts_as)
        .field("Title", "title")
        .field("From", "head")
        .field("Into", "base")
        .group(work_on_pull_requests())
        .default_mode(mode)
}

pub(super) fn ready(acts_as: GitHubActsAs, mode: PermissionMode) -> ToolPermission {
    on_repository(READY, "Mark pull requests ready for review", acts_as)
        .field("Pull request", "number")
        .group(work_on_pull_requests())
        .default_mode(mode)
}

pub(super) fn merge(acts_as: GitHubActsAs, mode: PermissionMode) -> ToolPermission {
    on_repository(MERGE, "Merge pull requests", acts_as)
        .field("Pull request", "number")
        .field("Commit", "head_sha")
        .field("How", "method")
        .default_mode(mode)
}

pub(super) fn merge_branch(acts_as: GitHubActsAs, mode: PermissionMode) -> ToolPermission {
    on_repository(
        MERGE_BRANCH,
        "Land a branch without a pull request",
        acts_as,
    )
    .field("Branch", "branch")
    .field("Commit", "head_sha")
    .default_mode(mode)
}
