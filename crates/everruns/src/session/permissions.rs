//! What a session's turns ask people to allow, and what they allowed.

use everruns_contracts::error::AgentLoopError;
use everruns_contracts::execution_api::{
    SubmitToolApprovalsRequest, ToolApprovalAnswer, ToolApprovalDecision,
};
use everruns_contracts::tool_approval_types::ToolApprovalRequired;

use super::Session;
use crate::RunError;
use crate::permissions::Answer;

impl Session {
    /// What the paused turn asks a person to allow. Empty when none waits.
    ///
    /// Stability: alpha — may change without a major bump; see
    /// [`stability`](crate::stability).
    pub async fn permission_requests(
        &self,
    ) -> Result<Vec<crate::permissions::PendingPermission>, RunError> {
        let status = self.authority()?.status(self.session_id()).await?;
        let Some(turn_id) = status.open_turn else {
            return Ok(Vec::new());
        };
        Ok(status
            .waiting
            .into_iter()
            .filter_map(|call| {
                let held: ToolApprovalRequired = serde_json::from_value(call.arguments).ok()?;
                Some(crate::permissions::PendingPermission {
                    id: call.id,
                    turn_id,
                    request: *held.permission?,
                    tool: held.tool,
                    arguments: held.arguments,
                })
            })
            .collect())
    }

    /// Answer one permission request; others stay open. `Answer::Later`
    /// changes nothing. Retry with the same `command` after an uncertain reply.
    ///
    /// Stability: alpha — may change without a major bump; see
    /// [`stability`](crate::stability).
    pub async fn answer_permission(
        &self,
        command: uuid::Uuid,
        request: &crate::permissions::PendingPermission,
        answer: Answer,
    ) -> Result<(), RunError> {
        let plain = |decision| ToolApprovalAnswer::new(request.id.clone(), decision);
        let decision = match answer {
            Answer::Allow { permission, scope } => ToolApprovalAnswer {
                permission,
                scope,
                ..plain(ToolApprovalDecision::Allow)
            },
            Answer::Deny { note } => ToolApprovalAnswer {
                note,
                ..plain(ToolApprovalDecision::Reject)
            },
            Answer::Later => return Ok(()),
        };
        self.answer_approvals(
            command,
            request.turn_id,
            SubmitToolApprovalsRequest {
                decisions: vec![decision],
                partial: true,
            },
            None,
        )
        .await
        .map(|_| ())
    }

    /// What people allowed for this session, oldest first. What an app keeps
    /// in its own [`GrantStore`](crate::permissions::GrantStore) is not here.
    ///
    /// Stability: alpha — may change without a major bump; see
    /// [`stability`](crate::stability).
    pub async fn grants(&self) -> Result<Vec<crate::permissions::PermissionGrant>, RunError> {
        let store = self.authority()?.reader(self.session_id()).storage_store;
        everruns_core::builtins::session_grants(store.as_ref(), self.session_id())
            .await
            .map_err(|error| AgentLoopError::store(error).into())
    }

    /// Take a grant back. It counts from the next call. `false` when the
    /// session has no such grant.
    ///
    /// Stability: alpha — may change without a major bump; see
    /// [`stability`](crate::stability).
    pub async fn revoke_grant(&self, command: uuid::Uuid, grant: &str) -> Result<bool, RunError> {
        if !self.grants().await?.iter().any(|kept| kept.id == grant) {
            return Ok(false);
        }
        self.authority()?
            .command(
                self.session_id(),
                everruns_core::session_commands::SessionCommand::RevokeGrant {
                    id: command.to_string(),
                    grant: grant.into(),
                },
            )
            .await?;
        Ok(true)
    }
}
