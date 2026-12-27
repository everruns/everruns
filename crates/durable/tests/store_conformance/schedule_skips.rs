//! Scheduled-activity skip cases of the store conformance suite.

use super::*;
use everruns_durable::{CreateScheduleRow, ScheduleTargetType, Schedules};

async fn activity_schedule<H: Harness>(h: &H, ty: &str) -> Uuid {
    h.store()
        .create_schedule(CreateScheduleRow {
            name: ty.to_string(),
            description: None,
            cron_expression: "@every 60s".into(),
            timezone: "UTC".into(),
            target_type: ScheduleTargetType::Activity,
            target_name: ty.to_string(),
            target_input: json!({}),
            enabled: true,
            max_concurrent: Some(1),
            catch_up_missed: false,
            max_catch_up: None,
            retry_policy: None,
            next_trigger_at: Some(chrono::Utc::now()),
        })
        .await
        .unwrap()
}

/// Fire the schedule's current occurrence; returns the enqueued task, if any.
async fn fire<H: Harness>(h: &H, id: Uuid, ty: &str) -> Option<Uuid> {
    let due = h
        .store()
        .get_schedule(id)
        .await
        .unwrap()
        .next_trigger_at
        .unwrap();
    h.store()
        .dispatch_scheduled_activity(
            id,
            due,
            due + chrono::Duration::seconds(60),
            task(None, ty, "tick"),
        )
        .await
        .unwrap()
}

/// A pending task keeps skipping later occurrences however many skipped rows
/// pile up after it, and once it is done the next occurrence enqueues again.
pub(super) async fn pending_task_skips_until_it_is_claimed<H: Harness>(h: H) {
    let ty = activity_type();
    let id = activity_schedule(&h, &ty).await;
    let first = fire(&h, id, &ty).await.expect("first occurrence enqueues");
    for _ in 0..25 {
        assert_eq!(fire(&h, id, &ty).await, None, "previous task still pending");
    }
    let w = worker(&h, &ty).await;
    assert_eq!(claim(&h, &w, &ty, 1).await, vec![first]);
    h.store().complete_task(first, &w, json!(1)).await.unwrap();
    let second = fire(&h, id, &ty).await.expect("enqueues once done");
    assert_ne!(second, first);
    let stats = h.store().get_schedule_stats(id).await.unwrap();
    assert_eq!(stats.successful_executions, 2);
    assert_eq!(stats.skipped_executions, 25);
}

/// The pending check must not walk the skipped (task-less) executions: in
/// prod it stepped over every tick a stuck task had skipped and became the
/// largest load on the database.
#[cfg(feature = "postgres-tests")]
#[tokio::test]
async fn pending_check_reads_one_execution_however_many_were_skipped() {
    let h = Postgres::connect().await;
    let ty = activity_type();
    let id = activity_schedule(&h, &ty).await;
    fire(&h, id, &ty).await.expect("first occurrence enqueues");
    let pool = h.0.pool();
    sqlx::query(
        "INSERT INTO durable_schedule_executions
           (id, schedule_id, scheduled_at, status, error, completed_at, duration_ms, created_at)
         SELECT gen_random_uuid(), $1, now(), 'skipped', 'previous task still pending', now(), 0,
                now() + make_interval(secs => g)
         FROM generate_series(1, 5000) g",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("ANALYZE durable_schedule_executions")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(fire(&h, id, &ty).await, None, "still pending");

    let pending_check =
        everruns_durable::persistence::PostgresWorkflowEventStore::LAST_DISPATCHED_TASK_PENDING;
    // A constant from this crate, not input.
    let explain = format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {pending_check}");
    let plan: serde_json::Value = sqlx::query_scalar(sqlx::AssertSqlSafe(explain))
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
    fn buffers(node: &serde_json::Value) -> i64 {
        node["Shared Hit Blocks"].as_i64().unwrap_or(0)
            + node["Shared Read Blocks"].as_i64().unwrap_or(0)
    }
    let root = &plan[0]["Plan"];
    assert!(
        buffers(root) < 50,
        "pending check read {} buffers over 5,000 skipped executions: {plan:#}",
        buffers(root)
    );
}

/// A `running` execution row on an activity schedule is a leftover of the
/// pre-dispatch path: it never finishes, so it must not count against
/// `max_concurrent`. Three such rows stopped the Agent source sync job for
/// seven weeks in prod.
pub(super) async fn leftover_running_execution_does_not_block<H: Harness>(h: H) {
    let ty = activity_type();
    let id = activity_schedule(&h, &ty).await;
    h.store()
        .create_schedule_execution(id, chrono::Utc::now() - chrono::Duration::days(50))
        .await
        .unwrap();
    assert!(
        fire(&h, id, &ty).await.is_some(),
        "an abandoned running row must not skip the occurrence"
    );
}

/// `max_concurrent` counts the schedule's tasks a worker still runs: a
/// claimed task skips the next occurrence, and once it completes the
/// schedule enqueues again.
pub(super) async fn claimed_task_holds_the_concurrency_slot<H: Harness>(h: H) {
    let ty = activity_type();
    let id = activity_schedule(&h, &ty).await;
    let first = fire(&h, id, &ty).await.expect("first occurrence enqueues");
    let w = worker(&h, &ty).await;
    assert_eq!(claim(&h, &w, &ty, 1).await, vec![first]);
    assert_eq!(fire(&h, id, &ty).await, None, "first task still running");
    h.store().complete_task(first, &w, json!(1)).await.unwrap();
    assert!(fire(&h, id, &ty).await.is_some(), "enqueues once done");
    let stats = h.store().get_schedule_stats(id).await.unwrap();
    assert_eq!(stats.successful_executions, 2);
    assert_eq!(stats.skipped_executions, 1);
}
