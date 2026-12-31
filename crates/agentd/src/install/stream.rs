//! The install's stream out (`GET /v1/stream`) and the control plane an
//! install runs for its own shards (agentd design, "Stream").
//!
//! Decisions:
//! - The stream is the feed. Every shard leader already sends its feed to a
//!   control plane and, once stored, archives it in the object store
//!   (`node_control.rs`). An install is that control plane for its own
//!   shards: it stores nothing and answers every batch as stored. The stream
//!   is that archive and then what the leader has yet to archive
//!   (`install_stream_tail.rs`), and a consumer reads it with its own
//!   cursor. agentd tracks no consumer; two can read at once.
//! - The same built-in control plane answers allowance requests from the
//!   group's spend ledger (`group.rs`), so shards meter spend exactly as
//!   they do on the hosted service.
//! - A cursor is each shard's position (incarnation, index, ordinal), so
//!   records come once and in order per shard; across shards they merge
//!   by time. A shard rebuilt from a restore starts a new incarnation,
//!   read after the old one.
//! - The archive keeps [`RETENTION`]. Older objects are deleted and a mark
//!   records how far, so a cursor from before it gets an explicit gap
//!   (410) instead of silently missing records. Each session keeps its
//!   own totals for life (`Record::Session`), so a consumer that fell
//!   behind can still bill from the newest summary.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use futures::TryStreamExt;
use object_store::ObjectStoreExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dp::{AllowanceGrant, AllowanceRequest, FeedAck, FeedBatch, FeedRecord};
use crate::gateway::Gateway;
use crate::group::GroupOp;
use crate::state::{Command, Response as Reply};
use crate::store::Store;

type ApiError = (StatusCode, String);
mod health;
mod health_custody;
pub(crate) mod tail;
use crate::store::feed_replay::FeedItem;
pub use health::PopulationReference;
use tail::Tails;

/// How long the stream keeps records.
pub const RETENTION: Duration = Duration::from_secs(30 * 24 * 3600);
/// How often a long poll looks again.
const POLL: Duration = Duration::from_millis(500);
/// The most a long poll waits.
const MAX_WAIT: Duration = Duration::from_secs(30);

/// Only advertise operations backed by this install's configured consumer.
pub(crate) fn control_capabilities(gateway: &Gateway) -> crate::dp::LinkCapabilities {
    let mut features: std::collections::BTreeSet<String> = [
        crate::dp::FEED_INGEST,
        crate::dp::FEED_MUTABLE,
        crate::dp::FEED_MUTABLE_RECOVERY,
        crate::dp::SPEND_ALLOWANCES,
        crate::dp::FEED_EVENT_ESCROW,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if gateway
        .install()
        .is_some_and(|install| install.store.is_some())
    {
        features.insert(crate::dp::FEED_HEALTH_PARTS.into());
    }
    crate::dp::LinkCapabilities { features }
}

async fn consumer_capabilities(
    State(gateway): State<Arc<Gateway>>,
) -> Json<crate::dp::LinkCapabilities> {
    Json(control_capabilities(&gateway))
}

/// The control plane an install runs for its own shards, served on the
/// nodes' internal address with the link's token.
pub fn control_plane(gateway: Arc<Gateway>) -> Router {
    Router::new()
        // What this controller consumes, read by its nodes before they
        // send (`node_control.rs`, `node_health_transport.rs`).
        .route(
            crate::dp::CAPABILITIES_PATH,
            axum::routing::get(crate::gateway_dp::capabilities),
        )
        .route(crate::dp::FEED_PATH, post(feed))
        .route(
            crate::dp::FEED_HEALTH_PATH,
            post(health_custody::accept).layer(axum::Extension(health_custody::Intake::new())),
        )
        .route(
            crate::dp::MUTABLE_RECONCILE_PATH,
            post(crate::state::mutable_recovery_api::install_reconcile)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            crate::dp::FEED_MUTABLE_PATH,
            post(feed).get(consumer_capabilities),
        )
        .route(crate::dp::ALLOWANCES_ROUTE, post(allowance))
        .with_state(gateway)
}

/// Every batch is stored as sent: the shard keeps it readable for the stream
/// and archives it with others.
async fn feed(Json(batch): Json<FeedBatch>) -> Json<FeedAck> {
    let through = batch
        .records
        .last()
        .map_or((0, 0), |r| (r.index, r.ordinal));
    Json(FeedAck {
        source: batch.source,
        incarnation: batch.incarnation,
        stored_through: through,
    })
}

async fn allowance(
    State(gateway): State<Arc<Gateway>>,
    Path(tenant): Path<String>,
    Json(request): Json<AllowanceRequest>,
) -> Result<Json<AllowanceGrant>, ApiError> {
    let directory = gateway.directory_shard()?;
    let command = Command::Group {
        org: tenant,
        change: GroupOp::Ask { request },
        now_ms: crate::node::now_ms(),
    };
    match gateway.propose(directory, &command).await? {
        Reply::Value { value } => serde_json::from_value(value)
            .map(Json)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())),
        other => Err((StatusCode::CONFLICT, format!("{other:?}"))),
    }
}

/// `/v1/stream`, on a gateway that runs an install with a store.
pub fn routes(store: Store) -> Router<Arc<Gateway>> {
    let population_store = store.clone();
    Router::new()
        .route(
            "/v1/stream",
            get(move |state, query, headers| stream(state, query, headers, store.clone())),
        )
        .route("/v1/stream/shards", get(stream_shards))
        .route(
            "/v1/stream/health-population",
            get(move |state, query| health::population(state, query, population_store.clone())),
        )
}

/// `GET /v1/stream/shards`: the shards a reader can split the stream by
/// (`?shard=N`), so each of a controller's instances reads its own.
async fn stream_shards(State(gateway): State<Arc<Gateway>>) -> Result<Json<Value>, ApiError> {
    let shards: Vec<u64> = gateway
        .topology()?
        .shards
        .keys()
        .map(|shard| u64::from(*shard))
        .collect();
    Ok(Json(json!({ "shards": shards })))
}

/// Each shard's position: `source` → (incarnation, index, ordinal).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor(pub BTreeMap<String, (u64, u64, u32)>);

impl Cursor {
    pub fn encode(&self) -> String {
        let json = serde_json::to_vec(&self.0).unwrap_or_default();
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json)
    }

    pub fn decode(text: &str) -> Result<Self, ApiError> {
        if text.is_empty() {
            return Ok(Self::default());
        }
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(text)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .map(Self)
            .ok_or((StatusCode::BAD_REQUEST, "not a stream cursor".into()))
    }
}

/// What a read asks for.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// Only this namespace's records (and fleet-wide ones, such as health,
    /// never: those carry no namespace).
    pub namespace: Option<String>,
    pub labels: BTreeMap<String, String>,
    /// Record types (`Usage`, `Session`, ...) or a session event's own type
    /// (`turn.completed`, ...), which an `Events` pointer names among its
    /// types; its events are read from the session. Empty: every one.
    pub types: Vec<String>,
}

impl Filter {
    fn wants(&self, record: &FeedRecord) -> bool {
        if self
            .namespace
            .as_ref()
            .is_some_and(|ns| *ns != record.org_id)
        {
            return false;
        }
        if !self
            .labels
            .iter()
            .all(|(k, v)| record.labels.get(k) == Some(v))
        {
            return false;
        }
        if self.types.is_empty() {
            return true;
        }
        if matches!(&record.record, crate::dp::Record::MutableReset { .. })
            && self
                .types
                .iter()
                .any(|kind| kind == "SessionResource" || kind == "Lease")
        {
            return true;
        }
        let kind = record.record.kind();
        let event_types: Vec<&str> = match &record.record {
            crate::dp::Record::Event { event, .. } => event["type"].as_str().into_iter().collect(),
            crate::dp::Record::Events { types, .. } => types.iter().map(String::as_str).collect(),
            _ => Vec::new(),
        };
        self.types
            .iter()
            .any(|t| t == kind || event_types.contains(&t.as_str()))
    }
}

/// One record as the stream gives it.
#[derive(Debug, Clone)]
pub struct StreamRecord {
    pub shard: String,
    pub incarnation: u64,
    /// The namespace the record belongs to.
    pub namespace: String,
    pub record: FeedRecord,
    /// An `Events` pointer's events, read from the session when served
    /// ([`expand`]): the stream gives every tapped event, as it did when
    /// the feed carried copies.
    pub events: Option<Vec<Value>>,
    pub population: Option<PopulationReference>,
}

/// Fill each `Events` pointer of `records` with the events it names, read
/// from its session. A session that cannot be read now leaves the pointer
/// without them; its events stay in the session's history.
/// With a type filter that names session event types (not the `Events`
/// record itself), only events of those types come with a pointer.
async fn expand(gateway: &Arc<Gateway>, records: &mut [StreamRecord], filter: &Filter) {
    let only = (!filter.types.is_empty() && !filter.types.iter().any(|kind| kind == "Events"))
        .then(|| filter.types.clone());
    let mut remaining = crate::store::feed_replay::PAGE_BYTES;
    for record in records.iter_mut() {
        let crate::dp::Record::Events {
            session_id,
            from,
            to,
            types,
            history_branch,
            custody,
        } = &record.record.record
        else {
            continue;
        };
        let Ok(session) = session_id.parse::<everruns_contracts::typed_id::SessionId>() else {
            continue;
        };
        let mut after = from.saturating_sub(1);
        let mut expanded = Vec::new();
        let mut used = 0usize;
        let mut complete = true;
        while after < *to {
            let query = crate::deleted_history::FeedQuery {
                org: None,
                from: after.saturating_add(1),
                to: *to,
                types: types.join(","),
                paged: Some(1),
                raw: true,
                feed_source: custody.as_ref().map(|_| record.shard.clone()),
                feed_incarnation: custody.as_ref().map(|_| record.incarnation),
                feed_index: custody.as_ref().map(|_| record.record.index),
                feed_ordinal: custody.as_ref().map(|_| record.record.ordinal),
                history_branch: custody.as_ref().and(*history_branch),
                custody_sha256: custody
                    .as_ref()
                    .map(|custody| custody.manifest_sha256.clone()),
            };
            let Ok(Json(page)) = crate::deleted_history::gateway_page(
                State(gateway.clone()),
                Path((record.record.org_id.clone(), session.to_string())),
                Query(query),
            )
            .await
            else {
                complete = false;
                break;
            };
            let last = page.page.events.last().map(|event| event.sequence);
            let more = page.page.more;
            let types = types.clone();
            let only = only.clone();
            let budget = remaining.saturating_sub(used);
            let result = tokio::task::spawn_blocking(move || {
                let mut values = Vec::new();
                let mut bytes = 0usize;
                for value in page.raw_events.unwrap_or_default() {
                    let kind = value["type"].as_str().ok_or(())?;
                    if (!types.iter().any(|wanted| wanted == "*" || wanted == kind))
                        || only.as_ref().is_some_and(|only| {
                            !only.iter().any(|wanted| wanted == "*" || wanted == kind)
                        })
                    {
                        continue;
                    }
                    let size = crate::payload::encoded_len(&value);
                    if size > budget.saturating_sub(bytes) {
                        return Err(());
                    }
                    bytes += size;
                    values.push(value);
                }
                Ok((values, bytes))
            })
            .await;
            let Ok(Ok((values, bytes))) = result else {
                complete = false;
                break;
            };
            expanded.extend(values);
            used += bytes;
            match last {
                Some(last) if last > after => after = last,
                _ if !more => break,
                _ => {
                    complete = false;
                    break;
                }
            }
            if !more {
                break;
            }
        }
        // An unexpanded pointer is honest and replayable; never publish only
        // part of its range while advancing the feed cursor past the pointer.
        if complete {
            remaining -= used;
            record.events = Some(expanded);
        }
    }
}

#[derive(Clone)]
struct Head {
    source: String,
    incarnation: u64,
    position: (u64, u32),
    time: i64,
    /// Read from the shard's leader: the archive does not have it yet.
    held: bool,
}

struct CachedRun {
    source: String,
    incarnation: u64,
    rows: std::collections::VecDeque<FeedItem>,
    held: bool,
}
impl CachedRun {
    fn head(&self) -> Option<Head> {
        self.rows.front().map(|record| Head {
            source: self.source.clone(),
            incarnation: self.incarnation,
            position: record.position(),
            time: record.header().at_unix_ms,
            held: self.held,
        })
    }
}

async fn next_head(
    store: &Store,
    source: &str,
    cursor: &Cursor,
    tails: &Tails,
) -> Result<Option<Head>, ApiError> {
    let position = cursor.0.get(source).copied();
    if tails.has_all_after(source, position) {
        return Ok(tails.head(source, position));
    }
    let mut incarnation = match position {
        Some((incarnation, _, _)) => Some(incarnation),
        None => store
            .next_feed_incarnation(source, None)
            .await
            .map_err(unavailable)?,
    };
    while let Some(inc) = incarnation {
        let after = position
            .filter(|(at, _, _)| *at == inc)
            .map(|(_, index, ordinal)| (index, ordinal));
        if let Some(record) = store
            .feed_page(source, inc, after, 1)
            .await
            .map_err(unavailable)?
            .pop()
        {
            return Ok(Some(Head {
                source: source.to_owned(),
                incarnation: inc,
                position: record.position(),
                time: record.header().at_unix_ms,
                held: false,
            }));
        }
        incarnation = store
            .next_feed_incarnation(source, Some(inc))
            .await
            .map_err(unavailable)?;
    }
    Ok(tails.head(source, position))
}

/// A page of the archive alone. A short/empty filtered page can still advance its
/// cursor; consumers continue from that cursor instead of rescanning history.
pub async fn read(
    store: &Store,
    sources: &[String],
    cursor: &Cursor,
    filter: &Filter,
    limit: usize,
) -> Result<(Vec<StreamRecord>, Cursor), ApiError> {
    read_mode(
        store,
        sources,
        cursor,
        filter,
        limit,
        false,
        &Tails::default(),
    )
    .await
}

/// A count/byte-bounded page of the stream as it is now: the archive, then
/// what each shard's leader has yet to archive.
async fn read_live(
    gateway: &Arc<Gateway>,
    store: &Store,
    sources: &[String],
    cursor: &Cursor,
    filter: &Filter,
    limit: usize,
    health_references: bool,
) -> Result<(Vec<StreamRecord>, Cursor), ApiError> {
    // Before the archive is read, so that a record archived in between is
    // in one or the other.
    let tails = tail::fetch(gateway, sources, cursor).await;
    read_mode(
        store,
        sources,
        cursor,
        filter,
        limit,
        health_references,
        &tails,
    )
    .await
}

async fn read_mode(
    store: &Store,
    sources: &[String],
    cursor: &Cursor,
    filter: &Filter,
    limit: usize,
    health_references: bool,
    tails: &Tails,
) -> Result<(Vec<StreamRecord>, Cursor), ApiError> {
    let mut scanned = cursor.clone();
    if limit == 0 {
        return Ok((Vec::new(), scanned));
    }
    let mut heads = BTreeMap::new();
    for source in sources {
        let position = cursor.0.get(source).copied();
        if let Some((incarnation, index, _)) = position
            && !tails.has_all_after(source, position)
            && trimmed(store, source, incarnation)
                .await
                .is_some_and(|trimmed| index.saturating_add(1) < trimmed)
        {
            return Err((
                StatusCode::GONE,
                "the stream no longer keeps this cursor's records (start again without one)"
                    .to_owned(),
            ));
        }
        if let Some(head) = next_head(store, source, cursor, tails).await? {
            heads.insert(source.clone(), head);
        }
    }
    // Keep only a small head per source; large record bodies are fetched only
    // for the selected source, never retained once per historical archive/shard.
    let mut out = Vec::new();
    let mut bytes = 0usize;
    let mut visited = 0usize;
    let mut cached: Option<CachedRun> = None;
    while out.len() < limit && visited < crate::store::feed_replay::PAGE_RECORDS {
        let Some(source) = heads
            .values()
            .min_by(|a, b| (a.time, &a.source).cmp(&(b.time, &b.source)))
            .map(|head| head.source.clone())
        else {
            break;
        };
        let head = heads
            .remove(&source)
            .ok_or_else(|| unavailable("stream head disappeared"))?;
        let after = scanned
            .0
            .get(&source)
            .filter(|(inc, _, _)| *inc == head.incarnation)
            .map(|(_, index, ordinal)| (*index, *ordinal));
        if cached.as_ref().is_none_or(|cache| {
            cache.source != source
                || cache.incarnation != head.incarnation
                || cache
                    .head()
                    .is_none_or(|next| next.position != head.position)
        }) {
            let rows = if head.held {
                tails.after(&source, after)
            } else {
                store
                    .feed_page(
                        &source,
                        head.incarnation,
                        after,
                        crate::store::feed_replay::PAGE_RECORDS,
                    )
                    .await
                    .map_err(unavailable)?
            };
            cached = Some(CachedRun {
                source: source.clone(),
                incarnation: head.incarnation,
                rows: rows.into(),
                held: head.held,
            });
        }
        let record = cached
            .as_mut()
            .and_then(|cache| cache.rows.pop_front())
            .ok_or_else(|| unavailable("stream archive changed while reading"))?;
        if record.position() != head.position || record.header().at_unix_ms != head.time {
            return Err(unavailable("stream archive changed its next position"));
        }
        if filter.wants(record.header()) {
            let (record, population) =
                health::project(record, &source, head.incarnation, health_references)?;
            let item = StreamRecord {
                shard: source.clone(),
                incarnation: head.incarnation,
                namespace: record.org_id.clone(),
                record,
                events: None,
                population,
            };
            let (item, size) = tokio::task::spawn_blocking(move || {
                let size = crate::payload::encoded_len(&item);
                (item, size)
            })
            .await
            .map_err(unavailable)?;
            if !out.is_empty() && bytes.saturating_add(size) > crate::store::feed_replay::PAGE_BYTES
            {
                break;
            }
            if size > crate::dp::FEED_INGEST_MAX_BYTES {
                return Err(unavailable("stream record exceeds its byte limit"));
            }
            bytes += size;
            out.push(item);
        }
        visited += 1;
        scanned.0.insert(
            source.clone(),
            (head.incarnation, head.position.0, head.position.1),
        );
        if bytes >= crate::store::feed_replay::PAGE_BYTES {
            break;
        }
        let next = cached
            .as_ref()
            .filter(|cache| cache.source == source)
            .and_then(CachedRun::head);
        if let Some(head) = next {
            heads.insert(source, head);
        } else if let Some(head) = next_head(store, &source, &scanned, tails).await? {
            heads.insert(source, head);
        }
    }
    Ok((out, scanned))
}

fn unavailable(error: impl std::fmt::Display) -> ApiError {
    (StatusCode::SERVICE_UNAVAILABLE, error.to_string())
}

/// The incarnations `source` has archived, oldest first.
async fn incarnations(store: &Store, source: &str) -> anyhow::Result<Vec<u64>> {
    let dir = store.key(&format!("feed/{source}"));
    let listed = store.inner.list_with_delimiter(Some(&dir)).await?;
    let mut out: Vec<u64> = listed
        .common_prefixes
        .iter()
        .filter_map(|p| p.filename()?.parse().ok())
        .collect();
    out.sort_unstable();
    Ok(out)
}

/// The mark of how far `source`'s archive was trimmed.
fn trim_mark(source: &str, incarnation: u64) -> String {
    format!("feed-trimmed/{source}/{incarnation}.json")
}

async fn trimmed(store: &Store, source: &str, incarnation: u64) -> Option<u64> {
    let bytes = store
        .get_object(&trim_mark(source, incarnation))
        .await
        .ok()?;
    serde_json::from_slice::<Value>(&bytes).ok()?["through_index"].as_u64()
}

/// Delete archived records older than `retention`, marking how far.
pub async fn trim(store: &Store, source: &str, retention: Duration) -> anyhow::Result<usize> {
    let cutoff =
        chrono::Utc::now() - chrono::Duration::from_std(retention).unwrap_or(chrono::Duration::MAX);
    let mut deleted = 0;
    for incarnation in incarnations(store, source).await? {
        let mut deleted_here = 0;
        let dir = store.key(&format!("feed/{source}/{incarnation}"));
        let listed: Vec<_> = store.inner.list(Some(&dir)).try_collect().await?;
        let mut through = trimmed(store, source, incarnation).await.unwrap_or(0);
        for meta in listed.iter().filter(|m| m.last_modified < cutoff) {
            let last = meta
                .location
                .filename()
                .and_then(|f| f.split('-').nth(2))
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0);
            through = through.max(last + 1);
            store.inner.delete(&meta.location).await?;
            deleted += 1;
            deleted_here += 1;
        }
        if deleted_here > 0 {
            store
                .put_object(
                    &trim_mark(source, incarnation),
                    serde_json::to_vec(&json!({ "through_index": through }))?,
                )
                .await?;
        }
    }
    Ok(deleted)
}

/// [`trim_loop`] as a task that never ends.
pub async fn trim_loop_task(gateway: Arc<Gateway>, store: Store) -> anyhow::Result<()> {
    trim_loop(gateway, store).await;
    Ok(())
}

/// How long the archive is kept: `AGENTD_STREAM_RETENTION_DAYS`, default
/// [`RETENTION`]; `0` keeps it for good.
///
/// Decision: the archive is also what a restored control plane replays its
/// feed from, so an operator whose controller keeps its own history (the
/// hosted fleet, 2026-12-18) keeps the archive instead of trimming it.
pub fn retention() -> Option<Duration> {
    match std::env::var("AGENTD_STREAM_RETENTION_DAYS") {
        Err(_) => Some(RETENTION),
        Ok(days) => match days.trim().parse::<u64>() {
            Ok(0) => None,
            Ok(days) => Some(Duration::from_secs(days.saturating_mul(86_400))),
            Err(_) => {
                tracing::warn!(%days, "AGENTD_STREAM_RETENTION_DAYS is not a number of days; keeping the default");
                Some(RETENTION)
            }
        },
    }
}

/// Trim every shard's archive once an hour (never with no [`retention`]).
pub async fn trim_loop(gateway: Arc<Gateway>, store: Store) {
    let Some(retention) = retention() else {
        tracing::info!("the stream archive is kept for good (AGENTD_STREAM_RETENTION_DAYS=0)");
        return;
    };
    loop {
        if let Ok(topology) = gateway.topology() {
            for shard in topology.shards.keys() {
                let source = format!("shard-{shard}");
                if let Err(error) = trim(&store, &source, retention).await {
                    tracing::warn!(error = %source.with_causes(), error = %error.with_causes(), "stream archive not trimmed");
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

/// `all` sources, or only those a reader asked for.
fn pick(only: &[String], all: Vec<String>) -> Vec<String> {
    if only.is_empty() {
        all
    } else {
        all.into_iter().filter(|s| only.contains(s)).collect()
    }
}

async fn stream(
    State(gateway): State<Arc<Gateway>>,
    Query(query): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    store: Store,
) -> Response {
    match stream_inner(gateway, query, headers, store).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn stream_inner(
    gateway: Arc<Gateway>,
    query: Vec<(String, String)>,
    headers: HeaderMap,
    store: Store,
) -> Result<Response, ApiError> {
    let param = |name: &str| {
        query
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    let health_references = match param("health").as_deref() {
        None | Some("inline") => false,
        Some("references-v1") => true,
        Some(_) => {
            return Err((
                StatusCode::BAD_REQUEST,
                "health must be inline or references-v1".into(),
            ));
        }
    };
    // `events=pointers`: leave each `Events` record as the pointer it is,
    // for a reader that reads a session's history itself (`.../history`),
    // instead of reading every tapped event for it here.
    let expand_events = match param("events").as_deref() {
        None | Some("inline") => true,
        Some("pointers") => false,
        Some(_) => {
            return Err((
                StatusCode::BAD_REQUEST,
                "events must be inline or pointers".into(),
            ));
        }
    };
    let filter = Filter {
        namespace: param("namespace"),
        labels: crate::install::label_filter(&query)?,
        types: query
            .iter()
            .filter(|(k, _)| k == "type")
            .flat_map(|(_, v)| v.split(',').map(str::to_owned))
            .filter(|t| !t.is_empty())
            .collect(),
    };
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut cursor = Cursor::decode(&param("after").or(last_event_id).unwrap_or_default())?;
    let limit = param("limit")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(500)
        .clamp(1, 5000);
    let wait = param("wait")
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(Duration::ZERO, Duration::from_secs)
        .min(MAX_WAIT);
    // `shard=N` (repeatable): read only those shards, so a controller
    // can split the stream between its instances, one reader per shard.
    let only: Vec<String> = query
        .iter()
        .filter(|(k, _)| k == "shard")
        .map(|(_, v)| format!("shard-{v}"))
        .collect();
    let only = Arc::new(only);
    let sources = || -> Result<Vec<String>, ApiError> {
        Ok(pick(
            &only,
            gateway
                .topology()?
                .shards
                .keys()
                .map(|s| format!("shard-{s}"))
                .collect(),
        ))
    };
    let sse = headers
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/event-stream"));
    if sse {
        // First read here, so a bad cursor answers with its status.
        let (mut first, next) = read_live(
            &gateway,
            &store,
            &sources()?,
            &cursor,
            &filter,
            limit,
            health_references,
        )
        .await?;
        if expand_events {
            expand(&gateway, &mut first, &filter).await;
        }
        // Each event's id is the cursor just past it, so a client that
        // reconnects with `Last-Event-ID` resumes there. Records filtered out
        // after the last one sent are read again then, and skipped again.
        let events = futures::stream::unfold(
            (first, cursor, next, gateway, store, filter, false),
            move |(mut pending, mut sent, mut next, gateway, store, filter, stopped)| {
                let only = only.clone();
                async move {
                    if stopped {
                        return None;
                    }
                    loop {
                        if !pending.is_empty() {
                            let record = pending.remove(0);
                            sent.0.insert(
                                record.shard.clone(),
                                (
                                    record.incarnation,
                                    record.record.index,
                                    record.record.ordinal,
                                ),
                            );
                            let id = if pending.is_empty() { &next } else { &sent };
                            let event = axum::response::sse::Event::default()
                                .id(id.encode())
                                .json_data(&record)
                                .unwrap_or_default();
                            return Some((
                                Ok::<_, std::convert::Infallible>(event),
                                (pending, sent, next, gateway, store, filter, false),
                            ));
                        }
                        sent = next.clone();
                        tokio::time::sleep(POLL).await;
                        let sources: Vec<String> = match gateway.topology() {
                            Ok(t) => pick(
                                &only,
                                t.shards.keys().map(|s| format!("shard-{s}")).collect(),
                            ),
                            Err(_) => continue,
                        };
                        match read_live(
                            &gateway,
                            &store,
                            &sources,
                            &next,
                            &filter,
                            500,
                            health_references,
                        )
                        .await
                        {
                            Ok((mut page, after)) => {
                                if expand_events {
                                    expand(&gateway, &mut page, &filter).await;
                                }
                                pending = page;
                                next = after;
                            }
                            Err((StatusCode::PAYLOAD_TOO_LARGE, message)) => {
                                let Ok(event) = axum::response::sse::Event::default().event("error").json_data(json!({
                                "code": "health_population_reference_required", "status": 413, "message": message,
                            })) else { return None; };
                                // No event id: the last successfully delivered cursor
                                // stays before the oversized primary record.
                                return Some((
                                    Ok(event),
                                    (pending, sent, next, gateway, store, filter, true),
                                ));
                            }
                            Err(_) => return None,
                        }
                    }
                }
            },
        );
        return Ok(axum::response::Sse::new(events)
            .keep_alive(axum::response::sse::KeepAlive::default())
            .into_response());
    }
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let (mut records, next) = read_live(
            &gateway,
            &store,
            &sources()?,
            &cursor,
            &filter,
            limit,
            health_references,
        )
        .await?;
        if !records.is_empty() || tokio::time::Instant::now() >= deadline {
            if expand_events {
                expand(&gateway, &mut records, &filter).await;
            }
            return Ok(Json(json!({ "data": records, "cursor": next.encode() })).into_response());
        }
        // Nothing yet: what was scanned past (filtered out) stays skipped.
        cursor = next;
        tokio::time::sleep(POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dp::Record;

    fn record(index: u64, at: i64, labels: &[(&str, &str)]) -> FeedRecord {
        FeedRecord {
            index,
            ordinal: 0,
            org_id: "g".into(),
            at_unix_ms: at,
            labels: labels
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            record: Record::ConfigApplied { version: index },
        }
    }

    #[tokio::test]
    async fn a_cursor_reads_each_record_once_in_order_across_shards() {
        let store = Store::open("memory://").unwrap();
        store
            .put_feed("shard-0", 1, &[record(1, 10, &[]), record(2, 30, &[])])
            .await
            .unwrap();
        store
            .put_feed("shard-1", 1, &[record(5, 20, &[("org", "a")])])
            .await
            .unwrap();
        let sources = vec!["shard-0".to_owned(), "shard-1".to_owned()];
        let all = Filter::default();
        let (page, cursor) = read(&store, &sources, &Cursor::default(), &all, 2)
            .await
            .unwrap();
        let times: Vec<i64> = page.iter().map(|r| r.record.at_unix_ms).collect();
        assert_eq!(times, vec![10, 20]);
        let (page, cursor) = read(&store, &sources, &cursor, &all, 10).await.unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].record.at_unix_ms, 30);
        let (page, _) = read(&store, &sources, &cursor, &all, 10).await.unwrap();
        assert!(page.is_empty());
        // Round trip through its text form.
        assert_eq!(Cursor::decode(&cursor.encode()).unwrap(), cursor);
    }

    #[tokio::test]
    async fn labels_filter_and_a_trimmed_cursor_is_a_gap() {
        let store = Store::open("memory://").unwrap();
        store
            .put_feed(
                "shard-0",
                1,
                &[
                    record(1, 10, &[("org", "a")]),
                    record(2, 11, &[("org", "b")]),
                ],
            )
            .await
            .unwrap();
        let sources = vec!["shard-0".to_owned()];
        let only_a = Filter {
            labels: [("org".to_owned(), "a".to_owned())].into(),
            ..Default::default()
        };
        let (page, cursor) = read(&store, &sources, &Cursor::default(), &only_a, 10)
            .await
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].record.labels["org"], "a");
        // Both were scanned: the cursor is past them.
        assert_eq!(cursor.0["shard-0"], (1, 2, 0));
        assert_eq!(trim(&store, "shard-0", Duration::ZERO).await.unwrap(), 1);
        let old = Cursor([("shard-0".to_owned(), (1, 1, 0))].into());
        let error = read(&store, &sources, &old, &Filter::default(), 10)
            .await
            .unwrap_err();
        assert_eq!(error.0, StatusCode::GONE);
    }

    #[tokio::test]
    async fn trimming_one_incarnation_does_not_mark_a_newer_one() {
        let store = Store::open("memory://").unwrap();
        store
            .put_feed("shard-0", 1, &[record(1, 10, &[])])
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(400)).await;
        store
            .put_feed("shard-0", 2, &[record(2, 20, &[])])
            .await
            .unwrap();
        assert_eq!(
            trim(&store, "shard-0", Duration::from_millis(200))
                .await
                .unwrap(),
            1
        );
        assert_eq!(trimmed(&store, "shard-0", 1).await, Some(2));
        assert_eq!(trimmed(&store, "shard-0", 2).await, None);
    }
    #[tokio::test]
    async fn stream_pages_cap_filtered_work_and_keep_cursor_progress() {
        let store = Store::open("memory://").unwrap();
        let page = crate::store::feed_replay::PAGE_RECORDS as u64;
        let rows: Vec<_> = (1..=page + 44)
            .map(|index| record(index, index as i64, &[]))
            .collect();
        // An archive holds at most one page of records.
        for archive in rows.chunks(page as usize) {
            store.put_feed("shard-0", 1, archive).await.unwrap();
        }
        let sources = vec!["shard-0".into()];
        let no_match = Filter {
            types: vec!["never".into()],
            ..Default::default()
        };
        let (first, cursor) = read(&store, &sources, &Cursor::default(), &no_match, 5000)
            .await
            .unwrap();
        assert!(first.is_empty());
        assert_eq!(cursor.0["shard-0"], (1, page, 0));
        let (next, cursor) = read(&store, &sources, &cursor, &Filter::default(), 5000)
            .await
            .unwrap();
        assert_eq!(next.len(), 44);
        assert_eq!(cursor.0["shard-0"], (1, page + 44, 0));
    }

    #[tokio::test]
    async fn a_reader_far_behind_catches_up_in_few_pages() {
        // Production, 2026-12-18: a 12-hour backlog replayed in 256-record
        // pages took about an hour. 40 archives of 1,000 records each, as the
        // once-a-minute archive writes them, now replay in ten pages.
        let store = Store::open("memory://").unwrap();
        for archive in 0..40u64 {
            let rows: Vec<_> = (1..=1000)
                .map(|n| {
                    let index = archive * 1000 + n;
                    record(index, index as i64, &[])
                })
                .collect();
            store.put_feed("shard-0", 1, &rows).await.unwrap();
        }
        let sources = vec!["shard-0".to_owned()];
        let (mut cursor, mut pages, mut read_rows) = (Cursor::default(), 0, 0);
        loop {
            let (page, next) = read(&store, &sources, &cursor, &Filter::default(), 4096)
                .await
                .unwrap();
            if page.is_empty() {
                break;
            }
            pages += 1;
            read_rows += page.len();
            cursor = next;
        }
        assert_eq!(read_rows, 40_000);
        assert!(pages <= 10, "{pages} pages");
    }

    #[tokio::test]
    async fn large_stream_records_page_without_skipping_same_index_ordinals() {
        let store = Store::open("memory://").unwrap();
        let rows: Vec<_> = (0..3)
            .map(|ordinal| FeedRecord {
                index: 7,
                ordinal,
                org_id: "g".into(),
                at_unix_ms: 100 - i64::from(ordinal),
                labels: Default::default(),
                record: crate::dp::Record::OrgEvent {
                    kind: "large".into(),
                    detail: "x".repeat(crate::store::feed_replay::PAGE_BYTES * 6 / 10),
                },
            })
            .collect();
        store.put_feed("shard-0", 1, &rows).await.unwrap();
        let sources = vec!["shard-0".into()];
        let mut cursor = Cursor::default();
        for ordinal in 0..3 {
            let (page, next) = read(&store, &sources, &cursor, &Filter::default(), 5000)
                .await
                .unwrap();
            assert_eq!(page.len(), 1);
            assert_eq!(page[0].record.ordinal, ordinal);
            cursor = next;
        }
        assert!(
            read(&store, &sources, &cursor, &Filter::default(), 5000)
                .await
                .unwrap()
                .0
                .is_empty()
        );
    }
}
