//! What a shard leader and an executor know of the tenants they serve: the
//! orgs that may not start new turns (suspended or deleted), as the
//! directory shard holds them (cp-dp-protocol.md, "Freshness").
//!
//! Decisions:
//! - The directory shard is the data plane's change stream: every shard
//!   leader and every executor polls its `/shard/tenants` read every
//!   [`POLL`]. A suspension therefore stops new turns within a poll
//!   everywhere that can reach the directory.
//! - Freshness bounds a partition: a leader or executor that hasn't heard
//!   from the directory within [`FRESH`] starts no new turn at all (a
//!   leader offers nothing, an executor pulls nothing). Running turns go
//!   on: suspension refuses new work, it doesn't kill turns.
//! - The same read carries each org's tapped event types (`tap.rs`); a
//!   leader whose shard holds others proposes them, so every replica taps
//!   the same events, within a poll of a policy change.
//! - Two guards, not one: the shard leader doesn't offer a stopped tenant's
//!   sessions, and the executor doesn't run one it was offered anyway (a
//!   leader whose view is a poll older than the executor's).

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::node::Node;

/// How often the view is refreshed.
pub const POLL: Duration = Duration::from_secs(2);
/// How old a view may be before no new turn starts.
pub const FRESH: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct TenantView {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    stopped: BTreeMap<String, String>,
    /// Groups' caps on running turns (`group.rs`).
    limits: BTreeMap<String, u32>,
    heard: Option<Instant>,
}

/// Whether a turn of a tenant may start now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admit {
    Yes,
    /// The view is older than [`FRESH`]: nothing starts.
    Stale,
    /// The tenant is suspended or deleted (the reason).
    Stopped(String),
}

impl TenantView {
    /// A view that has heard just now (a single-shard test fleet with no
    /// directory to poll, and unit tests).
    pub fn fresh() -> Self {
        let view = Self::default();
        view.heard(BTreeMap::new());
        view
    }

    /// The directory answered: these tenants are stopped.
    pub fn heard(&self, stopped: BTreeMap<String, String>) -> Vec<String> {
        let mut inner = self.inner.lock();
        let resumed = inner
            .stopped
            .keys()
            .filter(|t| !stopped.contains_key(*t))
            .cloned()
            .collect();
        inner.stopped = stopped;
        inner.heard = Some(Instant::now());
        resumed
    }

    /// The directory's turn caps, as last heard.
    pub fn heard_limits(&self, limits: BTreeMap<String, u32>) {
        self.inner.lock().limits = limits;
    }

    /// `tenant`'s cap on running turns per shard, if it has one.
    pub fn turn_limit(&self, tenant: Option<&str>) -> Option<u32> {
        self.inner.lock().limits.get(tenant?).copied()
    }

    pub fn is_fresh(&self) -> bool {
        self.inner
            .lock()
            .heard
            .is_some_and(|at| at.elapsed() < FRESH)
    }

    /// May a turn of `tenant` (none: an unmetered, tenantless session)
    /// start now?
    pub fn admit(&self, tenant: Option<&str>) -> Admit {
        let inner = self.inner.lock();
        if inner.heard.is_none_or(|at| at.elapsed() >= FRESH) {
            return Admit::Stale;
        }
        match tenant.and_then(|t| inner.stopped.get(t)) {
            Some(why) => Admit::Stopped(why.clone()),
            None => Admit::Yes,
        }
    }

    #[cfg(test)]
    fn age(&self, by: Duration) {
        let mut inner = self.inner.lock();
        inner.heard = inner.heard.and_then(|at| at.checked_sub(by));
    }
}

/// The directory's answer to `/shard/tenants`.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Tenants {
    /// Org id → why it is stopped (`suspended`, `deleted`, a reason).
    pub stopped: BTreeMap<String, String>,
    /// Org id → the event types its policy taps (`tap.rs`).
    #[serde(default)]
    pub taps: BTreeMap<String, Vec<String>>,
    /// Org id → its cap on running turns per shard (`group.rs`).
    #[serde(default)]
    pub limits: BTreeMap<String, u32>,
}

impl Node {
    /// While this node leads its shard: keep [`Node::tenants`] current.
    pub async fn tenants_loop(self: std::sync::Arc<Self>) {
        let mut tick = tokio::time::interval(POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if !self.is_leader() {
                continue;
            }
            match self.read_tenants().await {
                Ok(tenants) => {
                    self.tenants.heard(tenants.stopped);
                    self.tenants.heard_limits(tenants.limits);
                    self.sync_taps(tenants.taps).await;
                }
                Err(error) => {
                    tracing::debug!(shard = self.cfg.shard, error = %error.with_causes(), "tenants not read")
                }
            }
        }
    }

    async fn read_tenants(&self) -> anyhow::Result<Tenants> {
        let gateway = self
            .gateway
            .get()
            .ok_or_else(|| anyhow::anyhow!("no gateway yet"))?;
        let directory = gateway
            .directory_shard()
            .map_err(|(_, e)| anyhow::anyhow!(e))?;
        if directory == self.cfg.shard {
            let state = self.shared.state.read();
            return Ok(Tenants {
                stopped: state.orgs.stopped(),
                taps: state.orgs.policy_taps(),
                limits: state.orgs.turn_limits(),
            });
        }
        gateway
            .call(directory, "/shard/tenants", None)
            .await
            .map_err(|(_, e)| anyhow::anyhow!(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_tenant_waits_and_a_stale_view_stops_everything() {
        let view = TenantView::default();
        assert_eq!(view.admit(Some("o")), Admit::Stale, "never heard");
        view.heard(BTreeMap::from([("o".into(), "billing".into())]));
        assert_eq!(view.admit(Some("o")), Admit::Stopped("billing".into()));
        assert_eq!(view.admit(Some("p")), Admit::Yes);
        assert_eq!(view.admit(None), Admit::Yes);
        assert_eq!(view.heard(BTreeMap::new()), vec!["o".to_owned()], "resumed");
        assert_eq!(view.admit(Some("o")), Admit::Yes);
        view.age(FRESH);
        assert_eq!(view.admit(None), Admit::Stale);
    }
}
