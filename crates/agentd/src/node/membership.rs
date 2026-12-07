//! Membership transitions and protocol eligibility.

use std::collections::{BTreeMap, BTreeSet};

use openraft::BasicNode;

use super::{Node, NodeId};

impl Node {
    /// Decision: the shard's membership lives in Raft, not in the topology
    /// file. The file seeds the first membership; nodes join and leave with
    /// membership changes (`add_member`, `remove_member`), and every replica
    /// learns the result from the log.
    pub fn members(&self) -> BTreeMap<NodeId, String> {
        self.members.read().clone()
    }

    pub(super) fn member_addr(&self, id: NodeId) -> Option<String> {
        self.members.read().get(&id).cloned()
    }

    pub(super) fn refresh_members(&self) {
        let metrics = self.raft.metrics().borrow().clone();
        let nodes: BTreeMap<NodeId, String> = metrics
            .membership_config
            .nodes()
            .map(|(id, node)| (*id, node.addr.clone()))
            .collect();
        if !nodes.is_empty() {
            *self.members.write() = nodes;
        }
    }

    /// Add `id` at `addr` to this shard: catch it up as a learner, then make
    /// it a voter. Run on the leader.
    pub async fn add_member(&self, id: NodeId, addr: String) -> anyhow::Result<()> {
        let _change = self.membership_change.lock().await;
        let membership = self.raft.metrics().borrow().membership_config.clone();
        if membership.membership().voter_ids().any(|voter| voter == id) {
            let current = membership
                .nodes()
                .find(|(node, _)| **node == id)
                .map(|(_, node)| node.addr.as_str());
            if current == Some(addr.as_str()) {
                self.refresh_members();
                return Ok(());
            }
            anyhow::bail!("node {id} is already a voter at a different address");
        }
        let active = self.shared.state.read().active_protocol_version();
        if active > crate::protocol::MIN_PROTOCOL_VERSION {
            self.ensure_peer_supports(&addr, active).await?;
        }
        self.raft
            .add_learner(id, BasicNode { addr }, true)
            .await
            .map_err(|e| anyhow::anyhow!("add learner: {e}"))?;
        let mut voters: BTreeSet<NodeId> = self
            .raft
            .metrics()
            .borrow()
            .membership_config
            .membership()
            .voter_ids()
            .collect();
        voters.insert(id);
        self.raft
            .change_membership(voters, false)
            .await
            .map_err(|e| anyhow::anyhow!("change membership: {e}"))?;
        self.refresh_members();
        Ok(())
    }

    /// Remove `id` from this shard. Its turns move once it stops answering.
    /// Run on the leader.
    pub async fn remove_member(&self, id: NodeId) -> anyhow::Result<()> {
        let _change = self.membership_change.lock().await;
        let membership = self.raft.metrics().borrow().membership_config.clone();
        if !membership.membership().voter_ids().any(|voter| voter == id)
            && !membership.nodes().any(|(node, _)| *node == id)
        {
            self.refresh_members();
            return Ok(());
        }
        let voters: BTreeSet<NodeId> = membership
            .membership()
            .voter_ids()
            .filter(|v| *v != id)
            .collect();
        if voters.is_empty() {
            anyhow::bail!("a shard keeps at least one voter");
        }
        self.raft
            .change_membership(voters, false)
            .await
            .map_err(|e| anyhow::anyhow!("change membership: {e}"))?;
        self.refresh_members();
        Ok(())
    }
}
