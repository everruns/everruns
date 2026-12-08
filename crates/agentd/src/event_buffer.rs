//! Reclaim large drained journal buffers without a shrink on every trim.
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) static COMPACTIONS: AtomicU64 = AtomicU64::new(0);
pub(crate) static RECLAIMED_BYTES: AtomicU64 = AtomicU64::new(0);
const MIN_SAVED: usize = 256 << 10;
const MAX_RETAINED: usize = 64 << 10;
const MIN_SLOTS: usize = 64;

/// Bytes released from nominal Vec capacity, excluding allocator rounding.
/// Large live tails wait for a later trim rather than moving unbounded data
/// under the state lock. Empty buffers need no allocation/copy to release.
// THREAT[TM-DOS-063]: reclaim backing only; callers retain the same live tail.
pub(crate) fn reclaim<T>(values: &mut Vec<T>) -> u64 {
    let slot = std::mem::size_of::<T>();
    if slot == 0 {
        return 0;
    }
    let old = values.capacity();
    if values.is_empty() {
        *values = Vec::new();
    } else {
        let len = values.len();
        let floor = MIN_SLOTS.min(MAX_RETAINED.saturating_mul(2) / slot).max(1);
        let target = len.saturating_mul(2).max(floor);
        if old < len.saturating_mul(8)
            || len.saturating_mul(slot) > MAX_RETAINED
            || old.saturating_sub(target).saturating_mul(slot) < MIN_SAVED
        {
            return 0;
        }
        // Two live tails of headroom plus an8x trigger avoid resize ping-pong.
        // The target allocation moves at most128KiB of nominal element storage.
        values.shrink_to(target);
    }
    let bytes = old.saturating_sub(values.capacity()).saturating_mul(slot) as u64;
    if bytes > 0 {
        COMPACTIONS.fetch_add(1, Ordering::Relaxed);
        RECLAIMED_BYTES.fetch_add(bytes, Ordering::Relaxed);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_drained_high_water_buffer_releases_backing_and_keeps_tail() {
        let mut values = Vec::<u64>::with_capacity(65536);
        values.extend(0..32);
        let before = values.capacity();
        let bytes = reclaim(&mut values);
        assert_eq!(values, (0..32).collect::<Vec<_>>());
        assert!(values.capacity() < before);
        assert_eq!(bytes, (before - values.capacity()) as u64 * 8);
        let compacted = values.capacity();
        assert_eq!(reclaim(&mut values), 0);
        assert_eq!(
            values.capacity(),
            compacted,
            "unchanged tail does not reallocate on the next trim"
        );
    }
    #[test]
    fn normal_slack_and_large_live_tails_keep_capacity() {
        let mut ordinary = Vec::<u64>::with_capacity(65536);
        ordinary.extend(0..32768);
        let before = ordinary.capacity();
        assert_eq!(reclaim(&mut ordinary), 0);
        assert_eq!(ordinary.capacity(), before);
        let mut large = Vec::<u64>::with_capacity(1 << 20);
        large.extend(0..16384);
        let before = large.capacity();
        assert_eq!(reclaim(&mut large), 0);
        assert_eq!(large.capacity(), before);
    }
    #[test]
    fn empty_backing_is_freed_and_zero_sized_values_are_safe() {
        let mut empty = Vec::<u64>::with_capacity(65536);
        let before = empty.capacity();
        assert_eq!(reclaim(&mut empty), before as u64 * 8);
        assert_eq!(empty.capacity(), 0);
        assert_eq!(reclaim(&mut empty), 0);
        let mut zero = vec![(); 32];
        assert_eq!(reclaim(&mut zero), 0);
        assert_eq!(zero.len(), 32);
    }
    fn session() -> (
        everruns_contracts::typed_id::SessionId,
        crate::state::SessionState,
    ) {
        use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
        use everruns_core::events::{Event, EventContext, SessionActivatedData};
        let id = SessionId::new();
        let mut events = Vec::with_capacity((2 << 20) / std::mem::size_of::<Event>());
        for sequence in 1..=3 {
            let mut event = Event::new(
                id,
                EventContext::default(),
                SessionActivatedData {
                    turn_id: TurnId::new(),
                    input_message_id: MessageId::new(),
                },
            );
            event.sequence = Some(sequence);
            events.push(event);
        }
        (
            id,
            crate::state::SessionState {
                events,
                segments: vec![crate::store::SegRef::legacy(1, 2, 0)],
                turn_start: 3,
                ..Default::default()
            },
        )
    }
    #[test]
    fn busy_trim_preserves_current_turn_and_compacts_the_drained_backing() {
        let (id, session) = session();
        let tail = session.events[2].id;
        let shared = crate::sm::Shared::new(crate::store::Store::open("memory://").unwrap(), 0);
        shared.state.write().sessions.insert(id, session);
        let before = crate::state_memory::StateMemory::of(&shared.state.read());
        assert_eq!(shared.trim(id), 2);
        let state = shared.state.read();
        let kept = &state.sessions[&id];
        assert_eq!(kept.events.len(), 1);
        assert_eq!(kept.events[0].id, tail);
        assert_eq!(kept.events[0].sequence, Some(3));
        assert_eq!(kept.offloaded, 2);
        assert_eq!(kept.turn_start, 3);
        let after = crate::state_memory::StateMemory::of(&state);
        assert!(before.events.backing_bytes - after.events.backing_bytes >= MIN_SAVED as u64);
    }
    #[test]
    fn mirror_drop_preserves_unstored_tail_and_releases_empty_backing() {
        let (_, mut session) = session();
        let tail = session.events[2].id;
        assert_eq!(session.drop_stored(), 2);
        assert_eq!(session.events[0].id, tail);
        assert_eq!(session.offloaded, 2);
        session.segments.push(crate::store::SegRef::legacy(3, 3, 0));
        assert_eq!(session.drop_stored(), 1);
        assert_eq!(session.events.capacity(), 0);
        assert_eq!(session.last_sequence(), Some(3));
    }
}
