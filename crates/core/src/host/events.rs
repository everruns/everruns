//! Canonical host event persistence, bounded replay, and message projection.

use std::collections::HashMap;
use std::sync::Arc;

use crate::events::{Event, EventData, EventRequest, OutputMessageCompletedData};
use crate::message::{ContentPart, RuntimeMessage};
use crate::message_filter::{MessageFilter, MessageQuery};
use crate::message_retriever::{MessageHistory, MessageRetriever};
use async_trait::async_trait;
use everruns_contracts::error::{AgentLoopError, Result as CoreResult};
use everruns_contracts::typed_id::{EventId, MessageId, SessionId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;

/// Default number of canonical envelopes returned by a host event read.
pub const DEFAULT_EVENT_READ_LIMIT: usize = 256;
/// Hard upper bound for one host event read.
pub const MAX_EVENT_PAGE_SIZE: usize = 1024;
/// Maximum envelopes one [`EventHistory`] projection may examine in one call.
pub const MAX_EVENT_HISTORY_REPLAY: usize = 100_000;
/// Bytes of message JSON one [`EventHistory`] projection keeps in memory.
///
/// Decision (2026-12-04 hardening): the event cap above bounds how many
/// envelopes a projection reads, not how big they are, so an uncompacted
/// session full of large tool results could still load gigabytes into one
/// turn. Past this budget the projection keeps the newest messages, the way
/// v1's history read keeps the newest rows. It starts the kept window at a
/// person's input when it can, so no tool result outlives the assistant
/// message that asked for it. 32 MiB of JSON is far more than any model
/// context holds; the window only matters for a session that never compacted.
pub const MAX_EVENT_HISTORY_BYTES: usize = 32 << 20;
/// Maximum projected messages returned by one bounded history page.
pub const MAX_EVENT_HISTORY_PAGE_SIZE: usize = 256;
/// Maximum bytes loaded while rebuilding a local JSONL event index.
pub const MAX_JSONL_RECOVERY_BYTES: usize = 128 * 1024 * 1024;
/// Maximum canonical envelopes indexed from one local JSONL file.
pub const MAX_JSONL_RECOVERY_EVENTS: usize = 1_000_000;

/// Persistence guarantee provided by an [`EventLog`] implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventDurability {
    /// Accepted writes survive for the lifetime of the log instance only.
    Volatile,
    /// Accepted writes survive process crashes according to the backend contract.
    CrashDurable,
}

/// Errors from canonical event append or bounded replay.
#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum EventLogError {
    /// A cursor, snapshot, session binding, or limit was invalid.
    #[error("invalid event read: {detail}")]
    InvalidRead { detail: String },
    /// A cursor was presented for a different session.
    #[error("event cursor belongs to another session: {detail}")]
    CrossSessionCursor { detail: String },
    /// A cursor's position and stable snapshot are internally inconsistent.
    #[error("incompatible event cursor: {detail}")]
    IncompatibleCursor { detail: String },
    /// The cursor references a snapshot no longer available from this reader.
    #[error("expired event cursor: {detail}")]
    ExpiredCursor { detail: String },
    /// The request cannot be appended to a durable log.
    #[error("invalid event append: {detail}")]
    InvalidAppend { detail: String },
    /// Persisted canonical envelopes conflict or are malformed.
    #[error("event log corruption: {detail}")]
    Corruption { detail: String },
    /// A local log exceeds the bounded in-memory recovery contract.
    #[error("event log recovery limit exceeded: {detail}")]
    RecoveryLimitExceeded { detail: String },
    /// A conditional append found the session's log ending somewhere other
    /// than the caller expected; nothing was written.
    ///
    /// `None` means an empty log. A caller that lost the race re-reads from
    /// `actual` before deciding whether to try again.
    #[error(
        "event log sequence conflict for session {session_id}: expected last sequence {expected:?}, found {actual:?}"
    )]
    SequenceConflict {
        session_id: SessionId,
        expected: Option<i32>,
        actual: Option<i32>,
    },
    /// The storage backend failed.
    #[error("event log backend failure: {detail}")]
    Backend { detail: String },
}

impl From<std::io::Error> for EventLogError {
    fn from(error: std::io::Error) -> Self {
        Self::Backend {
            detail: error.to_string(),
        }
    }
}

/// Validated bound for one [`EventReader::read_page`] call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventReadLimit(u16);

impl EventReadLimit {
    /// Validate a non-zero read limit no larger than [`MAX_EVENT_PAGE_SIZE`].
    pub fn new(limit: usize) -> Result<Self, EventLogError> {
        if limit == 0 || limit > MAX_EVENT_PAGE_SIZE {
            return Err(EventLogError::InvalidRead {
                detail: format!("limit must be between 1 and {MAX_EVENT_PAGE_SIZE}, got {limit}"),
            });
        }
        Ok(Self(limit as u16))
    }

    /// Return the validated limit as a `usize`.
    pub fn get(self) -> usize {
        self.0 as usize
    }
}

impl Default for EventReadLimit {
    fn default() -> Self {
        Self(DEFAULT_EVENT_READ_LIMIT as u16)
    }
}

/// Snapshot-bound continuation cursor for canonical event replay.
///
/// A cursor is always bound to one session and carries a replay position plus
/// an optional pinned snapshot:
///
/// - [`EventCursor::continuation`] keeps an in-progress snapshot read pinned to
///   the high-watermark the first page captured, so later appends stay
///   invisible until that snapshot is exhausted.
/// - [`EventCursor::after`] carries no watermark. The next read captures the
///   then-current high-watermark, which is how a caller polls for appends made
///   after a completed snapshot.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventCursor {
    pub(crate) session_id: SessionId,
    pub(crate) after_sequence: i32,
    pub(crate) snapshot_high_watermark: Option<i32>,
}

impl EventCursor {
    /// Session this continuation is bound to.
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Last sequence returned before this continuation.
    pub fn after_sequence(&self) -> i32 {
        self.after_sequence
    }

    /// Stable high-watermark captured by the first page.
    ///
    /// `Some` means the cursor stays pinned to that snapshot; `None` means the
    /// next read starts a fresh snapshot (the polling form).
    pub fn snapshot_high_watermark(&self) -> Option<i32> {
        self.snapshot_high_watermark
    }

    /// Start a new snapshot after a previously observed high-watermark.
    ///
    /// This is the polling form: the next read captures the then-current
    /// high-watermark instead of remaining pinned to an earlier snapshot.
    pub fn after(session_id: SessionId, after_sequence: i32) -> Result<Self, EventLogError> {
        if after_sequence < 0 {
            return Err(EventLogError::InvalidRead {
                detail: "poll cursor sequence cannot be negative".into(),
            });
        }
        Ok(Self {
            session_id,
            after_sequence,
            snapshot_high_watermark: None,
        })
    }

    /// Continue reading inside an already captured snapshot.
    ///
    /// `after_sequence` is the last sequence the caller has consumed and
    /// `snapshot_high_watermark` is the value the first page of that snapshot
    /// reported through [`EventPage::snapshot_high_watermark`]. Reads resumed
    /// from this cursor never observe appends committed after that watermark.
    ///
    /// This is the cursor an [`EventReader`] returns as
    /// [`EventPage::next_cursor`]. Use [`EventCursor::after`] instead to start a
    /// new snapshot once the pinned one is exhausted.
    pub fn continuation(
        session_id: SessionId,
        after_sequence: i32,
        snapshot_high_watermark: i32,
    ) -> Result<Self, EventLogError> {
        if after_sequence < 0 {
            return Err(EventLogError::InvalidRead {
                detail: "continuation cursor sequence cannot be negative".into(),
            });
        }
        if snapshot_high_watermark < 0 {
            return Err(EventLogError::InvalidRead {
                detail: "snapshot high-watermark cannot be negative".into(),
            });
        }
        if after_sequence > snapshot_high_watermark {
            return Err(EventLogError::IncompatibleCursor {
                detail: format!(
                    "cursor position {after_sequence} exceeds its snapshot {snapshot_high_watermark}"
                ),
            });
        }
        Ok(Self {
            session_id,
            after_sequence,
            snapshot_high_watermark: Some(snapshot_high_watermark),
        })
    }
}

/// One bounded canonical event read.
#[derive(Clone, Debug)]
pub struct EventReadRequest {
    session_id: SessionId,
    cursor: Option<EventCursor>,
    limit: EventReadLimit,
    types: Option<&'static [&'static str]>,
}

impl EventReadRequest {
    /// Start a stable snapshot read for `session_id`.
    pub fn new(session_id: SessionId, limit: EventReadLimit) -> Self {
        Self {
            session_id,
            cursor: None,
            limit,
            types: None,
        }
    }

    /// Continue the stable snapshot represented by `cursor`.
    pub fn from_cursor(cursor: EventCursor, limit: EventReadLimit) -> Self {
        Self {
            session_id: cursor.session_id,
            cursor: Some(cursor),
            limit,
            types: None,
        }
    }

    /// Tell the reader only these event types are wanted.
    ///
    /// Decision: a hint, not a filter. A reader may skip other events (the
    /// in-memory log does, so a projection never copies a turn's
    /// `llm.generation` prompt), or return them; callers still match on
    /// the types they need. The limit then counts the wanted events, and a
    /// continuation resumes after the last one returned.
    pub fn with_types(mut self, types: &'static [&'static str]) -> Self {
        self.types = Some(types);
        self
    }

    /// The event types the caller wants, when it said (see
    /// [`Self::with_types`]).
    pub fn types(&self) -> Option<&'static [&'static str]> {
        self.types
    }

    /// Attach a cursor while retaining the explicitly selected session.
    ///
    /// Readers reject a cursor originating from another session.
    pub fn with_cursor(mut self, cursor: EventCursor) -> Self {
        self.cursor = Some(cursor);
        self
    }

    /// Session selected for this read.
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Continuation this read resumes from, if any.
    ///
    /// `None` is an initial read: the reader captures a fresh snapshot
    /// high-watermark. `Some` carries the caller's position and — when
    /// [`EventCursor::snapshot_high_watermark`] is set — the snapshot the read
    /// must stay pinned to.
    pub fn cursor(&self) -> Option<&EventCursor> {
        self.cursor.as_ref()
    }

    /// Validated page bound.
    pub fn limit(&self) -> EventReadLimit {
        self.limit
    }
}

/// A page of full canonical event envelopes in persisted sequence order.
///
/// Construct pages with [`EventPage::new`], which enforces the invariants every
/// [`EventReader`] must observe: sequences are positive, strictly increasing,
/// and bounded by the page snapshot; all events belong to one session; and a
/// continuation stays pinned to that same snapshot with more to return.
#[derive(Clone, Debug)]
pub struct EventPage {
    /// Full canonical envelopes, never projection records.
    pub events: Vec<Event>,
    /// Continuation within the first page's stable snapshot.
    pub next_cursor: Option<EventCursor>,
    snapshot_high_watermark: i32,
}

/// Validated projected-message bound for [`EventHistory::read_page`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventHistoryReadLimit(u16);

impl EventHistoryReadLimit {
    /// Validate a non-zero message limit no larger than
    /// [`MAX_EVENT_HISTORY_PAGE_SIZE`].
    pub fn new(limit: usize) -> Result<Self, EventLogError> {
        if limit == 0 || limit > MAX_EVENT_HISTORY_PAGE_SIZE {
            return Err(EventLogError::InvalidRead {
                detail: format!(
                    "history limit must be between 1 and {MAX_EVENT_HISTORY_PAGE_SIZE}, got {limit}"
                ),
            });
        }
        Ok(Self(limit as u16))
    }

    /// Validated projected-message count.
    pub fn get(self) -> usize {
        self.0 as usize
    }
}

impl Default for EventHistoryReadLimit {
    fn default() -> Self {
        Self(MAX_EVENT_HISTORY_PAGE_SIZE as u16)
    }
}

/// One bounded projected-history read.
#[derive(Clone, Debug)]
pub struct EventHistoryReadRequest {
    session_id: SessionId,
    cursor: Option<EventCursor>,
    limit: EventHistoryReadLimit,
}

impl EventHistoryReadRequest {
    /// Start a projected-message snapshot for `session_id`.
    pub fn new(session_id: SessionId, limit: EventHistoryReadLimit) -> Self {
        Self {
            session_id,
            cursor: None,
            limit,
        }
    }

    /// Continue or poll using a session-bound event cursor.
    pub fn with_cursor(mut self, cursor: EventCursor) -> Self {
        self.cursor = Some(cursor);
        self
    }

    /// Selected session.
    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Validated message-page bound.
    pub fn limit(&self) -> EventHistoryReadLimit {
        self.limit
    }
}

/// Bounded message projection and its stable event snapshot continuation.
#[derive(Clone, Debug)]
pub struct EventHistoryPage {
    /// Canonical messages in persisted event sequence order.
    pub messages: Vec<RuntimeMessage>,
    /// Continuation after the last examined canonical envelope.
    pub next_cursor: Option<EventCursor>,
    snapshot_high_watermark: i32,
}

impl EventHistoryPage {
    /// Stable canonical-event high-watermark used for this page.
    pub fn snapshot_high_watermark(&self) -> i32 {
        self.snapshot_high_watermark
    }
}

impl EventPage {
    /// High-watermark captured by the first read (`0` for an empty session).
    pub fn snapshot_high_watermark(&self) -> i32 {
        self.snapshot_high_watermark
    }

    /// Build a validated page of canonical events.
    ///
    /// This is the construction path for every [`EventReader`], in-crate or
    /// external, so all implementations expose the same observable invariants:
    ///
    /// - `snapshot_high_watermark` is the sequence the snapshot is pinned to.
    ///   `0` means the session has no durable events; such a page must be empty
    ///   and must not offer a continuation.
    /// - `events` are complete canonical envelopes carrying durable sequences.
    ///   Sequences are positive, strictly increasing, and never exceed the
    ///   snapshot. Gaps are allowed: a reader may project an append-only
    ///   physical log into a filtered logical sequence.
    /// - All events belong to one session.
    /// - `next_cursor`, when present, promises more events inside this same
    ///   snapshot. It must belong to the page's session, carry exactly this
    ///   `snapshot_high_watermark`, and sit at or after the last returned
    ///   sequence but strictly before the snapshot. Build it with
    ///   [`EventCursor::continuation`]. Return `None` once the snapshot is
    ///   exhausted; callers poll for later appends with [`EventCursor::after`].
    ///
    /// Violations return the typed [`EventLogError`] variant that describes the
    /// inconsistency rather than panicking.
    pub fn new(
        events: Vec<Event>,
        next_cursor: Option<EventCursor>,
        snapshot_high_watermark: i32,
    ) -> Result<Self, EventLogError> {
        if snapshot_high_watermark < 0 {
            return Err(EventLogError::InvalidRead {
                detail: format!(
                    "page snapshot high-watermark cannot be negative, got {snapshot_high_watermark}"
                ),
            });
        }
        let mut page_session: Option<SessionId> = None;
        let mut previous = 0i32;
        for event in &events {
            let sequence = event.sequence.ok_or_else(|| EventLogError::Corruption {
                detail: format!("event {} in a read page has no sequence", event.id),
            })?;
            if sequence <= 0 {
                return Err(EventLogError::Corruption {
                    detail: format!("event {} has non-positive sequence {sequence}", event.id),
                });
            }
            if sequence <= previous {
                return Err(EventLogError::Corruption {
                    detail: format!(
                        "page sequence {sequence} does not follow {previous} for event {}",
                        event.id
                    ),
                });
            }
            if sequence > snapshot_high_watermark {
                return Err(EventLogError::InvalidRead {
                    detail: format!(
                        "page sequence {sequence} exceeds its snapshot {snapshot_high_watermark}"
                    ),
                });
            }
            match page_session {
                None => page_session = Some(event.session_id),
                Some(session_id) if session_id != event.session_id => {
                    return Err(EventLogError::Corruption {
                        detail: format!(
                            "page mixes sessions {session_id} and {}",
                            event.session_id
                        ),
                    });
                }
                Some(_) => {}
            }
            previous = sequence;
        }
        if let Some(cursor) = &next_cursor {
            if let Some(session_id) = page_session
                && cursor.session_id != session_id
            {
                return Err(EventLogError::CrossSessionCursor {
                    detail: format!(
                        "continuation for session {} cannot follow a page of session {session_id}",
                        cursor.session_id
                    ),
                });
            }
            if cursor.snapshot_high_watermark != Some(snapshot_high_watermark) {
                return Err(EventLogError::IncompatibleCursor {
                    detail: format!(
                        "continuation must stay pinned to snapshot {snapshot_high_watermark}"
                    ),
                });
            }
            if cursor.after_sequence < previous {
                return Err(EventLogError::IncompatibleCursor {
                    detail: format!(
                        "continuation position {} rewinds before the last returned sequence {previous}",
                        cursor.after_sequence
                    ),
                });
            }
            if cursor.after_sequence >= snapshot_high_watermark {
                return Err(EventLogError::IncompatibleCursor {
                    detail: format!(
                        "continuation position {} leaves nothing in snapshot {snapshot_high_watermark}",
                        cursor.after_sequence
                    ),
                });
            }
        }
        Ok(Self {
            events,
            next_cursor,
            snapshot_high_watermark,
        })
    }
}

/// Bounded, ordered reader for canonical session events.
///
/// This trait is part of the public host SPI: an external crate can implement
/// it against its own storage using only public APIs. Implementations answer
/// three request shapes, distinguished through [`EventReadRequest::cursor`]:
///
/// - **Initial snapshot read** — no cursor. Capture the session's current
///   high-watermark, return up to [`EventReadRequest::limit`] events from
///   sequence `1` upward, and report the captured watermark as
///   [`EventPage::snapshot_high_watermark`]. An empty session reports `0`.
/// - **Continuation** — a cursor whose
///   [`EventCursor::snapshot_high_watermark`] is `Some`. Stay pinned to that
///   watermark and return events after [`EventCursor::after_sequence`] up to
///   and including it. Appends committed after the snapshot was captured must
///   remain invisible, so paging neither skips nor duplicates.
/// - **Poll** — a cursor whose snapshot high-watermark is `None`, produced by
///   [`EventCursor::after`]. Capture a fresh high-watermark and return events
///   after the cursor position, which is how callers observe appends made since
///   a completed snapshot.
///
/// A cursor is bound to one session: reject one presented for a different
/// session with [`EventLogError::CrossSessionCursor`], a position that cannot
/// belong to its snapshot with [`EventLogError::IncompatibleCursor`], and a
/// snapshot this reader can no longer serve with
/// [`EventLogError::ExpiredCursor`]. Build results with [`EventPage::new`],
/// which validates those page and cursor invariants for every implementation.
///
/// Sequences increase monotonically per session but need not be contiguous:
/// gaps are expected when a reader projects an append-only physical log into a
/// filtered logical event sequence.
#[async_trait]
pub trait EventReader: Send + Sync {
    /// Read one page. The first page fixes a snapshot high-watermark; continuations
    /// cannot observe concurrent appends and therefore neither skip nor duplicate.
    async fn read_page(&self, request: EventReadRequest) -> Result<EventPage, EventLogError>;

    /// The session's last durable sequence (`0` for an empty log), when the
    /// reader knows it without reading from the start. Lookups that concern
    /// the latest turn read back from it. `None`, the default, makes them
    /// learn it from a first page instead.
    async fn last_sequence(&self, _session_id: SessionId) -> Result<Option<i32>, EventLogError> {
        Ok(None)
    }
}

/// A coherent canonical event log.
///
/// Implementations explicitly pair their reader and writer and guarantee
/// read-your-accepted-writes, unique monotonic per-session sequences, and the
/// declared durability class. There is deliberately no blanket implementation.
///
/// This trait is part of the public host SPI. An external crate implements
/// [`EventReader`] plus [`EventLog::append`] and supplies the result to
/// composition through [`HostBackends::with_event_log`](crate::host::HostBackends::with_event_log).
/// The append side owns identity: the log assigns the [`EventId`] and the next
/// per-session sequence, finalizes the request with
/// [`EventRequest::into_event`], and returns that canonical [`Event`]. An
/// accepted append must be visible to the next read of the same session.
/// Ephemeral requests ([`EventRequest::is_ephemeral`]) never reach a durable
/// log; reject them with [`EventLogError::InvalidAppend`].
///
/// [`EventLog::append_conditional`] is the single-writer primitive: it commits
/// only when the session's log still ends at the sequence the caller last saw,
/// checked atomically with the sequence assignment, and otherwise fails with
/// [`EventLogError::SequenceConflict`] without writing. It is a required method
/// so no implementation can silently ignore the precondition.
///
/// The log is append-only. There is no truncate, rewind, or mutation contract.
#[async_trait]
pub trait EventLog: EventReader {
    /// Commit a durable request, assigning its event id and persisted sequence.
    async fn append(&self, request: EventRequest) -> Result<Event, EventLogError>;

    /// Commit a durable request only if the session's log currently ends at
    /// `expected_last_sequence` (`None`: the log is empty).
    ///
    /// The last sequence is the highest one the log has assigned for the
    /// session, including entries a filtered reader does not return. On a
    /// mismatch return [`EventLogError::SequenceConflict`] carrying the actual
    /// last sequence and write nothing. Of concurrent callers presenting the
    /// same expectation, at most one succeeds.
    async fn append_conditional(
        &self,
        request: EventRequest,
        expected_last_sequence: Option<i32>,
    ) -> Result<Event, EventLogError>;

    /// Commit several durable requests in order, as one write where the log
    /// can. The default appends them one at a time, so a failure may leave a
    /// prefix committed; the events either way are those [`append`] would
    /// have returned.
    ///
    /// [`append`]: EventLog::append
    async fn append_batch(&self, requests: Vec<EventRequest>) -> Result<Vec<Event>, EventLogError> {
        let mut events = Vec::with_capacity(requests.len());
        for request in requests {
            events.push(self.append(request).await?);
        }
        Ok(events)
    }

    /// [`append_batch`] for a caller that does not wait for the result: the
    /// commit runs behind the work that emitted it, in order with the other
    /// commits of its session. Logs that count authority round trips tell the
    /// two apart; the default is the same commit.
    ///
    /// [`append_batch`]: EventLog::append_batch
    async fn append_batch_behind(
        &self,
        requests: Vec<EventRequest>,
    ) -> Result<Vec<Event>, EventLogError> {
        self.append_batch(requests).await
    }

    /// Persistence guarantee used for acknowledged appends.
    fn durability(&self) -> EventDurability;
}

/// Non-blocking destination for already-finalized canonical envelopes.
pub trait EventSink: Send + Sync {
    fn prepare_causal_context(&self, _request: &EventRequest) -> Option<String> {
        None
    }
    fn turn_causal_context(
        &self,
        _context: &crate::events::EventContext,
    ) -> crate::causal::CausalContext {
        Default::default()
    }
    fn restore_turn_context(
        &self,
        _context: &crate::events::EventContext,
        _metadata: Option<&serde_json::Value>,
    ) {
    }

    /// Attempt immediate observational delivery without delaying execution.
    fn try_send(&self, event: Event) -> Result<(), EventSinkError>;
}

/// Observational delivery failures. They never change append or turn success.
#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub enum EventSinkError {
    /// The bounded sink cannot accept another envelope now.
    #[error("event sink is full")]
    Full {
        /// Number of envelopes the sink reports dropping.
        dropped: u64,
    },
    /// The sink has no remaining receiver.
    #[error("event sink is closed")]
    Closed,
}

/// Sink used when a host has no live observers.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopEventSink;

impl EventSink for NoopEventSink {
    fn try_send(&self, _event: Event) -> Result<(), EventSinkError> {
        Ok(())
    }
}

/// Counts observational failures without making them execution failures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventDeliveryStats {
    /// Envelopes rejected because the sink was full.
    pub full: u64,
    /// Envelopes rejected because the sink was closed.
    pub closed: u64,
}

#[path = "events/emitter.rs"]
mod emitter;
pub use emitter::HostEventEmitter;

#[derive(Default)]
struct EventIndex {
    by_session: HashMap<SessionId, Vec<Event>>,
    by_id: HashMap<EventId, [u8; 32]>,
    by_sequence: HashMap<(SessionId, i32), EventId>,
}

impl EventIndex {
    fn last_sequence(&self, session_id: SessionId) -> Option<i32> {
        self.by_session
            .get(&session_id)
            .and_then(|events| events.last())
            .and_then(|event| event.sequence)
    }

    /// Reject the append unless the session's log ends at `expected`.
    fn check_last_sequence(
        &self,
        session_id: SessionId,
        expected: Option<i32>,
    ) -> Result<(), EventLogError> {
        let actual = self.last_sequence(session_id);
        if actual == expected {
            Ok(())
        } else {
            Err(EventLogError::SequenceConflict {
                session_id,
                expected,
                actual,
            })
        }
    }

    fn next_sequence(&self, session_id: SessionId) -> Result<i32, EventLogError> {
        self.last_sequence(session_id)
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| EventLogError::InvalidAppend {
                detail: "session sequence exhausted".into(),
            })
    }

    fn insert_existing(&mut self, event: Event) -> Result<bool, EventLogError> {
        let sequence = event.sequence.ok_or_else(|| EventLogError::Corruption {
            detail: format!("durable event {} has no sequence", event.id),
        })?;
        if sequence <= 0 {
            return Err(EventLogError::Corruption {
                detail: format!("event {} has non-positive sequence {sequence}", event.id),
            });
        }
        let canonical = serde_json::to_vec(&event).map_err(|error| EventLogError::Corruption {
            detail: error.to_string(),
        })?;
        let canonical_hash: [u8; 32] = Sha256::digest(&canonical).into();
        if let Some(existing) = self.by_id.get(&event.id) {
            if existing == &canonical_hash {
                return Ok(false);
            }
            return Err(EventLogError::Corruption {
                detail: format!("event id {} has conflicting canonical envelopes", event.id),
            });
        }
        if let Some(existing_id) = self.by_sequence.get(&(event.session_id, sequence)) {
            return Err(EventLogError::Corruption {
                detail: format!(
                    "session {} sequence {sequence} conflicts between {} and {}",
                    event.session_id, existing_id, event.id
                ),
            });
        }
        if let Some(previous) = self
            .by_session
            .get(&event.session_id)
            .and_then(|events| events.last())
            .and_then(|event| event.sequence)
            && sequence <= previous
        {
            return Err(EventLogError::Corruption {
                detail: format!(
                    "session {} sequence {sequence} follows {previous}",
                    event.session_id
                ),
            });
        }
        self.by_id.insert(event.id, canonical_hash);
        self.by_sequence
            .insert((event.session_id, sequence), event.id);
        self.by_session
            .entry(event.session_id)
            .or_default()
            .push(event);
        Ok(true)
    }

    fn page(&self, request: EventReadRequest) -> Result<EventPage, EventLogError> {
        let events = self
            .by_session
            .get(&request.session_id)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let current_high = events.last().and_then(|event| event.sequence);
        let (after, snapshot) = match request.cursor {
            Some(cursor) => {
                if cursor.session_id != request.session_id {
                    return Err(EventLogError::CrossSessionCursor {
                        detail: "cursor belongs to another session".into(),
                    });
                }
                let snapshot = cursor
                    .snapshot_high_watermark
                    .unwrap_or(current_high.unwrap_or(0));
                if cursor.after_sequence > snapshot {
                    return Err(EventLogError::IncompatibleCursor {
                        detail: "cursor position exceeds its snapshot".into(),
                    });
                }
                if snapshot > current_high.unwrap_or(0) {
                    return Err(EventLogError::ExpiredCursor {
                        detail: "cursor snapshot is not available in this log".into(),
                    });
                }
                (cursor.after_sequence, snapshot)
            }
            None => (0, current_high.unwrap_or(0)),
        };
        if snapshot == 0 {
            return EventPage::new(Vec::new(), None, 0);
        }
        // Sequences ascend within a session: start at the cursor, not at
        // the session's first event, so a page costs the page. A typed read
        // examines at most `MAX_EVENT_PAGE_SIZE` events past the limit and
        // then continues after the last one examined, so a rare type costs
        // pages, not one scan of the whole session.
        let start = events.partition_point(|event| event.sequence.is_some_and(|s| s <= after));
        let in_snapshot = events[start..]
            .iter()
            .take_while(|event| event.sequence.is_some_and(|sequence| sequence <= snapshot));
        let limit = request.limit.get();
        let mut selected = Vec::new();
        let mut examined_to = after;
        let mut skipped = 0usize;
        let mut has_more = false;
        for event in in_snapshot {
            let sequence = event.sequence.expect("stored events carry sequences");
            let wanted = request
                .types
                .is_none_or(|types| types.contains(&event.event_type.as_str()));
            if (wanted && selected.len() == limit) || (!wanted && skipped == MAX_EVENT_PAGE_SIZE) {
                has_more = true;
                break;
            }
            if wanted {
                selected.push(event.clone());
            } else {
                skipped += 1;
            }
            examined_to = sequence;
        }
        let next_cursor = has_more
            .then(|| EventCursor::continuation(request.session_id, examined_to, snapshot))
            .transpose()?;
        EventPage::new(selected, next_cursor, snapshot)
    }
}

/// Volatile coherent event log used by default in-process hosts.
#[derive(Default)]
pub struct InMemoryEventLog {
    index: RwLock<EventIndex>,
}

impl InMemoryEventLog {
    /// Create an empty volatile log.
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl EventReader for InMemoryEventLog {
    async fn read_page(&self, request: EventReadRequest) -> Result<EventPage, EventLogError> {
        self.index.read().await.page(request)
    }

    async fn last_sequence(&self, session_id: SessionId) -> Result<Option<i32>, EventLogError> {
        Ok(self.index.read().await.last_sequence(session_id))
    }
}

fn reject_ephemeral(request: &EventRequest) -> Result<(), EventLogError> {
    if request.is_ephemeral() {
        return Err(EventLogError::InvalidAppend {
            detail: format!(
                "ephemeral event {} must be routed sink-only",
                request.event_type
            ),
        });
    }
    Ok(())
}

impl InMemoryEventLog {
    /// `expected`: `None` appends unconditionally, `Some(last)` only when the
    /// session's log ends at `last`. Checked under the same write lock that
    /// assigns the sequence.
    async fn append_checked(
        &self,
        request: EventRequest,
        expected: Option<Option<i32>>,
    ) -> Result<Event, EventLogError> {
        reject_ephemeral(&request)?;
        let mut index = self.index.write().await;
        if let Some(expected) = expected {
            index.check_last_sequence(request.session_id, expected)?;
        }
        let sequence = index.next_sequence(request.session_id)?;
        let event = request.into_event(EventId::new(), sequence);
        index.insert_existing(event.clone())?;
        Ok(event)
    }
}

#[async_trait]
impl EventLog for InMemoryEventLog {
    async fn append(&self, request: EventRequest) -> Result<Event, EventLogError> {
        self.append_checked(request, None).await
    }

    async fn append_conditional(
        &self,
        request: EventRequest,
        expected_last_sequence: Option<i32>,
    ) -> Result<Event, EventLogError> {
        self.append_checked(request, Some(expected_last_sequence))
            .await
    }

    fn durability(&self) -> EventDurability {
        EventDurability::Volatile
    }
}

#[cfg(feature = "host")]
mod jsonl;
#[path = "events/tail.rs"]
mod tail;
#[cfg(feature = "host")]
pub use jsonl::JsonlEventLog;
pub(crate) use tail::read_tail_until;

#[derive(Clone)]
struct ProjectedMessage {
    /// JSON bytes of the event's data, counted against the byte budget.
    size: usize,
    event_id: EventId,
    event_type: String,
    sequence: i32,
    tool_name: Option<String>,
    message: RuntimeMessage,
}

/// Read-only message/history projection rebuilt from canonical events.
#[derive(Clone)]
pub struct EventHistory {
    reader: Arc<dyn EventReader>,
    max_bytes: usize,
}

impl EventHistory {
    /// Project messages from a bounded canonical event reader.
    pub fn new(reader: Arc<dyn EventReader>) -> Self {
        Self {
            reader,
            max_bytes: MAX_EVENT_HISTORY_BYTES,
        }
    }

    /// The same history with another byte budget for one projection
    /// ([`MAX_EVENT_HISTORY_BYTES`] by default).
    pub fn with_max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes.max(1);
        self
    }

    /// Underlying canonical reader.
    pub fn event_reader(&self) -> Arc<dyn EventReader> {
        self.reader.clone()
    }

    /// Whether the canonical log contains any event for this session id.
    ///
    /// This reports history presence only. It is deliberately not a session
    /// identity/catalog check: a valid session can have no events, and retained
    /// events can outlive the session record that originally produced them.
    pub async fn has_history(&self, session_id: SessionId) -> Result<bool, EventLogError> {
        let page = self
            .reader
            .read_page(EventReadRequest::new(
                session_id,
                EventReadLimit::new(1).expect("one is a valid event read limit"),
            ))
            .await?;
        Ok(!page.events.is_empty())
    }

    /// Whether the log holds an event of one of `event_types`.
    pub(crate) async fn contains_event_type(
        &self,
        session_id: SessionId,
        event_types: &'static [&'static str],
    ) -> Result<bool, EventLogError> {
        let limit = EventReadLimit::default();
        let mut request = EventReadRequest::new(session_id, limit).with_types(event_types);
        let mut seen = 0usize;
        loop {
            let page = self.reader.read_page(request).await?;
            seen = seen.saturating_add(page.events.len());
            if page
                .events
                .iter()
                .any(|event| event_types.contains(&event.event_type.as_str()))
            {
                return Ok(true);
            }
            if seen > MAX_EVENT_HISTORY_REPLAY {
                return Err(EventLogError::InvalidRead {
                    detail: format!(
                        "event-type replay exceeds the {MAX_EVENT_HISTORY_REPLAY}-event bound"
                    ),
                });
            }
            let Some(cursor) = page.next_cursor else {
                return Ok(false);
            };
            request = EventReadRequest::from_cursor(cursor, limit).with_types(event_types);
        }
    }

    /// Read one bounded projected-message page without collecting the session.
    ///
    /// Raw event reads stay bounded by the remaining message slots, lifecycle
    /// envelopes are skipped, the first event snapshot is retained across all
    /// internal reads, and no more than [`MAX_EVENT_HISTORY_REPLAY`] envelopes
    /// are examined.
    pub async fn read_page(
        &self,
        request: EventHistoryReadRequest,
    ) -> Result<EventHistoryPage, EventLogError> {
        let message_limit = request.limit.get();
        let first_raw_limit = EventReadLimit::new(message_limit.min(MAX_EVENT_PAGE_SIZE))?;
        let mut raw_request = EventReadRequest::new(request.session_id, first_raw_limit)
            .with_types(MESSAGE_EVENT_TYPES);
        if let Some(cursor) = request.cursor {
            raw_request = raw_request.with_cursor(cursor);
        }
        let mut messages = Vec::with_capacity(message_limit);
        let mut examined = 0usize;
        loop {
            let page = self.reader.read_page(raw_request).await?;
            let snapshot_high_watermark = page.snapshot_high_watermark();
            examined = examined.saturating_add(page.events.len());
            if examined > MAX_EVENT_HISTORY_REPLAY {
                return Err(EventLogError::InvalidRead {
                    detail: format!(
                        "history page examined more than {MAX_EVENT_HISTORY_REPLAY} events"
                    ),
                });
            }
            for event in page.events {
                if let Some(message) = message_from_event(&event) {
                    messages.push(message);
                }
            }
            if messages.len() >= message_limit {
                // A raw continuation can point only to trailing lifecycle
                // envelopes. Probe within the same bounded snapshot so the
                // projected cursor truthfully means another message exists and
                // callers never need an empty terminal page after an exact
                // message boundary.
                let boundary_cursor = page.next_cursor.clone();
                let mut next_cursor = None;
                if let Some(boundary_cursor) = boundary_cursor {
                    let mut probe_request = EventReadRequest::from_cursor(
                        boundary_cursor.clone(),
                        EventReadLimit::default(),
                    )
                    .with_types(MESSAGE_EVENT_TYPES);
                    loop {
                        let probe = self.reader.read_page(probe_request).await?;
                        examined = examined.saturating_add(probe.events.len());
                        if examined > MAX_EVENT_HISTORY_REPLAY {
                            return Err(EventLogError::InvalidRead {
                                detail: format!(
                                    "history page examined more than {MAX_EVENT_HISTORY_REPLAY} events"
                                ),
                            });
                        }
                        if probe.events.iter().any(event_projects_message) {
                            next_cursor = Some(boundary_cursor);
                            break;
                        }
                        let Some(cursor) = probe.next_cursor else {
                            break;
                        };
                        probe_request =
                            EventReadRequest::from_cursor(cursor, EventReadLimit::default())
                                .with_types(MESSAGE_EVENT_TYPES);
                    }
                }
                return Ok(EventHistoryPage {
                    messages,
                    next_cursor,
                    snapshot_high_watermark,
                });
            }
            if page.next_cursor.is_none() {
                return Ok(EventHistoryPage {
                    messages,
                    next_cursor: None,
                    snapshot_high_watermark,
                });
            }
            let remaining = message_limit - messages.len();
            let raw_limit = EventReadLimit::new(remaining.min(MAX_EVENT_PAGE_SIZE))?;
            raw_request = EventReadRequest::from_cursor(
                page.next_cursor.expect("checked continuation above"),
                raw_limit,
            )
            .with_types(MESSAGE_EVENT_TYPES);
        }
    }

    async fn project(&self, session_id: SessionId) -> Result<Vec<ProjectedMessage>, EventLogError> {
        self.project_after(session_id, None).await
    }

    /// Project the messages after `after` (all when `None`). The read starts
    /// there, so a suffix after a compaction checkpoint costs the suffix, and
    /// only its envelopes count toward [`MAX_EVENT_HISTORY_REPLAY`].
    async fn project_after(
        &self,
        session_id: SessionId,
        after: Option<i64>,
    ) -> Result<Vec<ProjectedMessage>, EventLogError> {
        let limit = EventReadLimit::default();
        let mut request = EventReadRequest::new(session_id, limit).with_types(MESSAGE_EVENT_TYPES);
        if let Some(after) = after.filter(|after| *after > 0) {
            let after = i32::try_from(after).map_err(|_| EventLogError::InvalidRead {
                detail: format!("history read after {after} is out of range"),
            })?;
            request = request.with_cursor(EventCursor::after(session_id, after)?);
        }
        let mut projected = std::collections::VecDeque::new();
        let mut bytes = 0usize;
        let mut trimmed = false;
        let mut examined = 0usize;
        let mut first = after.is_some_and(|after| after > 0);
        loop {
            let page = match self.reader.read_page(request).await {
                Ok(page) => page,
                // A start past the log's end (a checkpoint that claims more
                // history than this log holds) has nothing after it; the
                // caller then falls back to the whole history.
                Err(
                    EventLogError::IncompatibleCursor { .. } | EventLogError::ExpiredCursor { .. },
                ) if first => return Ok(Vec::new()),
                Err(error) => return Err(error),
            };
            first = false;
            examined = examined.saturating_add(page.events.len());
            if examined > MAX_EVENT_HISTORY_REPLAY {
                return Err(EventLogError::InvalidRead {
                    detail: format!(
                        "history replay examined more than {MAX_EVENT_HISTORY_REPLAY} events"
                    ),
                });
            }
            for event in page.events {
                if let Some(message) = message_from_event(&event) {
                    let size = serde_json::to_vec(&event.data).map_or(0, |json| json.len());
                    bytes = bytes.saturating_add(size);
                    projected.push_back(ProjectedMessage {
                        size,
                        event_id: event.id,
                        event_type: event.event_type,
                        sequence: event.sequence.expect("reader returns durable events"),
                        tool_name: match &event.data {
                            EventData::ToolCompleted(data) => Some(data.tool_name.clone()),
                            _ => None,
                        },
                        message,
                    });
                }
            }
            while bytes > self.max_bytes && projected.len() > 1 {
                let dropped = projected.pop_front().expect("more than one message");
                bytes -= dropped.size;
                trimmed = true;
            }
            let Some(cursor) = page.next_cursor else {
                break;
            };
            request = EventReadRequest::from_cursor(cursor, limit).with_types(MESSAGE_EVENT_TYPES);
        }
        if trimmed {
            start_at_a_turn_boundary(&mut projected);
            tracing::warn!(
                session_id = %session_id,
                kept = projected.len(),
                max_bytes = self.max_bytes,
                "history projection kept only the newest messages within its byte budget"
            );
        }
        Ok(projected.into())
    }

    async fn filtered(&self, query: &MessageQuery) -> Result<Vec<ProjectedMessage>, EventLogError> {
        let projected = self
            .project_after(query.session_id, query.after_sequence)
            .await?;
        Ok(apply_filters(projected, query))
    }
}

/// After trimming the head, start the window at a person's input, else at an
/// assistant message, so no tool result is kept without its tool call. When
/// neither is left (one enormous tool result), keep what is there.
fn start_at_a_turn_boundary(projected: &mut std::collections::VecDeque<ProjectedMessage>) {
    let starts = |kind: &str| projected.iter().position(|item| item.event_type == kind);
    if let Some(at) = starts(crate::events::INPUT_MESSAGE)
        .or_else(|| starts(crate::events::OUTPUT_MESSAGE_COMPLETED))
    {
        projected.drain(..at);
    }
}

fn apply_filters(
    mut projected: Vec<ProjectedMessage>,
    query: &MessageQuery,
) -> Vec<ProjectedMessage> {
    if let Some(after) = query.after_sequence {
        projected.retain(|item| i64::from(item.sequence) > after);
    }
    for filter in &query.filters {
        match filter {
            MessageFilter::TimeRange { from, to } => projected.retain(|item| {
                from.is_none_or(|from| item.message.created_at >= from)
                    && to.is_none_or(|to| item.message.created_at <= to)
            }),
            MessageFilter::EventTypes(types) => {
                projected.retain(|item| types.contains(&item.event_type))
            }
            MessageFilter::ToolName(name) => {
                projected.retain(|item| item.tool_name.as_ref() == Some(name))
            }
            MessageFilter::Search(search) => {
                let search = search.to_lowercase();
                projected.retain(|item| {
                    // Tool observations are canonical history too. `text()`
                    // sees only a Text part, excluding ToolResult bodies.
                    // The model projection excludes opaque/reasoning artifacts.
                    item.message
                        .content_to_llm_string()
                        .to_lowercase()
                        .contains(&search)
                });
            }
            MessageFilter::ExcludeIds(ids) => {
                projected.retain(|item| !ids.contains(&item.event_id))
            }
            MessageFilter::IncludeIds(ids) => projected.retain(|item| ids.contains(&item.event_id)),
            MessageFilter::Custom(predicate) => projected.retain(|item| predicate(&item.message)),
        }
    }
    projected
}

/// Window bounds, the excluded-messages notice and injections, after filtering.
fn finish_messages(projected: Vec<ProjectedMessage>, query: &MessageQuery) -> Vec<RuntimeMessage> {
    let mut messages = projected
        .into_iter()
        .map(|item| item.message)
        .collect::<Vec<_>>();
    let count_before_limit = messages.len();
    query.apply_window_bounds(&mut messages);
    query.prepend_excluded_notice(&mut messages, count_before_limit);
    query.apply_injections(&mut messages);
    messages
}

/// The event types that project to a message (see [`message_from_event`]).
pub(crate) const MESSAGE_EVENT_TYPES: &[&str] = &[
    crate::events::INPUT_MESSAGE,
    crate::events::OUTPUT_MESSAGE_COMPLETED,
    crate::events::TOOL_COMPLETED,
];

fn event_projects_message(event: &Event) -> bool {
    matches!(
        &event.data,
        EventData::InputMessage(_)
            | EventData::OutputMessageCompleted(_)
            | EventData::ToolCompleted(_)
    )
}

#[async_trait]
impl MessageRetriever for EventHistory {
    async fn get(
        &self,
        session_id: SessionId,
        message_id: MessageId,
    ) -> CoreResult<Option<RuntimeMessage>> {
        // Callers ask for recent messages (a turn's input), so read from
        // the end: a long session's history is not replayed to find one.
        let found = |event: &Event| message_from_event(event).filter(|m| m.id == message_id);
        let events = read_tail_until(
            self.reader.as_ref(),
            session_id,
            MESSAGE_EVENT_TYPES,
            |events| events.iter().any(|event| found(event).is_some()),
        )
        .await
        .map_err(core_event_error)?;
        Ok(events.iter().rev().find_map(found))
    }

    async fn load(&self, session_id: SessionId) -> CoreResult<Vec<RuntimeMessage>> {
        Ok(self
            .project(session_id)
            .await
            .map_err(core_event_error)?
            .into_iter()
            .map(|item| item.message)
            .collect())
    }

    async fn load_filtered(&self, query: MessageQuery) -> CoreResult<Vec<RuntimeMessage>> {
        let projected = self.filtered(&query).await.map_err(core_event_error)?;
        Ok(finish_messages(projected, &query))
    }

    async fn load_filtered_history(&self, query: MessageQuery) -> CoreResult<MessageHistory> {
        // One projection serves both the messages and the source sequence;
        // with `after_sequence` it covers only the suffix.
        let mut projected = self
            .project_after(query.session_id, query.after_sequence)
            .await
            .map_err(core_event_error)?;
        if let Some(before) = query.before_sequence {
            projected.retain(|item| i64::from(item.sequence) < before);
        }
        let mut source_sequence = projected.last().map(|item| i64::from(item.sequence));
        if source_sequence.is_none() && query.after_sequence.is_some() {
            // No message after the boundary: the newest one is before it.
            source_sequence = self
                .project(query.session_id)
                .await
                .map_err(core_event_error)?
                .last()
                .map(|item| i64::from(item.sequence));
        }
        let sequences = projected
            .iter()
            .map(|item| (item.message.id, i64::from(item.sequence)))
            .collect();
        let messages = finish_messages(apply_filters(projected, &query), &query);
        Ok(MessageHistory {
            messages,
            source_sequence,
            sequences,
        })
    }

    async fn load_page(
        &self,
        session_id: SessionId,
        offset: usize,
        limit: usize,
    ) -> CoreResult<Vec<RuntimeMessage>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut cursor = None;
        let mut skipped = 0usize;
        let mut messages = Vec::with_capacity(limit.min(MAX_EVENT_HISTORY_PAGE_SIZE));
        loop {
            let requested = if skipped < offset {
                (offset - skipped).min(MAX_EVENT_HISTORY_PAGE_SIZE)
            } else {
                (limit - messages.len()).min(MAX_EVENT_HISTORY_PAGE_SIZE)
            };
            let mut request = EventHistoryReadRequest::new(
                session_id,
                EventHistoryReadLimit::new(requested).map_err(core_event_error)?,
            );
            if let Some(previous) = cursor {
                request = request.with_cursor(previous);
            }
            let page = self.read_page(request).await.map_err(core_event_error)?;
            if skipped < offset {
                skipped = skipped.saturating_add(page.messages.len());
            } else {
                messages.extend(page.messages);
            }
            cursor = page.next_cursor;
            if messages.len() >= limit || cursor.is_none() {
                messages.truncate(limit);
                return Ok(messages);
            }
        }
    }

    async fn count(&self, session_id: SessionId) -> CoreResult<usize> {
        Ok(self
            .project(session_id)
            .await
            .map_err(core_event_error)?
            .len())
    }
}

fn core_event_error(error: EventLogError) -> AgentLoopError {
    AgentLoopError::store(error.to_string())
}

fn message_from_event(event: &Event) -> Option<RuntimeMessage> {
    match &event.data {
        EventData::InputMessage(data) => Some(data.message.clone()),
        EventData::OutputMessageCompleted(OutputMessageCompletedData { message, .. }) => {
            Some(message.clone())
        }
        EventData::ToolCompleted(data) => {
            let mut message = tool_completed_to_message(data.clone());
            message.id = MessageId::from_uuid(event.id.uuid());
            message.created_at = event.ts;
            Some(message)
        }
        // `output.message.replaced` is live/persisted narration only. The later
        // completed envelope supplies the one canonical assistant message.
        _ => None,
    }
}

fn tool_completed_to_message(data: crate::events::ToolCompletedData) -> RuntimeMessage {
    // Media ride after the result in their original order: inline images,
    // and screenshots the host moved to its image store (`image_file`).
    let mut media = Vec::<ContentPart>::new();
    let result = data.result.map(|parts| {
        for part in &parts {
            match part {
                ContentPart::Image(image)
                    if image.base64.is_some() && image.media_type.is_some() =>
                {
                    media.push(part.clone());
                }
                ContentPart::ImageFile(_) => media.push(part.clone()),
                _ => {}
            }
        }
        let text_parts = parts
            .iter()
            .filter(|part| matches!(part, ContentPart::Text(_)))
            .collect::<Vec<_>>();
        if text_parts.len() == 1
            && let ContentPart::Text(text) = text_parts[0]
        {
            parse_structured_tool_result_text(&text.text)
        } else if text_parts.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::to_value(text_parts).unwrap_or_default()
        }
    });
    let mut message = if media.is_empty() {
        RuntimeMessage::tool_result(&data.tool_call_id, result, data.error)
    } else {
        let mut message = RuntimeMessage::tool_result(&data.tool_call_id, result, None);
        message.content.extend(media);
        message
    };
    let mut metadata = std::collections::HashMap::new();
    metadata.insert("tool_name".into(), serde_json::json!(data.tool_name));
    if let Some(value) = data.tool_call_fingerprint {
        metadata.insert("tool_call_fingerprint".into(), serde_json::json!(value));
    }
    if let Some(value) = data.tool_result_fingerprint {
        metadata.insert("tool_result_fingerprint".into(), serde_json::json!(value));
    }
    message.metadata = Some(metadata);
    message
}

fn parse_structured_tool_result_text(text: &str) -> serde_json::Value {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('{') && !trimmed.starts_with('[') {
        return serde_json::Value::String(text.to_string());
    }
    match serde_json::from_str(trimmed) {
        Ok(value @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) => value,
        _ => serde_json::Value::String(text.to_string()),
    }
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
