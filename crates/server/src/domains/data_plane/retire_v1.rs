//! Moving what v1 still holds onto data plane v2, on its own: the step that
//! lets an install drop its v1 workers.
//!
//! Decisions:
//! - Automatic (user, 2026-12-10). A server with a default data plane
//!   ([`DefaultDataPlane`]) moves every org still on v1 there, and every
//!   session v1 still holds, the same move `everruns-server dataplane move-orgs`
//!   runs ([`moves::move_session`]). It was proven on every hosted org
//!   (2026-12-09/10), keeps each session's id, record and history, and is
//!   resumable, so an upgrade needs no operator step. An org already on
//!   another data plane has its sessions moved there.
//! - A cluster job ([`job`]), not a loop on every replica: two replicas
//!   resuming the same switched move would import it twice. A run stops
//!   taking sessions after [`BUDGET`], so runs do not overlap.
//! - Archived sessions stay where they are, readable from the control
//!   plane's database; one unarchived later is moved by the next run.
//! - A turn no worker will finish is ended. With no v1 worker left, a
//!   session `active` or runnable with no live lease never idles, and a
//!   move waits for idle. Once nothing has touched it for
//!   [`STRANDED_AFTER`] (a worker leases a runnable session in seconds),
//!   the job records the cancel a person would ([`record_cancel_without_turn`])
//!   and moves the session; its next message runs on the shard. A turn a
//!   worker still holds is waited for. A turn waiting on tool results is
//!   left to the tool result timeout, which ends or resumes it.
//! - What the data plane refuses stays on v1 untouched and is logged once
//!   per reason per replica, not every run.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use everruns_contracts::typed_id::SessionId;

use super::default_plane::DefaultDataPlane;
use super::moves::{self, Moved};
use super::{ControlPlane, enable_org};
use crate::domains::sessions::commands::record_cancel_without_turn;
use crate::services::EventService;
use crate::storage::ActorCancel;

/// How often the job runs.
pub const EVERY: Duration = Duration::from_secs(120);
/// How long one run takes sessions before it leaves the rest to the next.
pub const BUDGET: Duration = Duration::from_secs(60);
/// How long a turn no worker holds may sit untouched before it is ended.
pub const STRANDED_AFTER: chrono::TimeDelta = chrono::TimeDelta::minutes(2);
/// How long a move waits for a turn that started just before its switch.
const DRAIN: Duration = Duration::from_secs(10);
/// Orgs read per run.
const ORGS: i64 = 500;
/// Sessions read per page.
const PAGE: i64 = 200;

const SCHEDULE: &str = "retire-data-plane-v1";
const ACTIVITY: &str = "retire_data_plane_v1";

/// What one run did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Retired {
    /// Orgs put on the default data plane.
    pub enabled: usize,
    pub moved: usize,
    /// Turns no worker would finish, ended so their sessions could move.
    pub ended: usize,
    /// Sessions left for a later run: a worker holds their turn, they wait
    /// on tool results, or they were touched too recently.
    pub waiting: usize,
    /// Refused by the data plane or failed; logged with the reason.
    pub failed: usize,
    /// The run stopped at its budget with orgs left.
    pub out_of_time: bool,
}

/// Whether a v1 session can move now.
#[derive(Debug, PartialEq, Eq)]
enum Turn {
    Idle,
    /// A worker runs it, it waits on tool results, or it may still start.
    Waiting(String),
    /// Nothing will ever finish it.
    Stranded,
}

async fn turn(cp: &ControlPlane, session: SessionId, org_id: i64) -> anyhow::Result<Turn> {
    let Some(row) = cp.db.get_session(org_id, session).await? else {
        return Ok(Turn::Idle);
    };
    if row.status == "waiting_for_tool_results" {
        return Ok(Turn::Waiting("waiting on tool results".into()));
    }
    let now = chrono::Utc::now();
    let actor = cp.db.get_session_actor(session).await?;
    if let Some(actor) = &actor
        && actor.lease_holder.is_some()
        && actor.lease_expires_at.is_some_and(|at| at > now)
    {
        return Ok(Turn::Waiting("a worker runs its turn".into()));
    }
    let pending = actor
        .as_ref()
        .is_some_and(|a| a.runnable_since.is_some() || a.consumed_seq < a.inbox_seq);
    if row.status != "active" && !pending {
        return Ok(Turn::Idle);
    }
    let touched = [
        Some(row.updated_at),
        actor.as_ref().and_then(|a| a.runnable_since),
        actor.as_ref().and_then(|a| a.lease_expires_at),
    ]
    .into_iter()
    .flatten()
    .max()
    .unwrap_or(row.updated_at);
    if now - touched < STRANDED_AFTER {
        return Ok(Turn::Waiting("its turn may still start".into()));
    }
    Ok(Turn::Stranded)
}

/// End `session`'s stranded v1 turn as a person's cancel would. `false`
/// when a worker took it meanwhile.
async fn end_turn(
    cp: &ControlPlane,
    events: &EventService,
    org_id: i64,
    session: SessionId,
) -> anyhow::Result<bool> {
    if cp.db.request_session_actor_cancel(session).await? == ActorCancel::Requested {
        return Ok(false);
    }
    let locale = cp
        .db
        .get_session(org_id, session)
        .await?
        .and_then(|row| row.locale);
    record_cancel_without_turn(&cp.db, events, session, locale.as_deref()).await;
    cp.db.set_session_status(org_id, session, "idle").await?;
    Ok(true)
}

/// Only scheduling hints. A restart may repeat a scan, never skip a move.
/// Rotate even on refusal, and remember interrupted scans of large orgs.
#[derive(Default)]
pub(super) struct Progress {
    last_org: std::sync::atomic::AtomicI64,
    sessions: parking_lot::Mutex<HashMap<i64, uuid::Uuid>>,
    reasons: Mutex<HashMap<SessionId, String>>,
}

/// Log `reason` for `session` unless this replica already did.
fn report_once(seen: &Mutex<HashMap<SessionId, String>>, session: SessionId, reason: String) {
    let mut seen = seen.lock().unwrap_or_else(|e| e.into_inner());
    if seen.get(&session) != Some(&reason) {
        tracing::warn!(%session, %reason, "v1 session not moved");
        seen.insert(session, reason);
    }
}

/// One run: put every org v1 still holds on `plane` (or its own data plane)
/// and move its sessions, until `budget` runs out.
pub(super) async fn run(
    cp: &ControlPlane,
    plane: &DefaultDataPlane,
    events: &EventService,
    budget: Duration,
    progress: &Progress,
) -> anyhow::Result<Retired> {
    let deadline = Instant::now() + budget;
    let mut out = Retired::default();
    use std::sync::atomic::Ordering;
    let orgs = cp
        .db
        .dp_orgs_on_v1(progress.last_org.load(Ordering::Relaxed), ORGS)
        .await?;
    if orgs.is_empty() {
        return Ok(out);
    }
    cp.db
        .dp_upsert_data_plane(&plane.id, &plane.url, &plane.url)
        .await?;
    for org_id in orgs {
        if Instant::now() >= deadline {
            out.out_of_time = true;
            break;
        }
        progress.last_org.store(org_id, Ordering::Relaxed);
        if cp.db.dp_org(org_id).await?.is_none() {
            if let Err(error) = enable_org(cp, org_id, &plane.id).await {
                tracing::warn!(org_id, error = %format!("{error:#}"), "v1 org not placed");
                out.failed += 1;
                continue;
            }
            tracing::info!(org_id, data_plane = %plane.id, "v1 org placed on the default data plane");
            out.enabled += 1;
        }
        let mut after = progress.sessions.lock().remove(&org_id).unwrap_or_default();
        'pages: loop {
            let page = cp.db.dp_v1_sessions(org_id, false, after, PAGE).await?;
            if page.is_empty() {
                break;
            }
            for id in page {
                if Instant::now() >= deadline {
                    out.out_of_time = true;
                    progress.sessions.lock().insert(org_id, after);
                    break 'pages;
                }
                after = id;
                let session = SessionId::from_uuid(id);
                match turn(cp, session, org_id).await? {
                    Turn::Idle => {}
                    Turn::Waiting(_) => {
                        out.waiting += 1;
                        continue;
                    }
                    Turn::Stranded => {
                        if !end_turn(cp, events, org_id, session).await? {
                            out.waiting += 1;
                            continue;
                        }
                        tracing::info!(org_id, %session, "v1 turn no worker would finish ended");
                        out.ended += 1;
                    }
                }
                match moves::move_session(cp, org_id, session, DRAIN).await {
                    Ok(Moved::Done(report)) => {
                        tracing::info!(
                            org_id,
                            %session,
                            messages = report.messages,
                            left_behind = report.left_behind.len(),
                            "v1 session moved"
                        );
                        out.moved += 1;
                    }
                    Ok(Moved::Skipped(reason)) if reason.starts_with("already") => {}
                    Ok(Moved::Skipped(_)) => out.waiting += 1,
                    Ok(Moved::Refused(reason)) => {
                        report_once(&progress.reasons, session, format!("refused: {reason}"));
                        out.failed += 1;
                    }
                    Err(error) => {
                        report_once(&progress.reasons, session, format!("{error:#}"));
                        out.failed += 1;
                    }
                }
            }
        }
    }
    Ok(out)
}

/// The cluster job, or a disabled one without a default data plane: then
/// nothing can take v1's sessions, and the server says so at start.
pub fn job(
    cp: Option<ControlPlane>,
    events: Arc<EventService>,
) -> crate::background::cluster_jobs::ClusterJob {
    let disabled = crate::background::cluster_jobs::ClusterJob::disabled(SCHEDULE, ACTIVITY);
    let Some(cp) = cp else { return disabled };
    let Some(plane) = DefaultDataPlane::from_env() else {
        tracing::error!(
            "no default data plane (EVERRUNS_DEFAULT_DATA_PLANE_URL with EVERRUNS_DP_KEY and \
             EVERRUNS_DP_TOKEN): organizations still on data plane v1 are not moved, and v1 \
             is gone, so their sessions do not run"
        );
        return disabled;
    };
    let seen = Arc::new(Progress::default());
    crate::background::cluster_jobs::ClusterJob::every(
        SCHEDULE,
        ACTIVITY,
        "Moves organizations and sessions still on data plane v1 to data plane v2.",
        EVERY,
        move || {
            let (cp, plane, events, seen) =
                (cp.clone(), plane.clone(), events.clone(), seen.clone());
            Box::pin(async move {
                match run(&cp, &plane, &events, BUDGET, &seen).await {
                    // Sessions that only wait would log every run otherwise.
                    Ok(done) if done.enabled + done.moved + done.ended > 0 => {
                        tracing::info!(?done, "data plane v1 retirement run");
                    }
                    Ok(done) => tracing::debug!(?done, "data plane v1 retirement run"),
                    Err(error) => {
                        tracing::warn!(error = %format!("{error:#}"), "data plane v1 retirement run failed");
                    }
                }
            })
        },
    )
}
