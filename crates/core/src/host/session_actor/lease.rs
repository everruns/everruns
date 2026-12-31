//! A held actor lease: renewal, the inbox cursor and the journal reads a
//! turn's inbox makes.
//!
//! Decisions:
//! - The cursor is the highest event sequence the holder examined for input.
//!   Every turn input up to it reached a turn (the fresh turn's own input, or
//!   steering handed to a reason). Renew and release commit it, so a holder
//!   that dies mid-turn leaves the next one a cursor that delivers only input
//!   the model never saw.
//! - A fresh turn's own input is not committed until the turn is in the log.
//!   The cursor moves over it at once (so the turn's inbox never hands it
//!   back as steering), but `turn.started` is a write-behind event stored at
//!   the first phase boundary, and setup before it reads the control plane
//!   (and can fail on it). A renew in that window used to commit the input,
//!   so a holder that failed or died before the turn started left the next
//!   one a consumed input and no open turn: the message was never answered.
//!   Renew and release commit below that input until the turn's events are
//!   stored ([`Lease::turn_stored`]).
//! - A turn input is an `input.message` without a turn id. Everything a turn
//!   or a resolution writes into the conversation carries the turn's id, so
//!   it is part of that turn's history, never input that starts or steers one.
//! - Lease loss is observed, never assumed away: a renew that finds another
//!   holder's fence, no successful renew for a whole TTL, or an event append
//!   the control plane refused for its fence flips `lost`, and the turn stops
//!   without writing anything more.
//! - Every event the turn appends carries the lease's holder and fence
//!   (`fence`), checked by the control plane in the insert's transaction, so
//!   a write still in flight when the lease was lost cannot land after
//!   another holder took the session.
//! - Progress after a death resets the poison guard. The guard counts
//!   leases since the last release, so three holder deaths inside one long
//!   turn sealed it even when every lease moved it on (the shard's chaos run:
//!   node kills, not the turn, cut it off three times). A lease after a death
//!   (`attempts > 1`) reports progress once, when a step it started is
//!   stored ([`Lease::step_stored`]): its second phase boundary, since the
//!   first only follows the resume's own repair of the cut-off call. A turn
//!   that kills its holder at the same step never gets there, so it is still
//!   sealed. Rejected: reporting progress on every lease (a write per turn
//!   for the rare case) and resetting on any append (a resume always appends
//!   its repair, so a poison turn would look alive).
//! - A lease lost to renewals that did not get through is not a holder
//!   death. A shard or control plane slow under load (the Mac mini's R9
//!   soak, 2026-11-25: 2,963 turns on 9 cores, renewals past the TTL) cost
//!   healthy turns three leases each, and the poison guard sealed them as
//!   "repeatedly failed without making progress". The holder is alive, so
//!   it says so once the turn has stopped
//!   ([`SessionActorStore::forgive_actor_lease`]) and the store takes the
//!   lease's attempt back. A holder that dies never does, so a turn that
//!   kills its holder is still sealed; the store bounds how often it
//!   forgives, so a turn that wedges its own holder is sealed too. A lease
//!   the watchdog stopped (`stalled`) or another holder took is not
//!   forgiven.
//! - A cancel targets the turn it was requested for: the control plane reports
//!   the inbox position it was requested at, and the lease raises `cancel`
//!   only for a turn whose input is at or before it. The cancel stays on the
//!   row until a release, and a holder that recorded it can die before
//!   releasing; a position needs nothing to run after `turn.cancelled` to stop
//!   it reaching the follow-up message's turn, where clearing it would.
//!   Any cancel requested while a turn runs targets it, since the turn's input
//!   is in the inbox by then.
//! - Stall watchdog. The renewer extends the lease whatever the turn does, so
//!   a holder stuck where nothing is written (setup before the turn is
//!   driven, or the flush and checkpoint after it) used to keep a session
//!   `active` with no events for days: the lease never expired, so neither
//!   resume nor the poison guard ever ran. Those phases are bounded by
//!   `stall_timeout`: the watchdog is armed while the holder is in one
//!   ([`Lease::arm_watchdog`]), and a renewer tick that finds it armed past
//!   the bound stops renewing and flips `lost` and `stalled` instead, so the
//!   lease expires and the next one resumes from the log (counting an attempt
//!   toward the poison guard). The driven turn is not bounded here: a long
//!   tool call or model stream is legitimate progress, with its own timeouts.

use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::rt::Instant;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
use tokio::sync::{Notify, watch};

use super::store::{ActorFence, ActorRelease, LeasedActor, SessionActorStore};
use crate::events::{Event, EventData};

/// The message id of `event` when it is input that starts or steers a turn.
pub(crate) fn turn_input(event: &Event) -> Option<MessageId> {
    match &event.data {
        EventData::InputMessage(data) if event.context.turn_id.is_none() => Some(data.message.id),
        _ => None,
    }
}

pub(crate) fn sequence(event: &Event) -> i64 {
    event.sequence.map_or(0, i64::from)
}

/// The input a fresh turn starts from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FreshInput {
    pub sequence: i64,
    pub message_id: MessageId,
}

pub(crate) struct Lease {
    store: Arc<dyn SessionActorStore>,
    holder: String,
    pub(crate) session_id: SessionId,
    fence: u64,
    ttl: Duration,
    page: u32,
    cursor: AtomicI64,
    /// The sequence of the fresh turn's input while its `turn.started` may
    /// not be stored yet; 0 when there is none. See the module notes.
    unstarted_input: AtomicI64,
    inbox_seq: AtomicI64,
    last_renewed: Mutex<Instant>,
    lost: Arc<watch::Sender<bool>>,
    /// Longest the watchdog may stay armed; see the module notes.
    stall_timeout: Duration,
    /// When the watchdog was armed; `None` while a turn is driven.
    watchdog: Mutex<Option<Instant>>,
    /// Raised (with `lost`) once the watchdog fired.
    stalled: watch::Sender<bool>,
    /// Raised once a pending cancel targets this lease's turn.
    cancel: watch::Sender<bool>,
    /// Lost because no renew got through within the TTL (module notes).
    timed_out: std::sync::atomic::AtomicBool,
    target: Mutex<CancelTarget>,
    /// The renewer is poked on every admission, so an in-turn inbox check
    /// may rely on its renewals (see [`Lease::refresh`]).
    pushed_inbox: bool,
    /// The lease follows a holder's death: it reports progress once (module
    /// notes).
    resumed: bool,
    /// Phase boundaries this lease stored.
    boundaries: std::sync::atomic::AtomicU32,
    /// Progress was reported, or need not be.
    progress_reported: std::sync::atomic::AtomicBool,
}

/// What decides whether a pending cancel ends this lease's turn.
#[derive(Debug, Default)]
struct CancelTarget {
    /// The inbox position of the latest reported cancel.
    pending: Option<i64>,
    /// The sequence of the running turn's input, once the turn is known; see
    /// [`Lease::open_turn_input`] for an open turn's.
    turn_input: Option<i64>,
}

impl Lease {
    pub(crate) fn new(
        store: Arc<dyn SessionActorStore>,
        holder: String,
        actor: &LeasedActor,
        ttl: Duration,
        page: u32,
    ) -> Self {
        Self {
            store,
            holder,
            session_id: actor.session_id,
            fence: actor.fence,
            ttl,
            page,
            cursor: AtomicI64::new(actor.consumed_seq),
            unstarted_input: AtomicI64::new(0),
            inbox_seq: AtomicI64::new(actor.inbox_seq),
            last_renewed: Mutex::new(Instant::now()),
            lost: Arc::new(watch::channel(false).0),
            stall_timeout: super::DEFAULT_ACTOR_STALL_TIMEOUT,
            // Armed from the start: setup writes nothing until the turn runs.
            watchdog: Mutex::new(Some(Instant::now())),
            stalled: watch::channel(false).0,
            cancel: watch::channel(false).0,
            timed_out: std::sync::atomic::AtomicBool::new(false),
            target: Mutex::new(CancelTarget {
                pending: actor.cancel_inbox_seq,
                turn_input: None,
            }),
            pushed_inbox: false,
            resumed: actor.attempts > 1,
            boundaries: std::sync::atomic::AtomicU32::new(0),
            progress_reported: std::sync::atomic::AtomicBool::new(actor.attempts <= 1),
        }
    }

    /// Bound the phases that write nothing by `timeout` (module notes).
    pub(crate) fn with_stall_timeout(mut self, timeout: Duration) -> Self {
        self.stall_timeout = timeout;
        self
    }

    /// The store pokes the renewer on every admission and cancellation.
    pub(crate) fn with_pushed_inbox(mut self, pushed: bool) -> Self {
        self.pushed_inbox = pushed;
        self
    }

    /// Renew to learn the inbox, unless the store pushes it and the renewer
    /// renewed within a renew period.
    ///
    /// Decision (data plane v2 step 1): each skipped renew is an authority
    /// write a chat turn no longer waits on. An admission the poke has not
    /// yet carried to the renewer is not lost: it stays past the cursor, the
    /// release reports the session still runnable, and it runs next.
    pub(crate) async fn refresh(&self) -> Result<()> {
        if self.pushed_inbox && self.since_renewed() < self.ttl / 3 {
            return Ok(());
        }
        self.renew().await
    }

    /// A held tool wait polls often; bound legacy authority reads to once per second.
    /// Push-fed actors still observe admitted input from the renewer immediately.
    pub(crate) async fn refresh_pending_input(&self) -> Result<()> {
        if self.since_renewed() < Duration::from_secs(1) {
            return Ok(());
        }
        self.refresh().await
    }

    /// The holder entered a phase that writes nothing: start the bound.
    pub(crate) fn arm_watchdog(&self) {
        *self
            .watchdog
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Instant::now());
    }

    /// The turn is about to be driven: lift the bound. `false` when the
    /// watchdog already fired, so the turn must not start.
    pub(crate) fn disarm_watchdog(&self) -> bool {
        let mut watchdog = self
            .watchdog
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.is_stalled() {
            return false;
        }
        *watchdog = None;
        true
    }

    /// Fire the watchdog when it has been armed for `stall_timeout`: the
    /// lease is lost and `stalled` is raised. `true` once it fired.
    pub(crate) fn check_watchdog(&self) -> bool {
        let watchdog = self
            .watchdog
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if watchdog.is_some_and(|armed| armed.elapsed() >= self.stall_timeout) {
            self.stalled.send_replace(true);
            self.lost.send_replace(true);
        }
        self.is_stalled()
    }

    /// Raised once the watchdog fired.
    pub(crate) fn stalled(&self) -> watch::Receiver<bool> {
        self.stalled.subscribe()
    }

    pub(crate) fn is_stalled(&self) -> bool {
        *self.stalled.borrow()
    }

    fn update_target(&self, update: impl FnOnce(&mut CancelTarget)) {
        let mut target = self
            .target
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        update(&mut target);
        if let (Some(position), Some(input)) = (target.pending, target.turn_input)
            && input <= position
        {
            self.cancel.send_replace(true);
        }
    }

    /// The lease runs the turn started from the input at `input_seq`: a
    /// pending cancel at or past it ends the turn.
    pub(crate) fn begin_turn(&self, input_seq: i64) {
        self.update_target(|target| target.turn_input = Some(input_seq));
    }

    /// The inbox position of the latest reported cancel, if any.
    pub(crate) fn pending_cancel(&self) -> Option<i64> {
        self.target
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pending
    }

    /// The input a recorded cancel consumes: input up to the position the
    /// authority reported. Later input starts its own turn. The server reports
    /// the inbox head at the request (a withdraw of everything pending);
    /// Framework authorities report the targeted admission's own sequence, so
    /// a message admitted behind the cancelled turn still runs (EVE-1344).
    /// The turn inbox also stops taking steering once a cancel is reported.
    /// Limit: a message the turn took as steering before the holder learned
    /// of the cancel (the cancel landed between two renews) is part of the
    /// cancelled turn, and its admission resolves with that turn's outcome.
    pub(crate) fn cancelled_inbox(&self) -> i64 {
        let inbox = self.inbox_seq();
        self.pending_cancel()
            .map_or(inbox, |position| position.min(inbox))
    }

    pub(crate) fn tool_batch_steering(
        &self,
        turn: TurnId,
    ) -> Arc<dyn crate::engine::tool_steering::ToolBatchSteering> {
        Arc::new(JournalSteering {
            store: self.store.clone(),
            session: self.session_id,
            turn,
            progress: Mutex::new((self.cursor(), false)),
        })
    }

    pub(crate) fn cursor(&self) -> i64 {
        self.cursor.load(Ordering::SeqCst)
    }

    pub(crate) fn advance(&self, sequence: i64) {
        self.cursor.fetch_max(sequence, Ordering::SeqCst);
    }

    /// A fresh turn starts from the input at `sequence`: move the cursor over
    /// it, but commit below it until [`Lease::turn_stored`].
    pub(crate) fn start_fresh(&self, sequence: i64) {
        self.unstarted_input.store(sequence, Ordering::SeqCst);
        self.advance(sequence);
    }

    /// The turn's queued events (its `turn.started` among them) are stored:
    /// its input may be committed.
    pub(crate) fn turn_stored(&self) {
        self.unstarted_input.store(0, Ordering::SeqCst);
    }

    /// A phase boundary's events are stored. On a lease after a death, the
    /// second one is progress: report it once so the poison guard counts
    /// from this lease again (module notes). A failed report only leaves
    /// the count as it was.
    pub(crate) async fn step_stored(&self) {
        let boundaries = self.boundaries.fetch_add(1, Ordering::SeqCst) + 1;
        if !self.resumed || boundaries < 2 || self.progress_reported.swap(true, Ordering::SeqCst) {
            return;
        }
        match self
            .store
            .record_actor_progress(self.session_id, &self.holder, self.fence)
            .await
        {
            Ok(true) => {}
            Ok(false) => {
                self.lost.send_replace(true);
            }
            Err(error) => {
                tracing::warn!(session_id = %self.session_id, error = %error.with_causes(), "Recording a resumed turn's progress failed");
            }
        }
    }

    /// Run the lease's turn again from the log (a retry after a
    /// control-plane failure, see `turn.rs`): the cursor goes back to what
    /// renew and release commit, as the next holder's would, so a fresh
    /// turn's input that never reached the log is found again.
    pub(crate) fn rewind(&self) {
        let committed = self.committed_cursor();
        self.unstarted_input.store(0, Ordering::SeqCst);
        self.cursor.store(committed, Ordering::SeqCst);
    }

    /// The cursor renew and release commit.
    pub(crate) fn committed_cursor(&self) -> i64 {
        let cursor = self.cursor();
        match self.unstarted_input.load(Ordering::SeqCst) {
            0 => cursor,
            input => cursor.min(input - 1),
        }
    }

    pub(crate) fn inbox_seq(&self) -> i64 {
        self.inbox_seq.load(Ordering::SeqCst)
    }

    /// Input arrived past the cursor (or the inbox moved for a resolution).
    pub(crate) fn has_pending(&self) -> bool {
        self.inbox_seq() > self.cursor()
    }

    /// The fence this lease's event appends carry; a refused append flips
    /// the lease lost.
    pub(crate) fn fence(&self) -> ActorFence {
        ActorFence::new(self.session_id, self.holder.clone(), self.fence)
            .with_lost_signal(self.lost.clone())
    }

    pub(crate) fn lost(&self) -> watch::Receiver<bool> {
        self.lost.subscribe()
    }

    pub(crate) fn is_lost(&self) -> bool {
        *self.lost.borrow()
    }

    pub(crate) fn cancel(&self) -> watch::Receiver<bool> {
        self.cancel.subscribe()
    }

    pub(crate) fn cancel_requested(&self) -> bool {
        *self.cancel.borrow()
    }

    /// Extend the lease and commit the cursor. A lost lease flips `lost`, as
    /// does a deleted session (`SessionNotFound`, EVE-1235); a store error
    /// does too once no renew succeeded for a whole TTL.
    pub(crate) async fn renew(&self) -> Result<()> {
        let started = Instant::now();
        let renewal = everruns_contracts::rt::timeout(
            self.ttl.saturating_sub(self.since_renewed()),
            self.store.renew_actor_lease(
                self.session_id,
                &self.holder,
                self.fence,
                self.ttl,
                self.committed_cursor(),
            ),
        )
        .await;
        let renewal = match renewal {
            Ok(result) => result,
            Err(_) => {
                self.timed_out.store(true, Ordering::SeqCst);
                self.lost.send_replace(true);
                return Err(super::store::actor_lease_lost(
                    self.session_id,
                    "lease renewal timed out",
                ));
            }
        };
        match renewal {
            Ok(Some(renewal)) => {
                *self
                    .last_renewed
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = started;
                self.inbox_seq
                    .fetch_max(renewal.inbox_seq, Ordering::SeqCst);
                if let Some(position) = renewal.cancel_inbox_seq {
                    self.update_target(|target| target.pending = Some(position));
                }
                Ok(())
            }
            Ok(None) => {
                self.lost.send_replace(true);
                Ok(())
            }
            Err(error @ AgentLoopError::SessionNotFound(_)) => {
                self.lost.send_replace(true);
                Err(error)
            }
            Err(error) => {
                if self.since_renewed() >= self.ttl {
                    self.timed_out.store(true, Ordering::SeqCst);
                    self.lost.send_replace(true);
                }
                Err(error)
            }
        }
    }

    /// The lease was lost only because renewals did not get through: tell
    /// the store this holder is alive (module notes). Best effort, bounded
    /// by a TTL; a store that cannot keeps counting the lease.
    pub(crate) async fn forgive_if_timed_out(&self) {
        if !self.timed_out.load(Ordering::SeqCst) || self.check_watchdog() {
            return;
        }
        let forgiven = everruns_contracts::rt::timeout(
            self.ttl,
            self.store
                .forgive_actor_lease(self.session_id, &self.holder, self.fence),
        )
        .await;
        match forgiven {
            Ok(Ok(forgiven)) => {
                tracing::info!(session_id = %self.session_id, forgiven, "Lease lost to slow renewals; the holder is alive");
            }
            Ok(Err(error)) => {
                tracing::warn!(session_id = %self.session_id, error = %error.with_causes(), "Reporting a lease lost to slow renewals failed");
            }
            Err(_) => {
                tracing::warn!(session_id = %self.session_id, "Reporting a lease lost to slow renewals timed out");
            }
        }
    }

    /// Time since the last successful renew (or the lease was taken).
    pub(crate) fn since_renewed(&self) -> Duration {
        self.last_renewed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .elapsed()
    }

    /// Give the actor back with the cursor as consumed input.
    pub(crate) async fn release(&self) -> Result<ActorRelease> {
        self.store
            .release_actor(
                self.session_id,
                &self.holder,
                self.fence,
                self.committed_cursor(),
            )
            .await
    }

    /// Hand the lease back mid-turn, leaving the actor runnable (see
    /// `SessionActorStore::hand_off_actor`).
    pub(crate) async fn hand_off(&self) -> Result<Option<ActorRelease>> {
        self.store
            .hand_off_actor(
                self.session_id,
                &self.holder,
                self.fence,
                self.committed_cursor(),
            )
            .await
    }

    /// The first event of the tail (the latest `turn.started`, when a turn is
    /// open): enough to name the turn without reading the rest of it.
    pub(crate) fn read_tail_head(
        &self,
    ) -> impl std::future::Future<Output = Result<super::store::ActorJournal>> + '_ {
        self.store.read_actor_journal(self.session_id, None, 1)
    }

    /// The log's tail from the session's latest `turn.started`: what a fold
    /// of its open turn needs.
    pub(crate) async fn read_tail(&self) -> Result<Vec<Event>> {
        let mut events = Vec::new();
        let mut after = None;
        loop {
            let journal = self
                .store
                .read_actor_journal(self.session_id, after, self.page)
                .await?;
            let more = journal.has_more && !journal.events.is_empty();
            after = journal.events.last().and_then(|event| event.sequence);
            events.extend(journal.events);
            if !more {
                return Ok(events);
            }
        }
    }

    /// Scan the log past the cursor, advancing it over every event read.
    /// Collects turn inputs, or, with `stop_at_input`, stops in front of the
    /// first one without consuming it.
    async fn scan(&self, stop_at_input: bool) -> Result<Vec<MessageId>> {
        let mut inputs = Vec::new();
        while self.has_pending() {
            let after = i32::try_from(self.cursor()).unwrap_or(i32::MAX);
            let journal = self
                .store
                .read_actor_journal(self.session_id, Some(after), self.page)
                .await?;
            if journal.events.is_empty() {
                // Nothing past the cursor: the inbox points at the log's head.
                self.advance(self.inbox_seq());
                break;
            }
            for event in &journal.events {
                if let Some(message_id) = turn_input(event) {
                    if stop_at_input {
                        return Ok(inputs);
                    }
                    inputs.push(message_id);
                }
                self.advance(sequence(event));
            }
            if !journal.has_more {
                break;
            }
        }
        Ok(inputs)
    }

    /// Every turn input past the cursor: steering for the running turn.
    pub(crate) async fn take_inputs(&self) -> Result<Vec<MessageId>> {
        self.scan(false).await
    }

    /// Turn inputs past the cursor and before `started_at`, where the open
    /// turn of `own` started, that came after `own`. Leaves the cursor: the
    /// caller moves it once the host knows they joined the turn.
    pub(crate) async fn inputs_before(
        &self,
        started_at: i64,
        own: MessageId,
    ) -> Result<Vec<MessageId>> {
        let mut inputs = Vec::new();
        let mut after = self.cursor();
        while after + 1 < started_at {
            let journal = self
                .store
                .read_actor_journal(
                    self.session_id,
                    Some(i32::try_from(after).unwrap_or(i32::MAX)),
                    self.page,
                )
                .await?;
            for event in &journal.events {
                if sequence(event) >= started_at {
                    return Ok(inputs);
                }
                match turn_input(event) {
                    // Input before the turn's own was never marked for it.
                    Some(message_id) if message_id == own => inputs.clear(),
                    Some(message_id) => inputs.push(message_id),
                    None => {}
                }
            }
            match journal.events.last() {
                Some(last) if journal.has_more => after = sequence(last),
                _ => break,
            }
        }
        Ok(inputs)
    }

    /// Move the cursor over events that are no turn's input (a resolution's
    /// writes, the turn's own events), stopping in front of the next input,
    /// so a release leaves the actor runnable only for real input.
    pub(crate) async fn skip_to_next_input(&self) -> Result<()> {
        self.scan(true).await.map(drop)
    }

    /// The sequence of the open turn's input (`input_message_id`, the turn
    /// started at `started_at`) as far as the pending cancel needs it: 0, which
    /// any cancel targets, unless the input came after the cancel. The tail
    /// starts at `turn.started`, so the input is looked for only when the turn
    /// started after the cancel's position, between the two.
    pub(crate) async fn open_turn_input(
        &self,
        input_message_id: MessageId,
        started_at: Option<i64>,
    ) -> Result<i64> {
        let (Some(position), Some(started_at)) = (self.pending_cancel(), started_at) else {
            return Ok(0);
        };
        if started_at <= position {
            return Ok(0);
        }
        let mut after = i32::try_from(position).unwrap_or(i32::MAX);
        loop {
            let journal = self
                .store
                .read_actor_journal(self.session_id, Some(after), self.page)
                .await?;
            for event in &journal.events {
                if sequence(event) >= started_at {
                    return Ok(0);
                }
                if turn_input(event) == Some(input_message_id) {
                    return Ok(sequence(event));
                }
            }
            match journal.events.last().and_then(|event| event.sequence) {
                Some(last) if journal.has_more => after = last,
                _ => return Ok(0),
            }
        }
    }

    /// The input a fresh turn starts from: the first turn input at or after
    /// `next_input_seq` when that is past the cursor (inputs before it were
    /// never marked, like a channel's history backfill), else the first turn
    /// input past the cursor. `None` when there is none.
    pub(crate) async fn fresh_input(&self, next_input_seq: i64) -> Result<Option<FreshInput>> {
        let consumed = self.cursor();
        let start_from = if next_input_seq > consumed {
            next_input_seq
        } else {
            consumed + 1
        };
        let mut first_after = None;
        let mut after = i32::try_from(consumed).unwrap_or(i32::MAX);
        loop {
            let journal = self
                .store
                .read_actor_journal(self.session_id, Some(after), self.page)
                .await?;
            for event in &journal.events {
                if let Some(message_id) = turn_input(event) {
                    let input = FreshInput {
                        sequence: sequence(event),
                        message_id,
                    };
                    if input.sequence >= start_from {
                        return Ok(Some(input));
                    }
                    first_after.get_or_insert(input);
                }
            }
            match journal.events.last().and_then(|event| event.sequence) {
                Some(last) if journal.has_more => after = last,
                _ => return Ok(first_after),
            }
        }
    }
}

/// Renew `lease` every third of its TTL, or at once when `poke` fires (a
/// cancel landed), until it is lost, its stall watchdog fires, or this task
/// is aborted.
///
/// Decision: the periodic renewals land on multiples of the period counted
/// from `epoch`, the holder's clock, not from when each lease was taken. A
/// holder's running turns then renew together and share one batched store
/// call (`renewals`). The first renewal comes at most a period after the
/// lease was taken, as before, and sometimes sooner.
///
/// Decision: after a failed renew the next one comes after a tenth of the TTL,
/// not a third. The lease is lost once no renew succeeds for a whole TTL (the
/// control plane hands the session on then, so the turn must stop by then);
/// retrying sooner lets a short control-plane blip end inside that window
/// instead of costing the turn and the model call it was waiting on.
pub(crate) async fn renew_loop(lease: Arc<Lease>, poke: Arc<Notify>, epoch: Instant) {
    let period = lease.ttl / 3;
    let retry = lease.ttl / 10;
    let mut failing = false;
    // Decision: the first renewal comes at once, not a period after the lease
    // was constructed. The control plane's expiry counts from the moment it
    // granted the lease, which on the Engine lane is the worker's batch lease,
    // a handshake before this driver builds its lease and starts the renewer.
    // Anchoring the client's deadline at construction then puts it a whole
    // handshake past the control plane's expiry, and a turn whose renewals
    // stop in between runs on past it (chaos harness: a 4.8 s offer-claim gap
    // let a worker keep going 3.1 s beside the next holder). A renewal before
    // the turn writes re-anchors the control plane at or after this client's
    // deadline (`renew` records `started` before the call), so the two agree
    // from the first moment the turn could append.
    let mut first = true;
    loop {
        // Decision: while renews fail, the last retry lands on the TTL itself
        // (where `renew`'s bound is zero and flips `lost`), not up to a retry
        // period past it. The control plane's expiry is at least that late
        // (its `now()` is read after `started`), so the turn stops before the
        // next holder can start (chaos harness: a worker cut off from a killed
        // server kept running 0.9 s past expiry, 0.5 s beside the next holder).
        let wait = if first {
            Duration::ZERO
        } else if failing {
            retry.min(lease.ttl.saturating_sub(lease.since_renewed()))
        } else {
            until_next_tick(epoch, period)
        };
        first = false;
        tokio::select! {
            _ = everruns_contracts::rt::sleep(wait) => {}
            _ = poke.notified() => {}
        }
        if lease.check_watchdog() {
            tracing::warn!(
                session_id = %lease.session_id,
                stall_timeout_ms = lease.stall_timeout.as_millis() as u64,
                "Actor made no progress before or after its turn; letting the lease expire"
            );
            return;
        }
        let since_renewed = lease.since_renewed();
        match lease.renew().await {
            Ok(()) => {
                if failing {
                    tracing::info!(
                        session_id = %lease.session_id,
                        since_renewed_ms = since_renewed.as_millis() as u64,
                        "Actor lease renewed after failed renews"
                    );
                }
                failing = false;
            }
            Err(AgentLoopError::SessionNotFound(_)) => {
                tracing::info!(session_id = %lease.session_id, "Session deleted, stopping turn");
                return;
            }
            Err(error) => {
                tracing::warn!(
                    session_id = %lease.session_id,
                    since_renewed_ms = since_renewed.as_millis() as u64,
                    error = %error.with_causes(),
                    "Actor lease renew failed"
                );
                failing = true;
            }
        }
        if lease.is_lost() {
            tracing::warn!(session_id = %lease.session_id, "Actor lease lost; stopping the turn");
            lease.forgive_if_timed_out().await;
            return;
        }
    }
}

/// Time from now to the next multiple of `period` after `epoch`.
pub(super) fn until_next_tick(epoch: Instant, period: Duration) -> Duration {
    let period_nanos = period.as_nanos().max(1);
    let elapsed = Instant::now().saturating_duration_since(epoch).as_nanos();
    let into = elapsed % period_nanos;
    Duration::from_nanos(u64::try_from(period_nanos - into).unwrap_or(u64::MAX))
}

// The probe tracks only sequences it actually examined. It never advances the
// consumed cursor, which still delivers the redirect with the next reason.
// Concurrent calls may read the same snapshot without serializing network I/O.
struct JournalSteering {
    store: Arc<dyn SessionActorStore>,
    session: SessionId,
    turn: TurnId,
    progress: Mutex<(i64, bool)>,
}

#[async_trait::async_trait]
impl crate::engine::tool_steering::ToolBatchSteering for JournalSteering {
    async fn redirected(&self, turn_id: TurnId) -> Result<bool> {
        if turn_id != self.turn {
            return Ok(false);
        }
        let (cursor, redirected) = *self.progress.lock().unwrap_or_else(|p| p.into_inner());
        if redirected {
            return Ok(true);
        }
        let mut after = i32::try_from(cursor)
            .map_err(|_| AgentLoopError::store("input cursor out of range"))?;
        let mut first_head = None;
        loop {
            let page = self
                .store
                .read_admission_journal(self.session, Some(after), 256)
                .await?;
            if first_head.is_none() {
                first_head = page.head_sequence;
            }
            let mut saw_redirect = false;
            let mut scanned = after;
            for event in &page.events {
                if event.context.turn_id.is_none()
                    && let EventData::InputMessage(input) = &event.data
                    && crate::engine::tool_steering::targets(
                        input.message.metadata.as_ref(),
                        turn_id,
                    )
                {
                    saw_redirect = true;
                }
                if let Some(seq) = event.sequence {
                    scanned = scanned.max(seq);
                }
            }
            let redirected = {
                let mut progress = self.progress.lock().unwrap_or_else(|p| p.into_inner());
                progress.0 = progress.0.max(i64::from(scanned));
                progress.1 |= saw_redirect;
                progress.1
            };
            if redirected || !page.has_more || first_head.is_some_and(|head| scanned >= head) {
                return Ok(redirected);
            }
            if scanned == after {
                return Err(AgentLoopError::store(
                    "admission journal pagination made no progress",
                ));
            }
            after = scanned;
        }
    }
}
