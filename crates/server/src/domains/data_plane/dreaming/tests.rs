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
