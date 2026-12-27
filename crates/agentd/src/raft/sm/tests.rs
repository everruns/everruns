use super::{event_allowance, log_wants_snapshot};
use std::time::Duration;

#[test]
fn a_log_past_a_sixteenth_of_the_budget_takes_a_snapshot() {
    let budget = 9 * GB;
    let s = Duration::from_secs;
    // The gate's dying nodes held 1.0 to 1.6 GB of log.
    assert!(log_wants_snapshot(GB, budget, 1, s(60), s(3)));
    // Below a sixteenth (576 MiB on 9 GiB) the entry count decides.
    assert!(!log_wants_snapshot(500 << 20, budget, 1, s(60), s(3)));
    // Later replicas wait a tenth more each, so a shard's nodes do not
    // all build at once.
    assert!(log_wants_snapshot(600 << 20, budget, 1, s(60), s(3)));
    assert!(!log_wants_snapshot(600 << 20, budget, 2, s(60), s(3)));
    // Not sooner than ten times the last snapshot took, at least 5 s.
    assert!(!log_wants_snapshot(GB, budget, 1, s(20), s(3)));
    assert!(!log_wants_snapshot(GB, budget, 1, s(4), Duration::ZERO));
    assert!(log_wants_snapshot(GB, budget, 1, s(6), Duration::ZERO));
}

const GB: u64 = 1 << 30;

#[test]
fn local_indexes_sweep_departed_sessions_but_keep_recent_publications() {
    use crate::state::{Change, SessionState};
    use crate::store::Store;
    use everruns_contracts::typed_id::SessionId;

    let shared = super::Shared::new(Store::open("memory://").unwrap(), 0);
    let live = SessionId::new();
    let departed = SessionId::new();
    let published_after_snapshot = SessionId::new();
    {
        let mut state = shared.state.write();
        state.sessions.insert(live, SessionState::default());
        state.last_applied = Some(openraft::LogId::new(
            openraft::CommittedLeaderId::new(1, 1),
            10,
        ));
    }
    shared.publish_at(Change::Session(live), 10);
    shared.publish_at(Change::Session(departed), 5);
    shared.publish_at(Change::Session(published_after_snapshot), 11);
    for id in [live, departed] {
        shared
            .touched
            .lock()
            .insert(id, std::time::Instant::now() - Duration::from_secs(120));
    }

    shared.sweep_local_indexes();
    let touched = shared.touched.lock();
    let changed = shared.changed.lock();
    assert!(touched.contains_key(&live));
    assert!(changed.contains_key(&live));
    assert!(!touched.contains_key(&departed));
    assert!(!changed.contains_key(&departed));
    assert!(touched.contains_key(&published_after_snapshot));
    assert!(changed.contains_key(&published_after_snapshot));
}

/// An applied event is not kept alive by the shard-wide change channel:
/// once its session lets it go, its memory is free (C3). Session
/// changes still reach the scheduler.
#[test]
fn the_shard_wide_channel_holds_no_events() {
    use crate::state::Change;
    use crate::store::Store;
    use everruns_contracts::typed_id::SessionId;
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    let shared = super::Shared::new(Store::open("memory://").unwrap(), 0);
    let mut scheduler = shared.changes.subscribe();
    let session = SessionId::new();
    let event = std::sync::Arc::new(Event::new(
        session,
        EventContext::default(),
        SessionActivatedData {
            turn_id: everruns_contracts::typed_id::TurnId::new(),
            input_message_id: everruns_contracts::typed_id::MessageId::new(),
        },
    ));
    shared.publish(Change::Event(session, event.clone()));
    assert_eq!(
        std::sync::Arc::strong_count(&event),
        1,
        "nothing else holds the event"
    );
    shared.publish(Change::Session(session));
    assert!(matches!(scheduler.try_recv(), Ok(Change::Session(s)) if s == session));
    assert!(scheduler.try_recv().is_err());
}

#[tokio::test]
async fn applied_sampling_uses_stable_identity_and_preserves_the_ema_weight() {
    use crate::state::{Change, SessionState};
    use crate::store::Store;
    use everruns_contracts::typed_id::{EventId, SessionId};
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    use std::sync::Arc;

    let shared = super::Shared::new(Store::open("memory://").unwrap(), 0);
    let session = SessionId::new();
    let mut event = Event::new(
        session,
        EventContext::default(),
        SessionActivatedData {
            turn_id: everruns_contracts::typed_id::TurnId::new(),
            input_message_id: everruns_contracts::typed_id::MessageId::new(),
        },
    );
    event.id = EventId::from_uuid(uuid::Uuid::from_u128(127));
    let event = Arc::new(event);
    shared.state.write().sessions.insert(
        session,
        SessionState {
            events: vec![event.as_ref().clone()],
            ..Default::default()
        },
    );
    assert_eq!(shared.resident(), (4096, 1));
    assert!(
        shared
            .weigh_applied(&Change::Session(session), (1, 0))
            .is_none()
    );
    let sampled = (4096 * 7
        + crate::payload::encoded_len(event.as_ref()) as u64 * super::HEAP_PER_JSON_BYTE)
        / 8;
    let change = Change::Event(session, event.clone());
    let reserved = super::CALIBRATIONS.clone().acquire_owned().await.unwrap();
    shared
        .weigh_applied_with(&change, (1, 0), Some(reserved))
        .unwrap()
        .await
        .unwrap();
    assert_eq!(shared.resident(), (sampled, 1));
    let mut other = event.as_ref().clone();
    other.id = EventId::from_uuid(uuid::Uuid::from_u128(128));
    assert!(!super::Shared::samples(&other));
    for index in 2..130 {
        assert!(
            shared
                .weigh_applied(&Change::Event(session, Arc::new(other.clone())), (index, 0))
                .is_none()
        );
    }
    assert_eq!(shared.resident(), (sampled, 1));
    assert!(
        super::Shared::samples(event.as_ref()),
        "selection does not depend on local call count or replay phase"
    );
}

/// Before a snapshot install: everything the store holds goes, an
/// unstored tail stays (no other copy exists), and a busy session keeps
/// what its next turn reads.
#[test]
fn shedding_drops_only_stored_events() {
    use crate::state::{SessionState, ShardState};
    use crate::store::{SegRef, Store};
    use everruns_contracts::typed_id::SessionId;
    use everruns_core::events::{EventContext, SessionActivatedData};

    fn session(id: SessionId, events: i32, stored: i32) -> SessionState {
        let events: Vec<_> = (1..=events)
            .map(|seq| {
                let mut event = everruns_core::events::Event::new(
                    id,
                    EventContext::default(),
                    SessionActivatedData {
                        turn_id: everruns_contracts::typed_id::TurnId::new(),
                        input_message_id: everruns_contracts::typed_id::MessageId::new(),
                    },
                );
                event.sequence = Some(seq);
                event
            })
            .collect();
        let mut s = SessionState {
            events,
            ..Default::default()
        };
        if stored > 0 {
            s.segments.push(SegRef::legacy(1, stored, 0));
        }
        s
    }
    let shared = super::Shared::new(Store::open("memory://").unwrap(), 0);
    let (stored, tail) = (SessionId::new(), SessionId::new());
    {
        let mut state: parking_lot::RwLockWriteGuard<'_, ShardState> = shared.state.write();
        state.sessions.insert(stored, session(stored, 5, 5));
        state.sessions.insert(tail, session(tail, 5, 3));
    }
    // A pressure pass unloads the stored session once, even when a
    // candidate was selected twice. The snapshot pass then trims the
    // stored prefix of the session with an unstored tail.
    assert_eq!(shared.unload_many([stored, stored, tail]), 5);
    assert_eq!(shared.shed_stored(), 3);
    let state = shared.state.read();
    assert!(state.sessions[&stored].events.is_empty());
    assert_eq!(state.sessions[&stored].last_sequence(), Some(5));
    let kept: Vec<_> = state.sessions[&tail]
        .events
        .iter()
        .map(|e| e.sequence)
        .collect();
    assert_eq!(kept, [Some(4), Some(5)], "the unstored tail stays");
}

#[test]
fn the_budget_counts_what_the_process_holds_besides_events() {
    // Unknown size (not Linux): events get the whole budget.
    assert_eq!(event_allowance(8 * GB, 0, 0), 8 * GB);
    // 3 GB of other state leaves 5 GB for events, however many are in.
    assert_eq!(event_allowance(8 * GB, 4 * GB, GB), 5 * GB);
    assert_eq!(event_allowance(8 * GB, 7 * GB, 4 * GB), 5 * GB);
    // The rest alone past the budget: an eighth, never nothing.
    assert_eq!(event_allowance(8 * GB, 12 * GB, GB), GB);
}

#[test]
fn move_and_executor_views_preserve_record_and_consistent_source_revision() {
    let mut session = crate::state::SessionState::default();
    session.record.title = Some("Copied metadata".into());
    session.record.revision = 7;
    session.state_revision = 41;
    for image in [
        super::move_image(&session),
        crate::remote::view(&session, None),
    ] {
        assert_eq!(image.record, session.record);
        assert_eq!(image.state_revision, 41);
        let reread: crate::state::SessionState =
            serde_json::from_value(serde_json::to_value(image).unwrap()).unwrap();
        assert_eq!(reread.record, session.record);
        assert_eq!(reread.state_revision, 41);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn jumbo_calibration_yields_and_busy_sampling_does_not_queue_payloads_or_change_event_counts()
{
    use crate::state::{Change, SessionState};
    use crate::store::Store;
    use everruns_contracts::typed_id::SessionId;
    use everruns_core::events::{Event, EventContext, InputMessageData};
    use std::sync::Arc;
    let shared = super::Shared::new(Store::open("memory://").unwrap(), 0);
    let id = SessionId::new();
    let mut event = Event::new(
        id,
        EventContext::empty(),
        InputMessageData::new(everruns_core::RuntimeMessage::user("x".repeat(32 << 20))),
    );
    event.id = everruns_contracts::typed_id::EventId::from_uuid(uuid::Uuid::from_u128(127));
    let event = Arc::new(event);
    shared.state.write().sessions.insert(
        id,
        SessionState {
            events: vec![event.as_ref().clone()],
            ..Default::default()
        },
    );
    let change = Change::Event(id, event.clone());
    // Reserve every dedicated slot: even sampled input must not enqueue an
    // Arc or wait on a reader/decoder lane from the Raft apply loop.
    let occupied = super::CALIBRATIONS
        .clone()
        .acquire_many_owned(2)
        .await
        .unwrap();
    let references = Arc::strong_count(&event);
    assert!(shared.weigh_applied(&change, (1, 0)).is_none());
    assert_eq!(Arc::strong_count(&event), references);
    assert!(shared.calibration.lock().is_none());
    assert_eq!(shared.resident().1, 1);
    drop(occupied);
    let reserved = super::CALIBRATIONS.clone().acquire_owned().await.unwrap();
    let worker = shared
        .weigh_applied_with(&change, (1, 0), Some(reserved))
        .unwrap();
    let mut ticks = 0;
    tokio::pin!(worker);
    // The heartbeat below is the responsiveness check. Leave room for
    // debug builds to serialize 32 MiB on a shared CI runner.
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            tokio::select! {
                result = &mut worker => { result.unwrap(); break; }
                _ = tokio::time::sleep(Duration::from_millis(1)) => { ticks += 1; }
            }
        }
    })
    .await
    .unwrap();
    assert!(
        ticks > 0,
        "heartbeat must run during actual jumbo sampled serialization"
    );
    assert_ne!(shared.resident().0, 4096);
    assert_eq!(shared.resident().1, 1);
    assert_eq!(*shared.calibration.lock(), Some((1, 0)));
}

#[test]
fn stale_or_duplicate_calibration_completion_cannot_overwrite_newer_results() {
    use std::sync::atomic::Ordering;
    let shared = super::Shared::new(crate::store::Store::open("memory://").unwrap(), 0);
    shared.weigh((2, 0), 10000);
    let newer = shared.event_bytes.load(Ordering::Relaxed);
    shared.weigh((1, 9), 1);
    shared.weigh((2, 0), 999999);
    assert_eq!(shared.event_bytes.load(Ordering::Relaxed), newer);
    shared.weigh((2, 1), 2000);
    assert_eq!(
        shared.event_bytes.load(Ordering::Relaxed),
        (newer * 7 + 2000 * super::HEAP_PER_JSON_BYTE) / 8
    );
    assert_eq!(*shared.calibration.lock(), Some((2, 1)));
}

#[test]
fn concurrent_results_keep_the_newest_order_without_losing_admitted_updates() {
    use std::sync::Arc;
    let shared = super::Shared::new(crate::store::Store::open("memory://").unwrap(), 0);
    let accepted = Arc::new(parking_lot::Mutex::new(Vec::new()));
    std::thread::scope(|scope| {
        for index in 1..=32 {
            let shared = shared.clone();
            let accepted = accepted.clone();
            scope.spawn(move || {
                let bytes = index as usize * 100;
                if shared.weigh((index, 0), bytes) {
                    accepted.lock().push((index, bytes));
                }
            });
        }
    });
    let mut accepted = accepted.lock();
    accepted.sort_unstable();
    let expected = accepted.iter().fold(4096u64, |old, (_, bytes)| {
        (old * 7 + *bytes as u64 * super::HEAP_PER_JSON_BYTE) / 8
    });
    assert_eq!(*shared.calibration.lock(), Some((32, 0)));
    assert_eq!(
        shared
            .event_bytes
            .load(std::sync::atomic::Ordering::Relaxed),
        expected
    );
    // Earlier completions are intentionally discarded, not queued/replayed.
    assert!(!shared.weigh((31, 999), 1));
    assert_eq!(
        shared
            .event_bytes
            .load(std::sync::atomic::Ordering::Relaxed),
        expected
    );
}

#[tokio::test]
async fn admitted_history_estimates_match_across_batching_shipping_and_leadership() {
    use crate::state::{Change, SessionState};
    use everruns_contracts::typed_id::{EventId, SessionId};
    use everruns_core::events::{Event, EventContext, InputMessageData};
    use std::sync::Arc;
    let id = SessionId::new();
    let history: Vec<Event> = (0..12)
        .map(|index| {
            let mut event = Event::new(
                id,
                EventContext::empty(),
                InputMessageData::new(everruns_core::RuntimeMessage::user(
                    "x".repeat(if index % 4 == 0 { 16384 } else { 64 }),
                )),
            );
            event.id = EventId::from_uuid(uuid::Uuid::from_u128((index + 1) * 127));
            event.sequence = Some(index as i32 + 1);
            event
        })
        .collect();
    let mut estimates = Vec::new();
    for batch in [1, 3, 7] {
        let shared = super::Shared::new(crate::store::Store::open("memory://").unwrap(), 0);
        shared.state.write().sessions.insert(
            id,
            SessionState {
                events: history.clone(),
                ..Default::default()
            },
        );
        for (batch_index, events) in history.chunks(batch).enumerate() {
            for (offset, event) in events.iter().enumerate() {
                let canonical = batch_index * batch + offset;
                let change = Change::Event(id, Arc::new(event.clone()));
                // Admission/completion are controlled here; contention is
                // covered separately and does not promise exact replicas.
                let permit = super::CALIBRATIONS.clone().acquire_owned().await.unwrap();
                shared
                    .weigh_applied_with(&change, (canonical as u64 + 1, 0), Some(permit))
                    .unwrap()
                    .await
                    .unwrap();
            }
            if (batch_index + batch) % 2 == 0 {
                let before = shared.resident();
                shared.set_leading(true);
                assert!(!shared.flush(1, Duration::ZERO, 1).await.is_empty());
                shared.set_leading(false);
                assert_eq!(
                    shared.resident(),
                    before,
                    "shipping/role switches never add calibration observations"
                );
            }
        }
        estimates.push(shared.resident());
    }
    assert!(estimates.windows(2).all(|pair| pair[0] == pair[1]));
}
