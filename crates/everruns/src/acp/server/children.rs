//! Project only registered children of the active root. A child is never
//! inserted in the root session map or accepted as a prompt target.
use super::*;
use everruns_core::{SessionTaskState, TASK_KIND_SUBAGENT};

pub(super) struct Child {
    task: String,
    state: SessionTaskState,
    translator: Translator,
}

impl Live {
    pub(in crate::acp) async fn refresh_children(&self, peer: &Peer, replay: bool) {
        if !self.view.features.children {
            return;
        }
        let mut children = self.children.lock().await;
        if replay {
            children.clear();
        }
        let Some(tasks) = self.host.tasks().await else {
            return;
        };
        let mut live = false;
        for task in tasks {
            if task.kind != TASK_KIND_SUBAGENT
                || task.session_id != self.host.session().session_id()
            {
                continue;
            }
            let Some(child) = task.links.child_session_id else {
                continue;
            };
            if child == self.host.session().session_id() {
                continue;
            }
            live |= !task.state.is_terminal();
            let id = child.to_string();
            let changed = children
                .get(&id)
                .is_none_or(|c| c.state != task.state || c.task != task.id);
            if !changed && task.state.is_terminal() {
                continue;
            }
            if changed {
                let state = match task.state {
                    SessionTaskState::AwaitingInput => {
                        wire::StateUpdate::RequiresAction(wire::RequiresActionStateUpdate::new())
                    }
                    SessionTaskState::Queued | SessionTaskState::Running => {
                        wire::StateUpdate::Running(wire::RunningStateUpdate::new())
                    }
                    _ => wire::StateUpdate::Idle(wire::IdleStateUpdate::new()),
                };
                let mut capabilities = wire::SubagentSessionCapabilities::new();
                if !task.state.is_terminal() {
                    capabilities = capabilities.cancel(wire::SessionCancelCapabilities::new());
                }
                let mut update = wire::SubagentUpdate::new(id.clone())
                    .title(task.display_name.clone())
                    .state(state)
                    .capabilities(capabilities);
                if let Some(summary) = task
                    .summary
                    .clone()
                    .or_else(|| task.error.as_ref().map(|e| e.message.clone()))
                {
                    update = update.description(summary);
                }
                peer.session_update(&self.acp_id, SessionUpdate::SubagentUpdate(update));
            }
            let entry = children.entry(id.clone()).or_insert_with(|| Child {
                task: task.id.clone(),
                state: task.state,
                translator: Translator::for_replay(self.host.turn_text()),
            });
            entry.task = task.id;
            entry.state = task.state;
            if let Ok(events) = self.host.child_events(child).await {
                for event in events.iter().filter(|e| e.session_id == child) {
                    for mut update in entry.translator.on_event(event) {
                        if matches!(update, SessionUpdate::ToolCall(_)) {
                            self.view.enrich(&mut update);
                        }
                        peer.session_update(&id, update);
                    }
                }
            }
        }
        self.view.live_children.store(live, Ordering::Release);
    }
}

impl Server {
    pub(in crate::acp) async fn cancel_child(&self, id: &str) {
        for root in self.sessions() {
            let task = root
                .children
                .lock()
                .await
                .get(id)
                .filter(|c| !c.state.is_terminal())
                .map(|c| c.task.clone());
            if let Some(task) = task {
                if let Err(error) = root.host.cancel_child(&task).await {
                    tracing::warn!(error = %error.with_causes(), "acp: cannot cancel subagent");
                }
                return;
            }
        }
    }
}
