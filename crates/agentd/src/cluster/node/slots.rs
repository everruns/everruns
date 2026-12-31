//! Finish directory slot handoffs after the directory leader that assigned
//! them dies before its delayed `DropSlot` task runs.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::Node;
use crate::state::{Command, ShardId};

const TICK: Duration = Duration::from_secs(5);
const GRACE: Duration = Duration::from_secs(10);
const PER_ROUND: usize = 32;

impl Node {
    pub(super) async fn slot_cleanup_loop(self: Arc<Self>) {
        let mut tick = tokio::time::interval(TICK);
        let mut pending: BTreeMap<u16, (ShardId, Instant)> = BTreeMap::new();
        let mut cleaned = BTreeSet::new();
        loop {
            tick.tick().await;
            if !self.is_leader() {
                pending.clear();
                cleaned.clear();
                continue;
            }
            let Some(gateway) = self.gateway.get() else {
                continue;
            };
            let sealed = self.shared.state.read().sealed.clone();
            pending.retain(|slot, _| sealed.contains_key(slot));
            cleaned.retain(|slot| sealed.contains_key(slot));
            if sealed.is_empty() {
                continue;
            }
            if !gateway.try_refresh_registry().await {
                pending.clear();
                continue;
            }
            let now = Instant::now();
            let mut due = Vec::new();
            for (&slot, &to) in &sealed {
                if cleaned.contains(&slot) {
                    continue;
                }
                let Ok(owner) = gateway.slot_owner(slot) else {
                    pending.remove(&slot);
                    continue;
                };
                if owner == self.cfg.shard {
                    pending.remove(&slot);
                    continue;
                }
                match pending.get(&slot) {
                    Some(&(seen_owner, since)) if seen_owner == owner && now - since >= GRACE => {
                        due.push((slot, to));
                    }
                    Some(&(seen_owner, _)) if seen_owner == owner => {}
                    _ => {
                        pending.insert(slot, (owner, now));
                    }
                }
                if due.len() == PER_ROUND {
                    break;
                }
            }
            for (slot, to) in due {
                if !self.is_leader() {
                    break;
                }
                // An Adopt may have unsealed and then re-sealed this slot
                // while the directory was being read. Do not drop that copy.
                if self.shared.state.read().sealed.get(&slot) != Some(&to) {
                    pending.remove(&slot);
                    continue;
                }
                match self.propose(Command::DropSlot { slot }).await {
                    Ok(_) => {
                        cleaned.insert(slot);
                        pending.remove(&slot);
                    }
                    Err(error) => {
                        tracing::debug!(slot, error = %error.with_causes(), "slot cleanup will retry");
                    }
                }
            }
        }
    }
}
