//! A data-plane sandbox's running time comes from the leases its shard
//! mirrors (`sandbox_lease_runs`): shown as lifecycle spans, priced once.
use super::feed_core::{drain, enqueue, input};
use super::*;
use chrono::{DateTime, Duration, Utc};
use everruns_contracts::typed_id::{LeasedResourceId, SessionId};

/// Minutes ago, on the shard's clock.
fn ago(minutes: i64) -> DateTime<Utc> {
    Utc::now() - Duration::minutes(minutes)
}

struct BoxLease {
    id: LeasedResourceId,
    kind: &'static str,
    provider: &'static str,
    started: DateTime<Utc>,
    used: DateTime<Utc>,
}

/// A Daytona box started and last used so many minutes ago.
fn daytona(started: i64, used: i64) -> BoxLease {
    BoxLease {
        id: LeasedResourceId::new(),
        kind: "sandbox",
        provider: "daytona",
        started: ago(started),
        used: ago(used),
    }
}

fn lease(session: SessionId, item: &BoxLease, released: bool) -> Record {
    Record::Lease {
        stamp: None,
        session_id: session.to_string(),
        lease: json!({
            "id": item.id, "session_id": session, "provider": item.provider,
            "resource_type": item.kind, "external_id": item.id.to_string(),
            "status": if released { "released" } else { "active" },
            "lease_duration_seconds": 1200, "last_touched_at": item.used,
            "lease_expires_at": item.used + Duration::minutes(20),
            "cleanup_attempts": 0, "metadata": {},
            "created_at": item.started, "updated_at": item.used,
        }),
    }
}

/// A data-plane session with a managed Daytona sandbox, whose own state the
/// control plane never sees change.
async fn session(cp: &ControlPlane) -> SessionId {
    let h = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(h);
    let id = cp.db.create_session(row).await.unwrap().id;
    sessions::created(cp, ORG, id, h, None, &[], None)
        .await
        .unwrap();
    sqlx::query("INSERT INTO sandboxes (id, org_id, session_id, provider, role, observed_state) VALUES ($1, $2, $3, 'daytona', 'primary', 'absent')")
        .bind(uuid::Uuid::now_v7())
        .bind(ORG)
        .bind(id.uuid())
        .execute(cp.db.pool())
        .await
        .unwrap();
    // The session is older than the boxes the tests put in its past.
    sqlx::query(
        "UPDATE sandbox_state_transitions SET at = at - interval '1 day' WHERE org_id = $1",
    )
    .bind(ORG)
    .execute(cp.db.pool())
    .await
    .unwrap();
    id
}

async fn send(cp: &ControlPlane, source: &str, records: Vec<Record>) {
    let records = records
        .into_iter()
        .zip(1..)
        .map(|(value, index)| record(index, value))
        .collect();
    enqueue(cp, input(source, records)).await;
    Box::pin(drain(cp)).await;
}

/// Minutes of each running span the Cost tab reads, and whether it is open.
async fn running(cp: &ControlPlane, id: SessionId) -> Vec<(i64, bool)> {
    cp.db
        .session_cost_sandbox_transitions(ORG, id.uuid())
        .await
        .unwrap()
        .into_iter()
        .filter(|span| span.state == "ready")
        .map(|span| {
            let seconds = (span.end_at - span.start_at).num_seconds() as f64;
            ((seconds / 60.0).round() as i64, span.current)
        })
        .collect()
}

/// Metered seconds-bearing journal rows of the session and their dollars.
async fn metered(cp: &ControlPlane, id: SessionId) -> (i64, f64) {
    BudgetService::new(cp.db.clone())
        .meter_sandbox_spans(50)
        .await
        .unwrap();
    let journals: Vec<uuid::Uuid> = sqlx::query_scalar(
        "SELECT id FROM usage_journal WHERE org_id = $1 AND session_id = $2 AND kind = 'sandbox_time'",
    )
    .bind(ORG)
    .bind(id.uuid())
    .fetch_all(cp.db.pool())
    .await
    .unwrap();
    let mut dollars = 0.0;
    for journal in &journals {
        dollars += cp.db.journal_cost(*journal).await.unwrap().0.unwrap_or(0.0);
    }
    (journals.len() as i64, dollars)
}

#[tokio::test]
async fn a_shards_released_sandbox_is_shown_and_priced_once() {
    let (cp, _, _) = control_plane().await;
    let id = session(&cp).await;
    let item = daytona(60, 50);
    send(&cp, "box", vec![lease(id, &item, false)]).await;
    assert_eq!(
        metered(&cp, id).await.0,
        0,
        "a box is priced when it is released"
    );

    // The release arrives half an hour after the lease ran out: only the
    // lease is proof of running, ten minutes of use and twenty of waiting.
    send(&cp, "box-released", vec![lease(id, &item, true)]).await;
    assert_eq!(running(&cp, id).await, [(30, false)]);
    let (count, dollars) = metered(&cp, id).await;
    assert_eq!(count, 1);
    assert!(dollars > 0.0, "the Daytona list price applies");
    assert_eq!(metered(&cp, id).await, (count, dollars));
}

#[tokio::test]
async fn a_running_box_is_open_and_its_replacement_joins_the_same_span() {
    let (cp, _, _) = control_plane().await;
    let id = session(&cp).await;
    let earlier = daytona(300, 290);
    let first = daytona(60, 40);
    let second = daytona(30, 1);
    send(
        &cp,
        "boxes",
        vec![
            lease(id, &earlier, false),
            lease(id, &first, false),
            lease(id, &second, false),
        ],
    )
    .await;
    assert_eq!(running(&cp, id).await, [(30, false), (60, true)]);
}

#[tokio::test]
async fn other_leases_of_the_session_are_not_its_sandbox_running() {
    let (cp, _, _) = control_plane().await;
    let id = session(&cp).await;
    let browser = BoxLease {
        kind: "browser",
        ..daytona(60, 50)
    };
    let foreign = BoxLease {
        provider: "e2b",
        ..daytona(60, 50)
    };
    send(
        &cp,
        "others",
        vec![
            lease(id, &browser, false),
            lease(id, &foreign, false),
            lease(id, &browser, true),
            lease(id, &foreign, true),
        ],
    )
    .await;
    assert!(running(&cp, id).await.is_empty());
    assert_eq!(metered(&cp, id).await.0, 0);
}
