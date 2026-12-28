//! A session's own rules: its history in memory and in segments, its
//! turns and its checkpoints (split from `state.rs`).

use super::*;

/// Events a compaction may rewrite into one segment
/// ([`SessionState::compaction_range`]).
pub const SEGMENT_MAX_EVENTS: i64 = 2048;

impl SessionState {
    pub fn last_sequence(&self) -> Option<i32> {
        self.events
            .last()
            .and_then(|event| event.sequence)
            .or((self.offloaded > 0).then_some(self.offloaded))
    }

    /// The last sequence this replica's segments cover.
    pub fn flushed(&self) -> i32 {
        self.segments.last().map(|s| s.to).unwrap_or(0)
    }

    /// Drop the resident events the session's segments hold, keeping the
    /// unstored tail; readers page the rest back from the object store.
    /// Returns the events dropped.
    pub fn drop_stored(&mut self) -> usize {
        let cut = self.flushed();
        if cut <= self.offloaded {
            return 0;
        }
        let dropped = ((cut - self.offloaded) as usize).min(self.events.len());
        self.events.drain(..dropped);
        crate::stream::event_buffer::reclaim(&mut self.events);
        self.offloaded = cut;
        dropped
    }

    /// Note that `seg` is stored, keeping `segments` contiguous from
    /// sequence 1. A segment that starts where a recorded one does and
    /// reaches the end replaces that one and those after it (compaction);
    /// one that does not continue the list is ignored.
    pub fn record(&mut self, seg: crate::store::SegRef) {
        let flushed = self.flushed();
        let first = self.segments.iter().position(|s| s.from == seg.from);
        let last = self.segments.iter().position(|s| s.to == seg.to);
        match (first, last) {
            // A compaction: it replaces exactly the run it covers.
            (Some(first), Some(last)) if first < last => {
                self.segments.splice(first..=last, [seg]);
            }
            _ if seg.from == flushed + 1 => self.segments.push(seg),
            _ => {}
        }
    }

    /// The run of segments a compaction rewrites into one: the trailing run
    /// whose older end is at most twice the size of what follows it, or
    /// none while that run is the newest segment alone.
    ///
    /// Decision: tiered, never from sequence 1 (that made every compaction
    /// cost the whole history), and never a forced pair. Forcing at least
    /// two segments merged the newest one, once large, with each later
    /// flush: an O(n) rewrite per flush (2400 times the events written in a
    /// simulation with flushes of 11 to 77 events). Waiting instead until
    /// the small segments after it add up to half its size keeps sizes
    /// geometric: an event is rewritten about log(n) times, and a session
    /// holds about COMPACT_AT segments. The run covers stored segments only;
    /// the unstored tail is a flush's.
    ///
    /// Decision (2026-12-17): a run never grows past [`SEGMENT_MAX_EVENTS`].
    /// Geometric sizes cascade: once the small segments add up, every older
    /// one joins the run in turn, so a long session's newest segment became
    /// nearly its whole history, and reading its latest turn meant fetching
    /// that one object (about 200 MB for 36,000 events). Full segments are
    /// left as they are; a session then holds about one segment per
    /// [`SEGMENT_MAX_EVENTS`] events, and a rewrite stays that size.
    pub fn compaction_range(&self) -> Option<(i32, i32)> {
        let segments = &self.segments;
        let len = |s: &crate::store::SegRef| i64::from(s.to - s.from + 1);
        let last = segments.len().checked_sub(1)?;
        let mut at = last;
        let mut size = len(&segments[at]);
        // The first segment (the session's first flush, with
        // `session.started`) is never merged: reads near the session's start
        // then parse a few events, not half its history.
        let floor = usize::from(segments.first().is_some_and(|s| s.from == 1));
        while at > floor
            && len(&segments[at - 1]) <= 2 * size
            && size + len(&segments[at - 1]) <= SEGMENT_MAX_EVENTS
        {
            at -= 1;
            size += len(&segments[at]);
        }
        (at < last && at >= floor).then(|| (segments[at].from, segments[last].to))
    }

    /// Where the current turn's events begin: its input or its
    /// `turn.started`, whichever is earlier. A turn resumes from the events
    /// after it; before it, only messages matter.
    ///
    /// Decision (2026-12-17): a finished turn's start no longer counts. It
    /// kept every event since the last turn whole, so the first read of a
    /// session whose last turn was long ago (reactions, records and
    /// bookkeeping since) decoded all of them: 40,000 events for one turn of
    /// a prod-sized session (`agentd-testkit/tests/big_session.rs`). A new
    /// turn resumes nothing; its input is named below.
    pub fn turn_from(&self) -> i32 {
        let mut from = self.last_sequence().unwrap_or(0) + 1;
        if self.turn_start > 0 && self.authority.in_turn() {
            from = from.min(self.turn_start);
        }
        // Admitted input no turn has consumed yet is read whole too.
        if let Some(first) = self
            .authority
            .pending_inputs
            .iter()
            .find(|seq| **seq > self.authority.consumed)
        {
            from = from.min(*first as i32);
        }
        from
    }

    /// Where an executor's copy of the log begins: the current turn's
    /// events, and the messages after the newest compaction checkpoint
    /// (the engine reads no further back while it can restore one). Older
    /// messages are read on demand.
    pub fn context_from(&self) -> i32 {
        let floor = self.checkpoints.iter().map(|c| c.source_sequence).max();
        match floor {
            Some(floor) => self.turn_from().min(floor.saturating_add(1) as i32),
            None => 1,
        }
    }

    /// Resident events with a sequence above `after`.
    pub fn resident_after(&self, after: i32) -> &[Event] {
        let skip = (after - self.offloaded).max(0) as usize;
        &self.events[skip.min(self.events.len())..]
    }

    /// An epoch holds the session (a turn runs, or its holder is presumed
    /// to until superseded).
    pub fn turn_running(&self) -> bool {
        self.authority.holder.is_some()
    }

    /// Admitted input no turn has consumed yet.
    pub fn queued(&self) -> usize {
        let consumed = self.authority.consumed;
        self.authority
            .pending_inputs
            .iter()
            .filter(|seq| **seq > consumed)
            .count()
    }

    /// The input message the session's turn is for: the open turn's, else
    /// the first admitted input no turn has consumed yet, the one the next
    /// turn takes.
    ///
    /// Decision: an executor resolves a turn's MCP servers (and signs their
    /// grant lookups) while it activates the session, before its
    /// `turn.started` is in the log. Naming only the open turn left those
    /// lookups with no turn, and the control plane refuses an MCP grant for
    /// no invocation, so a service-acting server (the GitHub MCP on an
    /// agent's GitHub App) failed discovery and was dropped from every turn
    /// (prod, 2026-12-04).
    pub fn turn_input(&self) -> Option<everruns_contracts::typed_id::MessageId> {
        if let Some(input) = self.authority.open.and(self.authority.open_input) {
            return Some(input);
        }
        let consumed = self.authority.consumed;
        let next = *self
            .authority
            .pending_inputs
            .iter()
            .find(|seq| **seq > consumed)?;
        let event = self.resident_after(i32::try_from(next - 1).ok()?).first()?;
        match &event.data {
            EventData::InputMessage(data) if event.sequence.map(i64::from) == Some(next) => {
                Some(data.message.id)
            }
            _ => None,
        }
    }

    /// Turns with a Framework outcome.
    pub fn turns_completed(&self) -> u64 {
        self.authority.outcomes
    }

    /// How long the last finished turn took, from its `turn.started` to the
    /// event that ended it, when both are still in memory.
    pub fn last_turn_ms(&self) -> Option<u64> {
        let mut events = self.events.iter().rev();
        let end = events.find(|e| {
            matches!(
                e.data,
                EventData::TurnCompleted(_)
                    | EventData::TurnFailed(_)
                    | EventData::TurnCancelled(_)
            )
        })?;
        let start = events.find(|e| matches!(e.data, EventData::TurnStarted(_)))?;
        u64::try_from((end.ts - start.ts).num_milliseconds()).ok()
    }

    /// No turn runs and none waits: safe to unload.
    pub fn idle(&self) -> bool {
        self.authority.holder.is_none()
            && !self.authority.runnable
            && self.authority.open.is_none()
            && self.placement == Placement::Live
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::runtime::RuntimeMessage;
    use everruns_contracts::runtime::events::InputMessageData;
    use everruns_core::events::EventContext;

    fn input(
        session: SessionId,
        sequence: i32,
    ) -> (Event, everruns_contracts::typed_id::MessageId) {
        let message = RuntimeMessage::user("check the repo");
        let id = message.id;
        let mut event = Event::new(
            session,
            EventContext::empty(),
            EventData::InputMessage(InputMessageData::new(message)),
        );
        event.sequence = Some(sequence);
        (event, id)
    }

    #[test]
    fn only_an_open_turn_keeps_its_events_whole() {
        let session = SessionId::new();
        let (event, _) = input(session, 40_013);
        let mut s = SessionState {
            offloaded: 40_012,
            events: vec![event],
            turn_start: 4,
            ..Default::default()
        };
        s.authority.pending_inputs = [40_013].into();
        // The last turn ended long ago: the new input starts the window.
        assert_eq!(s.turn_from(), 40_013);

        // A turn still open resumes from its own start.
        s.authority.open = Some(everruns_contracts::typed_id::TurnId::new());
        assert_eq!(s.turn_from(), 4);
    }

    #[test]
    fn the_turn_input_is_named_before_the_turn_starts() {
        let session = SessionId::new();
        let (first, first_id) = input(session, 1);
        let (second, second_id) = input(session, 2);
        let mut s = SessionState {
            events: vec![first, second],
            ..Default::default()
        };
        // Nothing admitted: no turn to name.
        assert_eq!(s.turn_input(), None);

        // Admitted, no turn open yet (an executor activating the session).
        s.authority.pending_inputs = [1, 2].into();
        assert_eq!(s.turn_input(), Some(first_id));

        // The first input consumed: the next turn's is named.
        s.authority.consumed = 1;
        assert_eq!(s.turn_input(), Some(second_id));

        // An open turn names its own input.
        s.authority.open = Some(everruns_contracts::typed_id::TurnId::new());
        s.authority.open_input = Some(first_id);
        assert_eq!(s.turn_input(), Some(first_id));
    }

    #[test]
    fn an_offloaded_or_missing_input_names_no_turn() {
        let session = SessionId::new();
        let (event, _) = input(session, 3);
        let s = SessionState {
            offloaded: 2,
            events: vec![event],
            authority: crate::authority::Authority {
                pending_inputs: [1].into(),
                ..Default::default()
            }
            .into(),
            ..Default::default()
        };
        // Sequence 1 is in the object store, not resident.
        assert_eq!(s.turn_input(), None);
    }
}
