//! Briefly cached running counts for the shard scheduler.
//!
//! One pass over session state supplies both node and tenant limits. A
//! per-candidate tenant scan used to make a 250 ms scheduler tick O(N²).

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use parking_lot::MutexGuard;

use super::{Node, now_ms};
use crate::state::ShardState;
use crate::types::NodeId;

pub(super) struct LoadCounts {
    pub(super) at: Instant,
    pub(super) nodes: BTreeMap<NodeId, usize>,
    tenants: HashMap<String, usize>,
    unassigned: usize,
}

impl LoadCounts {
    fn from_state(state: &ShardState, now: i64) -> Self {
        let mut nodes = BTreeMap::new();
        let mut tenants = HashMap::new();
        let mut unassigned = 0;
        for session in state.sessions.values() {
            if let Some(holder) = &session.authority.holder
                && holder.expires_ms > now
            {
                *nodes.entry(holder.node).or_insert(0) += 1;
                match session.tenant.as_deref() {
                    Some(tenant) => increment(&mut tenants, tenant),
                    None => unassigned += 1,
                }
            }
        }
        Self {
            at: Instant::now(),
            nodes,
            tenants,
            unassigned,
        }
    }

    fn tenant_count(&self, tenant: &Option<String>) -> usize {
        tenant.as_deref().map_or(self.unassigned, |tenant| {
            self.tenants.get(tenant).copied().unwrap_or(0)
        })
    }

    fn bump_tenant(&mut self, tenant: &Option<String>) {
        match tenant.as_deref() {
            Some(tenant) => increment(&mut self.tenants, tenant),
            None => self.unassigned += 1,
        }
    }
}

fn increment(counts: &mut HashMap<String, usize>, tenant: &str) {
    if let Some(count) = counts.get_mut(tenant) {
        *count += 1;
    } else {
        counts.insert(tenant.to_owned(), 1);
    }
}

impl Node {
    /// Recount at most every 100 ms, and account for dispatches between counts.
    pub(super) fn counted(&self, state: &ShardState) -> MutexGuard<'_, Option<LoadCounts>> {
        let mut cache = self.load.lock();
        if cache
            .as_ref()
            .is_none_or(|counts| counts.at.elapsed() > Duration::from_millis(100))
        {
            *cache = Some(LoadCounts::from_state(state, now_ms()));
        }
        cache
    }

    pub(super) fn running_for_tenant(&self, state: &ShardState, tenant: &Option<String>) -> usize {
        self.counted(state)
            .as_ref()
            .map(|counts| counts.tenant_count(tenant))
            .unwrap_or(0)
    }

    /// Turns running in the shard (every unexpired epoch), as last counted.
    pub fn running_turns(&self, state: &ShardState) -> usize {
        self.counted(state)
            .as_ref()
            .map_or(0, |counts| counts.nodes.values().sum())
    }

    /// Count a turn handed to a pull executor until the next recount.
    pub(super) fn bump_running(&self) {
        if let Some(counts) = self.load.lock().as_mut() {
            *counts.nodes.entry(crate::remote::EXECUTOR_IDS).or_insert(0) += 1;
        }
    }

    /// Count a dispatched turn for its tenant until its epoch appears in state.
    pub(super) fn bump_tenant(&self, tenant: &Option<String>) {
        if let Some(counts) = self.load.lock().as_mut() {
            counts.bump_tenant(tenant);
        }
    }
}

#[cfg(test)]
mod tests {
    use everruns_contracts::typed_id::SessionId;

    use super::*;
    use crate::authority::Holder;
    use crate::state::SessionState;

    #[test]
    fn counts_only_unexpired_epochs_by_node_and_tenant() {
        let mut state = ShardState::default();
        for (node, tenant, expires_ms) in [
            (1, Some("a"), 101),
            (2, Some("a"), 102),
            (1, Some("b"), 103),
            (2, Some("a"), 100),
        ] {
            state.sessions.insert(
                SessionId::new(),
                SessionState {
                    tenant: tenant.map(str::to_owned),
                    authority: crate::authority::Authority {
                        holder: Some(Holder {
                            name: "worker".into(),
                            node,
                            fence: 1,
                            expires_ms,
                        }),
                        ..Default::default()
                    }
                    .into(),
                    ..Default::default()
                },
            );
        }
        let mut counts = LoadCounts::from_state(&state, 100);
        assert_eq!(counts.nodes.get(&1), Some(&2));
        assert_eq!(counts.nodes.get(&2), Some(&1));
        assert_eq!(counts.tenant_count(&Some("a".into())), 2);
        assert_eq!(counts.tenant_count(&Some("b".into())), 1);
        assert_eq!(counts.tenant_count(&None), 0);
        counts.bump_tenant(&Some("a".into()));
        counts.bump_tenant(&None);
        assert_eq!(counts.tenant_count(&Some("a".into())), 3);
        assert_eq!(counts.tenant_count(&None), 1);
    }
}
