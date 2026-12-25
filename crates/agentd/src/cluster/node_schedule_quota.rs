//! Recover pending schedules through the same directory authority as new work.
use crate::node::Node;
use std::sync::Arc;
impl Node {
    pub(crate) async fn schedule_quota_recovery_loop(self: Arc<Self>) {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
        let mut after = None;
        loop {
            tick.tick().await;
            if !self.is_leader() {
                after = None;
                continue;
            }
            if self.shared.state.read().active_protocol_version() < 4 {
                continue;
            }
            let Some(gateway) = self.gateway.get() else {
                continue;
            };
            let page = self
                .shared
                .state
                .read()
                .schedule_inventory
                .pending_page(after.as_deref());
            if page.is_empty() {
                after = None;
                continue;
            }
            for (key, session, id) in page {
                after = Some(key);
                let live = self
                    .shared
                    .state
                    .read()
                    .sessions
                    .get(&session)
                    .is_some_and(|state| {
                        state.placement == crate::state::Placement::Live
                            && !state.importing
                            && state.revert_pending.is_none()
                    });
                if !live || !self.is_leader() {
                    continue;
                }
                match tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    crate::execution::schedule_quota_client::recover(gateway, session, id),
                )
                .await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err((_, reason))) => {
                        tracing::debug!(%session,%id,%reason,"schedule reauthorization pending")
                    }
                    Err(_) => {
                        tracing::debug!(%session,%id,"schedule reauthorization timed out; reservation remains conservative")
                    }
                }
            }
        }
    }
}
