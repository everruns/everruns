//! Two-phase capacity admission. Never release an uncertain write merely because
//! one read did not see it: fence its causal revision first, then release by token.
use crate::api::Lookup;
use crate::execution::schedule_quota_api::{
    DirectoryQuery, DirectoryView, InventoryPage, InventoryQuery, InventoryToken, SessionQuery,
    SessionView,
};
use crate::gateway::Gateway;
use crate::platform::Op;
use crate::schedule_quota::{Context, DirectoryOp, Permit};
use crate::state::{Command, Placement, Response, SessionState, ShardId};
use axum::http::StatusCode;
use everruns_contracts::typed_id::{EventId, ScheduleId, SessionId};
use serde_json::{Value, json};
use std::collections::BTreeMap;
type Error = (StatusCode, String);
fn unavailable(reason: impl ToString) -> Error {
    (StatusCode::SERVICE_UNAVAILABLE, reason.to_string())
}
fn conflict(reason: impl ToString) -> Error {
    (StatusCode::CONFLICT, reason.to_string())
}

async fn directory(
    gateway: &Gateway,
    org: &str,
    after: Option<String>,
    revision: Option<u64>,
) -> Result<DirectoryView, Error> {
    let shard = gateway.directory_shard()?;
    gateway
        .call(
            shard,
            "/shard/schedule-quota/directory",
            Some(&json!(DirectoryQuery {
                org: org.into(),
                after,
                revision
            })),
        )
        .await
}
async fn all_permits(gateway: &Gateway, org: &str) -> Result<(DirectoryView, Vec<Permit>), Error> {
    let first = directory(gateway, org, None, None).await?;
    let mut permits = first.permits.clone();
    let mut more = first.more;
    let mut after = first.next.clone();
    while more {
        let page = directory(gateway, org, after.clone(), Some(first.revision)).await?;
        if permits.len() + page.permits.len() > crate::schedule_quota::MAX_CAP {
            return Err(unavailable("quota permit response exceeds limit"));
        }
        permits.extend(page.permits);
        more = page.more;
        if more && page.next <= after {
            return Err(unavailable("quota permit cursor did not advance"));
        }
        after = page.next;
    }
    Ok((first, permits))
}
async fn inventory(
    gateway: &Gateway,
    shard: ShardId,
    org: &str,
    expected: Option<InventoryToken>,
    after: Option<String>,
) -> Result<InventoryPage, Error> {
    gateway
        .call(
            shard,
            "/shard/schedule-quota/inventory",
            Some(&json!(InventoryQuery {
                org: org.into(),
                expected,
                after
            })),
        )
        .await
}
async fn quota(gateway: &Gateway, org: &str, operation: DirectoryOp) -> Result<Response, Error> {
    gateway
        .propose(
            gateway.directory_shard()?,
            &Command::ScheduleQuota {
                org: org.into(),
                operation,
                now_ms: crate::node::now_ms(),
            },
        )
        .await
}
fn accepted(response: Response) -> Result<(), Error> {
    match response {
        Response::Ok | Response::Duplicate => Ok(()),
        Response::Rejected { reason } => Err(conflict(reason)),
        other => Err(unavailable(format!("quota refused: {other:?}"))),
    }
}

/// Every start token is captured before any final token. Identity membership is
/// stable across the intersecting intervals; only then may bootstrap commit its
/// directory registry/config CAS. All post4 active increases need reservations.
pub(crate) async fn ensure(gateway: &Gateway, org: &str) -> Result<DirectoryView, Error> {
    gateway.refresh_registry().await;
    let initial = directory(gateway, org, None, None).await?;
    if initial.used.is_some() {
        return Ok(initial);
    }
    if initial.shards.is_empty() {
        return Err(unavailable("schedule quota registry is not ready"));
    }
    let mut tokens = BTreeMap::new();
    for &shard in initial.shards.keys() {
        tokens.insert(
            shard,
            inventory(gateway, shard, org, None, None).await?.token,
        );
    }
    let mut existing = BTreeMap::new();
    for (&shard, &token) in &tokens {
        let mut after = None;
        loop {
            let page = inventory(gateway, shard, org, Some(token), after.clone()).await?;
            for row in page.rows {
                let permit = Permit {
                    org: org.into(),
                    session: row.session,
                    schedule: row.schedule,
                    request: EventId::new(),
                    context: Context {
                        incarnation: token.incarnation,
                        generation: row.generation,
                        branch: row.branch,
                        revision: row.revision,
                    },
                    reserved_at_ms: 0,
                    bootstrap: true,
                };
                existing.entry(permit.key()).or_insert(permit);
                if existing.len() > initial.limit {
                    return Err(unavailable(format!(
                        "at least{} existing active schedules exceed the trusted org cap{}; cancel existing schedules before enabling quota",
                        existing.len(),
                        initial.limit
                    )));
                }
            }
            if !page.more {
                break;
            }
            if page.next <= after {
                return Err(unavailable("quota inventory cursor did not advance"));
            }
            after = page.next;
        }
    }
    for (&shard, &token) in &tokens {
        inventory(gateway, shard, org, Some(token), None).await?;
    }
    accepted(
        quota(
            gateway,
            org,
            DirectoryOp::Bootstrap {
                registry: initial.registry,
                shards: initial.shards.keys().copied().collect(),
                config_revision: initial.config_revision,
                existing: existing.into_values().collect(),
            },
        )
        .await?,
    )?;
    directory(gateway, org, None, None).await
}

pub(crate) async fn view(
    gateway: &Gateway,
    session: SessionId,
    schedule: Option<ScheduleId>,
) -> Result<SessionView, Error> {
    gateway
        .with_shard(session, |shard| {
            let body = json!(SessionQuery { schedule });
            async move {
                gateway
                    .call::<Lookup<SessionView>>(
                        shard,
                        &format!("/shard/sessions/{session}/schedule-quota"),
                        Some(&body),
                    )
                    .await
            }
        })
        .await
}
async fn session_propose(
    gateway: &Gateway,
    session: SessionId,
    command: Command,
) -> Result<Response, Error> {
    gateway
        .with_shard(session, |shard| {
            let command = command.clone();
            async move {
                Ok(match gateway.propose(shard, &command).await? {
                    Response::Moved { shard } => Lookup::Moved { shard },
                    Response::NotFound => Lookup::Missing,
                    response => Lookup::Here(response),
                })
            }
        })
        .await
}
fn active(view: &SessionView) -> bool {
    view.schedule
        .as_ref()
        .is_some_and(|schedule| schedule.enabled && schedule.deleted_at.is_none())
}

async fn release(gateway: &Gateway, permit: &Permit) -> Result<(), Error> {
    // A generic Missing is never a deletion proof. All replica tombstones must
    // be confirmed before released capacity can be reused by another session.
    if gateway.placement(permit.session).await?.is_none() {
        let http = crate::api::shard_http::ShardHttp::new(
            reqwest::Client::builder()
                .no_proxy()
                .build()
                .map_err(unavailable)?,
            gateway.link_token(),
        );
        let topology = gateway.topology()?;
        crate::session::lifecycle::confirm_members(&topology, &http, permit.session).await?;
        return accepted(
            quota(
                gateway,
                &permit.org,
                DirectoryOp::Release {
                    permit: permit.clone(),
                    fence: None,
                    deleted: true,
                },
            )
            .await?,
        );
    }
    let current = view(gateway, permit.session, Some(permit.schedule)).await?;
    if active(&current) {
        return Ok(());
    }
    // This grace is only fairness for an admission currently completing. It
    // never authorizes release: an expired grace still requires the full
    // committed generation/history/revision fence below.
    if crate::node::now_ms().saturating_sub(permit.reserved_at_ms) < 5_000 {
        return Err(unavailable(
            "schedule admission is still in flight; retry capacity reconciliation",
        ));
    }
    if current.placement != Placement::Live && !current.restore_pending || current.importing {
        return Err(unavailable(
            "quota release waits for session placement to settle",
        ));
    }
    let response = session_propose(
        gateway,
        permit.session,
        Command::ScheduleFence {
            session: permit.session,
            expected: current.context,
        },
    )
    .await?;
    let fence = match response {
        Response::Value { value } => serde_json::from_value(value).map_err(unavailable)?,
        other => {
            return Err(unavailable(format!(
                "quota release fence refused: {other:?}"
            )));
        }
    };
    accepted(
        quota(
            gateway,
            &permit.org,
            DirectoryOp::Release {
                permit: permit.clone(),
                fence: Some(fence),
                deleted: false,
            },
        )
        .await?,
    )
}
async fn reconcile(gateway: &Gateway, org: &str) -> Result<(), Error> {
    let (_, permits) = all_permits(gateway, org).await?;
    for permit in permits {
        release(gateway, &permit).await?;
    }
    Ok(())
}
async fn reserve(gateway: &Gateway, permit: Permit) -> Result<Permit, Error> {
    match quota(
        gateway,
        &permit.org,
        DirectoryOp::Reserve {
            permit: permit.clone(),
        },
    )
    .await?
    {
        Response::Value { value } => serde_json::from_value(value).map_err(unavailable),
        Response::Rejected { reason } => Err(conflict(reason)),
        other => Err(unavailable(format!("schedule reserve failed: {other:?}"))),
    }
}
fn value(response: Response) -> Result<Value, Error> {
    match response {
        Response::Value { value } => Ok(value),
        Response::Rejected { reason } => Err(conflict(reason)),
        other => Err(unavailable(format!(
            "schedule operation refused: {other:?}"
        ))),
    }
}

pub(crate) async fn execute(
    gateway: &Gateway,
    session: SessionId,
    action: Op,
) -> Result<Value, Error> {
    execute_inner(gateway, session, action, false).await
}
pub(crate) async fn recover(
    gateway: &Gateway,
    session: SessionId,
    id: ScheduleId,
) -> Result<Value, Error> {
    let action = Op::UpdateSchedule {
        id,
        change: crate::platform::ScheduleChange {
            enabled: Some(true),
            ..Default::default()
        },
    };
    execute_inner(gateway, session, action, true).await
}
async fn execute_inner(
    gateway: &Gateway,
    session: SessionId,
    action: Op,
    recovery: bool,
) -> Result<Value, Error> {
    let shard = gateway.locate(session).await?;
    let report: crate::inspect::ShardReport = gateway.call(shard, "/shard/inspect", None).await?;
    if report.active_protocol_version < 4 {
        return value(
            session_propose(
                gateway,
                session,
                Command::Platform {
                    session,
                    action,
                    now_ms: crate::node::now_ms(),
                    seed: EventId::new(),
                },
            )
            .await?,
        );
    }
    let schedule = match &action {
        Op::CreateSchedule { schedule } => Some(schedule.id),
        Op::UpdateSchedule { id, .. } => Some(*id),
        _ => None,
    };
    let current = view(gateway, session, schedule).await?;
    if recovery && !current.reauthorization_required {
        return Err(conflict("schedule recovery was cancelled or completed"));
    }
    let Some(org) = current.tenant.as_deref() else {
        return value(
            session_propose(
                gateway,
                session,
                Command::Platform {
                    session,
                    action,
                    now_ms: crate::node::now_ms(),
                    seed: EventId::new(),
                },
            )
            .await?,
        );
    };
    if let Op::CreateSchedule { .. } = &action
        && let Some(existing) = &current.schedule
    {
        return Ok(json!(existing));
    }
    let needs = match &action {
        Op::CreateSchedule { schedule } => schedule.enabled && schedule.deleted_at.is_none(),
        Op::UpdateSchedule { change, .. } => {
            change.enabled == Some(true) && !change.deleted && !active(&current)
        }
        _ => false,
    };
    if !needs {
        return value(
            session_propose(
                gateway,
                session,
                Command::Platform {
                    session,
                    action,
                    now_ms: crate::node::now_ms(),
                    seed: EventId::new(),
                },
            )
            .await?,
        );
    }
    if crate::payload::encoded_len(&action) > 1 << 20 {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "schedule admission exceeds1MiB".into(),
        ));
    }
    ensure(gateway, org).await?;
    for attempt in 0..3 {
        let current = view(gateway, session, schedule).await?;
        if recovery && !current.reauthorization_required {
            return Err(conflict("schedule recovery was cancelled or completed"));
        }
        if current.placement != Placement::Live || current.importing || !current.next_available {
            return Err((
                StatusCode::LOCKED,
                "schedule admission waits for live session revision".into(),
            ));
        }
        let permit = Permit {
            org: org.into(),
            session,
            schedule: schedule.ok_or_else(|| conflict("schedule id missing"))?,
            request: EventId::new(),
            context: current.context,
            reserved_at_ms: 0,
            bootstrap: false,
        };
        let permit = match reserve(gateway, permit).await {
            Ok(permit) => permit,
            Err(_) if attempt < 2 => {
                reconcile(gateway, org).await?;
                continue;
            }
            Err(error) => return Err(error),
        };
        match session_propose(
            gateway,
            session,
            Command::ScheduleAdmission {
                session,
                permit,
                action: action.clone(),
                now_ms: crate::node::now_ms(),
                seed: EventId::new(),
            },
        )
        .await?
        {
            Response::Value { value } => return Ok(value),
            Response::Rejected { .. } | Response::Frozen if attempt < 2 => continue,
            response => return value(response),
        }
    }
    Err(unavailable("schedule admission kept changing; retry"))
}

/// This is authorized active capacity, including unresolved two-phase writes.
/// Over-cap legacy inventory returns a clear unavailable error, never a capped
/// count or zero. Reconciliation requires causal fencing before any release.
pub(crate) async fn count(gateway: &Gateway, org: &str) -> Result<u32, Error> {
    ensure(gateway, org).await?;
    reconcile(gateway, org).await?;
    let current = directory(gateway, org, None, None).await?;
    u32::try_from(
        current
            .used
            .ok_or_else(|| unavailable("schedule quota unavailable"))?,
    )
    .map_err(unavailable)
}

pub(crate) async fn restore_command(
    gateway: &Gateway,
    session: SessionId,
    image: Box<SessionState>,
    branch: u64,
    now_ms: i64,
) -> Result<Command, Error> {
    let current = view(gateway, session, None).await?;
    let Some(org) = current.tenant.as_deref() else {
        return Ok(Command::Revert {
            session,
            image,
            branch,
            now_ms,
        });
    };
    if image.platform.active() == 0 {
        return Ok(Command::Revert {
            session,
            image,
            branch,
            now_ms,
        });
    }
    if image.platform.active()
        > everruns_contracts::runtime::session_schedule::MAX_ACTIVE_SCHEDULES_PER_SESSION
    {
        return Err(conflict("restore exceeds per-session active schedule cap"));
    }
    ensure(gateway, org).await?;
    let (_, existing) = all_permits(gateway, org).await?;
    let mut permits = Vec::new();
    for schedule in image
        .platform
        .schedules
        .values()
        .filter(|s| s.enabled && s.deleted_at.is_none())
    {
        let live = view(gateway, session, Some(schedule.id)).await?;
        if live.context != current.context {
            return Err(unavailable(
                "restore session changed during quota preparation",
            ));
        }
        if let Some(held) = existing
            .iter()
            .find(|permit| permit.session == session && permit.schedule == schedule.id)
        {
            if active(&live) || held.context == current.context {
                permits.push(held.clone());
                continue;
            }
            release(gateway, held).await?;
            return Err(unavailable(
                "old restore reservation fenced; retry the restore",
            ));
        }
        permits.push(
            reserve(
                gateway,
                Permit {
                    org: org.into(),
                    session,
                    schedule: schedule.id,
                    request: EventId::new(),
                    context: current.context,
                    reserved_at_ms: 0,
                    bootstrap: false,
                },
            )
            .await?,
        );
    }
    Ok(Command::ScheduleRestore {
        session,
        image,
        branch,
        expected_revision: current.context.revision,
        permits,
        now_ms,
    })
}
