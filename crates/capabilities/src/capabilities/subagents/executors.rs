use super::spawn::settle_subagent_outcome;
use super::*;

// =============================================================================
// Task executor: subagent
// =============================================================================

/// Control plane for `subagent` tasks. Inbound messages and cooperative
/// cancellation route through the child session's message channel — there is
/// no hard kill, so cancel delivers a graceful stop request via `cancel_task`.
pub struct SubagentTaskExecutor;

#[async_trait]
impl TaskExecutor for SubagentTaskExecutor {
    fn kind(&self) -> &str {
        TASK_KIND_SUBAGENT
    }

    async fn deliver(
        &self,
        task: &SessionTask,
        message: &TaskMessage,
        context: &ToolContext,
    ) -> everruns_contracts::error::Result<()> {
        let Some(store) = context.subagent_delegate.as_ref() else {
            return Err(everruns_contracts::error::AgentLoopError::tool(
                "subagent task delivery requires platform_store context",
            ));
        };
        let Some(child_id) = task.links.child_session_id else {
            return Err(everruns_contracts::error::AgentLoopError::tool(format!(
                "subagent task {} has no child session link",
                task.id
            )));
        };
        let text = task_message_text(&message.content);
        store.send_message(child_id, &text).await
    }

    async fn cancel(
        &self,
        task: &SessionTask,
        context: &ToolContext,
    ) -> everruns_contracts::error::Result<()> {
        let Some(store) = context.subagent_delegate.as_ref() else {
            return Err(everruns_contracts::error::AgentLoopError::tool(
                "subagent task cancellation requires platform_store context",
            ));
        };
        let Some(child_id) = task.links.child_session_id else {
            return Err(everruns_contracts::error::AgentLoopError::tool(format!(
                "subagent task {} has no child session link",
                task.id
            )));
        };
        // Graceful stop request; takes effect after the current turn.
        store
            .send_message(
                child_id,
                "Cancellation requested by the parent session. Stop work, wind down, and reply with a brief summary of progress so far.",
            )
            .await
    }

    /// Converge a subagent task whose background watcher is gone (worker
    /// loss): probe the child's terminal turn status and mirror it onto the
    /// task. Called from wait_task's poll loop; no-op while the child is
    /// still working.
    async fn reconcile(
        &self,
        task: &SessionTask,
        context: &ToolContext,
    ) -> everruns_contracts::error::Result<()> {
        if task.state.is_terminal() {
            return Ok(());
        }
        let (Some(store), Some(child_id)) = (
            context.subagent_delegate.as_ref(),
            task.links.child_session_id,
        ) else {
            return Ok(());
        };
        // Zero-timeout probe: returns the terminal turn status when the child
        // already finished, or a timeout marker while it is still running.
        let status = store.wait_for_idle(child_id, Some(0)).await?;
        if terminal_subagent_status(&status).is_none() {
            return Ok(());
        }
        settle_subagent_outcome(
            store.as_ref(),
            context,
            child_id,
            &status,
            Some(&task.id),
            None,
        )
        .await
        .map(|_| ())
        .map_err(|_| {
            everruns_contracts::error::AgentLoopError::tool(
                "Failed to read subagent result during reconcile",
            )
        })
    }
}

inventory::submit! {
    TaskExecutorPlugin {
        executor: || Arc::new(SubagentTaskExecutor),
    }
}

/// Control plane for detached peer-session tracking tasks. `cancel` means
/// cancel everywhere (EVE-766): it cooperatively requests the peer session to
/// stop via the standard session cancel path, then settles the tracking task
/// `canceled`. The peer is a same-org session (inherited via fork lineage), so
/// the cooperative-cancel message routes through the ordinary send path — the
/// same mechanism linked subagents use.
pub struct DetachedSessionTaskExecutor;

#[async_trait]
impl TaskExecutor for DetachedSessionTaskExecutor {
    fn kind(&self) -> &str {
        TASK_KIND_SESSION
    }

    async fn cancel(
        &self,
        task: &SessionTask,
        context: &ToolContext,
    ) -> everruns_contracts::error::Result<()> {
        let Some(registry) = context.session_task_registry.as_ref() else {
            return Ok(());
        };
        // Option A (EVE-766): cancel actually cancels. Deliver a cooperative
        // stop to the peer session first; only settle the tracking task once
        // the request is in flight, so a delivery failure surfaces to the
        // caller instead of silently claiming the peer was canceled.
        let summary = match (
            context.subagent_delegate.as_ref(),
            task.links.child_session_id,
        ) {
            (Some(store), Some(peer_id)) => {
                store
                    .send_message(
                        peer_id,
                        "Cancellation requested by the session that spawned you. Stop work, wind down, and end your run.",
                    )
                    .await?;
                "Peer session cancellation requested; tracking settled canceled.".to_string()
            }
            (None, Some(_)) => {
                return Err(everruns_contracts::error::AgentLoopError::tool(
                    "detached session task cancellation requires platform_store context",
                ));
            }
            // No peer link to signal (e.g. never wired): nothing to stop, just
            // settle the tracking task so the intent is honored.
            (_, None) => {
                "Detached session tracking canceled; no peer session link to signal.".to_string()
            }
        };
        registry
            .update(
                task.session_id,
                &task.id,
                SessionTaskUpdate {
                    state: Some(SessionTaskState::Canceled),
                    summary: Some(summary),
                    ..Default::default()
                },
            )
            .await?;
        Ok(())
    }
}

inventory::submit! {
    TaskExecutorPlugin {
        executor: || Arc::new(DetachedSessionTaskExecutor),
    }
}
