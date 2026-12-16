//! Serialize command-boundary changes with reopen, including across hosts.
use super::*;

pub(crate) async fn latest_assignment(
    registry: &dyn SessionTaskRegistry,
    parent: SessionId,
    thread: SessionId,
) -> Result<Option<SessionTask>> {
    Ok(registry
        .list(
            parent,
            Some(&SessionTaskFilter {
                kind: Some(TASK_KIND_ASSIGNMENT.into()),
                state: None,
            }),
        )
        .await?
        .into_iter()
        .filter(|task| task.links.child_session_id == Some(thread))
        .max_by_key(|task| task.created_at))
}
impl EngineSessionRunner {
    pub(super) async fn cleanup_finished_delivery(&self, d: &Delivery) -> Result<()> {
        let _guard = self.work.lifecycle(d.thread).await?;
        if latest_assignment(self.registry.as_ref(), d.parent, d.thread)
            .await?
            .is_some_and(|task| task.id == d.task && task.state.is_terminal())
        {
            self.cleanup_interrupted_commands_locked(d.parent, d.thread)
                .await?;
            for id in self.work.pending_assignment_ids(d.thread, &d.task)? {
                self.work.finish(&id)?;
            }
        }
        Ok(())
    }
    pub(super) async fn cleanup_terminal_assignment(
        &self,
        parent: SessionId,
        thread: SessionId,
        assignment: &str,
    ) -> Result<()> {
        let _guard = self.work.lifecycle(thread).await?;
        let Some(latest) = latest_assignment(self.registry.as_ref(), parent, thread).await? else {
            return Ok(());
        };
        if latest.id != assignment
            || !latest.state.is_terminal()
            || latest.state_detail.as_deref() == Some("reopened")
        {
            return Ok(());
        }
        self.cleanup_interrupted_commands_locked(parent, thread)
            .await?;
        for id in self.work.pending_assignment_ids(thread, assignment)? {
            self.work.finish(&id)?;
        }
        Ok(())
    }
    pub(super) async fn cancel_thread(&self, thread: SessionId) -> Result<()> {
        let Some(parent) = self
            .sessions
            .get_session(thread)
            .await?
            .and_then(|s| s.parent_session_id)
        else {
            return Ok(());
        };
        if !self.work.owned(thread, parent)? {
            return Ok(());
        }
        self.set_thread_archived(parent, thread, true).await
    }
    pub(super) async fn set_thread_archived(
        &self,
        parent: SessionId,
        thread: SessionId,
        archived: bool,
    ) -> Result<()> {
        let _guard = self.work.lifecycle(thread).await?;
        // A scan or close callback can outlive the assignment it observed.
        // Revalidate only after excluding a concurrent unarchive operation.
        if archived {
            if latest_assignment(self.registry.as_ref(), parent, thread)
                .await?
                .is_some_and(|task| task.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL))
            {
                self.stop_turn(thread, true).await?;
            }
        } else {
            if let Some(latest) = latest_assignment(self.registry.as_ref(), parent, thread).await?
                && latest.state.is_terminal()
            {
                self.cleanup_interrupted_commands_locked(parent, thread)
                    .await?;
                for id in self.work.pending_assignment_ids(thread, &latest.id)? {
                    self.work.finish(&id)?;
                }
            }
            #[cfg(feature = "host-shell")]
            everruns_core::host::capabilities::shell::reopen_session_commands(thread)
                .map_err(|error| AgentLoopError::tool(error.to_string()))?;
        }
        Ok(())
    }
}
