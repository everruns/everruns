//! Durable core receipts, dependency progress, mutable FIFO and placement fences.
use super::*;
use everruns_contracts::dataplane::SubagentOrigin;
use everruns_contracts::typed_id::SessionId;

pub(super) fn input(source: &str, records: Vec<FeedRecord>) -> FeedBatch {
    FeedBatch {
        data_plane: "dp-1".into(),
        source: source.into(),
        incarnation: 1,
        records,
    }
}
pub(super) async fn enqueue(cp: &ControlPlane, batch: FeedBatch) {
    feed::ingest(cp, &BudgetService::new(cp.db.clone()), &[], batch)
        .await
        .unwrap();
}
pub(super) async fn drain(cp: &ControlPlane) {
    for _ in 0..32 {
        feed_worker::process_one(cp, &[], false).await.unwrap();
    }
}
async fn ready(cp: &ControlPlane) {
    sqlx::raw_sql("UPDATE dp_feed_inbox SET available_at = now(); DO $$ BEGIN IF to_regclass('dp_feed_inbox_wakes') IS NOT NULL THEN EXECUTE 'UPDATE dp_feed_inbox_wakes SET ready_at = now()'; ELSE EXECUTE 'UPDATE dp_feed_inbox_lanes SET ready_at = now()'; END IF; END $$")
        .execute(cp.db.pool()).await.unwrap();
}
async fn pending(cp: &ControlPlane) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM dp_feed_inbox WHERE NOT core_done")
        .fetch_one(cp.db.pool())
        .await
        .unwrap()
}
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
fn resource(session: SessionId, id: &str, remove: bool) -> Record {
    let now = chrono::Utc::now();
    Record::SessionResource {
        stamp: None,
        session_id: session.to_string(),
        resource_id: id.into(),
        resource: if remove {
            Value::Null
        } else {
            json!({ "resource_id": id, "session_id": session, "kind": "browser", "display_name": id,
            "status": "active", "metadata": {}, "created_at": now, "updated_at": now })
        },
    }
}
fn lease(
    session: SessionId,
    id: everruns_contracts::typed_id::LeasedResourceId,
    released: bool,
) -> Record {
    let now = chrono::Utc::now();
    Record::Lease {
        stamp: None,
        session_id: session.to_string(),
        lease: json!({
            "id": id, "session_id": session, "provider": "test", "resource_type": "browser", "external_id": "feed-core-test",
            "status": if released { "released" } else { "active" }, "lease_duration_seconds": 900,
            "last_touched_at": now, "lease_expires_at": now + chrono::Duration::minutes(15),
            "cleanup_attempts": 0, "metadata": {}, "created_at": now, "updated_at": now,
        }),
    }
}
fn outcome(version: u64, kind: &str) -> Record {
    let mut value = summary(version, version);
    if let Record::Session { last_turn, .. } = &mut value {
        *last_turn = kind.into();
    }
    value
}

#[tokio::test]
async fn late_summary_outcomes_count_once_across_core_reordering_sources_and_restore() {
    let (cp, _, _) = control_plane().await;
    enqueue(
        &cp,
        input(
            "summary-source-a",
            vec![
                record(1, outcome(2, "completed")),
                record(2, outcome(3, "failed")),
            ],
        ),
    )
    .await;
    sqlx::query(
        "UPDATE dp_feed_inbox SET available_at = now() + interval '1 hour' WHERE record_index = 1",
    )
    .execute(cp.db.pool())
    .await
    .unwrap();
    drain(&cp).await;
    assert_eq!(pending(&cp).await, 1);
    ready(&cp).await;
    drain(&cp).await;
    let mut replay = input(
        "summary-source-b",
        vec![
            record(1, outcome(3, "failed")),
            record(2, outcome(2, "completed")),
        ],
    );
    replay.incarnation = 2;
    enqueue(&cp, replay).await;
    drain(&cp).await;
    let counters: (i64, i64) = sqlx::query_as("SELECT COALESCE(sum(dp_turns_completed),0)::bigint, COALESCE(sum(dp_turns_failed),0)::bigint FROM monitoring_minutes WHERE org_id = $1")
        .bind(ORG).fetch_one(cp.db.pool()).await.unwrap();
    assert_eq!(counters, (1, 1));
    let latest: i64 = sqlx::query_scalar(
        "SELECT session_version FROM dp_session_summaries WHERE session_id = 's1'",
    )
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(
        latest, 3,
        "late v2 counts without rolling the projection back"
    );
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM dp_feed_session_counter_receipts WHERE org_id = $1",
    )
    .bind(ORG)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(receipts, 2);
}

#[tokio::test]
async fn foreign_summary_cannot_reserve_another_orgs_logical_outcome_receipt() {
    let (cp, _, _) = control_plane().await;
    enqueue(
        &cp,
        input("summary-owner", vec![record(1, outcome(1, "completed"))]),
    )
    .await;
    drain(&cp).await;
    sqlx::query("INSERT INTO organizations (org_id, public_id, name) VALUES (3, $1, 'Sibling') ON CONFLICT DO NOTHING")
        .bind(org_public(3))
        .execute(cp.db.pool())
        .await
        .unwrap();
    enable_org(&cp, 3, "dp-1").await.unwrap();
    let mut foreign = record(1, outcome(99, "failed"));
    foreign.org_id = org_public(3);
    enqueue(&cp, input("summary-foreign", vec![foreign])).await;
    drain(&cp).await;
    let poisoned: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM dp_feed_session_counter_receipts WHERE org_id = 3",
    )
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(poisoned, 0);
    let owner: i64 =
        sqlx::query_scalar("SELECT org_id FROM dp_session_summaries WHERE session_id = 's1'")
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(owner, ORG);
}

#[tokio::test]
async fn mutable_projection_retries_cannot_resurrect_removed_resources_or_released_leases() {
    let (cp, _, _) = control_plane().await;
    let session = tracked(&cp).await;
    let id = everruns_contracts::typed_id::LeasedResourceId::new();
    enqueue(
        &cp,
        input(
            "mutable-order",
            vec![
                record(1, resource(session, "browser", false)),
                record(2, resource(session, "browser", true)),
                record(3, lease(session, id, false)),
                record(4, lease(session, id, true)),
                record(5, usage("unrelated-meter", 1000)),
            ],
        ),
    )
    .await;
    sqlx::query(
        "UPDATE dp_feed_inbox SET available_at = now() + interval '1 hour' WHERE record_index = 1",
    )
    .execute(cp.db.pool())
    .await
    .unwrap();
    drain(&cp).await;
    assert_eq!(
        pending(&cp).await,
        4,
        "all later mutable writes for this session wait, but metering advances"
    );
    let cost: i64 = sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = $1")
        .bind(ORG)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(cost, 1000);
    ready(&cp).await;
    drain(&cp).await;
    let resources = cp
        .db
        .list_session_resources(session, None, None)
        .await
        .unwrap();
    assert!(
        !resources
            .iter()
            .any(|resource| resource.resource_id == "browser")
    );
    let status: String = sqlx::query_scalar(
        "SELECT status FROM leased_resources WHERE external_id = 'feed-core-test'",
    )
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(status, "released");
    assert_eq!(pending(&cp).await, 0);
}

#[tokio::test]
async fn immutable_child_creation_can_satisfy_an_earlier_mutable_projection_dependency() {
    let (cp, _, _) = control_plane().await;
    let parent = tracked(&cp).await;
    let h = harness(&cp.db, ORG).await;
    let child = SessionId::new();
    let origin = SubagentOrigin {
        parent_session_id: parent.to_string(),
        detached: false,
        harness_id: h.to_string(),
        agent_id: None,
        title: Some("late child".into()),
        locale: None,
    };
    enqueue(
        &cp,
        input(
            "child-resource-first",
            vec![
                record(1, resource(child, "browser", false)),
                record(
                    2,
                    Record::Subagent {
                        session_id: child.to_string(),
                        origin,
                    },
                ),
            ],
        ),
    )
    .await;
    feed_worker::process_one(&cp, &[], false).await.unwrap();
    sqlx::query(
        "UPDATE dp_feed_inbox SET available_at = now() + interval '1 hour' WHERE record_index = 1",
    )
    .execute(cp.db.pool())
    .await
    .unwrap();
    drain(&cp).await;
    assert!(cp.db.get_session(ORG, child).await.unwrap().is_some());
    assert_eq!(
        pending(&cp).await,
        1,
        "the missing projection was retained, not dropped"
    );
    ready(&cp).await;
    drain(&cp).await;
    assert!(
        cp.db
            .list_session_resources(child, None, None)
            .await
            .unwrap()
            .iter()
            .any(|resource| resource.resource_id == "browser")
    );
    assert_eq!(pending(&cp).await, 0);
}

#[tokio::test]
async fn old_parent_dependencies_remain_durable_and_deleted_children_are_idempotent() {
    let (cp, _, _) = control_plane().await;
    let root = tracked(&cp).await;
    let h = harness(&cp.db, ORG).await;
    let parent = SessionId::new();
    let child = SessionId::new();
    let origin = |parent: SessionId| SubagentOrigin {
        parent_session_id: parent.to_string(),
        detached: false,
        harness_id: h.to_string(),
        agent_id: None,
        title: None,
        locale: None,
    };
    let mut old = record(
        1,
        Record::Subagent {
            session_id: child.to_string(),
            origin: origin(parent),
        },
    );
    old.at_unix_ms -= 24 * 60 * 60 * 1000;
    enqueue(
        &cp,
        input(
            "durable-parent",
            vec![
                old.clone(),
                record(
                    2,
                    Record::Subagent {
                        session_id: parent.to_string(),
                        origin: origin(root),
                    },
                ),
            ],
        ),
    )
    .await;
    feed_worker::process_one(&cp, &[], false).await.unwrap();
    sqlx::query(
        "UPDATE dp_feed_inbox SET available_at = now() + interval '1 hour' WHERE record_index = 1",
    )
    .execute(cp.db.pool())
    .await
    .unwrap();
    drain(&cp).await;
    assert!(cp.db.get_session(ORG, parent).await.unwrap().is_some());
    assert_eq!(pending(&cp).await, 1);
    ready(&cp).await;
    drain(&cp).await;
    assert!(cp.db.get_session(ORG, child).await.unwrap().is_some());
    cp.db.delete_session(ORG, child).await.unwrap();
    let mut replay = input("restored-child", vec![old]);
    replay.incarnation = 2;
    enqueue(&cp, replay).await;
    drain(&cp).await;
    assert!(cp.db.get_session(ORG, child).await.unwrap().is_none());
    assert!(cp.db.get_session_unscoped(child).await.unwrap().is_some());
    assert_eq!(
        pending(&cp).await,
        0,
        "historical creation neither resurrects nor retries a duplicate PK forever"
    );
}

pub(super) async fn wait_for_lock(cp: &ControlPlane, needle: &str) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let waiting: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database() AND pid <> pg_backend_pid() AND wait_event_type = 'Lock' AND query LIKE $1)")
                .bind(format!("%{needle}%")).fetch_one(cp.db.pool()).await.unwrap();
            if waiting { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
}

#[tokio::test]
async fn return_to_v1_cannot_read_before_and_after_one_projection_commit() {
    let (cp, _, _) = control_plane().await;
    enqueue(
        &cp,
        input("return-race", vec![record(1, outcome(1, "completed"))]),
    )
    .await;
    let mut pause = everruns_durable::begin_transaction(cp.db.pool())
        .await
        .unwrap();
    sqlx::query("LOCK TABLE dp_session_summaries IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *pause)
        .await
        .unwrap();
    let worker_cp = cp.clone();
    let worker =
        tokio::spawn(async move { feed_worker::process_one(&worker_cp, &[], false).await });
    wait_for_lock(&cp, "INSERT INTO dp_session_summaries").await;
    let returning_cp = cp.clone();
    let returning = tokio::spawn(async move { returning_cp.db.dp_return_org_to_v1(ORG).await });
    wait_for_lock(&cp, "WHERE org_id = $1 AND returned_at IS NULL FOR UPDATE").await;
    everruns_durable::commit_transaction(pause).await.unwrap();
    worker.await.unwrap().unwrap();
    assert!(matches!(
        returning.await.unwrap().unwrap(),
        crate::storage::ReturnToV1::HasSessions(1)
    ));
    assert!(cp.db.dp_org(ORG).await.unwrap().is_some());
}

#[tokio::test]
async fn the_database_also_refuses_an_old_cli_return_while_custody_is_pending() {
    let (cp, _, _) = control_plane().await;
    enqueue(
        &cp,
        input("old-cli-return", vec![record(1, outcome(1, "completed"))]),
    )
    .await;
    let mut tx = everruns_durable::begin_transaction(cp.db.pool())
        .await
        .unwrap();
    let _: i64 = sqlx::query_scalar("SELECT org_id FROM dp_orgs WHERE org_id = $1 FOR UPDATE")
        .bind(ORG)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let summaries: i64 =
        sqlx::query_scalar("SELECT count(*) FROM dp_session_summaries WHERE org_id = $1")
            .bind(ORG)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(summaries, 0);
    let error = sqlx::query("UPDATE dp_orgs SET returned_at = now() WHERE org_id = $1")
        .bind(ORG)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    assert_eq!(
        error
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("23514")
    );
    tx.rollback().await.unwrap();
    drain(&cp).await;
    assert!(matches!(
        cp.db.dp_return_org_to_v1(ORG).await.unwrap(),
        crate::storage::ReturnToV1::HasSessions(1)
    ));
}

#[tokio::test]
async fn a_counter_failure_rolls_back_the_logical_receipt_and_projection_together() {
    let (cp, _, _) = control_plane().await;
    sqlx::raw_sql("CREATE FUNCTION refuse_feed_counter() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.org_id = 2 THEN RAISE EXCEPTION 'counter fault'; END IF; RETURN NEW; END $$; CREATE TRIGGER refuse_feed_counter BEFORE INSERT ON monitoring_minutes FOR EACH ROW EXECUTE FUNCTION refuse_feed_counter()")
        .execute(cp.db.pool()).await.unwrap();
    enqueue(
        &cp,
        input("counter-fault", vec![record(1, outcome(1, "completed"))]),
    )
    .await;
    feed_worker::process_one(&cp, &[], false).await.unwrap();
    let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_feed_session_counter_receipts")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    let projections: i64 =
        sqlx::query_scalar("SELECT count(*) FROM dp_session_summaries WHERE session_id = 's1'")
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!((receipts, projections), (0, 0));
    assert_eq!(pending(&cp).await, 1);
    sqlx::raw_sql("DROP TRIGGER refuse_feed_counter ON monitoring_minutes; DROP FUNCTION refuse_feed_counter()")
        .execute(cp.db.pool()).await.unwrap();
    ready(&cp).await;
    drain(&cp).await;
    let counted: i64 = sqlx::query_scalar("SELECT COALESCE(sum(dp_turns_completed),0)::bigint FROM monitoring_minutes WHERE org_id = $1")
        .bind(ORG).fetch_one(cp.db.pool()).await.unwrap();
    assert_eq!(counted, 1);
}

#[tokio::test]
async fn known_foreign_sessions_are_skipped_instead_of_becoming_projection_dependencies() {
    let (cp, _, _) = control_plane().await;
    sqlx::query("INSERT INTO organizations (org_id, public_id, name) VALUES (3, $1, 'Foreign owner') ON CONFLICT DO NOTHING")
        .bind(org_public(3)).execute(cp.db.pool()).await.unwrap();
    let foreign = cp
        .db
        .create_session(crate::storage::test_database::test_session_row(3))
        .await
        .unwrap()
        .id;
    enqueue(
        &cp,
        input(
            "foreign-resource",
            vec![record(1, resource(foreign, "foreign-browser", false))],
        ),
    )
    .await;
    drain(&cp).await;
    assert!(
        cp.db
            .list_session_resources(foreign, None, None)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(pending(&cp).await, 0);
}

#[tokio::test]
async fn an_expired_claimant_cannot_hold_a_shared_org_fence_behind_the_winning_lane() {
    let (cp, _, _) = control_plane().await;
    enqueue(
        &cp,
        input(
            "claim-org-upgrade",
            vec![record(1, usage("claim-org-upgrade", 50))],
        ),
    )
    .await;
    let mut pause = everruns_durable::begin_transaction(cp.db.pool())
        .await
        .unwrap();
    sqlx::query("SELECT org_id FROM dp_orgs WHERE org_id = $1 FOR UPDATE")
        .bind(ORG)
        .execute(&mut *pause)
        .await
        .unwrap();
    let old_cp = cp.clone();
    let old = tokio::spawn(async move { feed_worker::process_one(&old_cp, &[], false).await });
    wait_for_lock(&cp, "FOR UPDATE OF p").await;
    sqlx::query(
        "UPDATE dp_feed_inbox_lanes SET leased_until = now() - interval '1 second' WHERE NOT post",
    )
    .execute(cp.db.pool())
    .await
    .unwrap();
    ready(&cp).await;
    let new_cp = cp.clone();
    let replacement =
        tokio::spawn(async move { feed_worker::process_one(&new_cp, &[], false).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let waiting: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock' AND query LIKE '%FOR UPDATE OF p%'")
                .fetch_one(cp.db.pool()).await.unwrap();
            if waiting >= 2 { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    everruns_durable::commit_transaction(pause).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        old.await.unwrap().unwrap();
        replacement.await.unwrap().unwrap();
    })
    .await
    .unwrap();
    let cost: i64 = sqlx::query_scalar("SELECT feed_cost_micros FROM dp_orgs WHERE org_id = $1")
        .bind(ORG)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(cost, 50);
    assert_eq!(pending(&cp).await, 0);
}

fn branch_outcome(
    id: SessionId,
    branch: u64,
    version: u64,
    kind: &str,
    projection: bool,
) -> Record {
    let mut value = outcome(version, kind);
    if let Record::Session {
        session_id,
        history_branch,
        projection_only,
        ..
    } = &mut value
    {
        *session_id = id.to_string();
        *history_branch = Some(branch);
        *projection_only = projection;
    }
    value
}
async fn summary_counts(cp: &ControlPlane) -> (i64, i64) {
    sqlx::query_as("SELECT COALESCE(sum(dp_turns_completed),0)::bigint,COALESCE(sum(dp_turns_failed),0)::bigint FROM monitoring_minutes WHERE org_id=$1")
        .bind(ORG).fetch_one(cp.db.pool()).await.unwrap()
}
#[tokio::test]
async fn same_second_restore_projection_and_counters_use_full_authorized_branch() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    let prefix = 1_800_000_000u64 << 32;
    let version = prefix | 7;
    super::feed_mutable::authorize(&cp, id, prefix | 1).await;
    let old = branch_outcome(id, prefix | 1, version, "completed", false);
    enqueue(&cp, input("same-second-old", vec![record(1, old.clone())])).await;
    drain(&cp).await;
    super::feed_mutable::authorize(&cp, id, prefix | 2).await;
    let new = branch_outcome(id, prefix | 2, version, "failed", false);
    enqueue(&cp, input("same-second-new", vec![record(1, new.clone())])).await;
    drain(&cp).await;
    let mut replay = input("same-second-moved", vec![record(1, old), record(2, new)]);
    replay.incarnation = 2;
    enqueue(&cp, replay).await;
    drain(&cp).await;
    assert_eq!(summary_counts(&cp).await, (1, 1));
    let latest: (String, String) = sqlx::query_as(
        "SELECT history_branch::text,status FROM dp_session_summaries WHERE session_id=$1",
    )
    .bind(id.to_string())
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(latest, ((prefix | 2).to_string(), "idle".into()));
    let receipts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM dp_feed_session_counter_receipts WHERE org_id=$1")
            .bind(ORG)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(receipts, 2);
}
#[tokio::test]
async fn authorized_restore_replaces_old_future_and_old_unseen_outcomes_only_count() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    super::feed_mutable::authorize(&cp, id, 111).await;
    let mut old = branch_outcome(id, 111, 900, "failed", false);
    if let Record::Session {
        last_activity_unix_ms,
        ..
    } = &mut old
    {
        *last_activity_unix_ms = 1_900_000_000_000;
    }
    enqueue(&cp, input("old-future", vec![record(1, old)])).await;
    drain(&cp).await;
    super::feed_mutable::authorize(&cp, id, 222).await;
    let mut refresh = branch_outcome(id, 222, 7, "completed", true);
    if let Record::Session {
        last_activity_unix_ms,
        turns,
        ..
    } = &mut refresh
    {
        *last_activity_unix_ms = 1_800_000_000_000;
        *turns = 1;
    }
    enqueue(
        &cp,
        input("restore-refresh", vec![record(1, refresh.clone())]),
    )
    .await;
    drain(&cp).await;
    assert_eq!(
        summary_counts(&cp).await,
        (0, 1),
        "activation/Revert projection is not another outcome"
    );
    let row:(i64,String,i64)=sqlx::query_as("SELECT d.session_version,s.last_turn_status,(extract(epoch FROM s.last_turn_at)*1000)::bigint FROM dp_session_summaries d JOIN sessions s ON d.session_id=$1 AND s.id=$2").bind(id.to_string()).bind(id).fetch_one(cp.db.pool()).await.unwrap();
    assert_eq!(row, (7, "completed".into(), 1_800_000_000_000));
    // A projection-only receipt cannot reserve a real logical outcome.
    if let Record::Session {
        projection_only, ..
    } = &mut refresh
    {
        *projection_only = false;
    }
    enqueue(&cp, input("real-after-refresh", vec![record(1, refresh)])).await;
    drain(&cp).await;
    let unseen = branch_outcome(id, 111, 901, "completed", false);
    let mut legacy = outcome(999, "failed");
    if let Record::Session { session_id, .. } = &mut legacy {
        *session_id = id.to_string();
    }
    enqueue(
        &cp,
        input(
            "old-unseen",
            vec![record(1, unseen.clone()), record(2, legacy.clone())],
        ),
    )
    .await;
    drain(&cp).await;
    enqueue(
        &cp,
        input(
            "old-unseen-replay",
            vec![record(1, unseen), record(2, legacy)],
        ),
    )
    .await;
    drain(&cp).await;
    assert_eq!(
        summary_counts(&cp).await,
        (2, 2),
        "old unseen archive outcomes count once without overwriting latest"
    );
    let latest: (i64, String) = sqlx::query_as(
        "SELECT session_version,history_branch::text FROM dp_session_summaries WHERE session_id=$1",
    )
    .bind(id.to_string())
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(latest, (7, "222".into()));
}
#[tokio::test]
async fn unknown_branch_cannot_self_authorize_before_bootstrap_proof() {
    let (cp, _, _) = control_plane().await;
    let id = tracked(&cp).await;
    let now = chrono::Utc::now();
    let attempt = crate::storage::transaction::scope(
        &cp.db,
        async {
            cp.db
                .dp_upsert_session_summary_at_branch(
                    crate::storage::DpSessionSummary {
                        session_id: &id.to_string(),
                        org_id: ORG,
                        data_plane_id: "dp-1",
                        agent_id: "a",
                        session_version: 4,
                        title: "held",
                        status: "idle",
                        turns: 1,
                        cost_micros: 0,
                        created_at: now,
                        last_activity_at: now,
                    },
                    Some(444),
                )
                .await
        },
        |e| e,
    )
    .await;
    assert!(attempt.is_err());
    let branch: Option<String> = sqlx::query_scalar(
        "SELECT history_branch::text FROM dp_session_summaries WHERE session_id=$1",
    )
    .bind(id.to_string())
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(branch, None);
    super::feed_mutable::authorize(&cp, id, 444).await;
    enqueue(
        &cp,
        input(
            "bootstrap-projection",
            vec![record(1, branch_outcome(id, 444, 4, "completed", true))],
        ),
    )
    .await;
    drain(&cp).await;
    assert_eq!(summary_counts(&cp).await, (0, 0));
    let branch: String = sqlx::query_scalar(
        "SELECT history_branch::text FROM dp_session_summaries WHERE session_id=$1",
    )
    .bind(id.to_string())
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(branch, "444");
}
