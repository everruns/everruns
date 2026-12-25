//! Bounded, read-index-backed private quota inventory and status.
use crate::api::Lookup;
use crate::node::Node;
use crate::schedule_quota::{Context, PAGE, Permit, RegistryToken};
use crate::state::{Placement, ShardId};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use everruns_contracts::typed_id::{ScheduleId, SessionId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
type Error = (StatusCode, String);

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct DirectoryQuery {
    pub org: String,
    pub after: Option<String>,
    pub revision: Option<u64>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct DirectoryView {
    pub registry: RegistryToken,
    pub shards: BTreeMap<ShardId, BTreeMap<crate::types::NodeId, String>>,
    pub config_revision: u64,
    pub limit: usize,
    pub used: Option<usize>,
    pub revision: u64,
    pub permits: Vec<Permit>,
    pub more: bool,
    pub next: Option<String>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct InventoryToken {
    pub shard: ShardId,
    pub incarnation: u64,
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InventoryQuery {
    pub org: String,
    pub expected: Option<InventoryToken>,
    pub after: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct InventoryPage {
    pub token: InventoryToken,
    pub rows: Vec<crate::execution::schedule_inventory::Row>,
    pub more: bool,
    pub next: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SessionQuery {
    pub schedule: Option<ScheduleId>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct SessionView {
    pub context: Context,
    pub active_protocol: u32,
    pub tenant: Option<String>,
    pub placement: Placement,
    pub importing: bool,
    pub restore_pending: bool,
    pub next_available: bool,
    pub reauthorization_required: bool,
    pub schedule: Option<everruns_contracts::runtime::session_schedule::SessionSchedule>,
}

pub(crate) fn router(node: Arc<Node>) -> Router {
    Router::new()
        .route("/shard/schedule-quota/directory", post(directory))
        .route("/shard/schedule-quota/inventory", post(inventory))
        .route("/shard/sessions/{session}/schedule-quota", post(session))
        .layer(axum::extract::DefaultBodyLimit::max(4096))
        .with_state(node)
}
async fn ready(node: &Node) -> Result<(), Error> {
    crate::api_files::read_barrier(node)
        .await
        .map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e.to_string()))
}
fn invalid(reason: impl ToString) -> Error {
    (StatusCode::CONFLICT, reason.to_string())
}

async fn directory(
    State(node): State<Arc<Node>>,
    Json(query): Json<DirectoryQuery>,
) -> Result<Json<DirectoryView>, Error> {
    ready(&node).await?;
    if query.org.len() > 256 || query.after.as_ref().is_some_and(|s| s.len() > 256) {
        return Err(invalid("quota query exceeds bounds"));
    }
    let state = node.shared.state.read();
    if state.active_protocol_version() < 4 {
        return Err(invalid(
            "finalize directory protocol4 before schedule quota",
        ));
    }
    if state.shards.len() > 1024
        || state.shards.values().any(|members| members.len() > 64)
        || crate::payload::encoded_len(&state.shards) > 1 << 20
    {
        return Err(invalid("quota registry metadata exceeds bounds"));
    }
    let config = state
        .orgs
        .orgs
        .get(&query.org)
        .ok_or((StatusCode::NOT_FOUND, "org not found".into()))?;
    if config.stopped() {
        return Err(invalid("org is stopped"));
    }
    let limit = crate::schedule_quota::cap(config).map_err(invalid)?;
    let ledger = config.schedule_quota.as_ref();
    let revision = ledger.map_or(0, |ledger| ledger.revision);
    if query.revision.is_some_and(|expected| expected != revision) {
        return Err(invalid("quota ledger changed while paging"));
    }
    let (permits, more, next) = match ledger {
        Some(ledger) => {
            use std::ops::Bound::{Excluded, Unbounded};
            let mut iter = ledger
                .permits
                .range((Excluded(query.after.unwrap_or_default()), Unbounded));
            let rows: Vec<_> = iter
                .by_ref()
                .take(PAGE)
                .map(|(key, permit)| (key.clone(), permit.clone()))
                .collect();
            let next = rows.last().map(|(key, _)| key.clone());
            (
                rows.into_iter().map(|(_, permit)| permit).collect(),
                iter.next().is_some(),
                next,
            )
        }
        None => (Vec::new(), false, None),
    };
    Ok(Json(DirectoryView {
        registry: RegistryToken {
            incarnation: state.incarnation.max(1),
            revision: state.registry_revision,
        },
        shards: state.shards.clone(),
        config_revision: config.credential_revision,
        limit,
        used: ledger.map(|ledger| ledger.permits.len()),
        revision,
        permits,
        more,
        next,
    }))
}
async fn inventory(
    State(node): State<Arc<Node>>,
    Json(query): Json<InventoryQuery>,
) -> Result<Json<InventoryPage>, Error> {
    ready(&node).await?;
    if query.org.len() > 256 || query.after.as_ref().is_some_and(|s| s.len() > 256) {
        return Err(invalid("quota inventory cursor exceeds bounds"));
    }
    let state = node.shared.state.read();
    if state.active_protocol_version() < 4 {
        return Err(invalid(
            "finalize every shard protocol4 before quota inventory",
        ));
    }
    let token = InventoryToken {
        shard: node.cfg.shard,
        incarnation: state.incarnation.max(1),
        revision: state
            .schedule_inventory
            .revision(&query.org)
            .map_err(invalid)?,
    };
    if query.expected.is_some_and(|expected| expected != token) {
        return Err(invalid("schedule inventory changed; retry all shards"));
    }
    let (rows, more, next) = state
        .schedule_inventory
        .page(&query.org, query.after.as_deref());
    Ok(Json(InventoryPage {
        token,
        rows,
        more,
        next,
    }))
}
async fn session(
    State(node): State<Arc<Node>>,
    Path(id): Path<String>,
    Json(query): Json<SessionQuery>,
) -> Result<Json<Lookup<SessionView>>, Error> {
    let id: SessionId = crate::gateway::parse(&id)?;
    ready(&node).await?;
    let state = node.shared.state.read();
    let view = match state.sessions.get(&id) {
        Some(session) => {
            let schedule = query
                .schedule
                .and_then(|id| session.platform.schedules.get(&id.to_string()).cloned());
            if crate::payload::encoded_len(&schedule) > 1 << 20 {
                return Err(invalid("schedule row exceeds quota read budget"));
            }
            Lookup::Here(SessionView {
                context: Context::of(session, state.incarnation),
                active_protocol: state.active_protocol_version(),
                tenant: session.tenant.clone(),
                placement: session.placement,
                importing: session.importing,
                restore_pending: session.revert_pending.is_some(),
                next_available: session.next_mutation_revision().is_some(),
                reauthorization_required: query.schedule.is_some_and(|id| {
                    session
                        .platform
                        .quota_reauthorization_required
                        .contains_key(&id.to_string())
                }),
                schedule,
            })
        }
        None => match state.forwarded.get(&id) {
            Some(left) => Lookup::Moved { shard: left.shard },
            None => Lookup::Missing,
        },
    };
    Ok(Json(view))
}
