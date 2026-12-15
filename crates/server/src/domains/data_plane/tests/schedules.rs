//! A v2 session's schedules (`schedules.rs`), on a real database: the
//! control plane's schedule of a moved session moves to its shard once and
//! stops firing here; a fire a shard sends back for its Slack session is
//! kept once until sent.

use super::*;
use crate::domains::data_plane::schedules as dp_schedules;
use crate::domains::session_schedules::SessionScheduleService;

async fn v2_session(cp: &ControlPlane) -> everruns_contracts::typed_id::SessionId {
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let id = cp.db.create_session(row).await.unwrap().id;
    sessions::created(cp, ORG, id, harness, None, &[], None)
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn a_moved_sessions_schedule_moves_to_its_shard_once() {
    let (cp, seen, _) = control_plane().await;
    let id = v2_session(&cp).await;
    let service = SessionScheduleService::new(cp.db.clone());
    let later = chrono::Utc::now() + chrono::Duration::hours(1);
    let legacy = service
        .create(
            ORG,
            id,
            "brief the family".into(),
            None,
            Some(later),
            "UTC".into(),
        )
        .await
        .unwrap();
    // Due within the minute: the control plane's scheduler fires it, the
    // sweep leaves it.
    let soon = service
        .create(
            ORG,
            id,
            "almost due".into(),
            None,
            Some(chrono::Utc::now() + chrono::Duration::seconds(20)),
            "UTC".into(),
        )
        .await
        .unwrap();

    assert_eq!(dp_schedules::sweep(&cp).await.unwrap(), (0, 1));

    let sent: Vec<Value> = seen
        .lock()
        .commands
        .iter()
        .filter(|(s, c, _)| s == &id.to_string() && c == "schedules")
        .map(|(_, _, body)| body.clone())
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["action"]["op"], "create_schedule");
    assert_eq!(sent[0]["action"]["schedule"]["id"], json!(legacy.id));
    assert_eq!(
        sent[0]["action"]["schedule"]["next_trigger_at"],
        json!(legacy.next_trigger_at)
    );

    let moved = cp
        .db
        .get_session_schedule(ORG, legacy.id)
        .await
        .unwrap()
        .unwrap();
    assert!(moved.deleted_at.is_some(), "kept, marked deleted");
    assert_eq!(moved.stop_reason.as_deref(), Some(dp_schedules::MOVED));
    assert!(moved.next_trigger_at.is_none(), "never fires here again");
    let kept = cp
        .db
        .get_session_schedule(ORG, soon.id)
        .await
        .unwrap()
        .unwrap();
    assert!(kept.deleted_at.is_none());

    assert_eq!(dp_schedules::sweep(&cp).await.unwrap(), (0, 0), "once");
}

#[tokio::test]
async fn a_shards_schedule_fire_is_kept_once_until_sent() {
    let (cp, _, _) = control_plane().await;
    let id = v2_session(&cp).await;
    let message = everruns_contracts::typed_id::MessageId::new().to_string();
    let metadata = json!({"source": "schedule", "schedule_id": "sched_x"});
    for _ in 0..2 {
        dp_schedules::record_fire(
            &cp,
            ORG,
            &id.to_string(),
            "sched_x",
            &message,
            "brief the family",
            &metadata,
        )
        .await
        .unwrap();
    }
    // Another org's session: dropped.
    dp_schedules::record_fire(
        &cp,
        ORG + 1,
        &id.to_string(),
        "sched_y",
        "m2",
        "x",
        &metadata,
    )
    .await
    .unwrap();

    let fires = dp_schedules::claim_fires(&cp, 10).await.unwrap();
    assert_eq!(fires.len(), 1, "{fires:?}");
    assert_eq!(fires[0].message_id, message);
    assert_eq!(fires[0].text, "brief the family");
    assert_eq!(fires[0].attempts, 1);
    assert!(
        dp_schedules::claim_fires(&cp, 10).await.unwrap().is_empty(),
        "claimed for a while"
    );
    dp_schedules::fire_sent(&cp, &message, "channel")
        .await
        .unwrap();
    let via: Option<String> =
        sqlx::query_scalar("SELECT sent_via FROM dp_schedule_fires WHERE message_id = $1")
            .bind(&message)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(via.as_deref(), Some("channel"));
}

/// A move whose answer was lost keeps its claim: the control plane's
/// scheduler never fires a row the adoption holds, however old the claim,
/// since the shard may already own the schedule.
#[tokio::test]
async fn the_scheduler_never_takes_a_row_the_adoption_holds() {
    let (cp, _, _) = control_plane().await;
    let id = v2_session(&cp).await;
    let service = SessionScheduleService::new(cp.db.clone());
    let due = service
        .create(
            ORG,
            id,
            "held".into(),
            None,
            Some(chrono::Utc::now() + chrono::Duration::hours(1)),
            "UTC".into(),
        )
        .await
        .unwrap();
    sqlx::query(
        "UPDATE session_schedules
            SET next_trigger_at = NOW() - INTERVAL '1 minute',
                claimed_by = $2, claimed_at = NOW() - INTERVAL '1 hour'
          WHERE id = $1",
    )
    .bind(due.id.uuid())
    .bind(dp_schedules::ADOPTION)
    .execute(cp.db.pool())
    .await
    .unwrap();

    let claimed = cp
        .db
        .claim_due_session_schedules("scheduler-1", 100)
        .await
        .unwrap();
    assert!(
        claimed.iter().all(|row| row.id != due.id),
        "a stale adoption claim is not the scheduler's to take"
    );
}

/// A move whose first answer was lost (HTTP 500) stays held past the row's
/// due time and is asked again; the second answer moves it. The control
/// plane's scheduler takes nothing meanwhile, so one place owns the
/// occurrence.
#[tokio::test]
async fn a_held_move_is_asked_again_after_its_due_time() {
    let (cp, seen, _) = control_plane().await;
    let id = v2_session(&cp).await;
    let service = SessionScheduleService::new(cp.db.clone());
    let row = service
        .create(
            ORG,
            id,
            "held".into(),
            None,
            Some(chrono::Utc::now() + chrono::Duration::hours(1)),
            "UTC".into(),
        )
        .await
        .unwrap();
    seen.lock().schedule_answers.push_back(500);

    assert_eq!(dp_schedules::sweep(&cp).await.unwrap(), (0, 0));
    let held = cp
        .db
        .get_session_schedule(ORG, row.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(held.claimed_by.as_deref(), Some(dp_schedules::ADOPTION));
    assert!(held.deleted_at.is_none());

    // The due time passes while the row is held.
    sqlx::query(
        "UPDATE session_schedules SET next_trigger_at = NOW() - INTERVAL '1 minute' WHERE id = $1",
    )
    .bind(row.id.uuid())
    .execute(cp.db.pool())
    .await
    .unwrap();
    let fired = cp
        .db
        .claim_due_session_schedules("scheduler-1", 100)
        .await
        .unwrap();
    assert!(
        fired.iter().all(|r| r.id != row.id),
        "the scheduler leaves a held row"
    );

    assert_eq!(dp_schedules::sweep(&cp).await.unwrap(), (0, 1));
    let moved = cp
        .db
        .get_session_schedule(ORG, row.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(moved.stop_reason.as_deref(), Some(dp_schedules::MOVED));
    let creates = seen
        .lock()
        .commands
        .iter()
        .filter(|(s, c, b)| {
            s == &id.to_string() && c == "schedules" && b["action"]["op"] == "create_schedule"
        })
        .count();
    assert_eq!(creates, 2, "the same create, asked again");
}

/// A first attempt the shard refused (HTTP 4xx) hands the row back to the
/// control plane's scheduler at once.
#[tokio::test]
async fn a_refused_move_hands_the_row_back() {
    let (cp, seen, _) = control_plane().await;
    let id = v2_session(&cp).await;
    let service = SessionScheduleService::new(cp.db.clone());
    let row = service
        .create(
            ORG,
            id,
            "refused".into(),
            None,
            Some(chrono::Utc::now() + chrono::Duration::hours(1)),
            "UTC".into(),
        )
        .await
        .unwrap();
    seen.lock().schedule_answers.push_back(422);

    assert_eq!(dp_schedules::sweep(&cp).await.unwrap(), (0, 0));
    let back = cp
        .db
        .get_session_schedule(ORG, row.id)
        .await
        .unwrap()
        .unwrap();
    assert!(back.claimed_by.is_none(), "{:?}", back.claimed_by);
    assert!(back.deleted_at.is_none());
}

/// A lost answer (500), then the gateway turning the retry away (429 Busy):
/// the retry never reached the shard, so it says nothing about the first
/// attempt and the row stays held. The next sweep moves it.
#[tokio::test]
async fn a_busy_retry_keeps_a_held_move() {
    let (cp, seen, _) = control_plane().await;
    let id = v2_session(&cp).await;
    let service = SessionScheduleService::new(cp.db.clone());
    let row = service
        .create(
            ORG,
            id,
            "busy".into(),
            None,
            Some(chrono::Utc::now() + chrono::Duration::hours(1)),
            "UTC".into(),
        )
        .await
        .unwrap();
    seen.lock().schedule_answers.extend([500, 429]);

    for _ in 0..2 {
        assert_eq!(dp_schedules::sweep(&cp).await.unwrap(), (0, 0));
        let held = cp
            .db
            .get_session_schedule(ORG, row.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(held.claimed_by.as_deref(), Some(dp_schedules::ADOPTION));
        assert!(held.deleted_at.is_none());
    }

    assert_eq!(dp_schedules::sweep(&cp).await.unwrap(), (0, 1));
    let moved = cp
        .db
        .get_session_schedule(ORG, row.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(moved.stop_reason.as_deref(), Some(dp_schedules::MOVED));
}

#[tokio::test]
async fn a_schedule_fire_waits_for_its_projection_but_skips_a_deleted_session() {
    use everruns_contracts::typed_id::{MessageId, SessionId};

    let (cp, _, _) = control_plane().await;
    let session = SessionId::new();
    let session_id = session.to_string();
    let message = MessageId::new().to_string();
    let now = chrono::Utc::now();
    cp.db
        .dp_upsert_session_summary(crate::storage::DpSessionSummary {
            session_id: &session_id,
            org_id: ORG,
            data_plane_id: "dp-1",
            agent_id: "",
            session_version: 0,
            title: "",
            status: "idle",
            turns: 0,
            cost_micros: 0,
            created_at: now,
            last_activity_at: now,
        })
        .await
        .unwrap();
    let metadata = json!({"source": "schedule"});
    let error = dp_schedules::record_fire(
        &cp,
        ORG,
        &session_id,
        "schedule",
        &message,
        "brief",
        &metadata,
    )
    .await
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("no control-plane projection yet")
    );
    assert!(dp_schedules::claim_fires(&cp, 10).await.unwrap().is_empty());

    // The same durable inbox record may retry after a later summary creates the CP row.
    cp.db
        .create_session_with_id(
            session.uuid(),
            crate::storage::test_database::test_session_row(ORG),
        )
        .await
        .unwrap();
    for _ in 0..2 {
        dp_schedules::record_fire(
            &cp,
            ORG,
            &session_id,
            "schedule",
            &message,
            "brief",
            &metadata,
        )
        .await
        .unwrap();
    }
    assert_eq!(dp_schedules::claim_fires(&cp, 10).await.unwrap().len(), 1);
    cp.db.delete_session(ORG, session).await.unwrap();
    dp_schedules::record_fire(
        &cp,
        ORG,
        &session_id,
        "schedule",
        "deleted-session-occurrence",
        "brief",
        &metadata,
    )
    .await
    .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_schedule_fires")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(
        count, 1,
        "the deleted session did not accept another occurrence"
    );
}

#[tokio::test]
async fn a_schedule_fire_and_its_sent_marker_use_the_core_transaction_connection() {
    let (cp, _, _) = control_plane().await;
    let session_id = v2_session(&cp).await.to_string();
    let metadata = json!({"source": "schedule"});
    let message = everruns_contracts::typed_id::MessageId::new().to_string();
    // Leave precisely one pool connection for the core transaction. A raw pool query
    // inside it would wait for itself; all reads and writes must reuse its connection.
    let mut reserved = Vec::new();
    for _ in 1..cp.db.pool().options().get_max_connections() {
        reserved.push(cp.db.pool().acquire().await.unwrap());
    }
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        crate::storage::transaction::scope(
            &cp.db,
            async {
                dp_schedules::record_fire(
                    &cp,
                    ORG,
                    &session_id,
                    "schedule",
                    &message,
                    "brief",
                    &metadata,
                )
                .await?;
                dp_schedules::fire_sent(&cp, &message, "channel").await?;
                let sent: bool = sqlx::query_scalar(
                    "SELECT sent_at IS NOT NULL FROM dp_schedule_fires WHERE message_id = $1",
                )
                .bind(&message)
                .fetch_one(cp.db.database().tx_pool())
                .await?;
                assert!(sent);
                Err::<(), _>(anyhow::anyhow!("roll back schedule custody"))
            },
            |error| error,
        ),
    )
    .await
    .expect("schedule custody waited for a second pool connection");
    assert_eq!(
        result.unwrap_err().to_string(),
        "roll back schedule custody"
    );
    drop(reserved);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM dp_schedule_fires WHERE message_id = $1")
            .bind(&message)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(
        count, 0,
        "schedule custody must roll back with its core receipt"
    );
}
