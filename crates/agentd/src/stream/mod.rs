//! Live streaming (design.md "Live streaming"): one stream node per session.
//!
//! Decisions:
//! - The stream node of a session is chosen by rendezvous hashing of the
//!   session id over the shard's committed membership view: the Raft
//!   configuration, and its log index as the view's generation. The edge
//!   and the executors compute it themselves from a cached view (no
//!   lookup), and send the generation they hashed with; a node that sees
//!   another generation, or that is not the owner, answers 409 with its
//!   own view instead of serving.
//! - Liveness: the owner is the first node in rank order that is up. A
//!   caller that cannot reach the first tries the next; a node accepts
//!   when every node ranked above it is down in its own liveness view.
//!   Both sides converge on the same node without a lookup.
//! - Deltas go straight from the executor to the owner and never touch
//!   Raft or disk. The owner drops them when nobody watches the session,
//!   when they come from an older epoch (`fence`), when their `seq` is not
//!   past the last one taken, and, per stream, once the committed event
//!   that ends their attempt has been sent (the stream task tracks that, in
//!   commit order, so a late delta never follows its own completion).
//! - Committed events come from the owner's own replica as it applies
//!   them. A cursor the replica hasn't applied yet waits for it; a cursor
//!   never moves backwards.
//! - A move ends the stream with a `moved` event; the client reconnects
//!   and the edge re-resolves. Connections cycle every five minutes with
//!   `disconnecting`, as the control plane's SSE does.

pub(crate) mod event_buffer;
pub mod event_custody;
pub mod event_pages;
pub(crate) mod event_previews;
pub(crate) mod feed_hold;
pub(crate) mod feed_replay_api;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::convert::Infallible;
use std::sync::{Arc, LazyLock, Weak};
use std::time::Duration;

use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use everruns_contracts::typed_id::SessionId;
use everruns_core::events::Event;
use futures::Stream;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Digest;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;

use crate::api::Lookup;
use crate::node::{Node, now_ms};
use crate::state::{Change, ShardId};
use crate::types::NodeId;

/// How long a stream stays open before it cycles.
pub const CYCLE: Duration = Duration::from_secs(300);
/// How long a stream waits for its replica to reach a client's cursor.
const CURSOR_WAIT: Duration = Duration::from_secs(10);
/// Deltas a watcher may fall behind before it skips them.
const WATCHER_DELTAS: usize = 1024;
/// How long a stream node waits to apply a newer owner's claim before it
/// drops that owner's live deltas: a follower learns of a new epoch a
/// replication round after the executor starts publishing under it.
const EPOCH_LAG: Duration = Duration::from_millis(500);
/// Bound the number of watcher tasks and their buffered SSE frames per process.
const MAX_STREAMS: usize = 1024;
const DENSE_STREAMS: usize = 4096;

struct StreamBudget {
    limit: usize,
    permits: Arc<Semaphore>,
}

impl StreamBudget {
    fn for_profile(profile: Option<&str>) -> Self {
        let limit = match profile {
            Some("dense") => DENSE_STREAMS,
            _ => MAX_STREAMS,
        };
        Self {
            limit,
            permits: Arc::new(Semaphore::new(limit)),
        }
    }

    // Keep the aggregate watcher ring and frame slot counts fixed. Both
    // divisors are powers of two because broadcast rounds capacity up.
    fn slots(&self, standard: usize) -> usize {
        standard * MAX_STREAMS / self.limit
    }
}

static STREAMS: LazyLock<StreamBudget> = LazyLock::new(|| {
    StreamBudget::for_profile(std::env::var("AGENTD_STREAM_PROFILE").ok().as_deref())
});

pub(crate) fn watcher_counts() -> (usize, usize) {
    (
        STREAMS.limit,
        STREAMS.limit - STREAMS.permits.available_permits(),
    )
}

pub(crate) fn relay_slots() -> usize {
    STREAMS.slots(64)
}

/// A shard's committed membership, as the stream hash reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    /// The log index of the membership: changes when membership changes.
    pub generation: u64,
    pub members: BTreeMap<NodeId, String>,
}

impl View {
    /// Members in the session's rendezvous order, the owner first.
    pub fn rank(&self, session: SessionId) -> Vec<(NodeId, String)> {
        let mut ranked: Vec<(u64, NodeId, String)> = self
            .members
            .iter()
            .map(|(node, addr)| (score(session, *node), *node, addr.clone()))
            .collect();
        // Highest score first; the node id breaks a tie the same way
        // everywhere.
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        ranked
            .into_iter()
            .map(|(_, node, addr)| (node, addr))
            .collect()
    }
}

fn score(session: SessionId, node: NodeId) -> u64 {
    let mut hash = sha2::Sha256::new();
    hash.update(session.uuid().as_bytes());
    hash.update(node.to_le_bytes());
    let digest = hash.finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(first)
}

/// What a node that won't serve says: hash again with this view.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Redirect {
    pub view: View,
    /// The node this one takes for the owner.
    pub owner: String,
}

/// One delta on the wire: its stream (the attempt it belongs to within
/// the turn), its order within the epoch, and the event.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveItem {
    pub stream: String,
    pub seq: u64,
    pub event: Event,
}

/// `POST /shard/exec/live`: an epoch's deltas for the session's owner.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveBatch {
    pub session: SessionId,
    pub fence: u64,
    /// The view generation the sender hashed with; 0 when it has none.
    #[serde(default)]
    pub view: u64,
    pub deltas: Vec<LiveItem>,
}

/// A delta as watchers get it.
#[derive(Debug, Clone)]
pub struct Live {
    pub stream: String,
    pub event: Arc<Event>,
}

/// The deltas of the sessions this node streams.
#[derive(Default)]
pub struct LiveHub {
    sessions: Arc<Mutex<HashMap<SessionId, Slot>>>,
}

struct Slot {
    tx: broadcast::Sender<Live>,
    fence: u64,
    /// The last delta taken in `fence`; none yet. The Engine numbers an
    /// epoch's deltas from 0, so "none" must not read as 0.
    seq: Option<u64>,
}

/// A stream owns its subscription and releases its unused ring on exit, even
/// when no future subscription or delta arrives to sweep the hub.
pub struct LiveSubscription {
    receiver: Option<broadcast::Receiver<Live>>,
    channel: broadcast::Sender<Live>,
    sessions: Weak<Mutex<HashMap<SessionId, Slot>>>,
    session: SessionId,
}

impl LiveSubscription {
    pub async fn recv(&mut self) -> Result<Live, broadcast::error::RecvError> {
        match self.receiver.as_mut() {
            Some(receiver) => receiver.recv().await,
            None => Err(broadcast::error::RecvError::Closed),
        }
    }

    pub fn try_recv(&mut self) -> Result<Live, broadcast::error::TryRecvError> {
        match self.receiver.as_mut() {
            Some(receiver) => receiver.try_recv(),
            None => Err(broadcast::error::TryRecvError::Closed),
        }
    }
}

// THREAT[TM-DOS-063]: ended streams release channel backing without later traffic.
impl Drop for LiveSubscription {
    fn drop(&mut self) {
        // Receiver::drop releases unread payloads. The hub's Sender would
        // otherwise keep the fixed ring allocation after that cleanup.
        drop(self.receiver.take());
        let Some(sessions) = self.sessions.upgrade() else {
            return;
        };
        let mut sessions = sessions.lock();
        // Another stream may subscribe between the receiver drop and this
        // lock, or replace an unused channel. Never remove its live generation.
        if sessions.get(&self.session).is_some_and(|slot| {
            slot.tx.same_channel(&self.channel) && slot.tx.receiver_count() == 0
        }) {
            sessions.remove(&self.session);
        }
    }
}

impl LiveHub {
    pub fn subscribe(&self, session: SessionId) -> LiveSubscription {
        let mut sessions = self.sessions.lock();
        let slot = sessions.entry(session).or_insert_with(|| Slot {
            tx: broadcast::channel(STREAMS.slots(WATCHER_DELTAS)).0,
            fence: 0,
            seq: None,
        });
        LiveSubscription {
            receiver: Some(slot.tx.subscribe()),
            channel: slot.tx.clone(),
            sessions: Arc::downgrade(&self.sessions),
            session,
        }
    }

    /// Hand `deltas` of epoch `fence` to the session's watchers; how many
    /// were taken. None when nobody watches.
    pub fn publish(&self, session: SessionId, fence: u64, deltas: Vec<LiveItem>) -> usize {
        let mut sessions = self.sessions.lock();
        let Some(slot) = sessions.get_mut(&session) else {
            return 0;
        };
        if slot.tx.receiver_count() == 0 {
            sessions.remove(&session);
            return 0;
        }
        if fence < slot.fence {
            return 0;
        }
        if fence > slot.fence {
            slot.fence = fence;
            slot.seq = None;
        }
        let mut taken = 0;
        for item in deltas {
            if slot.seq.is_some_and(|last| item.seq <= last) {
                continue;
            }
            slot.seq = Some(item.seq);
            taken += 1;
            let _ = slot.tx.send(Live {
                stream: item.stream,
                event: Arc::new(item.event),
            });
        }
        taken
    }

    /// Sessions with a watcher here.
    pub fn watched(&self) -> usize {
        self.sessions
            .lock()
            .values()
            .filter(|slot| slot.tx.receiver_count() > 0)
            .count()
    }
}

/// The stream an event belongs to (`everruns::hosting::LiveAttempt`'s
/// `stream`, the same rule the Engine's delta tee applies).
pub fn stream_of(event: &Event) -> Option<String> {
    use everruns_core::events::EventData;
    match &event.data {
        EventData::OutputMessageDelta(data) => Some(data.message_id.to_string()),
        EventData::OutputMessageCompleted(data) => Some(data.message.id.to_string()),
        EventData::ToolOutputDelta(data) => Some(data.tool_call_id.clone()),
        EventData::ToolCompleted(data) => Some(data.tool_call_id.clone()),
        _ => event.context.exec_id.map(|exec| exec.to_string()),
    }
}

/// A committed event that ends the attempt it belongs to.
fn ends_stream(event: &Event) -> bool {
    use everruns_core::events::EventData;
    matches!(
        event.data,
        EventData::OutputMessageCompleted(_)
            | EventData::ToolCompleted(_)
            | EventData::ReasonCompleted(_)
    )
}

fn ends_turn(event: &Event) -> bool {
    use everruns_core::events::EventData;
    matches!(
        event.data,
        EventData::TurnCompleted(_)
            | EventData::TurnFailed(_)
            | EventData::TurnCancelled(_)
            | EventData::TurnSealed(_)
    )
}

impl Node {
    /// This shard's view, as Raft last committed it.
    pub fn stream_view(&self) -> View {
        let metrics = self.raft.metrics().borrow().clone();
        let generation = metrics
            .membership_config
            .log_id()
            .as_ref()
            .map_or(0, |id| id.index);
        let members: BTreeMap<NodeId, String> = metrics
            .membership_config
            .membership()
            .voter_ids()
            .filter_map(|id| {
                metrics
                    .membership_config
                    .nodes()
                    .find(|(n, _)| **n == id)
                    .map(|(n, node)| (*n, node.addr.clone()))
            })
            .collect();
        View {
            generation,
            members: if members.is_empty() {
                self.cfg.members.clone()
            } else {
                members
            },
        }
    }

    /// The session's stream node as this node sees it: the first member in
    /// rank order that is up.
    pub fn stream_owner(&self, session: SessionId) -> (NodeId, String) {
        let view = self.stream_view();
        let alive = self.alive_members();
        let ranked = view.rank(session);
        ranked
            .iter()
            .find(|(node, _)| alive.contains(node))
            .or(ranked.first())
            .cloned()
            .unwrap_or((self.cfg.node_id, String::new()))
    }

    /// Refuse (with the view to hash again with) unless this node streams
    /// `session` in view `generation`.
    pub fn check_stream_owner(
        &self,
        session: SessionId,
        generation: Option<u64>,
    ) -> Result<(), Redirect> {
        let view = self.stream_view();
        let (owner, addr) = self.stream_owner(session);
        let same_view = generation.is_none_or(|g| g == view.generation);
        if same_view && owner == self.cfg.node_id {
            Ok(())
        } else {
            Err(Redirect { view, owner: addr })
        }
    }

    /// Whether `fence` is the session's current epoch here.
    pub fn epoch_current(&self, session: SessionId, fence: u64) -> bool {
        self.shared
            .state
            .read()
            .sessions
            .get(&session)
            .is_some_and(|s| s.authority.current(fence, now_ms()))
    }

    /// [`epoch_current`](Self::epoch_current), waiting up to [`EPOCH_LAG`]
    /// when this replica has not applied the claim that made `fence` yet.
    /// Decision: a claim commits on a quorum, so the stream node can be the
    /// one member that has not applied it when the epoch's first deltas
    /// arrive; dropping them would lose the start of the answer. A fence
    /// older than the newest one known is stale at once.
    pub async fn epoch_current_soon(&self, session: SessionId, fence: u64) -> bool {
        let deadline = tokio::time::Instant::now() + EPOCH_LAG;
        let mut applied = self.shared.applied.subscribe();
        loop {
            let (current, behind) = {
                let state = self.shared.state.read();
                match state.sessions.get(&session) {
                    Some(s) => (
                        s.authority.current(fence, now_ms()),
                        s.authority.fence < fence,
                    ),
                    None => (false, true),
                }
            };
            if current || !behind {
                return current;
            }
            match tokio::time::timeout_at(deadline, applied.changed()).await {
                Ok(Ok(())) => {}
                _ => return false,
            }
        }
    }

    /// Take an epoch's deltas for the session's watchers, if the epoch is
    /// still the session's current one.
    pub async fn publish_live(
        &self,
        session: SessionId,
        fence: u64,
        deltas: Vec<LiveItem>,
    ) -> bool {
        let current = self.epoch_current_soon(session, fence).await;
        if current {
            self.live.publish(session, fence, deltas);
        }
        current
    }
}

fn redirect(redirect: Redirect) -> Response {
    (StatusCode::CONFLICT, Json(redirect)).into_response()
}

/// `/shard/view`, `/shard/exec/live` and the session stream on a node.
pub fn router(node: Arc<Node>) -> Router {
    Router::new()
        .route("/shard/view", get(view))
        .route("/shard/exec/live", post(live))
        .route("/shard/sessions/{session}/sse", get(sse))
        .with_state(node)
}

async fn view(State(node): State<Arc<Node>>) -> Json<View> {
    Json(node.stream_view())
}

async fn live(State(node): State<Arc<Node>>, Json(batch): Json<LiveBatch>) -> Response {
    // A superseded epoch is dropped wherever it lands: no redirect for it.
    if !node.epoch_current_soon(batch.session, batch.fence).await {
        return Json(json!({ "taken": false })).into_response();
    }
    let view = Some(batch.view).filter(|generation| *generation != 0);
    if let Err(r) = node.check_stream_owner(batch.session, view) {
        return redirect(r);
    }
    let taken = node
        .publish_live(batch.session, batch.fence, batch.deltas)
        .await;
    Json(json!({ "taken": taken })).into_response()
}

/// What a session stream follows, from its query.
#[derive(Debug, Default, Clone)]
pub struct StreamQuery {
    pub since_id: Option<String>,
    pub after_sequence: Option<i32>,
    pub types: Vec<String>,
    pub exclude: Vec<String>,
    /// The view generation the caller hashed with.
    pub view: Option<u64>,
}

impl StreamQuery {
    pub fn parse(raw: Option<&str>) -> Result<Self, (StatusCode, String)> {
        let mut query = Self::default();
        let bad = |what: &str| (StatusCode::BAD_REQUEST, format!("invalid {what}"));
        for (key, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
            match key.as_ref() {
                "since_id" => query.since_id = Some(value.into_owned()),
                "after_sequence" => {
                    query.after_sequence = Some(value.parse().map_err(|_| bad("after_sequence"))?)
                }
                "types" | "types[]" => query.types.push(value.into_owned()),
                "exclude" | "exclude[]" => query.exclude.push(value.into_owned()),
                "view" => query.view = Some(value.parse().map_err(|_| bad("view"))?),
                _ => {}
            }
        }
        Ok(query)
    }

    pub fn passes(&self, event_type: &str) -> bool {
        (self.types.is_empty() || self.types.iter().any(|t| t == event_type))
            && !self.exclude.iter().any(|t| t == event_type)
    }
}

async fn sse(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    let session = match SessionId::parse(&session) {
        Ok(session) => session,
        Err(error) => return (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    };
    let query = match StreamQuery::parse(raw.as_deref()) {
        Ok(query) => query,
        Err(error) => return error.into_response(),
    };
    if let Err(r) = node.check_stream_owner(session, query.view) {
        return redirect(r);
    }
    match serve(node, session, query).await {
        Ok(sse) => sse.into_response(),
        Err(error) => error.into_response(),
    }
}

/// The sequence of event `since` in `session`, waiting for this replica to
/// apply it.
async fn cursor_of(
    node: &Node,
    session: SessionId,
    since: &str,
) -> Result<i32, (StatusCode, String)> {
    let deadline = tokio::time::Instant::now() + CURSOR_WAIT;
    let mut changes = node.shared.watch(session);
    // Five-minute reconnects usually ask for the newest committed event.
    // Look in a bounded tail before paging from the start, including when
    // the session was offloaded. Never infer a cursor from the tip itself.
    let last = node
        .shared
        .state
        .read()
        .sessions
        .get(&session)
        .and_then(|s| s.last_sequence())
        .unwrap_or(0);
    let mut cursor = (last - 32).max(0);
    let mut probing_tail = cursor > 0;
    loop {
        loop {
            let page = tokio::time::timeout_at(
                deadline,
                node.shared.read_events_page(
                    session,
                    cursor,
                    i32::MAX,
                    crate::event_pages::EVENT_PAGE_BYTES,
                ),
            )
            .await
            .map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "cursor lookup timed out".into(),
                )
            })?;
            let Some(page) = page else {
                break;
            };
            let page =
                page.map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
            if let Some(seq) = page
                .events
                .iter()
                .find(|event| event.id.to_string() == since)
                .and_then(|event| event.sequence)
            {
                return Ok(seq);
            }
            let next = page
                .events
                .last()
                .and_then(|event| event.sequence)
                .unwrap_or(cursor);
            if next <= cursor || !page.more {
                if probing_tail {
                    probing_tail = false;
                    cursor = 0;
                    continue;
                }
                cursor = next;
                break;
            }
            cursor = next;
        }
        if let Lookup::Moved { shard } = lookup_placement(node, session) {
            return Err((StatusCode::GONE, format!("moved to shard {shard}")));
        }
        match tokio::time::timeout_at(deadline, changes.recv()).await {
            Err(_) => {
                return Err((StatusCode::NOT_FOUND, format!("unknown since_id {since}")));
            }
            Ok(Err(broadcast::error::RecvError::Closed)) => {
                return Err((StatusCode::SERVICE_UNAVAILABLE, "closing".into()));
            }
            Ok(_) => {}
        }
    }
}

fn lookup_placement(node: &Node, session: SessionId) -> Lookup<()> {
    let state = node.shared.state.read();
    if state.sessions.contains_key(&session) {
        Lookup::Here(())
    } else if let Some(left) = state.forwarded.get(&session) {
        Lookup::Moved { shard: left.shard }
    } else {
        Lookup::Missing
    }
}

fn frame(event: &Event) -> SseEvent {
    crate::api::sse_event(event)
}

/// What one stream has sent, for dropping late deltas.
#[derive(Default)]
struct Sent {
    last: i32,
    /// Streams whose ending committed event went out, by turn.
    closed: HashSet<String>,
}

impl Sent {
    fn committed(&mut self, event: &Event) {
        if let Some(seq) = event.sequence {
            self.last = seq;
        }
        if ends_turn(event) {
            self.closed.clear();
        } else if ends_stream(event)
            && let Some(stream) = stream_of(event)
        {
            self.closed.insert(stream);
        }
    }
}

/// Serve `session`'s stream from this node: `connected`, the committed
/// events after the cursor, then committed events and deltas as they come.
pub async fn serve(
    node: Arc<Node>,
    session: SessionId,
    query: StreamQuery,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, (StatusCode, String)> {
    if matches!(lookup_placement(&node, session), Lookup::Missing) {
        return Err((StatusCode::NOT_FOUND, format!("no session {session}")));
    }
    let permit = STREAMS
        .permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, "too many streams".into()))?;
    let after = match (&query.since_id, query.after_sequence) {
        (Some(since), _) => cursor_of(&node, session, since).await?,
        (None, Some(after)) => after.max(0),
        (None, None) => node
            .shared
            .state
            .read()
            .sessions
            .get(&session)
            .and_then(|s| s.last_sequence())
            .unwrap_or(0),
    };
    // A client with no cursor gets live events only, as the control plane
    // streams: it read the history it shows with `GET .../events`.
    let replay = query.since_id.is_some() || query.after_sequence.is_some();
    let (tx, rx) = mpsc::channel::<SseEvent>(STREAMS.slots(256));
    // Subscribe before answering: once a client has the response, nothing
    // committed or published for the session can miss its stream.
    let changes = node.shared.watch(session);
    let live = node.live.subscribe(session);
    let feeds = Feeds {
        changes,
        live,
        _permit: permit,
    };
    tokio::spawn(follow(node, session, query, after, replay, feeds, tx));
    // `sequence` is where the stream starts: a relay resumes from it when
    // it reconnects before any event went out.
    let connected = futures::stream::once(async move {
        Ok(SseEvent::default()
            .event("connected")
            .data(json!({ "status": "connected", "sequence": after }).to_string())
            .retry(Duration::from_millis(100)))
    });
    let stream = futures::StreamExt::chain(
        connected,
        futures::StreamExt::map(ReceiverStream::new(rx), Ok),
    );
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(10))))
}

/// A stream's subscriptions: committed changes and live deltas.
struct Feeds {
    changes: broadcast::Receiver<Change>,
    live: LiveSubscription,
    _permit: OwnedSemaphorePermit,
}

/// Send committed events from one page, bounding each send by the stream's
/// five-minute lifetime so a stalled watcher cannot keep the task alive.
async fn send_committed(
    node: &Node,
    session: SessionId,
    query: &StreamQuery,
    sent: &mut Sent,
    tx: &mpsc::Sender<SseEvent>,
    deadline: tokio::time::Instant,
    mut events: Vec<Event>,
) -> bool {
    if !matches!(
        tokio::time::timeout_at(deadline, node.shared.resolved(session, &mut events)).await,
        Ok(Ok(()))
    ) {
        return false;
    }
    for event in events {
        if event.sequence.is_none_or(|seq| seq <= sent.last) {
            continue;
        }
        sent.committed(&event);
        if query.passes(&event.event_type)
            && !matches!(
                tokio::time::timeout_at(deadline, tx.send(frame(&event))).await,
                Ok(Ok(()))
            )
        {
            return false;
        }
    }
    true
}

/// Replay one byte-bounded page at a time, including a gap after a lagged
/// broadcast, without holding a session's entire event tail in memory.
async fn read_after(
    node: &Node,
    session: SessionId,
    query: &StreamQuery,
    sent: &mut Sent,
    tx: &mpsc::Sender<SseEvent>,
    deadline: tokio::time::Instant,
) -> bool {
    loop {
        let before = sent.last;
        let page = match tokio::time::timeout_at(
            deadline,
            node.shared.read_events_page(
                session,
                before,
                i32::MAX,
                crate::event_pages::EVENT_PAGE_BYTES,
            ),
        )
        .await
        {
            Ok(Some(Ok(page))) => page,
            _ => return false,
        };
        if !send_committed(node, session, query, sent, tx, deadline, page.events).await {
            return false;
        }
        if !page.more {
            return true;
        }
        if sent.last <= before || tokio::time::Instant::now() >= deadline {
            return false;
        }
    }
}

async fn follow(
    node: Arc<Node>,
    session: SessionId,
    query: StreamQuery,
    after: i32,
    replay_first: bool,
    feeds: Feeds,
    tx: mpsc::Sender<SseEvent>,
) {
    // Subscribed (in `serve`) before reading, so nothing falls between.
    let Feeds {
        mut changes,
        mut live,
        _permit,
    } = feeds;
    let mut sent = Sent {
        last: after,
        ..Default::default()
    };
    let started = tokio::time::Instant::now();
    let deadline = started + CYCLE;
    if replay_first && !read_after(&node, session, &query, &mut sent, &tx, deadline).await {
        return;
    }
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    loop {
        let cycle = CYCLE.saturating_sub(started.elapsed());
        tokio::select! {
            change = changes.recv() => match change {
                Ok(Change::Event(_, event)) => {
                    let seq = event.sequence.unwrap_or(0);
                    if seq == sent.last + 1 {
                        if !send_committed(&node, session, &query, &mut sent, &tx, deadline, vec![(*event).clone()]).await { return; }
                    } else if seq > sent.last + 1
                        && !read_after(&node, session, &query, &mut sent, &tx, deadline).await
                    {
                        return;
                    }
                }
                Ok(Change::Session(_)) => {
                    if moved(&node, session, &tx, deadline).await { return; }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if !read_after(&node, session, &query, &mut sent, &tx, deadline).await { return; }
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },
            delta = live.recv() => match delta {
                Ok(delta) => {
                    if sent.closed.contains(&delta.stream) || !query.passes(&delta.event.event_type) {
                        continue;
                    }
                    if !matches!(tokio::time::timeout_at(deadline, tx.send(frame(&delta.event))).await, Ok(Ok(()))) { return; }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = tick.tick() => {
                if moved(&node, session, &tx, deadline).await { return; }
            }
            _ = tokio::time::sleep(cycle) => {
                let _ = tx.try_send(
                    SseEvent::default()
                        .event("disconnecting")
                        .data(r#"{"reason":"connection_cycle","retry_ms":100}"#)
                        .retry(Duration::from_millis(100)),
                );
                return;
            }
            _ = tx.closed() => return,
        }
    }
}

/// End the stream with `moved` if the session left this shard.
async fn moved(
    node: &Node,
    session: SessionId,
    tx: &mpsc::Sender<SseEvent>,
    deadline: tokio::time::Instant,
) -> bool {
    match lookup_placement(node, session) {
        Lookup::Moved { shard } => {
            let _ = tokio::time::timeout_at(deadline, tx.send(moved_event(shard))).await;
            true
        }
        Lookup::Missing => true,
        Lookup::Here(()) => false,
    }
}

pub fn moved_event(shard: ShardId) -> SseEvent {
    SseEvent::default()
        .event("moved")
        .data(json!({ "shard": shard, "retry_ms": 0 }).to_string())
        .retry(Duration::from_millis(0))
}

/// Where an epoch's deltas go: the session's stream node, found from a
/// cached view of its shard.
#[derive(Default)]
pub struct Deliver {
    views: Mutex<HashMap<ShardId, (tokio::time::Instant, View)>>,
}

/// How long a cached view is trusted before it is read again.
const VIEW_FOR: Duration = Duration::from_secs(5);

impl Deliver {
    /// `shard`'s view, from the cache unless `refresh`; read from any of
    /// `seeds` (the shard's members) otherwise.
    pub async fn view(
        &self,
        http: &reqwest::Client,
        shard: ShardId,
        seeds: &[String],
        refresh: bool,
    ) -> Option<View> {
        self.view_shard(
            &crate::api::shard_http::ShardHttp::new(http.clone(), None),
            shard,
            seeds,
            refresh,
        )
        .await
    }

    pub(crate) async fn view_shard(
        &self,
        http: &crate::api::shard_http::ShardHttp,
        shard: ShardId,
        seeds: &[String],
        refresh: bool,
    ) -> Option<View> {
        if !refresh
            && let Some((at, view)) = self.views.lock().get(&shard)
            && at.elapsed() < VIEW_FOR
        {
            return Some(view.clone());
        }
        for addr in seeds {
            if let Ok(reply) = http
                .get(format!("http://{addr}/shard/view"))
                .timeout(Duration::from_secs(2))
                .send()
                .await
                && reply.status().is_success()
                && let Ok(view) = reply.json::<View>().await
            {
                self.learn(shard, view.clone());
                return Some(view);
            }
        }
        self.views.lock().get(&shard).map(|(_, v)| v.clone())
    }

    pub fn learn(&self, shard: ShardId, view: View) {
        self.views
            .lock()
            .insert(shard, (tokio::time::Instant::now(), view));
    }

    /// Send `batch` to its stream node. Best effort: a batch nobody takes
    /// is dropped, and the committed event that ends its stream still
    /// carries the whole text.
    pub async fn send(
        &self,
        http: &reqwest::Client,
        shard: ShardId,
        seeds: &[String],
        batch: LiveBatch,
    ) -> bool {
        self.send_shard(
            &crate::api::shard_http::ShardHttp::new(http.clone(), None),
            shard,
            seeds,
            batch,
        )
        .await
    }

    pub(crate) async fn send_shard(
        &self,
        http: &crate::api::shard_http::ShardHttp,
        shard: ShardId,
        seeds: &[String],
        mut batch: LiveBatch,
    ) -> bool {
        for _ in 0..3 {
            // A redirect taught the cache the newer view.
            let Some(view) = self.view_shard(http, shard, seeds, false).await else {
                return false;
            };
            batch.view = view.generation;
            let mut targets: Vec<String> = view
                .rank(batch.session)
                .into_iter()
                .map(|(_, a)| a)
                .collect();
            let mut i = 0;
            let mut redirected = false;
            while i < targets.len() {
                let addr = targets[i].clone();
                i += 1;
                let sent = http
                    .post(format!("http://{addr}/shard/exec/live"))
                    .json(&batch)
                    .timeout(Duration::from_secs(2))
                    .send()
                    .await;
                match sent {
                    Ok(reply) if reply.status().is_success() => return true,
                    Ok(reply) if reply.status() == StatusCode::CONFLICT => {
                        let Ok(r) = reply.json::<Redirect>().await else {
                            return false;
                        };
                        let same = r.view.generation == view.generation;
                        self.learn(shard, r.view);
                        if same && !r.owner.is_empty() && r.owner != addr {
                            // Same view, another owner by that node's
                            // liveness: try the one it names next.
                            targets.retain(|t| *t != r.owner);
                            targets.insert(i, r.owner);
                            continue;
                        }
                        redirected = true;
                        break;
                    }
                    Ok(_) => return false,
                    // Down: the next in rank order takes over.
                    Err(_) => continue,
                }
            }
            if !redirected {
                return false;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_streams_share_the_standard_queue_budget() {
        let normal = StreamBudget::for_profile(None);
        let dense = StreamBudget::for_profile(Some("dense"));
        assert_eq!(normal.limit, 1024);
        assert_eq!(dense.limit, 4096);
        assert_eq!(StreamBudget::for_profile(Some("40960")).limit, normal.limit);
        for size in [WATCHER_DELTAS, 256, 64] {
            assert_eq!(dense.limit * dense.slots(size), normal.limit * size);
            assert!(dense.slots(size).is_power_of_two());
        }
        let held = dense.permits.clone().try_acquire_many_owned(4096).unwrap();
        assert!(dense.permits.clone().try_acquire_owned().is_err());
        drop(held);
        assert_eq!(dense.permits.available_permits(), dense.limit);
    }

    #[test]
    fn a_sealed_turn_closes_its_live_deltas() {
        use everruns_core::events::{EventContext, TurnSealedData};

        let session = SessionId::new();
        let event = Event::new(
            session,
            EventContext::default(),
            TurnSealedData {
                turn_id: everruns_contracts::typed_id::TurnId::new(),
                reason: "no_progress".into(),
                detail: None,
                iterations: None,
                usage: None,
            },
        );
        let mut sent = Sent::default();
        sent.closed.insert("delta".into());
        sent.committed(&event);
        assert!(sent.closed.is_empty());
    }

    fn view(nodes: &[u64]) -> View {
        View {
            generation: 7,
            members: nodes
                .iter()
                .map(|n| (*n, format!("127.0.0.1:{}", 7000 + n)))
                .collect(),
        }
    }

    #[test]
    fn every_caller_ranks_a_session_the_same_way() {
        let session = SessionId::new();
        let a = view(&[1, 2, 3]).rank(session);
        let mut shuffled = view(&[3, 1, 2]);
        shuffled.generation = 9;
        assert_eq!(a, shuffled.rank(session));
        assert_eq!(a.len(), 3);
    }

    #[test]
    fn sessions_spread_over_the_members() {
        let members = view(&[1, 2, 3]);
        let mut owners = BTreeMap::<NodeId, usize>::new();
        for _ in 0..3000 {
            *owners
                .entry(members.rank(SessionId::new())[0].0)
                .or_default() += 1;
        }
        assert_eq!(owners.len(), 3);
        assert!(owners.values().all(|n| *n > 800), "{owners:?}");
    }

    #[test]
    fn removing_a_member_moves_only_its_sessions() {
        let before = view(&[1, 2, 3]);
        let after = view(&[1, 2]);
        for _ in 0..500 {
            let session = SessionId::new();
            let owner = before.rank(session)[0].0;
            if owner != 3 {
                assert_eq!(after.rank(session)[0].0, owner);
            }
        }
    }

    fn delta(seq: u64, stream: &str) -> LiveItem {
        use everruns_core::events::{EventContext, OutputMessageDeltaData};
        let session = SessionId::new();
        LiveItem {
            stream: stream.into(),
            seq,
            event: Event::new(
                session,
                EventContext::default(),
                OutputMessageDeltaData {
                    message_id: everruns_contracts::typed_id::MessageId::new(),
                    delta: "x".into(),
                    accumulated: "x".into(),
                    turn_id: everruns_contracts::typed_id::TurnId::new(),
                    phase: None,
                },
            ),
        }
    }

    #[test]
    fn the_last_subscription_releases_its_ring_without_future_traffic() {
        let hub = LiveHub::default();
        let session = SessionId::new();
        let rx = hub.subscribe(session);
        let event = Arc::new(delta(0, "m").event);
        let payload = Arc::downgrade(&event);
        hub.sessions.lock()[&session]
            .tx
            .send(Live {
                stream: "m".into(),
                event,
            })
            .unwrap();
        assert!(payload.upgrade().is_some());
        // Tokio already drops unread payloads with its last receiver. The hub
        // must also stop owning the now-unused fixed-capacity channel array.
        drop(rx);
        assert!(payload.upgrade().is_none());
        assert!(hub.sessions.lock().is_empty());
        assert_eq!(hub.watched(), 0);
    }

    #[test]
    fn dropping_one_subscription_preserves_other_receivers() {
        let hub = LiveHub::default();
        let session = SessionId::new();
        let first = hub.subscribe(session);
        let mut second = hub.subscribe(session);
        drop(first);
        assert_eq!(hub.watched(), 1);
        assert_eq!(hub.publish(session, 1, vec![delta(0, "kept")]), 1);
        assert_eq!(second.try_recv().unwrap().stream, "kept");
        drop(second);
        assert!(hub.sessions.lock().is_empty());
    }

    #[test]
    fn a_stale_subscription_cannot_remove_a_replacement_channel() {
        let hub = LiveHub::default();
        let session = SessionId::new();
        let mut first = hub.subscribe(session);
        // Model the window after the old receiver drops and before its
        // cleanup locks the map, with a replacement generation installed.
        drop(first.receiver.take());
        hub.sessions.lock().remove(&session);
        let mut replacement = hub.subscribe(session);
        drop(first);
        assert_eq!(hub.watched(), 1);
        assert_eq!(hub.publish(session, 1, vec![delta(0, "new")]), 1);
        assert_eq!(replacement.try_recv().unwrap().stream, "new");
        drop(replacement);
        assert!(hub.sessions.lock().is_empty());
    }

    #[test]
    fn concurrent_resubscription_survives_old_receiver_cleanup() {
        for _ in 0..64 {
            let hub = Arc::new(LiveHub::default());
            let session = SessionId::new();
            let previous = hub.subscribe(session);
            let cleanup = std::thread::spawn(move || drop(previous));
            let mut current = hub.subscribe(session);
            cleanup.join().unwrap();
            assert_eq!(hub.watched(), 1);
            assert_eq!(hub.publish(session, 1, vec![delta(0, "current")]), 1);
            assert_eq!(current.try_recv().unwrap().stream, "current");
            drop(current);
            assert!(hub.sessions.lock().is_empty());
        }
    }

    #[test]
    fn a_stale_epoch_and_repeated_seqs_are_dropped() {
        let hub = LiveHub::default();
        let session = SessionId::new();
        assert_eq!(
            hub.publish(session, 1, vec![delta(1, "m")]),
            0,
            "no watcher"
        );
        let mut rx = hub.subscribe(session);
        assert_eq!(
            hub.publish(session, 2, vec![delta(0, "m"), delta(1, "m")]),
            2,
            "an epoch's first delta is seq 0"
        );
        assert_eq!(hub.publish(session, 2, vec![delta(0, "m")]), 0, "repeated");
        assert_eq!(hub.publish(session, 2, vec![delta(2, "m")]), 1);
        assert_eq!(hub.publish(session, 2, vec![delta(2, "m")]), 0, "repeated");
        assert_eq!(
            hub.publish(session, 1, vec![delta(9, "m")]),
            0,
            "stale epoch"
        );
        assert_eq!(
            hub.publish(session, 3, vec![delta(0, "n")]),
            1,
            "a new epoch starts over"
        );
        assert_eq!(rx.try_recv().unwrap().stream, "m");
    }
}
