//! Member health used for executor placement and stream ownership.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::types::NodeId;

use super::Node;

impl Node {
    pub(crate) fn alive_members(&self) -> BTreeSet<NodeId> {
        let fresh = Duration::from_millis(1500);
        let alive = self.alive.lock();
        let mut set: BTreeSet<NodeId> = alive
            .iter()
            .filter(|(_, seen)| seen.elapsed() < fresh)
            .map(|(id, _)| *id)
            .collect();
        set.insert(self.cfg.node_id);
        set
    }

    /// Track which members answer, for executor placement.
    pub(super) async fn liveness_loop(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_millis(300));
        loop {
            tick.tick().await;
            self.refresh_members();
            for (id, addr) in self.members() {
                if id == self.cfg.node_id {
                    continue;
                }
                let node = self.clone();
                tokio::spawn(async move {
                    let ok = node
                        .shard_http
                        .get(format!("http://{addr}/health"))
                        .timeout(Duration::from_millis(250))
                        .send()
                        .await
                        .is_ok_and(|r| r.status().is_success());
                    if ok {
                        node.alive.lock().insert(id, Instant::now());
                    }
                });
            }
        }
    }
}
