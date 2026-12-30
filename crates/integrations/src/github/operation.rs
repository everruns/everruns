//! One vendor operation with host-owned credential acquisition.

use async_trait::async_trait;
use everruns_contracts::runtime::{
    GitHubAccess, tool_context::ToolContext, tools::ToolExecutionResult,
};

use super::{GitHubActsAs, client::GitHubClient, tools};

#[async_trait]
pub(super) trait GitHubApi: Send + Sync {
    async fn client(
        &self,
        repository: &str,
        permissions: &[(&str, &str)],
    ) -> Result<GitHubClient, ToolExecutionResult>;
}

pub(super) struct HostedGitHubApi<'a> {
    pub context: &'a ToolContext,
    pub acts_as: GitHubActsAs,
    /// The permission this use was allowed under, when the agent may have had
    /// to ask for it: its token then covers what a person allowed.
    pub permission: Option<&'static str>,
}

#[async_trait]
impl GitHubApi for HostedGitHubApi<'_> {
    async fn client(
        &self,
        repository: &str,
        permissions: &[(&str, &str)],
    ) -> Result<GitHubClient, ToolExecutionResult> {
        tools::enforce_github_network_access(self.context)?;
        let mut access = GitHubAccess::new(self.acts_as.into(), permissions);
        if !repository.is_empty() {
            access = access.for_repository(repository);
        }
        if let Some(permission) = self.permission {
            access = access.under_permission(permission);
        }
        tools::get_github_token(self.context, &access)
            .await
            .map(tools::github_client)
    }
}
