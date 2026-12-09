//! Payload for `agent.problem_reported`: an agent's own report that its task
//! or environment is broken.
//!
//! Decision (2026-12-09, "Unhobbling agent harnesses"): an unattended agent
//! that hits a credential that does not work, a missing file or a tool that
//! fails silently had no way to say so except in its final answer, which
//! nobody reads on a scheduled run. The `report_problem` tool emits this
//! event; the control plane turns it into a Health issue.

use serde::{Deserialize, Serialize};

#[cfg(feature = "openapi")]
use utoipa::ToSchema;

/// What kind of problem the agent ran into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub enum ProblemKind {
    /// A credential, token or sign-in that is missing, expired or refused.
    Credential,
    /// A file, repository, record or other resource the task needs is missing.
    MissingResource,
    /// A tool that errors, fails silently or returns wrong results.
    ToolFailure,
    /// The sandbox, network or other environment does not work as expected.
    Environment,
    /// The instructions contradict each other or the task cannot be done as asked.
    Instructions,
    /// Anything else.
    Other,
}

impl ProblemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Credential => "credential",
            Self::MissingResource => "missing_resource",
            Self::ToolFailure => "tool_failure",
            Self::Environment => "environment",
            Self::Instructions => "instructions",
            Self::Other => "other",
        }
    }

    /// The kind in a few plain words.
    pub fn label(self) -> &'static str {
        match self {
            Self::Credential => "credential",
            Self::MissingResource => "missing resource",
            Self::ToolFailure => "tool failure",
            Self::Environment => "environment",
            Self::Instructions => "instructions",
            Self::Other => "other",
        }
    }
}

/// An agent reported a problem with its task or environment.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct AgentProblemReportedData {
    /// What kind of problem it is.
    pub kind: ProblemKind,
    /// The agent's description: what failed and what it needs. Written by
    /// the agent, so it may quote untrusted input.
    #[cfg_attr(
        feature = "openapi",
        schema(example = "GitHub token returns 401 on every repository read")
    )]
    pub summary: String,
    /// The tool the problem concerns, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "github_get_file"))]
    pub tool: Option<String>,
}
