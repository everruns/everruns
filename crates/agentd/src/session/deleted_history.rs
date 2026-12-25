//! Immutable private history custody for feed pointers after public deletion.
//! Deleted sessions never retain executable state, secrets, files or parsed events.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use everruns_contracts::dataplane::{
    SESSION_EVENTS_MAX_BYTES, SESSION_EVENTS_MAX_ROWS, SessionEventPage, SessionEventRow,
};
use everruns_contracts::typed_id::SessionId;
use serde::{Deserialize, Serialize};

use crate::api::Lookup;
use crate::gateway::{Gateway, parse};
use crate::node::Node;
use crate::state::{Command, Response};
use crate::store::SegRef;

type ApiError = (StatusCode, String);
pub(crate) const RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeletedHistory {
    pub tenant: Option<String>,
    pub generation: u64,
    pub branch: u64,
    pub segments: Vec<SegRef>,
    pub through: i32,
    pub expires_ms: Option<i64>,
}

/// The fleet-token listener calls this only after a directory reservation.
/// Every page is stored and replicated before progress advances, so a crash
/// resumes from its last immutable page rather than losing feed-owned history.
pub(crate) async fn delete_copy(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
) -> Result<Json<bool>, ApiError> {
    let session = parse(&session)?;
    let failure = |error: anyhow::Error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string());
    let (prepared, _) = node
        .propose(Command::DeletePrepare { session })
        .await
        .map_err(failure)?;
    if !matches!(prepared, Response::Ok | Response::Duplicate) {
        return Err((
            StatusCode::CONFLICT,
            format!("delete prepare refused: {prepared:?}"),
        ));
    }
    loop {
        let next = {
            let state = node.shared.state.read();
            state.sessions.get(&session).map(|live| {
                let cursor = state
                    .deleted_history
                    .get(&session)
                    .map_or(0, |history| history.through);
                (
                    cursor,
                    live.last_sequence().unwrap_or(0),
                    live.branch,
                    state.incarnation,
                )
            })
        };
        let Some((cursor, last, branch, incarnation)) = next else {
            break;
        };
        if cursor >= last {
            break;
        }
        let mut page = node
            .shared
            .read_events_page(session, cursor, last, SESSION_EVENTS_MAX_BYTES)
            .await
            .ok_or((StatusCode::CONFLICT, "delete source disappeared".into()))?
            .map_err(failure)?;
        node.shared
            .resolved(session, &mut page.events)
            .await
            .map_err(failure)?;
        if page.events.is_empty() {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "delete history has an unexpected gap".into(),
            ));
        }
        let mut pack = crate::packs::PackBuilder::new(crate::packs::PackId::new(
            node.cfg.shard,
            incarnation,
            node.cfg.node_id,
        ));
        let seg = pack.add(&page.events, branch).map_err(failure)?;
        node.cfg.store.put_pack(pack).await.map_err(failure)?;
        node.cfg
            .store
            .pin_deleted_history(session, seg)
            .await
            .map_err(failure)?;
        let (stored, _) = node
            .propose(Command::DeleteHistoryPart {
                session,
                seg,
                now_ms: crate::node::now_ms(),
                standalone: node
                    .gateway
                    .get()
                    .is_some_and(|gateway| gateway.install().is_some()),
            })
            .await
            .map_err(failure)?;
        if !matches!(stored, Response::Ok | Response::Duplicate) {
            return Err((
                StatusCode::CONFLICT,
                format!("delete history refused: {stored:?}"),
            ));
        }
    }
    let (deleted, _) = node
        .propose(Command::DeleteSession {
            session,
            now_ms: crate::node::now_ms(),
        })
        .await
        .map_err(failure)?;
    if matches!(deleted, Response::Frozen) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "deletion is fenced and waiting for original feed custody; retry DELETE".into(),
        ));
    }
    if !matches!(deleted, Response::Ok | Response::Duplicate) {
        return Err((StatusCode::CONFLICT, format!("delete refused: {deleted:?}")));
    }
    let tenant = node
        .shared
        .state
        .read()
        .deleted_history
        .get(&session)
        .and_then(|history| history.tenant.clone());
    if let Some(tenant) = tenant {
        let gateway = node.gateway.get().ok_or((
            StatusCode::SERVICE_UNAVAILABLE,
            "no gateway for scoped credential cleanup".into(),
        ))?;
        crate::scoped_records::cleanup(gateway, &tenant, session).await?;
    }
    Ok(Json(true))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FeedQuery {
    pub org: Option<String>,
    pub feed_source: Option<String>,
    pub feed_incarnation: Option<u64>,
    pub feed_index: Option<u64>,
    pub feed_ordinal: Option<u32>,
    pub history_branch: Option<u64>,
    pub custody_sha256: Option<String>,
    #[serde(default = "first")]
    pub from: i32,
    #[serde(default = "last")]
    pub to: i32,
    #[serde(default)]
    pub types: String,
    pub paged: Option<u8>,
    #[serde(default)]
    pub raw: bool,
}
fn first() -> i32 {
    1
}
fn last() -> i32 {
    i32::MAX
}

/// CP clients read the flattened page. Standalone stream expansion requests
/// the original public envelopes too, preserving their metadata and `type`.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct CustodyPage {
    #[serde(flatten)]
    pub page: SessionEventPage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_events: Option<Vec<serde_json::Value>>,
    /// Node-to-gateway metadata, removed from the external page body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_row_bytes: Option<u64>,
}

/// Internal only. Exact org binding is checked again at the node, even though
/// the fleet caller authenticated at the gateway. Public org/session JWTs do
/// not authorize this listener or the control-plane link route.
pub(crate) async fn page(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Query(query): Query<FeedQuery>,
) -> Result<Json<Lookup<CustodyPage>>, ApiError> {
    let session = parse(&session)?;
    let org = query
        .org
        .as_deref()
        .ok_or((StatusCode::BAD_REQUEST, "org required".into()))?;
    if query.from < 1
        || query.to < query.from
        || query.types.len() > 4096
        || query.paged.is_some_and(|paged| paged != 1)
    {
        return Err((StatusCode::BAD_REQUEST, "invalid feed history range".into()));
    }
    if query
        .immutable()
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?
    {
        // Immutable escrow belongs to the original incarnation. No current
        // placement, live session or current-shard ReadIndex is required.
        return crate::event_custody::read(&node.cfg.store, org, session, &query)
            .await
            .map(|page| Json(page.map_or(Lookup::Missing, Lookup::Here)))
            .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()));
    }
    crate::api_files::read_barrier(&node)
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    // THREAT[TM-TENANT-029]: transport identity never substitutes for the
    // exact tenant binding on the retained descriptor or live authority.
    let source = {
        let state = node.shared.state.read();
        if let Some(live) = state.sessions.get(&session) {
            if live.tenant.as_deref() != Some(org) {
                return Ok(Json(Lookup::Missing));
            }
            None
        } else if let Some(history) = state.deleted_history.get(&session) {
            if history.tenant.as_deref() != Some(org) {
                return Ok(Json(Lookup::Missing));
            }
            if history
                .expires_ms
                .is_some_and(|expires| expires < crate::node::now_ms())
            {
                return Err((
                    StatusCode::GONE,
                    "deleted feed history retention expired".into(),
                ));
            }
            Some(history.clone())
        } else {
            return Ok(Json(Lookup::Missing));
        }
    };
    let wanted: Vec<_> = query
        .types
        .split(',')
        .filter(|kind| !kind.is_empty())
        .collect();
    let mut cursor = query.from - 1;
    let mut result = CustodyPage {
        page: SessionEventPage::default(),
        raw_events: query.raw.then(Vec::new),
        max_row_bytes: None,
    };
    let mut bytes = 0usize;
    loop {
        let (events, more) = match &source {
            Some(history) => {
                let end = query.to.min(history.through);
                let Some(seg) = history
                    .segments
                    .iter()
                    .find(|seg| seg.to > cursor && seg.from <= end)
                else {
                    break;
                };
                let events = node
                    .cfg
                    .store
                    .load(session, &[*seg], cursor + 1, seg.to.min(end))
                    .await
                    .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
                (events, seg.to < end)
            }
            None => {
                let Some(page) = node
                    .shared
                    .read_events_page(session, cursor, query.to, SESSION_EVENTS_MAX_BYTES)
                    .await
                else {
                    return Ok(Json(Lookup::Missing));
                };
                let mut page =
                    page.map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
                node.shared
                    .resolved(session, &mut page.events)
                    .await
                    .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
                (page.events, page.more)
            }
        };
        let mut advanced = false;
        for event in events {
            let Some(sequence) = event.sequence else {
                continue;
            };
            if sequence <= cursor || sequence > query.to {
                continue;
            }
            if event.event_type.ends_with(".delta")
                || (!wanted.is_empty()
                    && !wanted.contains(&"*")
                    && !wanted.contains(&event.event_type.as_str()))
            {
                cursor = sequence;
                advanced = true;
                continue;
            }
            let public = serde_json::to_value(event.clone().into_public())
                .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
            let row = SessionEventRow {
                id: event.id.to_string(),
                sequence,
                event_type: event.event_type,
                ts: event.ts,
                context: public["context"].clone(),
                data: public["data"].clone(),
            };
            let size = serde_json::to_vec(&row)
                .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
                .len();
            let size = if query.raw {
                size.max(
                    serde_json::to_vec(&public)
                        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
                        .len(),
                )
            } else {
                size
            };
            if result.page.events.len() >= SESSION_EVENTS_MAX_ROWS
                || (!result.page.events.is_empty()
                    && bytes.saturating_add(size) > SESSION_EVENTS_MAX_BYTES)
            {
                result.page.more = true;
                return Ok(Json(Lookup::Here(result)));
            }
            bytes = bytes.saturating_add(size);
            cursor = sequence;
            advanced = true;
            result.page.events.push(row);
            if let Some(events) = &mut result.raw_events {
                events.push(public);
            }
        }
        if !more {
            break;
        }
        if !advanced {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "feed history page did not advance".into(),
            ));
        }
    }
    Ok(Json(Lookup::Here(result)))
}

/// Deleted placement no longer locates an owner; search fleet members with
/// bounded concurrency and retain one bounded page. Old forwarding copies may
/// answer Missing; every usable answer independently enforces the tenant.
pub(crate) async fn gateway_page(
    State(gateway): State<Arc<Gateway>>,
    Path((org, session)): Path<(String, String)>,
    Query(mut query): Query<FeedQuery>,
) -> Result<Json<CustodyPage>, ApiError> {
    use futures::StreamExt;
    let session: SessionId = parse(&session)?;
    query.org = Some(org);
    if query.from < 1
        || query.to < query.from
        || query.types.len() > 4096
        || query.paged.is_some_and(|paged| paged != 1)
    {
        return Err((StatusCode::BAD_REQUEST, "invalid feed history range".into()));
    }
    let immutable = query
        .immutable()
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let path = {
        let mut encoded = url::form_urlencoded::Serializer::new(String::new());
        if immutable {
            let (
                Some(source),
                Some(incarnation),
                Some(index),
                Some(ordinal),
                Some(branch),
                Some(digest),
            ) = (
                query.feed_source.as_deref(),
                query.feed_incarnation,
                query.feed_index,
                query.feed_ordinal,
                query.history_branch,
                query.custody_sha256.as_deref(),
            )
            else {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "feed escrow context must be complete".into(),
                ));
            };
            encoded
                .append_pair("feed_source", source)
                .append_pair("feed_incarnation", &incarnation.to_string())
                .append_pair("feed_index", &index.to_string())
                .append_pair("feed_ordinal", &ordinal.to_string())
                .append_pair("history_branch", &branch.to_string())
                .append_pair("custody_sha256", digest);
        }
        encoded
            .append_pair("org", query.org.as_deref().unwrap_or_default())
            .append_pair("from", &query.from.to_string())
            .append_pair("to", &query.to.to_string())
            .append_pair("types", &query.types)
            .append_pair("paged", "1")
            .append_pair("raw", if query.raw { "true" } else { "false" });
        format!("/shard/feed-events/{session}?{}", encoded.finish())
    };
    if !immutable && let Ok(shard) = gateway.locate(session).await {
        let report: crate::inspect::ShardReport =
            gateway.call(shard, "/shard/inspect", None).await?;
        if report.max_protocol_version < 4 {
            legacy_read_barrier(&gateway, shard).await?;
            return legacy_page(&gateway, session, &query).await.map(Json);
        }
        match gateway
            .call::<Lookup<CustodyPage>>(shard, &path, None)
            .await?
        {
            Lookup::Here(page) => return Ok(Json(page)),
            Lookup::Missing | Lookup::Moved { .. } => {}
        }
    }
    gateway.refresh_registry().await;
    let shards: Vec<_> = gateway.topology()?.shards.keys().copied().collect();
    let mut reads = futures::stream::iter(shards)
        .map(|shard| {
            let path = path.clone();
            let gateway = gateway.clone();
            async move {
                gateway
                    .call::<Lookup<CustodyPage>>(shard, &path, None)
                    .await
            }
        })
        .buffer_unordered(8);
    let mut best: Option<CustodyPage> = None;
    let mut failure = None;
    while let Some(reply) = reads.next().await {
        match reply {
            Ok(Lookup::Here(page))
                if best.as_ref().is_none_or(|current| {
                    current.page.events.last().map(|row| row.sequence)
                        < page.page.events.last().map(|row| row.sequence)
                }) =>
            {
                best = Some(page)
            }
            Ok(_) => {}
            Err(error) => failure = Some(error),
        }
    }
    match best {
        Some(page) => Ok(Json(page)),
        None => Err(failure.unwrap_or((StatusCode::NOT_FOUND, "feed history not found".into()))),
    }
}

// Explicit previous-reader fallback only. Auth, transport and private-route
// errors never select a weaker public history path.
async fn legacy_page(
    gateway: &Arc<Gateway>,
    session: SessionId,
    query: &FeedQuery,
) -> Result<CustodyPage, ApiError> {
    if gateway.session_tenant(session).await?.as_deref() != query.org.as_deref() {
        return Err((StatusCode::NOT_FOUND, "feed history not found".into()));
    }
    let wanted: Vec<_> = query
        .types
        .split(',')
        .filter(|kind| !kind.is_empty())
        .collect();
    let mut result = CustodyPage {
        page: SessionEventPage::default(),
        raw_events: query.raw.then(Vec::new),
        max_row_bytes: None,
    };
    let mut bytes = 0usize;
    crate::gateway_v1::each_event_page(gateway, session, query.from - 1, query.to, |events| {
        for event in events {
            let Some(sequence) = event.sequence else {
                continue;
            };
            if event.event_type.ends_with(".delta")
                || (!wanted.is_empty()
                    && !wanted.contains(&"*")
                    && !wanted.contains(&event.event_type.as_str()))
            {
                continue;
            }
            // Event and row consist only of serializable data.
            let public = serde_json::to_value(event.clone().into_public())
                .unwrap_or(serde_json::Value::Null);
            let row = SessionEventRow {
                id: event.id.to_string(),
                sequence,
                event_type: event.event_type,
                ts: event.ts,
                context: public["context"].clone(),
                data: public["data"].clone(),
            };
            let size = serde_json::to_vec(&row).map_or(usize::MAX, |value| value.len());
            let size = if query.raw {
                size.max(serde_json::to_vec(&public).map_or(usize::MAX, |value| value.len()))
            } else {
                size
            };
            if result.page.events.len() >= SESSION_EVENTS_MAX_ROWS
                || (!result.page.events.is_empty()
                    && bytes.saturating_add(size) > SESSION_EVENTS_MAX_BYTES)
            {
                result.page.more = true;
                return false;
            }
            bytes = bytes.saturating_add(size);
            result.page.events.push(row);
            if let Some(events) = &mut result.raw_events {
                events.push(public);
            }
        }
        true
    })
    .await?;
    Ok(result)
}

// The previous node page API did not take ReadIndex. Before using it, wait
// for every candidate reader to hold the quorum's index, so a lagging
// follower cannot turn a durable pointer into a false empty completion.
async fn legacy_read_barrier(
    gateway: &Gateway,
    shard: crate::state::ShardId,
) -> Result<(), ApiError> {
    use std::time::Duration;
    let index: u64 = gateway.call(shard, "/shard/read-index", None).await?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
    let http = crate::api::shard_http::ShardHttp::new(client, gateway.link_token());
    let topology = gateway.topology()?;
    let members = topology.shards.get(&shard).ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "shard membership unavailable".into(),
    ))?;
    for addr in members.values() {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let response = http
                .get(format!("http://{addr}/shard/inspect"))
                .send()
                .await
                .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
            let report = response
                .error_for_status()
                .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?
                .json::<crate::inspect::ShardReport>()
                .await
                .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?;
            if report.applied >= index {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    "previous-version feed reader has not caught up".into(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
    Ok(())
}

/// External authenticated reader. A jumbo row stays valid, and the receiver
/// can reserve a bounded spool/decode slot using the manifest's exact bound.
pub(crate) async fn gateway_http(
    state: State<Arc<Gateway>>,
    path: Path<(String, String)>,
    query: Query<FeedQuery>,
) -> Result<axum::response::Response, ApiError> {
    let Json(page) = gateway_page(state, path, query).await?;
    http_page(page)
}

pub(crate) fn http_page(mut page: CustodyPage) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;
    let bound = page.max_row_bytes.take();
    let bytes = serde_json::to_vec(&page)
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let length = bytes.len();
    let mut response = bytes.into_response();
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    response.headers_mut().insert(
        axum::http::header::CONTENT_LENGTH,
        axum::http::HeaderValue::from(length),
    );
    if let Some(bound) = bound {
        response.headers_mut().insert(
            "x-everruns-feed-max-row-bytes",
            axum::http::HeaderValue::from(bound),
        );
    }
    Ok(response)
}
