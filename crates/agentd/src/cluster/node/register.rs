//! Keeping the shard's entry in the directory's shard registry current.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use super::{Node, NodeId};
use crate::state::{Command, Response};

impl Node {
    /// While this node leads, keep the shard's entry in the directory's shard
    /// registry equal to its Raft membership: that is how a new shard joins
    /// the fleet and how gateways learn a shard's nodes changed.
    pub(super) async fn register_loop(self: Arc<Self>) {
        let mut registered: Option<BTreeMap<NodeId, String>> = None;
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            if !self.is_leader() {
                registered = None;
                continue;
            }
            let Some(gateway) = self.gateway.get() else {
                continue;
            };
            let members = self.members();
            if registered.as_ref() == Some(&members) {
                continue;
            }
            let Ok(directory) = gateway.directory_shard() else {
                continue;
            };
            let local_protocol = self.shared.state.read().active_protocol_version();
            // Decision (prod 2026-12-18): the directory shard registers itself
            // through its own log, never through a gateway. A gateway finds
            // a shard's nodes in the directory's registry, so after a restore
            // at new addresses (a namespace move) the directory's own entry
            // still names the old ones: routing this write through it could
            // never land, and every call to the shard failed until DNS for
            // the old name was faked.
            let own_directory = directory == self.cfg.shard;
            let directory_protocol = if own_directory {
                local_protocol
            } else {
                gateway
                    .call::<crate::inspect::ShardReport>(directory, "/shard/inspect", None)
                    .await
                    .map(|report| report.active_protocol_version)
                    .unwrap_or(1)
            };
            let command = if local_protocol >= 4 && directory_protocol >= 4 {
                Command::RegisterQuotaShard {
                    shard: self.cfg.shard,
                    members: members.clone().into_iter().collect(),
                    active_protocol: local_protocol,
                    empty_metered_schedules: !self
                        .shared
                        .state
                        .read()
                        .schedule_inventory
                        .has_metered(),
                }
            } else {
                Command::RegisterShard {
                    shard: self.cfg.shard,
                    members: members.clone().into_iter().collect(),
                }
            };
            let proposed = if own_directory {
                self.propose(command)
                    .await
                    .map(|(response, _)| response)
                    .map_err(|error| {
                        (
                            axum::http::StatusCode::SERVICE_UNAVAILABLE,
                            format!("{error:#}"),
                        )
                    })
            } else {
                gateway.propose(directory, &command).await
            };
            match proposed {
                Ok(Response::Ok | Response::Duplicate) => {
                    // The gateway sharing this node routes by the new entry
                    // now; a directory node reads it from its own state, as
                    // a remote read would go through the stale entry.
                    if own_directory {
                        let registry = crate::api::Registry::of(&self.shared.state.read());
                        gateway.set_registry(registry);
                    } else {
                        gateway.refresh_registry().await;
                    }
                    tracing::info!(shard = self.cfg.shard, ?members, "shard registered");
                    registered = Some(members);
                }
                Ok(other) => tracing::debug!(
                    ?other,
                    "shard registration refused; finalize protocol4 for an empty new shard when quota is active"
                ),
                Err((_, error)) => {
                    tracing::debug!(error = %error.with_causes(), "shard registration failed")
                }
            }
        }
    }
}
