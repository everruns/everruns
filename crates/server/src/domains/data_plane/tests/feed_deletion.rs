//! CP soft deletion and delayed mutable mirrors share the session row fence.
use super::feed_core::{drain, enqueue, input, wait_for_lock};
use super::*;
use everruns_contracts::typed_id::{LeasedResourceId, SessionId};

async fn tracked(cp: &ControlPlane) -> SessionId {
    let h = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(h);
    let session = cp.db.create_session(row).await.unwrap().id;
    sessions::created(cp, ORG, session, h, None, &[], None)
        .await
        .unwrap();
    session
}
fn resource(session: SessionId, name: &str) -> Record {
    Record::SessionResource {
        stamp: None,
        session_id: session.to_string(),
        resource_id: "guarded".into(),
        resource: json!({"resource_id":"guarded", "session_id":session,
            "kind":"browser", "display_name":name, "status":"active", "metadata":{},
            "created_at":chrono::Utc::now(), "updated_at":chrono::Utc::now()}),
    }
}
fn lease(session: SessionId, id: LeasedResourceId, released: bool) -> Record {
    let now = chrono::Utc::now();
    Record::Lease {
        stamp: None,
        session_id: session.to_string(),
        lease: json!({
            "id":id, "session_id":session, "provider":"test", "resource_type":"browser",
            "external_id":"deletion-guard", "status":if released {"released"} else {"active"},
            "lease_duration_seconds":900, "last_touched_at":now,
            "lease_expires_at":now+chrono::Duration::minutes(15), "cleanup_attempts":0,
            "metadata":{}, "created_at":now, "updated_at":now,
        }),
    }
}
async fn assert_no_mirrors(cp: &ControlPlane, session: SessionId) {
    let resources: i64 =
        sqlx::query_scalar("SELECT count(*) FROM session_resources WHERE session_id = $1")
            .bind(session)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    let leases: i64 =
        sqlx::query_scalar("SELECT count(*) FROM leased_resources WHERE session_id = $1")
            .bind(session)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!((resources, leases), (0, 0));
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_feed_inbox WHERE NOT core_done")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(
        pending, 0,
        "a known deletion is a durable skip, not an endless dependency"
    );
}

#[tokio::test]
async fn deleted_before_delivery_never_creates_resource_or_lease_mirrors() {
    let (cp, _, _) = control_plane().await;
    let session = tracked(&cp).await;
    assert!(cp.db.delete_session(ORG, session).await.unwrap());
    enqueue(
        &cp,
        input(
            "deleted-before",
            vec![
                record(1, resource(session, "late")),
                record(2, lease(session, LeasedResourceId::new(), false)),
            ],
        ),
    )
    .await;
    drain(&cp).await;
    assert_no_mirrors(&cp, session).await;
}

#[tokio::test]
async fn delayed_updates_do_not_change_the_historical_mirrors_of_a_deleted_session() {
    let (cp, _, _) = control_plane().await;
    let session = tracked(&cp).await;
    let id = LeasedResourceId::new();
    enqueue(
        &cp,
        input(
            "before-delete-history",
            vec![
                record(1, resource(session, "historical")),
                record(2, lease(session, id, false)),
                record(3, lease(session, id, true)),
            ],
        ),
    )
    .await;
    drain(&cp).await;
    assert!(cp.db.delete_session(ORG, session).await.unwrap());
    enqueue(
        &cp,
        input(
            "after-delete-history",
            vec![
                record(1, resource(session, "late-replacement")),
                record(2, lease(session, id, false)),
            ],
        ),
    )
    .await;
    drain(&cp).await;
    let name: String = sqlx::query_scalar("SELECT display_name FROM session_resources WHERE session_id = $1 AND resource_id = 'guarded'")
        .bind(session).fetch_one(cp.db.pool()).await.unwrap();
    let status: String =
        sqlx::query_scalar("SELECT status FROM leased_resources WHERE session_id = $1")
            .bind(session)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!((name.as_str(), status.as_str()), ("historical", "released"));
}

#[tokio::test]
async fn delete_waits_for_an_already_guarded_mirror_write_then_fences_later_records() {
    let (cp, _, _) = control_plane().await;
    let session = tracked(&cp).await;
    enqueue(
        &cp,
        input(
            "guard-before-delete",
            vec![record(1, resource(session, "before-delete"))],
        ),
    )
    .await;
    let mut pause = everruns_durable::begin_transaction(cp.db.pool())
        .await
        .unwrap();
    sqlx::query("LOCK TABLE session_resources IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *pause)
        .await
        .unwrap();
    let worker_cp = cp.clone();
    let worker =
        tokio::spawn(async move { feed_worker::process_one(&worker_cp, &[], false).await });
    wait_for_lock(&cp, "INSERT INTO session_resources").await;
    let deleting_cp = cp.clone();
    let deleting = tokio::spawn(async move { deleting_cp.db.delete_session(ORG, session).await });
    wait_for_lock(&cp, "UPDATE sessions s SET deleted_at").await;
    everruns_durable::commit_transaction(pause).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        worker.await.unwrap().unwrap();
        assert!(deleting.await.unwrap().unwrap());
    })
    .await
    .unwrap();
    enqueue(
        &cp,
        input(
            "guard-after-delete",
            vec![
                record(1, resource(session, "after-delete")),
                record(2, lease(session, LeasedResourceId::new(), false)),
            ],
        ),
    )
    .await;
    drain(&cp).await;
    let name: String =
        sqlx::query_scalar("SELECT display_name FROM session_resources WHERE session_id = $1")
            .bind(session)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    let leases: i64 =
        sqlx::query_scalar("SELECT count(*) FROM leased_resources WHERE session_id = $1")
            .bind(session)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!((name.as_str(), leases), ("before-delete", 0));
}

#[tokio::test]
async fn a_worker_waiting_behind_the_actual_delete_observes_the_committed_tombstone() {
    let (cp, _, _) = control_plane().await;
    let session = tracked(&cp).await;
    enqueue(
        &cp,
        input(
            "delete-before-guard",
            vec![
                record(1, resource(session, "late")),
                record(2, lease(session, LeasedResourceId::new(), false)),
            ],
        ),
    )
    .await;
    // The real delete has marked/locked the session and pauses at its next
    // statement. A worker's locking read must see that committed deletion,
    // even though its statement snapshot began while deletion was in flight.
    let mut pause = everruns_durable::begin_transaction(cp.db.pool())
        .await
        .unwrap();
    sqlx::query("LOCK TABLE sandboxes IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *pause)
        .await
        .unwrap();
    let deleting_cp = cp.clone();
    let deleting = tokio::spawn(async move { deleting_cp.db.delete_session(ORG, session).await });
    wait_for_lock(&cp, "UPDATE sandboxes sb").await;
    let worker_cp = cp.clone();
    let worker =
        tokio::spawn(async move { feed_worker::process_one(&worker_cp, &[], false).await });
    wait_for_lock(&cp, "deleted_at IS NOT NULL FROM sessions").await;
    everruns_durable::commit_transaction(pause).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        assert!(deleting.await.unwrap().unwrap());
        worker.await.unwrap().unwrap();
    })
    .await
    .unwrap();
    drain(&cp).await;
    assert_no_mirrors(&cp, session).await;
}

#[tokio::test]
async fn direct_mirror_calls_keep_missing_dependencies_but_skip_known_foreign_rows() {
    let (cp, _, _) = control_plane().await;
    let missing = SessionId::new();
    let Record::SessionResource {
        resource: value, ..
    } = resource(missing, "missing")
    else {
        unreachable!()
    };
    assert!(
        session_records::resource(&cp, ORG, &missing.to_string(), "guarded", &value)
            .await
            .is_err()
    );
    sqlx::query("INSERT INTO organizations (org_id, public_id, name) VALUES (3, $1, 'Foreign owner') ON CONFLICT DO NOTHING")
        .bind(org_public(3)).execute(cp.db.pool()).await.unwrap();
    let foreign = cp
        .db
        .create_session(crate::storage::test_database::test_session_row(3))
        .await
        .unwrap()
        .id;
    let Record::SessionResource {
        resource: value, ..
    } = resource(foreign, "foreign")
    else {
        unreachable!()
    };
    session_records::resource(&cp, ORG, &foreign.to_string(), "guarded", &value)
        .await
        .unwrap();
    assert_no_mirrors(&cp, foreign).await;
}
