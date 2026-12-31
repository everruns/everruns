//! Protocol ratchet: prove every current member decodes the next version
//! before committing it, including learners that might later be promoted.
//!
//! Decision (2026-12-08): the leader finalizes the next version on its own
//! once every member has advertised it for [`finalize_after`] (30 minutes by
//! default, `AGENTD_PROTOCOL_FINALIZE_AFTER` seconds, `off` to leave it to
//! an operator). Finalizing closes the way back to a build that cannot
//! decode the new version, so it waits out a rollout first; a step nobody
//! has to remember beats new commands staying inert after every release.

use everruns_contracts::error_causes::WithCauses as _;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::network::raft_addr;
use crate::state::{Command, Response};

use super::Node;

/// The setting's name.
pub const FINALIZE_AFTER_ENV: &str = "AGENTD_PROTOCOL_FINALIZE_AFTER";
const FINALIZE_AFTER_DEFAULT: Duration = Duration::from_secs(30 * 60);
static FINALIZE_AFTER: OnceLock<Option<Duration>> = OnceLock::new();

/// How long every member must advertise the next version before the leader
/// finalizes it; `None` when an operator does it.
pub fn finalize_after() -> Option<Duration> {
    *FINALIZE_AFTER.get_or_init(|| parse_finalize_after(std::env::var(FINALIZE_AFTER_ENV).ok()))
}

/// Set the delay for this process before any node reads it (tests).
pub fn set_finalize_after(after: Option<Duration>) {
    let _ = FINALIZE_AFTER.set(after);
}

fn parse_finalize_after(value: Option<String>) -> Option<Duration> {
    match value.as_deref().map(str::trim) {
        None | Some("") => Some(FINALIZE_AFTER_DEFAULT),
        Some("off" | "false" | "never") => None,
        Some(secs) => match secs.parse::<u64>() {
            Ok(secs) => Some(Duration::from_secs(secs)),
            Err(_) => {
                tracing::warn!(
                    value = secs,
                    "{FINALIZE_AFTER_ENV} is not seconds or `off`; using the default"
                );
                Some(FINALIZE_AFTER_DEFAULT)
            }
        },
    }
}

impl Node {
    /// Leader only: finalize the next protocol version once every member
    /// has advertised it for [`finalize_after`].
    pub(super) async fn protocol_loop(self: std::sync::Arc<Self>) {
        let Some(after) = finalize_after() else {
            return;
        };
        let mut tick = tokio::time::interval(
            (after / 4).clamp(Duration::from_millis(200), Duration::from_secs(60)),
        );
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut ready: Option<(u32, Instant)> = None;
        loop {
            tick.tick().await;
            let next = self.shared.state.read().active_protocol_version() + 1;
            if !self.is_leader() || next > crate::protocol::MAX_PROTOCOL_VERSION {
                ready = None;
                continue;
            }
            if let Err(error) = self.members_support(next).await {
                if ready.take().is_some() {
                    tracing::info!(error = %error.with_causes(), version = next, "protocol finalize waits again");
                }
                continue;
            }
            if !matches!(ready, Some((version, _)) if version == next) {
                ready = Some((next, Instant::now()));
            }
            if ready.is_some_and(|(_, since)| since.elapsed() < after) {
                continue;
            }
            match self.finalize_protocol(next).await {
                Ok(()) => {
                    tracing::info!(
                        version = next,
                        "protocol finalized: every member advertised it"
                    );
                    ready = None;
                }
                Err(error) => {
                    tracing::warn!(error = %error.with_causes(), version = next, "finalizing the protocol")
                }
            }
        }
    }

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
        let members = self.members_support(version).await?;
        let command = Command::BumpProtocol { version, members };
        #[cfg(unix)]
        let response = if self.custody.is_some() {
            self.batcher.submit(command).await?.0
        } else {
            self.raft.client_write(command).await?.data
        };
        #[cfg(not(unix))]
        let response = self.raft.client_write(command).await?.data;
        anyhow::ensure!(
            matches!(&response, Response::Ok),
            "protocol ratchet rejected: {:?}",
            response
        );
        Ok(())
    }

    /// The committed members, in id order, once each one (this node
    /// included) advertises that it decodes `version`.
    async fn members_support(&self, version: u32) -> anyhow::Result<Vec<crate::types::NodeId>> {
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
        Ok(members.into_iter().map(|(id, _)| id).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_finalize_delay_reads_seconds_or_off() {
        assert_eq!(parse_finalize_after(None), Some(FINALIZE_AFTER_DEFAULT));
        assert_eq!(
            parse_finalize_after(Some(" ".into())),
            Some(FINALIZE_AFTER_DEFAULT)
        );
        assert_eq!(parse_finalize_after(Some("off".into())), None);
        assert_eq!(
            parse_finalize_after(Some("120".into())),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            parse_finalize_after(Some("soon".into())),
            Some(FINALIZE_AFTER_DEFAULT)
        );
    }
}
