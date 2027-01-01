// Dependency blocker detection
//
// The neutral reason value stays in core. Store-backed lifecycle probes live
// in everruns_contracts::runtime::host.

/// Reason why execution was blocked before it started.
#[derive(Debug, Clone, Copy)]
pub enum DependencyBlocker {
    HarnessArchived,
    HarnessDeleted,
    AgentArchived,
    AgentDeleted,
}

impl DependencyBlocker {
    /// User-facing message explaining why execution stopped.
    pub fn message(self) -> &'static str {
        match self {
            DependencyBlocker::HarnessArchived => {
                "This chat's harness was archived, so it cannot run. Restore it, or start a chat with another agent."
            }
            DependencyBlocker::HarnessDeleted => {
                "This chat's harness was deleted, so it cannot run. Start a chat with another agent."
            }
            DependencyBlocker::AgentArchived => {
                "This chat's agent was archived, so it cannot run. Restore it, or start a chat with another agent."
            }
            DependencyBlocker::AgentDeleted => {
                "This chat's agent was deleted, so it cannot run. Start a chat with another agent."
            }
        }
    }

    /// Error code for events.
    pub fn error_code(self) -> &'static str {
        "dependency_unavailable"
    }
}
