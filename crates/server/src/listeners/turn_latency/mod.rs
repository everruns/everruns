// Turn latency breakdown — one structured log line and a few histograms per turn.
//
// Why: a chat turn spends time in four places — the queue (message to
// `turn.started`, and every hand-off between durable phases), context
// assembly before each LLM call, the LLM itself, and tools. Per-event spans
// existed (OTel, when enabled), but nothing said how much of a slow turn was
// the platform and how much the model. Production runs with OTel off and ships
// only logs, so the summary is a log line first: `turn latency` with numeric
// fields, which the SaaS log pipeline lifts into queryable columns.
//
// Decision: computed on the server from the event stream every worker already
// sends, so it needs no worker change and covers every runtime. Timestamps are
// the events' own (`Event.ts`), written by the process that emitted them; the
// server and workers share a host clock in the hosted deployment.
//
// Decision: the input time comes from the turn's `input_message_id` when it is
// a UUIDv7 (the chat API mints those), read from the id's own timestamp. The
// `input.message` event is the fallback, not the source: the HTTP message path
// emits it through an `EventService` built without listeners, so the listener
// never sees it there. The id travels on every turn event, so this also works
// when the input and the turn land on different server replicas.
//
// Decision: the summary is replayed from the turn's stored events when its
// terminal event arrives, not accumulated in memory. Workers spread their
// event writes over every server replica (worker `grpc_balance`), so no replica
// sees a whole turn: in-memory clocks reported partial turns, with model time
// missing and counted as overhead. One indexed read per finished turn, off the
// write path (listeners run in their own task).
//
// Decision: the listener feed made the replay the exception. The feed hands
// every event of a session, in order, to the one replica holding the
// session's partition, so the listener keeps each running turn's clock in
// memory and reads storage only for a turn whose start it did not see (a
// partition that moved mid-turn, or a restart).
//
// Decision: the replay reads only each event's type, time, input message and
// durations (`list_turn_timings`), never the payloads. After a restart every
// turn that ends is replayed, and the feed redelivers at least once; reading
// a long turn's whole events (about 2,700, with full `llm.generation` and
// `tool.completed` payloads) took a 2 GiB server to its memory limit within
// seconds of starting, and the same turn then took down the next replica.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use everruns_core::{
    ACT_COMPLETED, ACT_STARTED, Event, EventData, EventListener, INPUT_MESSAGE, LLM_GENERATION,
    REASON_COMPLETED, REASON_STARTED, TOOL_COMPLETED, TURN_CANCELLED, TURN_COMPLETED, TURN_FAILED,
    TURN_STARTED,
};

use crate::metrics_names as names;
use crate::storage::{StorageBackend, TurnTimingRow};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};

/// The events a turn's breakdown is replayed from.
const TURN_EVENT_TYPES: [&str; 8] = [
    INPUT_MESSAGE,
    TURN_STARTED,
    REASON_STARTED,
    REASON_COMPLETED,
    ACT_STARTED,
    ACT_COMPLETED,
    LLM_GENERATION,
    TOOL_COMPLETED,
];

/// What the listener needs from one event, independent of `Event`'s shape.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Observation<'a> {
    pub event_type: &'a str,
    pub ts: DateTime<Utc>,
    /// `llm.generation`: generation duration and time to first token.
    pub llm_duration_ms: Option<u64>,
    pub ttft_ms: Option<u64>,
    /// `tool.completed`: tool duration.
    pub tool_duration_ms: Option<u64>,
    /// When the turn's input message was created, from its UUIDv7 id.
    pub input_created_at: Option<DateTime<Utc>>,
}

impl<'a> Observation<'a> {
    fn from_event(event: &'a Event) -> Self {
        let (llm_duration_ms, ttft_ms, tool_duration_ms) = match &event.data {
            EventData::LlmGeneration(data) => (
                data.metadata.duration_ms,
                data.metadata.time_to_first_token_ms,
                None,
            ),
            EventData::ToolCompleted(data) => (None, None, data.duration_ms),
            _ => (None, None, None),
        };
        Self {
            event_type: &event.event_type,
            ts: event.ts,
            llm_duration_ms,
            ttft_ms,
            tool_duration_ms,
            input_created_at: event
                .context
                .input_message_id
                .and_then(|id| uuid_v7_time(id.uuid())),
        }
    }
}

impl<'a> Observation<'a> {
    /// The same observation from a stored event's timing row, which carries
    /// no payload (`TurnTimingRow`).
    fn from_timing(row: &'a TurnTimingRow) -> Self {
        let ms = |v: Option<i64>| v.and_then(|v| u64::try_from(v).ok());
        Self {
            event_type: &row.event_type,
            ts: row.ts,
            llm_duration_ms: ms(row.llm_duration_ms),
            ttft_ms: ms(row.ttft_ms),
            tool_duration_ms: ms(row.tool_duration_ms),
            input_created_at: row
                .input_message_id
                .as_deref()
                .and_then(|id| MessageId::parse(id).ok())
                .and_then(|id| uuid_v7_time(id.uuid())),
        }
    }
}

/// Creation time embedded in a UUIDv7; `None` for any other version.
fn uuid_v7_time(id: uuid::Uuid) -> Option<DateTime<Utc>> {
    if id.get_version_num() != 7 {
        return None;
    }
    let (secs, nanos) = id.get_timestamp()?.to_unix();
    DateTime::from_timestamp(secs as i64, nanos)
}

/// Where one finished turn spent its time. Every `*_ms` is wall-clock.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TurnLatency {
    pub outcome: &'static str,
    /// Input message persisted to `turn.started`: enqueue plus worker pickup.
    pub pickup_ms: Option<u64>,
    /// Input message to the first streamed token of the first LLM call: what
    /// the user waits before anything appears.
    pub first_token_ms: Option<u64>,
    /// `turn.started` to the terminal turn event.
    pub turn_ms: u64,
    /// Input message to the terminal turn event.
    pub total_ms: Option<u64>,
    pub llm_ms: u64,
    pub tool_ms: u64,
    /// Sum of hand-offs between durable phases (`turn.started` or a phase's
    /// end, to the next phase's start): queue wait inside the turn.
    pub phase_gap_ms: u64,
    pub max_phase_gap_ms: u64,
    /// Sum, over reason phases, of `reason.started` to the LLM request start:
    /// context assembly before the model is called.
    pub prep_ms: u64,
    /// `turn_ms` not spent in the LLM or tools.
    pub overhead_ms: u64,
    pub phases: u32,
    pub llm_calls: u32,
    pub tool_calls: u32,
}

#[derive(Debug, Default)]
struct TurnClock {
    input_at: Option<DateTime<Utc>>,
    started_at: Option<DateTime<Utc>>,
    last_phase_end: Option<DateTime<Utc>>,
    reason_started_at: Option<DateTime<Utc>>,
    first_token_at: Option<DateTime<Utc>>,
    llm_ms: u64,
    tool_ms: u64,
    phase_gap_ms: u64,
    max_phase_gap_ms: u64,
    prep_ms: u64,
    phases: u32,
    llm_calls: u32,
    tool_calls: u32,
}

fn ms_between(from: DateTime<Utc>, to: DateTime<Utc>) -> u64 {
    (to - from).num_milliseconds().max(0) as u64
}

/// One phase hand-off, so the histogram sees each gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PhaseGap {
    pub phase: &'static str,
    pub ms: u64,
}

impl TurnClock {
    /// Feed one event. Returns the phase gap it closed, if any.
    fn observe(&mut self, obs: &Observation<'_>) -> Option<PhaseGap> {
        match obs.event_type {
            INPUT_MESSAGE => {
                // A message steering a running turn does not restart its clock.
                if self.started_at.is_none() {
                    self.input_at = Some(obs.ts);
                }
                None
            }
            TURN_STARTED => {
                let input_at = obs.input_created_at.or(self.input_at);
                *self = Self {
                    input_at,
                    started_at: Some(obs.ts),
                    last_phase_end: Some(obs.ts),
                    ..Self::default()
                };
                None
            }
            REASON_STARTED | ACT_STARTED => {
                let phase = if obs.event_type == REASON_STARTED {
                    self.reason_started_at = Some(obs.ts);
                    "reason"
                } else {
                    "act"
                };
                self.phases += 1;
                let gap = self.last_phase_end.take().map(|end| PhaseGap {
                    phase,
                    ms: ms_between(end, obs.ts),
                });
                if let Some(gap) = gap {
                    self.phase_gap_ms += gap.ms;
                    self.max_phase_gap_ms = self.max_phase_gap_ms.max(gap.ms);
                }
                gap
            }
            REASON_COMPLETED | ACT_COMPLETED => {
                self.last_phase_end = Some(obs.ts);
                None
            }
            LLM_GENERATION => {
                self.llm_calls += 1;
                let duration = obs.llm_duration_ms.unwrap_or(0);
                self.llm_ms += duration;
                // The event is written when the generation ends.
                let request_start = obs.ts - chrono::Duration::milliseconds(duration as i64);
                if let Some(reason_start) = self.reason_started_at.take() {
                    self.prep_ms += ms_between(reason_start, request_start);
                }
                if self.first_token_at.is_none()
                    && let Some(ttft) = obs.ttft_ms
                {
                    self.first_token_at =
                        Some(request_start + chrono::Duration::milliseconds(ttft as i64));
                }
                None
            }
            TOOL_COMPLETED => {
                self.tool_calls += 1;
                self.tool_ms += obs.tool_duration_ms.unwrap_or(0);
                None
            }
            _ => None,
        }
    }

    fn finish(&self, outcome: &'static str, ended_at: DateTime<Utc>) -> Option<TurnLatency> {
        let started_at = self.started_at?;
        let turn_ms = ms_between(started_at, ended_at);
        Some(TurnLatency {
            outcome,
            pickup_ms: self.input_at.map(|input| ms_between(input, started_at)),
            first_token_ms: self
                .input_at
                .zip(self.first_token_at)
                .map(|(input, token)| ms_between(input, token)),
            turn_ms,
            total_ms: self.input_at.map(|input| ms_between(input, ended_at)),
            llm_ms: self.llm_ms,
            tool_ms: self.tool_ms,
            phase_gap_ms: self.phase_gap_ms,
            max_phase_gap_ms: self.max_phase_gap_ms,
            prep_ms: self.prep_ms,
            // Parallel tools can sum past wall-clock; clamp rather than wrap.
            overhead_ms: turn_ms.saturating_sub(self.llm_ms + self.tool_ms),
            phases: self.phases,
            llm_calls: self.llm_calls,
            tool_calls: self.tool_calls,
        })
    }
}

/// Outcome name for a terminal turn event, or `None` if the event is not one.
fn terminal_outcome(event_type: &str) -> Option<&'static str> {
    match event_type {
        TURN_COMPLETED => Some("completed"),
        TURN_FAILED => Some("failed"),
        TURN_CANCELLED => Some("cancelled"),
        _ => None,
    }
}

/// Replay one finished turn's events (oldest first, terminal event excluded):
/// its phase gaps and its breakdown, or no breakdown when the turn's start is
/// missing.
pub(crate) fn summarize(
    events: &[Observation<'_>],
    outcome: &'static str,
    ended_at: DateTime<Utc>,
) -> (Vec<PhaseGap>, Option<TurnLatency>) {
    let mut clock = TurnClock::default();
    let gaps = events.iter().filter_map(|obs| clock.observe(obs)).collect();
    (gaps, clock.finish(outcome, ended_at))
}

/// A clock untouched this long belongs to a turn whose end will not come here
/// (its partition moved, or it never ended), and is dropped.
const STALE_CLOCK: Duration = Duration::from_secs(60 * 60);
/// How often stale clocks are looked for.
const SWEEP_EVERY: Duration = Duration::from_secs(60);

/// One session's running turn, as the feed delivered it here.
#[derive(Debug)]
struct SessionClock {
    turn_id: Option<TurnId>,
    clock: TurnClock,
    gaps: Vec<PhaseGap>,
    /// Highest sequence observed, so a redelivered event is not counted twice.
    last_sequence: i32,
    touched: Instant,
}

impl SessionClock {
    fn new() -> Self {
        Self {
            turn_id: None,
            clock: TurnClock::default(),
            gaps: Vec::new(),
            last_sequence: 0,
            touched: Instant::now(),
        }
    }
}

/// What one event told the in-memory clocks.
#[derive(Debug, PartialEq)]
enum Observed {
    /// Not the end of a turn.
    Pending,
    /// The end of a turn whose every event was seen here.
    Finished(Vec<PhaseGap>, TurnLatency),
    /// The end of a turn whose start was not seen here.
    Unseen,
}

/// Logs `turn latency` and records the turn histograms for every finished turn.
pub struct TurnLatencyListener {
    db: Arc<StorageBackend>,
    clocks: parking_lot::Mutex<HashMap<SessionId, SessionClock>>,
    last_sweep: parking_lot::Mutex<Instant>,
}

impl TurnLatencyListener {
    pub fn new(db: Arc<StorageBackend>) -> Self {
        Self {
            db,
            clocks: parking_lot::Mutex::new(HashMap::new()),
            last_sweep: parking_lot::Mutex::new(Instant::now()),
        }
    }

    /// Feed one event to its session's clock.
    fn observe(&self, event: &Event) -> Observed {
        self.sweep();
        let obs = Observation::from_event(event);
        let turn_id = event.context.turn_id;
        let mut clocks = self.clocks.lock();
        let entry = clocks
            .entry(event.session_id)
            .or_insert_with(SessionClock::new);
        if let Some(sequence) = event.sequence {
            if sequence <= entry.last_sequence {
                return Observed::Pending;
            }
            entry.last_sequence = sequence;
        }
        entry.touched = Instant::now();

        if let Some(outcome) = terminal_outcome(&event.event_type) {
            let seen = entry.turn_id.is_some() && entry.turn_id == turn_id;
            let finished = seen
                .then(|| entry.clock.finish(outcome, event.ts))
                .flatten();
            let gaps = std::mem::take(&mut entry.gaps);
            clocks.remove(&event.session_id);
            return match finished {
                Some(latency) => Observed::Finished(gaps, latency),
                None => Observed::Unseen,
            };
        }
        match obs.event_type {
            TURN_STARTED => {
                entry.turn_id = turn_id;
                entry.gaps.clear();
                entry.clock.observe(&obs);
            }
            // Before the turn starts it sets the input time; during it, a
            // steering message changes nothing (`TurnClock::observe`).
            INPUT_MESSAGE => {
                entry.clock.observe(&obs);
            }
            _ if entry.turn_id.is_some() && entry.turn_id == turn_id => {
                if let Some(gap) = entry.clock.observe(&obs) {
                    entry.gaps.push(gap);
                }
            }
            _ => {}
        }
        Observed::Pending
    }

    fn sweep(&self) {
        {
            let mut last = self.last_sweep.lock();
            if last.elapsed() < SWEEP_EVERY {
                return;
            }
            *last = Instant::now();
        }
        self.clocks
            .lock()
            .retain(|_, clock| clock.touched.elapsed() < STALE_CLOCK);
    }

    /// The phase gaps and breakdown of the turn `event` ends, replayed from
    /// the turn's stored events; `None` for any other event or a turn whose
    /// start is not stored.
    async fn replay(&self, event: &Event) -> Option<(Vec<PhaseGap>, TurnLatency)> {
        let outcome = terminal_outcome(&event.event_type)?;
        let turn_id = event.context.turn_id.as_ref()?;
        let types = TURN_EVENT_TYPES.map(str::to_string);
        let rows = self
            .db
            .list_turn_timings(event.session_id, &turn_id.to_string(), &types)
            .await
            .inspect_err(|e| {
                tracing::debug!(error = %e.with_causes(), "turn latency: could not read the turn's events");
            })
            .ok()?;
        let observations: Vec<Observation<'_>> =
            rows.iter().map(Observation::from_timing).collect();
        let (gaps, latency) = summarize(&observations, outcome, event.ts);
        Some((gaps, latency?))
    }
}

fn secs(ms: u64) -> f64 {
    ms as f64 / 1000.0
}

#[async_trait]
impl EventListener for TurnLatencyListener {
    async fn on_event(&self, event: &Event) {
        let (gaps, l) = match self.observe(event) {
            Observed::Pending => return,
            Observed::Finished(gaps, latency) => (gaps, latency),
            Observed::Unseen => {
                let Some(replayed) = self.replay(event).await else {
                    return;
                };
                replayed
            }
        };
        for gap in gaps {
            metrics::histogram!(names::TURN_PHASE_GAP_DURATION, "phase" => gap.phase)
                .record(secs(gap.ms));
        }
        let outcome = l.outcome;
        if let Some(pickup) = l.pickup_ms {
            metrics::histogram!(names::TURN_PICKUP_DURATION).record(secs(pickup));
        }
        if let Some(first_token) = l.first_token_ms {
            metrics::histogram!(names::TURN_FIRST_TOKEN_DURATION).record(secs(first_token));
        }
        metrics::histogram!(names::TURN_OVERHEAD_DURATION, "outcome" => outcome)
            .record(secs(l.overhead_ms));

        // Field names are a contract with the SaaS log pipeline
        // (`infra/vector.yaml` in everruns/saas): rename them together.
        tracing::info!(
            target: "everruns_server::turn_latency",
            session_id = %event.session_id,
            turn_id = event.context.turn_id.as_ref().map(tracing::field::display),
            outcome,
            pickup_ms = l.pickup_ms,
            first_token_ms = l.first_token_ms,
            turn_ms = l.turn_ms,
            total_ms = l.total_ms,
            llm_ms = l.llm_ms,
            tool_ms = l.tool_ms,
            phase_gap_ms = l.phase_gap_ms,
            max_phase_gap_ms = l.max_phase_gap_ms,
            prep_ms = l.prep_ms,
            overhead_ms = l.overhead_ms,
            phases = l.phases,
            llm_calls = l.llm_calls,
            tool_calls = l.tool_calls,
            "turn latency"
        );
    }

    fn event_types(&self) -> Option<Vec<&'static str>> {
        let mut types = TURN_EVENT_TYPES.to_vec();
        types.extend([TURN_COMPLETED, TURN_FAILED, TURN_CANCELLED]);
        Some(types)
    }

    fn name(&self) -> &'static str {
        "TurnLatencyListener"
    }
}

#[cfg(test)]
mod tests;
