use super::lease::Lease;
use super::store::*;
use super::*;
use everruns_contracts::error::{AgentLoopError, Result};
use std::sync::atomic::{AtomicU8, Ordering};

struct Deletable(AtomicU8);

#[async_trait]
impl SessionActorStore for Deletable {
    async fn renew_actor_lease(
        &self,
        session_id: SessionId,
        _holder: &str,
        _fence: u64,
        _ttl: Duration,
        _consumed: i64,
    ) -> Result<Option<ActorRenewal>> {
        if self.0.load(Ordering::SeqCst) == 2 {
            return std::future::pending().await;
        }
        if self.0.load(Ordering::SeqCst) == 1 {
            Err(AgentLoopError::session_not_found(session_id))
        } else {
            Ok(Some(ActorRenewal {
                inbox_seq: 1,
                cancel_inbox_seq: None,
            }))
        }
    }
    async fn release_actor(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
        _consumed: i64,
    ) -> Result<ActorRelease> {
        unreachable!("the test only probes ownership")
    }
    async fn read_actor_journal(
        &self,
        _id: SessionId,
        _after: Option<i32>,
        _limit: u32,
    ) -> Result<ActorJournal> {
        unreachable!("the test only probes ownership")
    }
}

/// EVE-1235: unrelated read failures become a quiet stop only when the
/// authority confirms that the session was deleted. Moved with the driver.
#[tokio::test]
async fn a_failure_after_the_session_was_deleted_reads_as_the_delete() {
    let store = Arc::new(Deletable(AtomicU8::new(0)));
    let actor = LeasedActor {
        session_id: SessionId::new(),
        org_id: 1,
        fence: 1,
        inbox_seq: 1,
        cancel_inbox_seq: None,
        consumed_seq: 0,
        next_input_seq: 1,
        attempts: 1,
    };
    let lease = Lease::new(
        store.clone(),
        "worker".into(),
        &actor,
        Duration::from_secs(3),
        3,
    );
    let unrelated = AgentLoopError::store("User message not found: message_x");
    assert!(!super::turn::session_deleted(&lease, &unrelated).await);
    store.0.store(1, Ordering::SeqCst);
    assert!(super::turn::session_deleted(&lease, &unrelated).await);
}

#[tokio::test(start_paused = true)]
async fn a_hung_authority_renewal_marks_the_driver_lease_lost() {
    let store = Arc::new(Deletable(AtomicU8::new(2)));
    let actor = LeasedActor {
        session_id: SessionId::new(),
        org_id: 1,
        fence: 1,
        inbox_seq: 1,
        cancel_inbox_seq: None,
        consumed_seq: 0,
        next_input_seq: 1,
        attempts: 1,
    };
    let lease = Lease::new(store, "worker".into(), &actor, Duration::from_secs(1), 3);
    let result = tokio::time::timeout(Duration::from_secs(2), lease.renew())
        .await
        .expect("renewal has a bound");
    assert!(result.is_err());
    assert!(lease.is_lost());
}

/// Counts renews; every one succeeds.
#[derive(Default)]
struct Renews(std::sync::atomic::AtomicUsize);

#[async_trait]
impl SessionActorStore for Renews {
    async fn renew_actor_lease(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
        _ttl: Duration,
        _consumed: i64,
    ) -> Result<Option<ActorRenewal>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Some(ActorRenewal {
            inbox_seq: 1,
            cancel_inbox_seq: None,
        }))
    }
    async fn release_actor(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
        _consumed: i64,
    ) -> Result<ActorRelease> {
        unreachable!("the watchdog tests never release")
    }
    async fn read_actor_journal(
        &self,
        _id: SessionId,
        _after: Option<i32>,
        _limit: u32,
    ) -> Result<ActorJournal> {
        unreachable!("the watchdog tests read nothing")
    }
}

fn leased() -> LeasedActor {
    LeasedActor {
        session_id: SessionId::new(),
        org_id: 1,
        fence: 1,
        inbox_seq: 1,
        cancel_inbox_seq: None,
        consumed_seq: 0,
        next_input_seq: 1,
        attempts: 1,
    }
}

/// The incident: a holder stuck before its turn started kept renewing for
/// days. A lease armed past the stall bound stops renewing and is lost.
#[tokio::test(start_paused = true)]
async fn a_lease_stuck_before_its_turn_stops_renewing_at_the_stall_bound() {
    let store = Arc::new(Renews::default());
    let lease = Arc::new(
        Lease::new(
            store.clone(),
            "worker".into(),
            &leased(),
            Duration::from_secs(3),
            3,
        )
        .with_stall_timeout(Duration::from_secs(2)),
    );
    let renewer = tokio::spawn(super::lease::renew_loop(
        lease.clone(),
        Arc::new(tokio::sync::Notify::new()),
        tokio::time::Instant::now(),
    ));
    tokio::time::timeout(Duration::from_secs(60), renewer)
        .await
        .expect("the renewer gives up at the stall bound")
        .expect("renewer task");
    assert!(lease.is_stalled());
    assert!(
        lease.is_lost(),
        "a stalled lease is lost: nothing more is written"
    );
    // One renew at once, then one more at 1 s; the bound ends it at 2 s.
    let renews = store.0.load(Ordering::SeqCst);
    assert_eq!(renews, 2);
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(
        store.0.load(Ordering::SeqCst),
        renews,
        "renewed past the bound"
    );
    assert!(
        !lease.disarm_watchdog(),
        "a turn must not start after the watchdog fired"
    );
}

/// The incident: the Engine lane held a session lease through an offer→claim
/// handshake before this driver built its lease. The control plane's expiry
/// counted from the grant, while the client's deadline counted from
/// construction, so the two disagreed by the handshake: renewals that stopped
/// working left the client still believing it held the lease past the store's
/// expiry, and the next worker took the session while this one was still
/// running it (chaos harness, 3.1 s of overlap).
///
/// The renewer therefore renews as soon as it starts, not a period later. The
/// store re-anchors the lease at that renewal, so from the first moment the
/// turn could append the client's deadline is the store's expiry (or earlier:
/// the renewal writes `NOW() + ttl` after this client's `started`), and no
/// handshake delay can push the client's deadline past the store's.
#[tokio::test(start_paused = true)]
async fn a_long_handshake_cannot_skew_the_client_lease_clock() {
    let store = Arc::new(Renews::default());
    let lease = Arc::new(Lease::new(
        store.clone(),
        "worker".into(),
        &leased(),
        Duration::from_secs(3),
        3,
    ));
    // Time between building the lease and starting its renewer: the Engine
    // lane's offer→claim handshake.
    tokio::time::advance(Duration::from_secs(1)).await;
    let renewer = tokio::spawn(super::lease::renew_loop(
        lease.clone(),
        Arc::new(tokio::sync::Notify::new()),
        tokio::time::Instant::now(),
    ));
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        store.0.load(Ordering::SeqCst),
        1,
        "the lease was not renewed when the renewer started, so its expiries stay skewed by the handshake"
    );
    assert_eq!(
        lease.since_renewed(),
        Duration::ZERO,
        "the client counts its TTL from construction, past the store's expiry"
    );
    renewer.abort();
}

/// A driven turn is not bounded: long tool calls and model streams are
/// progress with their own timeouts.
#[tokio::test(start_paused = true)]
async fn a_driven_turn_keeps_renewing_past_the_stall_bound() {
    let store = Arc::new(Renews::default());
    let lease = Arc::new(
        Lease::new(
            store.clone(),
            "worker".into(),
            &leased(),
            Duration::from_secs(3),
            3,
        )
        .with_stall_timeout(Duration::from_secs(2)),
    );
    assert!(lease.disarm_watchdog());
    let renewer = tokio::spawn(super::lease::renew_loop(
        lease.clone(),
        Arc::new(tokio::sync::Notify::new()),
        tokio::time::Instant::now(),
    ));
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(!lease.is_lost());
    assert!(store.0.load(Ordering::SeqCst) >= 20);
    // Re-armed after the turn (the post-turn flush), the bound applies again.
    lease.arm_watchdog();
    tokio::time::timeout(Duration::from_secs(60), renewer)
        .await
        .expect("the renewer gives up at the stall bound")
        .expect("renewer task");
    assert!(lease.is_stalled() && lease.is_lost());
}

/// Renews succeed until `fail` is set, then fail at once (the control plane
/// is unreachable).
#[derive(Default)]
struct Unreachable {
    fail: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl SessionActorStore for Unreachable {
    async fn renew_actor_lease(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
        _ttl: Duration,
        _consumed: i64,
    ) -> Result<Option<ActorRenewal>> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(AgentLoopError::store(
                "Service unavailable: tcp connect error",
            ));
        }
        Ok(Some(ActorRenewal {
            inbox_seq: 1,
            cancel_inbox_seq: None,
        }))
    }
    async fn release_actor(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
        _consumed: i64,
    ) -> Result<ActorRelease> {
        unreachable!("the renew test never releases")
    }
    async fn read_actor_journal(
        &self,
        _id: SessionId,
        _after: Option<i32>,
        _limit: u32,
    ) -> Result<ActorJournal> {
        unreachable!("the renew test reads nothing")
    }
}

/// Chaos harness: renews kept failing after a server was killed, and the
/// lease was flagged lost only at the first failed-renew retry after the TTL,
/// 0.9 s after the control plane had already handed the session to another
/// worker. Lost is flagged by the TTL counted from the last successful renew.
#[tokio::test(start_paused = true)]
async fn failing_renews_lose_the_lease_by_its_ttl() {
    let store = Arc::new(Unreachable::default());
    let ttl = Duration::from_secs(10);
    let lease = Arc::new(Lease::new(
        store.clone(),
        "worker".into(),
        &leased(),
        ttl,
        3,
    ));
    assert!(lease.disarm_watchdog());
    let start = tokio::time::Instant::now();
    let renewer = tokio::spawn(super::lease::renew_loop(
        lease.clone(),
        Arc::new(tokio::sync::Notify::new()),
        tokio::time::Instant::now(),
    ));
    // The first renew (at a third of the TTL) succeeds; every later one fails.
    tokio::time::sleep_until(start + ttl / 3 + Duration::from_millis(1)).await;
    assert!(lease.since_renewed() < Duration::from_millis(5));
    store.fail.store(true, Ordering::SeqCst);
    let deadline = start + ttl / 3 + ttl;
    tokio::time::sleep_until(deadline - Duration::from_millis(1)).await;
    assert!(!lease.is_lost(), "lost before its TTL ran out");
    tokio::time::sleep_until(deadline + Duration::from_millis(1)).await;
    assert!(
        lease.is_lost(),
        "still held past the TTL since the last renew"
    );
    tokio::time::timeout(Duration::from_secs(1), renewer)
        .await
        .expect("the renewer stops once the lease is lost")
        .expect("renewer task");
}

/// A fixed journal; recovery only reads it.
struct Journal(Vec<crate::events::Event>);

#[async_trait]
impl SessionActorStore for Journal {
    async fn renew_actor_lease(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
        _ttl: Duration,
        _consumed: i64,
    ) -> Result<Option<ActorRenewal>> {
        unreachable!("recovery reads the journal only")
    }
    async fn release_actor(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
        _consumed: i64,
    ) -> Result<ActorRelease> {
        unreachable!("recovery reads the journal only")
    }
    async fn read_actor_journal(
        &self,
        _id: SessionId,
        after: Option<i32>,
        _limit: u32,
    ) -> Result<ActorJournal> {
        let events: Vec<_> = self
            .0
            .iter()
            .filter(|event| event.sequence > after)
            .cloned()
            .collect();
        Ok(ActorJournal {
            head_sequence: self.0.last().and_then(|event| event.sequence),
            events,
            has_more: false,
        })
    }
}

/// EVE-1344: a Framework authority records a targeted cancel at the targeted
/// admission's own sequence. A holder that takes over an open turn after the
/// previous one died must still apply that cancel to the turn started from
/// exactly that input (the journal read after the position skips it), and
/// must not apply it to the turn of an input admitted after it.
#[tokio::test]
async fn a_takeover_applies_a_targeted_cancel_only_to_the_turn_of_its_input() {
    use crate::events::{Event, EventContext, EventData, InputMessageData};
    let session_id = SessionId::new();
    let input = |sequence: i32| {
        let mut event = Event::new(
            session_id,
            EventContext::empty(),
            InputMessageData::new(crate::RuntimeMessage::user("input")),
        );
        event.sequence = Some(sequence);
        event
    };
    let message_id = |event: &Event| match &event.data {
        EventData::InputMessage(data) => data.message.id,
        _ => unreachable!("an input"),
    };
    // An event the turn wrote (it carries the turn id), standing in for its
    // `turn.started` at `sequence`.
    let turn_event = |sequence: i32, of: &Event| {
        let mut event = Event::new(
            session_id,
            EventContext::turn(TurnId::new(), message_id(of)),
            InputMessageData::new(crate::RuntimeMessage::user("turn")),
        );
        event.sequence = Some(sequence);
        event
    };
    // A at 1 starts its turn at 2; B is admitted behind it at 3 and its turn
    // starts at 4. The cancel targets A: position 1.
    let (a, b) = (input(1), input(3));
    let journal = vec![a.clone(), turn_event(2, &a), b.clone(), turn_event(4, &b)];
    let lease = || {
        let mut actor = leased();
        actor.session_id = session_id;
        actor.inbox_seq = 3;
        actor.cancel_inbox_seq = Some(1);
        Lease::new(
            Arc::new(Journal(journal.clone())),
            "next".into(),
            &actor,
            Duration::from_secs(3),
            1,
        )
    };

    let taken_over = lease();
    taken_over.begin_turn(
        taken_over
            .open_turn_input(message_id(&a), Some(2))
            .await
            .unwrap(),
    );
    assert!(taken_over.cancel_requested(), "A's open turn is cancelled");
    assert_eq!(
        taken_over.cancelled_inbox(),
        1,
        "recording the cancel leaves B pending"
    );

    let next = lease();
    let input_seq = next.open_turn_input(message_id(&b), Some(4)).await.unwrap();
    assert_eq!(input_seq, 3);
    next.begin_turn(input_seq);
    assert!(
        !next.cancel_requested(),
        "A's cancel does not reach B's turn"
    );
}

/// Counts progress reports; renews succeed.
#[derive(Default)]
struct Progress(std::sync::atomic::AtomicUsize);

#[async_trait]
impl SessionActorStore for Progress {
    async fn renew_actor_lease(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
        _ttl: Duration,
        _consumed: i64,
    ) -> Result<Option<ActorRenewal>> {
        Ok(Some(ActorRenewal {
            inbox_seq: 1,
            cancel_inbox_seq: None,
        }))
    }
    async fn record_actor_progress(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
    ) -> Result<bool> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    }
    async fn release_actor(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
        _consumed: i64,
    ) -> Result<ActorRelease> {
        unreachable!("the progress tests never release")
    }
    async fn read_actor_journal(
        &self,
        _id: SessionId,
        _after: Option<i32>,
        _limit: u32,
    ) -> Result<ActorJournal> {
        unreachable!("the progress tests read nothing")
    }
}

/// The shard's chaos run: node kills cut one long turn off three times while
/// every lease moved it on, and the poison guard sealed it. A lease after a
/// death reports progress once, at its second stored boundary (the first
/// only follows the resume's repair); the first lease never reports.
#[tokio::test]
async fn a_resumed_lease_reports_progress_once_after_a_step_it_ran() {
    let store = Arc::new(Progress::default());
    let resumed = Lease::new(
        store.clone(),
        "worker".into(),
        &LeasedActor {
            attempts: 2,
            ..leased()
        },
        Duration::from_secs(3),
        3,
    );
    resumed.step_stored().await;
    assert_eq!(
        store.0.load(Ordering::SeqCst),
        0,
        "the resume's own repair is not progress"
    );
    resumed.step_stored().await;
    resumed.step_stored().await;
    assert_eq!(store.0.load(Ordering::SeqCst), 1, "reported once");
    assert!(!resumed.is_lost());

    let first = Lease::new(
        store.clone(),
        "worker".into(),
        &leased(),
        Duration::from_secs(3),
        3,
    );
    for _ in 0..3 {
        first.step_stored().await;
    }
    assert_eq!(
        store.0.load(Ordering::SeqCst),
        1,
        "a first lease has nothing to reset"
    );
}

#[tokio::test]
async fn explicit_redirect_probe_is_read_only_targeted_and_reconstructible() {
    use crate::engine::tool_steering::REDIRECT_TURN;
    use crate::events::{Event, EventContext, InputMessageData};
    let session_id = SessionId::new();
    let target = TurnId::new();
    let mut message = crate::RuntimeMessage::user("redirect");
    message.metadata = Some(std::collections::HashMap::from([(
        REDIRECT_TURN.to_string(),
        serde_json::json!(target.to_string()),
    )]));
    let mut event = Event::new(
        session_id,
        EventContext::empty(),
        InputMessageData::new(message),
    );
    event.sequence = Some(3);
    let retained = Arc::new(Journal(vec![event]));
    let rebuild = || {
        let mut actor = leased();
        actor.session_id = session_id;
        actor.inbox_seq = 3;
        let lease = Lease::new(
            retained.clone(),
            "holder".into(),
            &actor,
            Duration::from_secs(3),
            1,
        );
        lease.advance(2);
        lease
    };
    let warm = rebuild();
    assert!(
        warm.tool_batch_steering(target)
            .redirected(target)
            .await
            .unwrap()
    );
    assert_eq!(
        warm.cursor(),
        2,
        "probing cannot consume the next reason's input"
    );
    assert!(
        !warm
            .tool_batch_steering(target)
            .redirected(TurnId::new())
            .await
            .unwrap()
    );
    drop(warm);
    let restarted = rebuild();
    assert!(
        restarted
            .tool_batch_steering(target)
            .redirected(target)
            .await
            .unwrap()
    );
    restarted.advance(3);
    assert!(
        !restarted
            .tool_batch_steering(target)
            .redirected(target)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn explicit_redirect_probe_only_reloads_new_journal_sequences() {
    use crate::engine::tool_steering::REDIRECT_TURN;
    use crate::events::{Event, EventContext, InputMessageData};
    use std::sync::Mutex;

    #[derive(Default)]
    struct TrackedJournal {
        events: Mutex<Vec<Event>>,
        offsets: Mutex<Vec<Option<i32>>>,
    }
    #[async_trait]
    impl SessionActorStore for TrackedJournal {
        async fn renew_actor_lease(
            &self,
            _: SessionId,
            _: &str,
            _: u64,
            _: Duration,
            _: i64,
        ) -> Result<Option<ActorRenewal>> {
            unreachable!("read-only steering fixture")
        }
        async fn release_actor(
            &self,
            _: SessionId,
            _: &str,
            _: u64,
            _: i64,
        ) -> Result<ActorRelease> {
            unreachable!("read-only steering fixture")
        }
        async fn read_actor_journal(
            &self,
            id: SessionId,
            after: Option<i32>,
            limit: u32,
        ) -> Result<ActorJournal> {
            self.offsets.lock().unwrap().push(after);
            let current = Journal(self.events.lock().unwrap().clone());
            current.read_actor_journal(id, after, limit).await
        }
    }

    let actor = leased();
    let target = TurnId::new();
    let journal = Arc::new(TrackedJournal::default());
    let append = |index, target: Option<TurnId>| {
        let mut input = crate::RuntimeMessage::user("input");
        if let Some(target) = target {
            input.metadata = Some(std::collections::HashMap::from([(
                REDIRECT_TURN.to_string(),
                serde_json::json!(target.to_string()),
            )]));
        }
        let mut event = Event::new(
            actor.session_id,
            EventContext::empty(),
            InputMessageData::new(input),
        );
        event.sequence = Some(index);
        journal.events.lock().unwrap().push(event);
    };
    let lease = Lease::new(
        journal.clone(),
        "holder".into(),
        &actor,
        Duration::from_secs(3),
        1,
    );
    lease.advance(2);
    append(3, Some(TurnId::new()));
    let gate = lease.tool_batch_steering(target);
    assert!(!gate.redirected(target).await.unwrap());
    append(4, Some(target));
    assert!(gate.redirected(target).await.unwrap());
    assert!(gate.redirected(target).await.unwrap());
    assert_eq!(*journal.offsets.lock().unwrap(), vec![Some(2), Some(3)]);
    assert_eq!(lease.cursor(), 2);
}

/// Renews hang (a shard too busy to answer within the TTL) or report the
/// lease taken; counts the holder's reports that it is alive.
#[derive(Default)]
struct Busy {
    fenced: std::sync::atomic::AtomicBool,
    forgiven: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl SessionActorStore for Busy {
    async fn renew_actor_lease(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
        _ttl: Duration,
        _consumed: i64,
    ) -> Result<Option<ActorRenewal>> {
        if self.fenced.load(Ordering::SeqCst) {
            return Ok(None);
        }
        std::future::pending().await
    }
    async fn forgive_actor_lease(&self, _id: SessionId, _holder: &str, fence: u64) -> Result<bool> {
        assert_eq!(fence, 1);
        self.forgiven.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    }
    async fn release_actor(
        &self,
        _id: SessionId,
        _holder: &str,
        _fence: u64,
        _consumed: i64,
    ) -> Result<ActorRelease> {
        unreachable!("the renew test never releases")
    }
    async fn read_actor_journal(
        &self,
        _id: SessionId,
        _after: Option<i32>,
        _limit: u32,
    ) -> Result<ActorJournal> {
        unreachable!("the renew test reads nothing")
    }
}

async fn renew_until_lost(store: Arc<Busy>, armed: bool) -> Arc<Lease> {
    let lease = Arc::new(
        Lease::new(
            store,
            "worker".into(),
            &leased(),
            Duration::from_secs(10),
            3,
        )
        .with_stall_timeout(Duration::from_secs(5)),
    );
    if !armed {
        assert!(lease.disarm_watchdog());
    }
    let renewer = tokio::spawn(super::lease::renew_loop(
        lease.clone(),
        Arc::new(tokio::sync::Notify::new()),
        tokio::time::Instant::now(),
    ));
    tokio::time::timeout(Duration::from_secs(120), renewer)
        .await
        .expect("the renewer stops once the lease is lost")
        .expect("renewer task");
    assert!(lease.is_lost());
    lease
}

/// The R9 soak (Mac mini, 2026-11-25): renewals of a busy shard ran past the
/// TTL, each lost lease counted as a holder death, and the poison guard
/// sealed healthy turns. A holder whose lease was lost only to renewals that
/// did not get through says it is alive, once.
#[tokio::test(start_paused = true)]
async fn a_lease_lost_to_slow_renewals_reports_its_holder_alive() {
    let store = Arc::new(Busy::default());
    renew_until_lost(store.clone(), false).await;
    assert_eq!(store.forgiven.load(Ordering::SeqCst), 1);
}

/// A lease another holder took, or one the stall watchdog stopped, is not
/// forgiven: those count toward the poison guard as before.
#[tokio::test(start_paused = true)]
async fn a_lease_taken_or_stalled_is_not_forgiven() {
    let taken = Arc::new(Busy::default());
    taken.fenced.store(true, Ordering::SeqCst);
    renew_until_lost(taken.clone(), false).await;
    assert_eq!(taken.forgiven.load(Ordering::SeqCst), 0);

    let stalled = Arc::new(Busy::default());
    let lease = renew_until_lost(stalled.clone(), true).await;
    assert!(lease.is_stalled());
    assert_eq!(stalled.forgiven.load(Ordering::SeqCst), 0);
}
