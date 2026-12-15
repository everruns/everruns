//! Handing activations to executors that pull them with credits (data plane
//! v2 step 6, design.md "Executors").
//!
//! Decisions:
//! - Executors are a pool shared by every shard. An executor offers each
//!   shard some of its free slots as **credits** in a long poll
//!   (`/shard/exec/pull`); the shard's leader hands out an activation only
//!   against a credit, so an executor is never oversubscribed. Credits the
//!   shard can't use within the poll go back with an empty reply, and the
//!   executor offers them elsewhere.
//! - **Soft affinity**: a session goes first to the executor that ran it
//!   last, while that executor has a credit here, because its mirror and
//!   caches are warm; otherwise to the executor offering the most credits.
//! - Owed sessions no credit was free for wait in a queue, oldest first,
//!   and are handed out as credits arrive; the scheduler's periodic sweep
//!   covers anything the queue missed.
//! - A pull whose executor went away (its connection dropped, so the
//!   handler never finished) is withdrawn at once: its credits would
//!   otherwise stay on offer, and soft affinity would keep handing that
//!   executor's sessions to nobody until they ran out.
//! - **Quarantine**: a turn whose holders died [`QUARANTINE_AFTER`] times
//!   without progress goes only to a quarantine executor (`--quarantine`,
//!   one slot), and waits for one while any is in the fleet. Ordinary
//!   turns never go there. With no quarantine executor seen for
//!   [`QUARANTINE_PRESENT`], it runs as before. Its one slot pulls from
//!   one shard at a time, so it also announces itself to every shard with
//!   no credit (a pull of zero) and rotates the slot between shards:
//!   otherwise the shard holding the turn never sees it, and gives the
//!   turn to an ordinary executor.
//!
//! Decision (prod 2026-12-07): one Developer turn killed whichever
//! executor ran it, and each kill ended every other turn on it, about 60
//! at a time, three times over before the poison guard sealed it (19 kills
//! across two executors). What a turn will need can't be known up front,
//! so a turn that has killed its holder twice gets its last try alone,
//! where it can take down nothing but itself.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use everruns_contracts::typed_id::SessionId;
use parking_lot::Mutex;
use tokio::sync::Notify;

use crate::remote::ExecutorId;

/// Claims since a turn last made progress after which it is quarantined:
/// its holders died this many times, and the next claim is its last
/// before the poison guard seals it (Engine seals past 3).
pub const QUARANTINE_AFTER: u32 = 2;

/// How long after a quarantine executor last pulled quarantined turns wait
/// for one rather than run with the others.
pub const QUARANTINE_PRESENT: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Dispatch {
    pulls: Mutex<HashMap<ExecutorId, Pull>>,
    runtime_executors: Mutex<runtime::RuntimeExecutors>,
    waiting: Mutex<Waiting>,
    /// The executor that last got each session.
    last: Mutex<HashMap<SessionId, ExecutorId>>,
    /// Sessions whose next claim is quarantined ([`mark`](Self::mark)).
    quarantined: Mutex<HashSet<SessionId>>,
    runtime_required: Mutex<HashSet<SessionId>>,
    /// When a quarantine executor last pulled.
    quarantine_seen: Mutex<Option<Instant>>,
    next_token: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
struct Waiting {
    order: VecDeque<SessionId>,
    queued: HashSet<SessionId>,
}

struct Pull {
    token: u64,
    credits: usize,
    quarantine: bool,
    injected_runtime: bool,
    offered: Vec<SessionId>,
    notify: Arc<Notify>,
}

/// A registered pull: wait on `notify`, then [`Dispatch::take`] it.
pub struct Ticket {
    pub executor: ExecutorId,
    pub token: u64,
    pub notify: Arc<Notify>,
}

impl Dispatch {
    /// Hold `credits` from `executor` until taken. A newer pull from the
    /// same executor replaces an older one (whose waiter then finds it
    /// gone and returns what it was offered, if anything).
    pub fn register(&self, executor: ExecutorId, credits: usize, quarantine: bool) -> Ticket {
        self.register_runtime(executor, credits, quarantine, false)
    }

    pub fn register_runtime(
        &self,
        executor: ExecutorId,
        credits: usize,
        quarantine: bool,
        injected_runtime: bool,
    ) -> Ticket {
        if quarantine {
            self.quarantine_seen();
        }
        let token = self
            .next_token
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let notify = Arc::new(Notify::new());
        let replaced = self.pulls.lock().insert(
            executor,
            Pull {
                token,
                credits,
                quarantine,
                injected_runtime,
                offered: Vec::new(),
                notify: notify.clone(),
            },
        );
        if let Some(old) = replaced {
            // Its offers would be lost with it: put them back first.
            for session in old.offered {
                self.queue_front(session);
            }
            old.notify.notify_one();
        }
        Ticket {
            executor,
            token,
            notify,
        }
    }

    pub fn require_runtime(&self, session: SessionId, required: bool) {
        let mut required_sessions = self.runtime_required.lock();
        if required {
            required_sessions.insert(session);
        } else {
            required_sessions.remove(&session);
        }
    }

    /// Whether `ticket`'s pull has used all its credits.
    pub fn full(&self, ticket: &Ticket) -> bool {
        self.pulls
            .lock()
            .get(&ticket.executor)
            .is_none_or(|p| p.token != ticket.token || p.credits == 0)
    }

    /// End `ticket`'s pull and take what it was offered.
    pub fn take(&self, ticket: &Ticket) -> Vec<SessionId> {
        let mut pulls = self.pulls.lock();
        match pulls.get(&ticket.executor) {
            Some(pull) if pull.token == ticket.token => pulls
                .remove(&ticket.executor)
                .map(|p| p.offered)
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Withdraw `ticket`'s pull, abandoned before [`take`](Self::take):
    /// its credits go, and what it was offered waits again, first in line.
    pub fn abandon(&self, ticket: &Ticket) {
        let offered = {
            let mut pulls = self.pulls.lock();
            match pulls.get(&ticket.executor) {
                Some(pull) if pull.token == ticket.token => pulls
                    .remove(&ticket.executor)
                    .map(|p| p.offered)
                    .unwrap_or_default(),
                _ => return,
            }
        };
        for session in offered.into_iter().rev() {
            self.queue_front(session);
        }
    }

    /// Whether `session`'s next claim is quarantined: `attempts` claims
    /// since it last made progress. Called before it is offered or queued.
    pub fn mark(&self, session: SessionId, attempts: u32) {
        let mut quarantined = self.quarantined.lock();
        if attempts >= QUARANTINE_AFTER {
            quarantined.insert(session);
        } else {
            quarantined.remove(&session);
        }
    }

    /// A quarantine executor pulled here, or announced itself with no
    /// credit to offer (its one slot was pulling from another shard).
    pub fn quarantine_seen(&self) {
        *self.quarantine_seen.lock() = Some(Instant::now());
    }

    /// Whether a quarantine executor pulled within [`QUARANTINE_PRESENT`].
    fn quarantine_present(&self) -> bool {
        self.quarantine_seen
            .lock()
            .is_some_and(|at| at.elapsed() < QUARANTINE_PRESENT)
    }

    /// The kind of pull `session` may go to: `Some(true)` only a
    /// quarantine one, `Some(false)` only an ordinary one, `None` any.
    fn wants(&self, session: &SessionId) -> Option<bool> {
        if !self.quarantined.lock().contains(session) {
            Some(false)
        } else if self.quarantine_present() {
            Some(true)
        } else {
            None
        }
    }

    /// Hand `session` to a pull with a free credit, the executor that ran
    /// it last first; a quarantined one only to a quarantine executor
    /// while there is one. `None`: no credit is free for it.
    pub fn offer(&self, session: SessionId) -> Option<ExecutorId> {
        let wants = self.wants(&session);
        let required = self.runtime_required.lock().contains(&session);
        let fits = |p: &Pull| {
            p.credits > 0
                && wants.is_none_or(|q| p.quarantine == q)
                && (!required || p.injected_runtime)
        };
        let mut pulls = self.pulls.lock();
        // A quarantined turn's last executor is the one it killed.
        let last = (wants == Some(false))
            .then(|| self.last.lock().get(&session).copied())
            .flatten();
        let executor = last
            .filter(|last| pulls.get(last).is_some_and(fits))
            .or_else(|| {
                pulls
                    .iter()
                    .filter(|(_, p)| fits(p))
                    .max_by_key(|(id, p)| (p.credits, std::cmp::Reverse(**id)))
                    .map(|(id, _)| *id)
            })?;
        if wants == Some(true) {
            tracing::warn!(
                %session,
                executor,
                "quarantined: the turn's holders kept dying, it runs alone"
            );
        }
        let pull = pulls.get_mut(&executor)?;
        pull.credits -= 1;
        pull.offered.push(session);
        pull.notify.notify_one();
        drop(pulls);
        self.last.lock().insert(session, executor);
        Some(executor)
    }

    /// Credits held and not yet used.
    pub fn free_credits(&self) -> usize {
        self.pulls.lock().values().map(|p| p.credits).sum()
    }

    /// Up to as many waiting sessions as free credits can take, oldest
    /// first, out of the queue: quarantined ones against quarantine
    /// credits, the rest against ordinary ones. The others keep their
    /// place.
    pub fn waiting_for_credits(&self) -> Vec<SessionId> {
        let (mut ordinary, mut quarantine) = (0usize, 0usize);
        for pull in self.pulls.lock().values() {
            if pull.quarantine {
                quarantine += pull.credits;
            } else {
                ordinary += pull.credits;
            }
        }
        let present = self.quarantine_present();
        if !present {
            ordinary += quarantine;
            quarantine = 0;
        }
        let quarantined = self.quarantined.lock().clone();
        let mut waiting = self.waiting.lock();
        let mut out = Vec::new();
        let mut kept = VecDeque::with_capacity(waiting.order.len());
        while ordinary + quarantine > 0
            && let Some(session) = waiting.order.pop_front()
        {
            let budget = if present && quarantined.contains(&session) {
                &mut quarantine
            } else {
                &mut ordinary
            };
            if *budget == 0 {
                kept.push_back(session);
                continue;
            }
            *budget -= 1;
            out.push(session);
        }
        kept.extend(waiting.order.drain(..));
        waiting.order = kept;
        for session in &out {
            waiting.queued.remove(session);
        }
        out
    }

    /// Owed `session` waits for a credit.
    pub fn queue(&self, session: SessionId) {
        let mut waiting = self.waiting.lock();
        if waiting.queued.insert(session) {
            waiting.order.push_back(session);
        }
    }

    fn queue_front(&self, session: SessionId) {
        let mut waiting = self.waiting.lock();
        if waiting.queued.insert(session) {
            waiting.order.push_front(session);
        }
    }

    /// Up to `n` waiting sessions, oldest first, out of the queue.
    pub fn waiting(&self, n: usize) -> Vec<SessionId> {
        let mut waiting = self.waiting.lock();
        let n = n.min(waiting.order.len());
        let out: Vec<SessionId> = waiting.order.drain(..n).collect();
        for session in &out {
            waiting.queued.remove(session);
        }
        out
    }

    pub fn queued(&self) -> usize {
        self.waiting.lock().order.len()
    }

    /// Forget sessions that are no longer here.
    pub fn retain(&self, here: impl Fn(&SessionId) -> bool) {
        self.last.lock().retain(|session, _| here(session));
        self.quarantined.lock().retain(|session| here(session));
        self.runtime_required.lock().retain(|session| here(session));
        let mut waiting = self.waiting.lock();
        waiting.order.retain(|session| here(session));
        let order: HashSet<SessionId> = waiting.order.iter().copied().collect();
        waiting.queued = order;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_goes_back_to_its_last_executor_while_it_has_credit() {
        let dispatch = Dispatch::default();
        let s = SessionId::new();
        let a = dispatch.register(1, 1, false);
        assert_eq!(dispatch.offer(s), Some(1));
        assert_eq!(dispatch.take(&a), vec![s]);
        let _a = dispatch.register(1, 1, false);
        let _b = dispatch.register(2, 5, false);
        assert_eq!(dispatch.offer(s), Some(1), "affinity beats more credits");
        assert_eq!(dispatch.offer(SessionId::new()), Some(2));
    }

    #[test]
    fn no_credit_no_activation() {
        let dispatch = Dispatch::default();
        assert_eq!(dispatch.offer(SessionId::new()), None);
        let ticket = dispatch.register(1, 1, false);
        assert!(dispatch.offer(SessionId::new()).is_some());
        assert!(dispatch.full(&ticket));
        assert_eq!(dispatch.offer(SessionId::new()), None);
    }

    #[test]
    fn a_replaced_pull_gives_its_offers_back() {
        let dispatch = Dispatch::default();
        let s = SessionId::new();
        let old = dispatch.register(1, 2, false);
        dispatch.offer(s);
        let _new = dispatch.register(1, 2, false);
        assert!(dispatch.take(&old).is_empty());
        assert_eq!(dispatch.waiting(10), vec![s]);
    }

    #[test]
    fn an_abandoned_pull_frees_its_credits_and_gives_its_offers_back() {
        let dispatch = Dispatch::default();
        let (a, b) = (SessionId::new(), SessionId::new());
        let gone = dispatch.register(1, 4, false);
        assert_eq!(dispatch.offer(a), Some(1));
        dispatch.abandon(&gone);
        assert_eq!(dispatch.free_credits(), 0, "the gone executor's credits");
        assert_eq!(dispatch.waiting(10), vec![a], "its offer waits again");
        let _other = dispatch.register(2, 4, false);
        assert_eq!(
            dispatch.offer(a),
            Some(2),
            "affinity no longer points at the executor that went away"
        );
        assert_eq!(dispatch.offer(b), Some(2));
    }

    #[test]
    fn abandoning_a_replaced_pull_leaves_the_newer_one() {
        let dispatch = Dispatch::default();
        let old = dispatch.register(1, 2, false);
        let _new = dispatch.register(1, 3, false);
        dispatch.abandon(&old);
        assert_eq!(dispatch.free_credits(), 3);
    }

    #[test]
    fn waiting_sessions_leave_in_order_once() {
        let dispatch = Dispatch::default();
        let (a, b) = (SessionId::new(), SessionId::new());
        dispatch.queue(a);
        dispatch.queue(b);
        dispatch.queue(a);
        assert_eq!(dispatch.waiting(10), vec![a, b]);
        assert!(dispatch.waiting(10).is_empty());
    }

    /// Prod 2026-12-07: a turn that killed two executors gets its last
    /// claim on the quarantine executor, never on the one it killed.
    #[test]
    fn a_turn_whose_holders_kept_dying_runs_only_on_a_quarantine_executor() {
        let dispatch = Dispatch::default();
        let poison = SessionId::new();
        let first = dispatch.register(1, 4, false);
        assert_eq!(dispatch.offer(poison), Some(1));
        dispatch.take(&first);
        let _ordinary = dispatch.register(1, 4, false);
        let quarantine = dispatch.register(9, 1, true);
        dispatch.mark(poison, QUARANTINE_AFTER);
        assert_eq!(
            dispatch.offer(poison),
            Some(9),
            "not back to the killed one"
        );
        assert_eq!(dispatch.take(&quarantine), vec![poison]);
        // The quarantine executor is busy: the turn waits for it.
        assert_eq!(dispatch.offer(poison), None);
        // It made progress (attempts back to 1): ordinary again.
        dispatch.mark(poison, 1);
        assert_eq!(dispatch.offer(poison), Some(1));
    }

    #[test]
    fn ordinary_turns_never_go_to_a_quarantine_executor() {
        let dispatch = Dispatch::default();
        let _quarantine = dispatch.register(9, 1, true);
        let s = SessionId::new();
        dispatch.mark(s, 1);
        assert_eq!(dispatch.offer(s), None);
        assert_eq!(dispatch.offer(SessionId::new()), None, "unmarked too");
        let _ordinary = dispatch.register(1, 1, false);
        assert_eq!(dispatch.offer(s), Some(1));
    }

    /// Self-hosted fleets with no quarantine executor run such a turn as
    /// before, so it still reaches the poison guard.
    #[test]
    fn with_no_quarantine_executor_a_quarantined_turn_runs_as_before() {
        let dispatch = Dispatch::default();
        let _ordinary = dispatch.register(1, 2, false);
        let s = SessionId::new();
        dispatch.mark(s, QUARANTINE_AFTER + 1);
        assert_eq!(dispatch.offer(s), Some(1));
        // A quarantine executor last seen long ago counts as gone.
        *dispatch.quarantine_seen.lock() = Instant::now().checked_sub(QUARANTINE_PRESENT * 2);
        let t = SessionId::new();
        dispatch.mark(t, QUARANTINE_AFTER);
        assert_eq!(dispatch.offer(t), Some(1));
    }

    /// The quarantine executor's one slot is pulling from another shard:
    /// its announcement (a pull of zero) still keeps the turn waiting here
    /// for it instead of going to an ordinary executor.
    #[test]
    fn an_announced_quarantine_executor_holds_its_turns_while_its_slot_is_elsewhere() {
        let dispatch = Dispatch::default();
        let _ordinary = dispatch.register(1, 2, false);
        dispatch.quarantine_seen();
        let s = SessionId::new();
        dispatch.mark(s, QUARANTINE_AFTER);
        assert_eq!(dispatch.offer(s), None);
        dispatch.queue(s);
        let _quarantine = dispatch.register(9, 1, true);
        assert_eq!(dispatch.waiting_for_credits(), vec![s]);
        assert_eq!(dispatch.offer(s), Some(9));
    }

    #[test]
    fn waiting_turns_go_to_the_credits_that_can_take_them_and_others_keep_their_place() {
        let dispatch = Dispatch::default();
        let [a, poison, b, c] = std::array::from_fn(|_| SessionId::new());
        for s in [a, poison, b, c] {
            dispatch.queue(s);
        }
        dispatch.mark(poison, QUARANTINE_AFTER);
        let _quarantine = dispatch.register(9, 1, true);
        assert_eq!(dispatch.waiting_for_credits(), vec![poison]);
        assert_eq!(dispatch.queued(), 3);
        let _ordinary = dispatch.register(1, 2, false);
        assert_eq!(dispatch.waiting_for_credits(), vec![a, b]);
        assert_eq!(dispatch.waiting(10), vec![c], "kept its place");
    }
}

#[cfg(test)]
mod runtime_tests {
    use super::*;
    #[test]
    fn migrated_sessions_never_go_to_legacy_executor_even_with_affinity() {
        let d = Dispatch::default();
        let session = SessionId::new();
        let old = d.register(1, 2, false);
        assert_eq!(d.offer(session), Some(1));
        d.take(&old);
        let old = d.register(1, 2, false);
        let new = d.register_runtime(2, 1, false, true);
        d.require_runtime(session, true);
        assert_eq!(d.offer(session), Some(2));
        assert!(d.take(&old).is_empty());
        assert_eq!(d.take(&new), vec![session]);
        let old = d.register(1, 2, false);
        assert_eq!(d.offer(session), None);
        d.require_runtime(session, false);
        assert_eq!(d.offer(session), Some(1));
        d.take(&old);
    }
    #[test]
    fn old_executor_pull_wire_is_explicitly_unsupported() {
        let old: crate::remote::PullRequest =
            serde_json::from_value(serde_json::json!({"executor":1,"credits":4,"wait_ms":1}))
                .unwrap();
        assert!(!old.injected_runtime);
        assert_eq!(old.capacity, 0);
    }
}

#[path = "dispatch_runtime.rs"]
mod runtime;
