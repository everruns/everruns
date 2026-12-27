//! Causal floors, tombstones and snapshot items survive arbitrary source order.
use super::feed_core::{drain, enqueue, input};
use super::*;
use everruns_contracts::dataplane::MutableStamp;
use everruns_contracts::typed_id::{LeasedResourceId, SessionId};
fn stamp(revision: u64) -> MutableStamp {
    MutableStamp {
        history_branch: 0,
        generation: 1,
        revision,
    }
}
async fn tracked(cp: &ControlPlane) -> SessionId {
    let id = tracked_legacy(cp).await;
    authorize(cp, id, 0).await;
    id
}
async fn tracked_legacy(cp: &ControlPlane) -> SessionId {
    let h = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(h);
    let id = cp.db.create_session(row).await.unwrap().id;
    sessions::created(cp, ORG, id, h, None, &[], None)
        .await
        .unwrap();
    id
}
pub(super) fn authorize<'a>(
    cp: &'a ControlPlane,
    id: SessionId,
    branch: u64,
) -> impl std::future::Future<Output = ()> + 'a {
    Box::pin(async move {
        let request = everruns_contracts::typed_id::EventId::new().to_string();
        assert!(
            cp.db
                .dp_begin_mutable_reconcile(ORG, id, &request)
                .await
                .unwrap()
        );
        let plane = cp.db.dp_org(ORG).await.unwrap().unwrap().data_plane_id;
        let proof_boot = super::super::mutable_recovery::boot(cp).await.unwrap();
        let authority = json!({"session":id,"org":org_public(ORG),"incarnation":1,"generation":1,"history_branch":branch,"revision":0,"pending":true});
        crate::storage::transaction::scope(
            &cp.db,
            async {
                assert!(
                    cp.db
                        .dp_commit_mutable_authority(
                            ORG,
                            id,
                            &request,
                            &proof_boot,
                            &plane,
                            &authority
                        )
                        .await
                        .unwrap()
                );
                Ok::<_, anyhow::Error>(())
            },
            |error| error,
        )
        .await
        .unwrap();
        cp.db
            .dp_finish_mutable_reconcile(ORG, id, &request)
            .await
            .unwrap();
    })
}
fn resource(id: SessionId, key: &str, name: Option<&str>, stamp: Option<MutableStamp>) -> Record {
    Record::SessionResource {session_id:id.to_string(),resource_id:key.into(),stamp,
        resource:name.map(|name|json!({"session_id":id,"resource_id":key,"kind":"browser","display_name":name,"status":"active","metadata":{"a":1,"b":2},"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"})).unwrap_or(Value::Null)}
}
fn lease(
    id: SessionId,
    key: LeasedResourceId,
    released: bool,
    stamp: Option<MutableStamp>,
) -> Record {
    Record::Lease {
        session_id: id.to_string(),
        stamp,
        lease: json!({"id":key,"session_id":id,"provider":"test","resource_type":"browser","external_id":"mutable-test","status":if released {"released"}else{"active"},"lease_duration_seconds":900,"last_touched_at":"2026-01-01T00:00:00Z","lease_expires_at":"2026-01-01T00:15:00Z","cleanup_attempts":0,"metadata":{},"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}),
    }
}
// Heap-own the worker-driving future once per fixture operation. Repeated
// inline send awaits otherwise inflate debug test poll frames past their stack.
fn send<'a>(
    cp: &'a ControlPlane,
    source: &'a str,
    recording: Record,
) -> impl std::future::Future<Output = ()> + 'a {
    Box::pin(async move {
        enqueue(cp, input(source, vec![record(1, recording)])).await;
        drain(cp).await;
    })
}
async fn reset(cp: &ControlPlane, id: SessionId, source: &str, revision: u64) {
    send(
        cp,
        source,
        Record::MutableReset {
            session_id: id.to_string(),
            stamp: stamp(revision),
        },
    )
    .await;
}
async fn pending(cp: &ControlPlane) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM dp_feed_inbox WHERE NOT core_done AND NOT completed")
        .fetch_one(cp.db.pool())
        .await
        .unwrap()
}
async fn ready(cp: &ControlPlane) {
    sqlx::raw_sql("UPDATE dp_feed_inbox SET available_at=now(); UPDATE dp_feed_inbox_wakes SET ready_at=now()")
        .execute(cp.db.pool()).await.unwrap();
}

#[tokio::test]
async fn snapshot_items_newer_keys_and_older_resets_commute_across_source_histories() {
    let (cp, _, _) = control_plane().await;
    let id = tracked_legacy(&cp).await;
    send(
        &cp,
        "legacy-only",
        resource(id, "cp-only", Some("stale"), None),
    )
    .await;
    // Seed the pre-opt-in mirror before sticky branch authority rejects legacy writes.
    authorize(&cp, id, 0).await;
    send(
        &cp,
        "snapshot-before-reset",
        resource(id, "keep", Some("snapshot"), Some(stamp(10))),
    )
    .await;
    send(
        &cp,
        "newer-before-reset",
        resource(id, "new", Some("latest"), Some(stamp(12))),
    )
    .await;
    reset(&cp, id, "reset-10", 10).await;
    reset(&cp, id, "old-reset-9", 9).await;
    send(
        &cp,
        "late-old-create",
        resource(id, "keep", Some("old"), Some(stamp(9))),
    )
    .await;
    send(
        &cp,
        "late-legacy",
        resource(id, "keep", Some("legacy"), None),
    )
    .await;
    send(
        &cp,
        "restored-replay",
        resource(id, "keep", Some("snapshot"), Some(stamp(10))),
    )
    .await;
    let keep = cp
        .db
        .get_session_resource(id, "keep")
        .await
        .unwrap()
        .unwrap();
    let newer = cp
        .db
        .get_session_resource(id, "new")
        .await
        .unwrap()
        .unwrap();
    let old = cp
        .db
        .get_session_resource(id, "cp-only")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            keep.display_name.as_str(),
            newer.display_name.as_str(),
            old.status.as_str()
        ),
        ("snapshot", "latest", "released")
    );
    assert_eq!(pending(&cp).await, 0);
}
#[tokio::test]
async fn a_delete_tombstone_and_released_lease_prevent_older_source_resurrection() {
    let (cp, _, _) = control_plane().await;
    let id = tracked_legacy(&cp).await;
    let key = LeasedResourceId::new();
    send(&cp, "legacy-lease", lease(id, key, false, None)).await;
    // Seed the pre-opt-in mirror before sticky branch authority rejects legacy writes.
    authorize(&cp, id, 0).await;
    reset(&cp, id, "new-history", 10).await;
    let status: String =
        sqlx::query_scalar("SELECT status FROM leased_resources WHERE session_id=$1")
            .bind(id)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(status, "released");
    send(
        &cp,
        "create-new",
        resource(id, "deleted", Some("new"), Some(stamp(11))),
    )
    .await;
    send(
        &cp,
        "delete-new",
        resource(id, "deleted", None, Some(stamp(13))),
    )
    .await;
    send(
        &cp,
        "old-create",
        resource(id, "deleted", Some("old"), Some(stamp(12))),
    )
    .await;
    send(&cp, "old-active", lease(id, key, false, Some(stamp(9)))).await;
    send(&cp, "new-active", lease(id, key, false, Some(stamp(14)))).await;
    send(&cp, "new-release", lease(id, key, true, Some(stamp(16)))).await;
    send(&cp, "late-active", lease(id, key, false, Some(stamp(15)))).await;
    assert!(
        cp.db
            .get_session_resource(id, "deleted")
            .await
            .unwrap()
            .is_none()
    );
    let status: String =
        sqlx::query_scalar("SELECT status FROM leased_resources WHERE session_id=$1")
            .bind(id)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(status, "released");
    assert_eq!(pending(&cp).await, 0);
}
#[tokio::test]
async fn conflicting_equal_revision_payload_is_retained_until_a_new_baseline_obsoletes_it() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    reset(&cp, id, "initial-reset", 20).await;
    send(
        &cp,
        "first-value",
        resource(id, "same", Some("first"), Some(stamp(20))),
    )
    .await;
    send(
        &cp,
        "conflict-value",
        resource(id, "same", Some("conflict"), Some(stamp(20))),
    )
    .await;
    assert_eq!(pending(&cp).await, 1);
    assert_eq!(
        cp.db
            .get_session_resource(id, "same")
            .await
            .unwrap()
            .unwrap()
            .display_name,
        "first"
    );
    // Reset has no mutable FIFO key. It can pass a backoff predecessor and
    // establish authority that makes the obsolete conflict a durable no-op.
    reset(&cp, id, "replacement-reset", 21).await;
    let revision: String = sqlx::query_scalar(
        "SELECT revision::text FROM dp_mutable_floors WHERE org_id=$1 AND session_id=$2",
    )
    .bind(ORG)
    .bind(id)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(revision, "21");
    ready(&cp).await;
    drain(&cp).await;
    assert_eq!(pending(&cp).await, 0);
    assert_eq!(
        cp.db
            .get_session_resource(id, "same")
            .await
            .unwrap()
            .unwrap()
            .status,
        "released"
    );
}
#[tokio::test]
async fn conflicting_baseline_authority_never_changes_projection_or_reserves_new_keys() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    reset(&cp, id, "baseline", 30).await;
    let mut conflict = stamp(30);
    conflict.history_branch = 99;
    send(
        &cp,
        "wrong-branch",
        resource(id, "foreign-branch", Some("no"), Some(conflict)),
    )
    .await;
    assert!(
        cp.db
            .get_session_resource(id, "foreign-branch")
            .await
            .unwrap()
            .is_none()
    );
    send(
        &cp,
        "wrong-reset",
        Record::MutableReset {
            session_id: id.to_string(),
            stamp: conflict,
        },
    )
    .await;
    assert_eq!(pending(&cp).await, 0);
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM dp_mutable_receipts WHERE org_id=$1 AND session_id=$2",
    )
    .bind(ORG)
    .bind(id)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(count, 0);
}
#[tokio::test]
async fn known_deleted_sessions_cannot_poison_causal_floors_or_receipts() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    cp.db.delete_session(ORG, id).await.unwrap();
    reset(&cp, id, "deleted-reset", u64::MAX).await;
    send(
        &cp,
        "deleted-value",
        resource(id, "no", Some("no"), Some(stamp(u64::MAX))),
    )
    .await;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM dp_mutable_floors WHERE session_id=$1")
            .bind(id)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(count, 1); // Existing authorized floor is unchanged by deletion replay.
    let revision: String =
        sqlx::query_scalar("SELECT revision::text FROM dp_mutable_floors WHERE session_id=$1")
            .bind(id)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(revision, "0");
    assert_eq!(pending(&cp).await, 0);
}
#[tokio::test]
async fn a_later_baseline_releases_receipt_capacity_without_waiting_for_a_failed_prefix() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    reset(&cp, id, "capacity-floor", 1).await;
    sqlx::query("INSERT INTO dp_mutable_receipts(org_id,session_id,kind,key_hash,key_data,revision,stamp,digest) SELECT $1,$2,'resource',n::text,to_jsonb(n::text),1,'{\"history_branch\":0,\"generation\":1,\"revision\":1}', '{}'::jsonb FROM generate_series(1,4096) n")
        .bind(ORG).bind(id).execute(cp.db.pool()).await.unwrap();
    send(
        &cp,
        "blocked-new-key",
        resource(id, "after-capacity", Some("new"), Some(stamp(5001))),
    )
    .await;
    assert_eq!(pending(&cp).await, 1);
    reset(&cp, id, "capacity-reset", 5000).await;
    ready(&cp).await;
    drain(&cp).await;
    assert_eq!(pending(&cp).await, 0);
    assert_eq!(
        cp.db
            .get_session_resource(id, "after-capacity")
            .await
            .unwrap()
            .unwrap()
            .display_name,
        "new"
    );
}

#[tokio::test]
async fn attested_new_branch_accepts_low_revisions_and_archived_future_revisions_stay_obsolete() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    reset(&cp, id, "old-future-floor", 900).await;
    send(
        &cp,
        "old-future-value",
        resource(id, "old-only", Some("old"), Some(stamp(901))),
    )
    .await;
    authorize(&cp, id, 77).await;
    let modern = MutableStamp {
        history_branch: 77,
        generation: 1,
        revision: 1,
    };
    send(
        &cp,
        "current-reset",
        Record::MutableReset {
            session_id: id.to_string(),
            stamp: modern,
        },
    )
    .await;
    send(
        &cp,
        "current-value",
        resource(id, "current", Some("new"), Some(modern)),
    )
    .await;
    send(
        &cp,
        "delayed-future",
        resource(id, "old-only", Some("resurrected"), Some(stamp(u64::MAX))),
    )
    .await;
    send(
        &cp,
        "delayed-future-reset",
        Record::MutableReset {
            session_id: id.to_string(),
            stamp: stamp(u64::MAX),
        },
    )
    .await;
    assert_eq!(pending(&cp).await, 0);
    assert_eq!(
        cp.db
            .get_session_resource(id, "old-only")
            .await
            .unwrap()
            .unwrap()
            .status,
        "released"
    );
    assert!(
        cp.db
            .get_session_resource(id, "current")
            .await
            .unwrap()
            .is_some()
    );
    let authority = cp
        .db
        .dp_mutable_authority(ORG, id)
        .await
        .unwrap()
        .unwrap()
        .0;
    assert_eq!(authority["history_branch"], 77);
}

#[tokio::test]
async fn expired_probe_ticket_cannot_overwrite_a_newer_branch_or_release_its_lease() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    let old = "probe-old";
    let new = "probe-new";
    assert!(
        cp.db
            .dp_begin_mutable_reconcile(ORG, id, old)
            .await
            .unwrap()
    );
    assert!(
        !cp.db
            .dp_begin_mutable_reconcile(ORG, id, new)
            .await
            .unwrap()
    );
    sqlx::query("UPDATE dp_mutable_floors SET reconcile_until=now()-interval '1 second' WHERE session_id=$1")
        .bind(id).execute(cp.db.pool()).await.unwrap();
    assert!(
        cp.db
            .dp_begin_mutable_reconcile(ORG, id, new)
            .await
            .unwrap()
    );
    let plane = cp.db.dp_org(ORG).await.unwrap().unwrap().data_plane_id;
    let proof_boot = super::super::mutable_recovery::boot(&cp).await.unwrap();
    crate::storage::transaction::scope(
        &cp.db,
        async {
            assert!(
                cp.db
                    .dp_commit_mutable_authority(
                        ORG,
                        id,
                        new,
                        &proof_boot,
                        &plane,
                        &json!({"history_branch":77})
                    )
                    .await
                    .unwrap()
            );
            assert!(
                !cp.db
                    .dp_commit_mutable_authority(
                        ORG,
                        id,
                        old,
                        &proof_boot,
                        &plane,
                        &json!({"history_branch":0})
                    )
                    .await
                    .unwrap()
            );
            Ok::<_, anyhow::Error>(())
        },
        |error| error,
    )
    .await
    .unwrap();
    cp.db
        .dp_finish_mutable_reconcile(ORG, id, old)
        .await
        .unwrap();
    let ticket: Option<String> =
        sqlx::query_scalar("SELECT reconcile_ticket FROM dp_mutable_floors WHERE session_id=$1")
            .bind(id)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(ticket.as_deref(), Some(new));
    assert_eq!(
        cp.db
            .dp_mutable_authority(ORG, id)
            .await
            .unwrap()
            .unwrap()
            .0["history_branch"],
        77
    );
}

#[tokio::test]
async fn a_feed_reset_cannot_self_elect_an_unknown_branch_after_cp_point_in_time_loss() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    sqlx::query("UPDATE dp_mutable_floors SET authority=NULL,proof_boot=NULL WHERE session_id=$1")
        .bind(id)
        .execute(cp.db.pool())
        .await
        .unwrap();
    let unknown = MutableStamp {
        history_branch: 88,
        generation: 5,
        revision: u64::MAX,
    };
    let result = crate::storage::transaction::scope(
        &cp.db,
        async { cp.db.dp_reset_mutable(ORG, id, unknown).await },
        |error| error,
    )
    .await;
    assert!(result.is_err());
    assert!(cp.db.dp_mutable_authority(ORG, id).await.unwrap().is_none());
    // A current-fleet re-handshake may restore authority; archive replay may not.
    authorize(&cp, id, 77).await;
    let current = MutableStamp {
        history_branch: 77,
        generation: 1,
        revision: 1,
    };
    send(
        &cp,
        "cp-restored-current",
        Record::MutableReset {
            session_id: id.to_string(),
            stamp: current,
        },
    )
    .await;
    send(
        &cp,
        "cp-restored-unknown",
        Record::MutableReset {
            session_id: id.to_string(),
            stamp: unknown,
        },
    )
    .await;
    assert_eq!(
        cp.db
            .dp_mutable_authority(ORG, id)
            .await
            .unwrap()
            .unwrap()
            .0["history_branch"],
        77
    );
    assert_eq!(pending(&cp).await, 0);
}

#[derive(Clone)]
struct EpochFleet {
    key: seal::Key,
    current: Arc<Mutex<everruns_contracts::dataplane::MutableAuthority>>,
    restore_on_proof: Arc<std::sync::atomic::AtomicBool>,
}
async fn epoch_read(
    State(fleet): State<EpochFleet>,
) -> Json<everruns_contracts::dataplane::MutableAuthority> {
    Json(fleet.current.lock().clone())
}
async fn epoch_step(
    State(fleet): State<EpochFleet>,
    Json(step): Json<everruns_contracts::dataplane::MutableRecoveryStep>,
) -> Result<Json<everruns_contracts::dataplane::MutableAuthority>, axum::http::StatusCode> {
    let mut current = fleet.current.lock();
    if !step.activate
        && fleet
            .restore_on_proof
            .swap(false, std::sync::atomic::Ordering::SeqCst)
    {
        current.history_branch = 88;
        current.revision = 1;
        current.pending = true;
    }
    if current.incarnation != step.authority.incarnation
        || current.generation != step.authority.generation
        || current.history_branch != step.authority.history_branch
        || current.revision != step.authority.revision
    {
        return Err(axum::http::StatusCode::CONFLICT);
    }
    current.pending = !step.activate;
    if step.activate {
        current.revision += 1;
    }
    Ok(Json(current.clone()))
}
async fn epoch_call(
    State(fleet): State<EpochFleet>,
    Path((org, session)): Path<(String, String)>,
    Json(secret): Json<everruns_contracts::dataplane::SealedSecret>,
) -> Result<Json<everruns_contracts::dataplane::MutableAuthority>, axum::http::StatusCode> {
    let plain = seal::unseal(&fleet.key, &org, &secret)
        .map_err(|_| axum::http::StatusCode::UNAUTHORIZED)?;
    let call: everruns_contracts::dataplane::MutableRecoveryCall =
        serde_json::from_slice(&plain).map_err(|_| axum::http::StatusCode::UNAUTHORIZED)?;
    if fleet.current.lock().org != org || fleet.current.lock().session.to_string() != session {
        return Err(axum::http::StatusCode::NOT_FOUND);
    }
    match call.step {
        Some(step) => epoch_step(State(fleet), Json(step)).await,
        None => Ok(epoch_read(State(fleet)).await),
    }
}
async fn epoch_fleet(cp: &ControlPlane, id: SessionId) -> EpochFleet {
    let fleet = EpochFleet {
        key: super::super::credentials::link_for(cp, "dp-1")
            .await
            .unwrap()
            .dp_key
            .unwrap(),
        current: Arc::new(Mutex::new(
            everruns_contracts::dataplane::MutableAuthority {
                session: id,
                org: org_public(ORG),
                incarnation: 2,
                generation: 1,
                history_branch: 77,
                revision: 1,
                pending: true,
            },
        )),
        restore_on_proof: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route(
            "/v1/namespaces/{org}/sessions/{session}/mutable-recovery",
            axum::routing::post(epoch_call),
        )
        .with_state(fleet.clone());
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    cp.db
        .dp_upsert_data_plane("dp-1", &url, &url)
        .await
        .unwrap();
    fleet
}

#[tokio::test]
async fn cp_pit_preflight_automatically_attests_current_fleet_instead_of_the_archived_record() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    reset(&cp, id, "prior-cp-floor", 900).await;
    let fleet = epoch_fleet(&cp, id).await;
    sqlx::query(
        "UPDATE dp_mutable_floors SET proof_boot='before-physical-pit' WHERE session_id=$1",
    )
    .bind(id)
    .execute(cp.db.pool())
    .await
    .unwrap();
    let hostile = resource(
        id,
        "future-archive",
        Some("no"),
        Some(MutableStamp {
            history_branch: 99,
            generation: 9,
            revision: u64::MAX,
        }),
    );
    super::super::mutable_recovery::preflight(&cp, ORG, &hostile)
        .await
        .unwrap();
    assert!(!fleet.current.lock().pending);
    assert_eq!(fleet.current.lock().history_branch, 77);
    assert_eq!(
        cp.db
            .dp_mutable_authority(ORG, id)
            .await
            .unwrap()
            .unwrap()
            .0["history_branch"],
        77
    );
    send(&cp, "hostile-after-cp-pit", hostile).await;
    assert!(
        cp.db
            .get_session_resource(id, "future-archive")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(pending(&cp).await, 0);
}

#[tokio::test]
async fn restore_between_read_probe_and_quorum_proof_does_not_switch_cp_authority() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    let fleet = epoch_fleet(&cp, id).await;
    fleet
        .restore_on_proof
        .store(true, std::sync::atomic::Ordering::SeqCst);
    sqlx::query(
        "UPDATE dp_mutable_floors SET proof_boot='before-physical-pit' WHERE session_id=$1",
    )
    .bind(id)
    .execute(cp.db.pool())
    .await
    .unwrap();
    let event = resource(id, "probe-race", Some("no"), Some(stamp(1)));
    assert!(
        super::super::mutable_recovery::preflight(&cp, ORG, &event)
            .await
            .is_err()
    );
    assert_eq!(
        cp.db
            .dp_mutable_authority(ORG, id)
            .await
            .unwrap()
            .unwrap()
            .0["history_branch"],
        0
    );
    assert_eq!(fleet.current.lock().history_branch, 88);
    assert!(fleet.current.lock().pending);
}

#[tokio::test]
async fn core_rechecks_the_live_database_tag_even_after_an_earlier_preflight() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    // Model the row a PIT restore reintroduced after preflight had returned.
    sqlx::query(
        "UPDATE dp_mutable_floors SET proof_boot='restored-old-server' WHERE session_id=$1",
    )
    .bind(id)
    .execute(cp.db.pool())
    .await
    .unwrap();
    let result = crate::storage::transaction::scope(
        &cp.db,
        async { cp.db.dp_reset_mutable(ORG, id, stamp(99)).await },
        |error| error,
    )
    .await;
    assert!(result.is_err());
    let revision: String =
        sqlx::query_scalar("SELECT revision::text FROM dp_mutable_floors WHERE session_id=$1")
            .bind(id)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(revision, "0");
}

#[tokio::test]
async fn reconciliation_uses_registered_plane_key_and_link_instead_of_global_or_another_plane() {
    use base64::Engine as _;
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    let key_a = seal::random_key();
    let key_b = seal::random_key();
    super::super::credentials::configure(
        &cp,
        "dp-1",
        super::super::credentials::CredentialInput {
            dp_key: base64::engine::general_purpose::STANDARD.encode(key_a),
            token: "cp-plane-a-link".into(),
        },
    )
    .await
    .unwrap();
    let fleet = epoch_fleet(&cp, id).await;
    let row = cp.db.dp_data_plane("dp-1").await.unwrap().unwrap();
    cp.db
        .dp_upsert_data_plane("dp-2", &row.url, &row.admin_url)
        .await
        .unwrap();
    super::super::credentials::configure(
        &cp,
        "dp-2",
        super::super::credentials::CredentialInput {
            dp_key: base64::engine::general_purpose::STANDARD.encode(key_b),
            token: "cp-plane-b-link".into(),
        },
    )
    .await
    .unwrap();
    assert_ne!(key_a, cp.link.dp_key.unwrap());
    assert_ne!(
        super::super::credentials::link_for(&cp, "dp-1")
            .await
            .unwrap()
            .token,
        super::super::credentials::link_for(&cp, "dp-2")
            .await
            .unwrap()
            .token
    );
    sqlx::query(
        "UPDATE dp_mutable_floors SET proof_boot='before-physical-pit' WHERE session_id=$1",
    )
    .bind(id)
    .execute(cp.db.pool())
    .await
    .unwrap();
    super::super::mutable_recovery::preflight(
        &cp,
        ORG,
        &resource(id, "registered", Some("current"), Some(stamp(1))),
    )
    .await
    .unwrap();
    assert!(!fleet.current.lock().pending);
    assert_eq!(
        cp.db
            .dp_mutable_authority(ORG, id)
            .await
            .unwrap()
            .unwrap()
            .0["history_branch"],
        77
    );
    let call = everruns_contracts::dataplane::MutableRecoveryCall {
        expires_unix_ms: chrono::Utc::now().timestamp_millis() + 15_000,
        step: None,
    };
    let wrong = seal::seal(
        &key_b,
        "mutable-recovery",
        &org_public(ORG),
        &format!("mutable-recovery/{id}"),
        1,
        &serde_json::to_vec(&call).unwrap(),
        seal::random_nonce(),
    )
    .unwrap();
    let response = cp
        .http
        .post(format!(
            "{}/v1/namespaces/{}/sessions/{id}/mutable-recovery",
            row.url,
            org_public(ORG)
        ))
        .bearer_auth("cp-plane-b-link")
        .json(&wrong)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 401);
}
