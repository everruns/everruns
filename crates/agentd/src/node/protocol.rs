//! Protocol ratchet: prove every current member decodes the next version
//! before committing it, including learners that might later be promoted.

use std::time::Duration;

use crate::network::raft_addr;
use crate::state::{Command, Response};

use super::Node;

impl Node {
    pub(super) async fn ensure_peer_supports(
        &self,
        addr: &str,
        version: u32,
    ) -> anyhow::Result<()> {
        let url = format!(
            "http://{}/raft/protocol",
            raft_addr(addr, self.cfg.raft_port_offset)
        );
        let response = self
            .shard_http
            .get(url)
            .timeout(Duration::from_secs(3))
            .send()
            .await?
            .error_for_status()?;
        let range = response
            .headers()
            .get(crate::protocol::HEADER)
            .and_then(|header| header.to_str().ok());
        anyhow::ensure!(
            crate::protocol::supports(range, version),
            "member {addr} cannot decode protocol {version} (advertises {range:?})"
        );
        Ok(())
    }

    /// Finalize one protocol step on the leader. The membership lock blocks
    /// a local learner or voter change until the ratchet is committed; the
    /// replicated member list also rejects a stale check after leader change.
    pub async fn finalize_protocol(&self, version: u32) -> anyhow::Result<()> {
        let _change = self.membership_change.lock().await;
        anyhow::ensure!(self.is_leader(), "not the shard leader");
        crate::protocol::ensure_supported(version)?;
        let active = self.shared.state.read().active_protocol_version();
        if active == version {
            return Ok(());
        }
        anyhow::ensure!(
            version == active + 1,
            "protocol ratchet must advance one version"
        );
        let membership = self.raft.metrics().borrow().membership_config.clone();
        let mut members: Vec<_> = membership
            .nodes()
            .map(|(id, node)| (*id, node.addr.clone()))
            .collect();
        members.sort_by_key(|(id, _)| *id);
        anyhow::ensure!(!members.is_empty(), "shard has no committed members");
        for (id, addr) in &members {
            if *id == self.cfg.node_id {
                anyhow::ensure!(
                    crate::protocol::supports(Some(&crate::protocol::supported_range()), version),
                    "this node cannot decode protocol {version}"
                );
            } else {
                self.ensure_peer_supports(addr, version).await?;
            }
        }
        let written = self
            .raft
            .client_write(Command::BumpProtocol {
                version,
                members: members.into_iter().map(|(id, _)| id).collect(),
            })
            .await?;
        anyhow::ensure!(
            matches!(&written.data, Response::Ok),
            "protocol ratchet rejected: {:?}",
            written.data
        );
        Ok(())
    }
}
