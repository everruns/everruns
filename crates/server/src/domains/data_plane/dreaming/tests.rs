use super::*;

async fn claim(db: &StorageBackend, session: SessionId) -> uuid::Uuid {
    let token = uuid::Uuid::new_v4();
    sqlx::query("UPDATE dp_dreaming_work SET lease_token=$1,leased_until=now()+interval '6 minutes' WHERE session_id=$2")
        .bind(token)
        .bind(session.uuid())
        .execute(db.pool())
        .await
        .unwrap();
    token
}

/// (failures, seconds until the next pick)
async fn state(db: &StorageBackend, session: SessionId) -> (i32, f64) {
    let row = sqlx::query("SELECT failures, extract(epoch from retry_at-now())::float8 AS wait FROM dp_dreaming_work WHERE session_id=$1")
        .bind(session.uuid())
        .fetch_one(db.pool())
        .await
        .unwrap();
    (row.get("failures"), row.get("wait"))
}

#[tokio::test]
async fn a_failing_session_backs_off_exponentially_and_a_finished_pass_resets_it() {
    let db = StorageBackend::test_database();
    let session = db.create_test_session().await;
    sqlx::query("INSERT INTO dp_dreaming_work(session_id,org_id) VALUES($1,1)")
        .bind(session.uuid())
        .execute(db.pool())
        .await
        .unwrap();

    let mut waits = Vec::new();
    for _ in 0..12 {
        let token = claim(&db, session).await;
        assert!(
            release(db.pool(), session, 1, token, 1, 0, false)
                .await
                .unwrap()
        );
        waits.push(state(&db, session).await);
    }
    // 1, 2, 4 ... minutes, capped at six hours.
    assert_eq!(waits[0].0, 1);
    assert!((55.0..=60.0).contains(&waits[0].1), "{waits:?}");
    assert!((115.0..=120.0).contains(&waits[1].1), "{waits:?}");
    assert!((235.0..=240.0).contains(&waits[2].1), "{waits:?}");
    assert_eq!(waits[11].0, 12);
    assert!((21_595.0..=21_600.0).contains(&waits[11].1), "{waits:?}");

    // A new completed turn wakes it at once without forgetting the failures.
    sqlx::query("UPDATE dp_dreaming_work SET requested_version=requested_version+1,retry_at=LEAST(retry_at,now()) WHERE session_id=$1")
        .bind(session.uuid())
        .execute(db.pool())
        .await
        .unwrap();
    assert!(state(&db, session).await.1 <= 0.0);

    let token = claim(&db, session).await;
    assert!(
        release(db.pool(), session, 1, token, 2, 3, true)
            .await
            .unwrap()
    );
    let (failures, wait) = state(&db, session).await;
    assert_eq!(failures, 0);
    assert!((10.0..=15.0).contains(&wait), "{wait}");
}

#[tokio::test]
async fn a_stale_lease_cannot_release_the_session() {
    let db = StorageBackend::test_database();
    let session = db.create_test_session().await;
    sqlx::query("INSERT INTO dp_dreaming_work(session_id,org_id) VALUES($1,1)")
        .bind(session.uuid())
        .execute(db.pool())
        .await
        .unwrap();
    claim(&db, session).await;
    assert!(
        !release(db.pool(), session, 1, uuid::Uuid::new_v4(), 1, 0, false)
            .await
            .unwrap()
    );
    assert_eq!(state(&db, session).await.0, 0);
}

use crate::worker_link::direct_worker_adapters::tests as fixtures;

fn encrypted_adapters() -> DirectWorkerAdapters {
    let encryption = crate::storage::EncryptionService::new(
        "v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        &[],
    )
    .unwrap();
    fixtures::test_adapters().with_encryption(Some(Arc::new(encryption)))
}

async fn session_without_a_person(adapters: &DirectWorkerAdapters) -> SessionId {
    let org = everruns_core::DEFAULT_ORG_ID;
    let db = &adapters.db;
    let harness = fixtures::seed_harness_for_platform_store(db, org, "platform-chat", true).await;
    fixtures::seed_platform_session(db, org, harness, None).await
}

fn destination(mount: &str) -> Value {
    serde_json::json!({"destinations": [{"mount": mount, "path": "/learned"}]})
}

/// Prod, 2026-12-30: Worker's default destination on a session no person
/// started was retried for as long as the session existed.
#[tokio::test]
async fn a_session_without_a_person_is_refused_private_memory_before_any_history_is_read() {
    let adapters = encrypted_adapters();
    let org = everruns_core::DEFAULT_ORG_ID;
    let session = session_without_a_person(&adapters).await;
    let ask = |config| refusal(&adapters, org, session, config);

    assert!(ask(destination("/memory/user")).await.unwrap().is_some());
    assert_eq!(ask(destination("/memory/shared")).await.unwrap(), None);
    // A config nobody can read is a failure, not a refusal.
    assert!(ask(serde_json::json!({"destinations": 1})).await.is_err());
}

#[tokio::test]
async fn stopping_ends_a_queued_job_and_keeps_proposals_awaiting_review() {
    let adapters = encrypted_adapters();
    let org = everruns_core::DEFAULT_ORG_ID;
    let store = adapters.dreaming_store().unwrap();
    for completed in [false, true] {
        let session = adapters.db.create_test_session().await;
        let key = runner::job_key(session);
        let output =
            serde_json::json!({"notes": [{"text": "t", "kind": "fact", "evidence": ["e"]}]});
        let state = serde_json::json!({"job": {
            "session_id": session, "config": destination("/memory/user"), "source_end": "e",
            "evidence": [], "due_at": 5, "operation_id": "op", "destination_index": 0,
            "output": null, "proposals": {"0": output}, "completed": completed, "attempts": 0,
        }});
        let due = (!completed).then_some(5);
        store
            .compare_exchange(org, &key, None, &state.to_string(), Some(session), due)
            .await
            .unwrap();

        stop_unwritable(&adapters, org, session).await.unwrap();

        let row = store.get(org, &key).await.unwrap().unwrap();
        let state: runner::DreamSessionState = serde_json::from_str(&row.value).unwrap();
        let job = state.job.unwrap();
        assert!(job.completed);
        assert_eq!(job.proposals.len(), 1);
        assert_eq!(row.due_at, None);
        // Work that had already ended is left untouched.
        assert_eq!(row.revision, if completed { 1 } else { 2 });
    }
}
