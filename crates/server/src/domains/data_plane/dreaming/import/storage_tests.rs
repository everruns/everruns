use super::*;
fn cp() -> ControlPlane {
    let db = Arc::new(StorageBackend::test_database());
    let encryption = Arc::new(
        crate::storage::EncryptionService::new(
            "v1:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            &[],
        )
        .unwrap(),
    );
    ControlPlane::new(db, Some(encryption), super::super::super::Link::default())
}
async fn value(cp: &ControlPlane, key: &str) -> Value {
    let encrypted: Vec<u8> =
        sqlx::query_scalar("SELECT value_encrypted FROM dreaming_state WHERE org_id=1 AND key=$1")
            .bind(key)
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    serde_json::from_str(
        &cp.encryption()
            .unwrap()
            .decrypt_to_string(&encrypted)
            .unwrap(),
    )
    .unwrap()
}
#[tokio::test]
async fn concurrent_retained_imports_add_shared_budgets_once_and_encrypt_the_state() {
    let cp = cp();
    let a = cp.db.create_test_session().await;
    let b = cp.db.create_test_session().await;
    let row = everruns_core::dreaming::DreamStateRow {
        revision: 7,
        value: r#"{"day":20,"runs":2,"reserved_usd":0.25}"#.into(),
        session_id: None,
        due_at: None,
    };
    let (first, duplicate) = tokio::join!(
        import_row(&cp, 1, a, "budget:shared", &row),
        import_row(&cp, 1, a, "budget:shared", &row)
    );
    first.unwrap();
    duplicate.unwrap();
    import_row(&cp, 1, b, "budget:shared", &row).await.unwrap();
    assert_eq!(value(&cp, "budget:shared").await["runs"], 4);
    assert_eq!(value(&cp, "budget:shared").await["reserved_usd"], 0.5);
    let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_dreaming_imports")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(receipts, 2);
}
#[tokio::test]
async fn stale_workers_cannot_advance_turn_counters_or_cursors_and_replays_do_not_recount() {
    let cp = cp();
    let session = cp.db.create_test_session().await;
    let token = uuid::Uuid::new_v4();
    sqlx::query("INSERT INTO dp_dreaming_work(session_id,org_id,imported,imported_turn,lease_token,leased_until) VALUES($1,1,TRUE,'old',$2,now()+interval '6 minutes')")
        .bind(session.uuid()).bind(token).execute(cp.db.pool()).await.unwrap();
    assert!(
        !observed(&cp, 1, session, token, 1, "before-old")
            .await
            .unwrap()
    );
    assert!(!observed(&cp, 1, session, token, 2, "old").await.unwrap());
    assert!(observed(&cp, 1, session, token, 3, "new").await.unwrap());
    assert!(!observed(&cp, 1, session, token, 3, "new").await.unwrap());
    let key = format!("turns:{session}");
    assert_eq!(value(&cp, &key).await["new_turns"], 1);
    assert!(
        observed(&cp, 1, session, uuid::Uuid::new_v4(), 4, "stale")
            .await
            .is_err()
    );
    sqlx::query(
        "UPDATE dp_dreaming_work SET leased_until=now()-interval '1 second' WHERE session_id=$1",
    )
    .bind(session.uuid())
    .execute(cp.db.pool())
    .await
    .unwrap();
    assert!(
        observed(&cp, 1, session, token, 4, "expired")
            .await
            .is_err()
    );
    assert_eq!(value(&cp, &key).await["new_turns"], 1);
    let cursor: i32 =
        sqlx::query_scalar("SELECT after_sequence FROM dp_dreaming_work WHERE session_id=$1")
            .bind(session.uuid())
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(cursor, 3);
}
/// Prod, 2026-12-30: the last turn v1 counted stays in the control plane when
/// the session moves, so the data plane's log never cleared the marker and the
/// session was deferred for good.
#[tokio::test]
async fn a_marker_in_the_v1_history_settles_and_counts_the_turns_after_it() {
    let cp = cp();
    let session = cp.db.create_test_session().await;
    let token = uuid::Uuid::new_v4();
    let key = format!("turns:{session}");
    let state = everruns_core::dreaming::DreamStateRow {
        revision: 1,
        value: r#"{"observed_turn":"v1-last","new_turns":4,"last_source":null,"job":null}"#.into(),
        session_id: Some(session),
        due_at: None,
    };
    import_row(&cp, 1, session, &key, &state).await.unwrap();
    sqlx::query("INSERT INTO dp_dreaming_work(session_id,org_id,imported,imported_turn,lease_token,leased_until) VALUES($1,1,TRUE,'v1-last',$2,now()+interval '6 minutes')")
        .bind(session.uuid()).bind(token).execute(cp.db.pool()).await.unwrap();
    for (sequence, turn) in [(11, "after-1"), (12, "after-2")] {
        assert!(
            !observed(&cp, 1, session, token, sequence, turn)
                .await
                .unwrap()
        );
    }
    // Not a moved session: a marker the log lacks stays an error.
    assert!(!settle_marker(&cp, 1, session, token).await.unwrap());
    sqlx::query("INSERT INTO dp_session_moves(session_id,org_id,state,from_sequence) VALUES($1,1,'done',10)")
        .bind(session.to_string()).execute(cp.db.pool()).await.unwrap();
    // Moved, but the turn is in neither history.
    assert!(!settle_marker(&cp, 1, session, token).await.unwrap());
    sqlx::query(
        "INSERT INTO events(session_id,sequence,event_type,data) VALUES($1,9,'turn.completed',$2)",
    )
    .bind(session.uuid())
    .bind(serde_json::json!({"turn_id":"v1-last"}))
    .execute(cp.db.pool())
    .await
    .unwrap();
    assert!(
        settle_marker(&cp, 1, session, uuid::Uuid::new_v4())
            .await
            .is_err()
    );
    assert_eq!(value(&cp, &key).await["new_turns"], 4);

    assert!(settle_marker(&cp, 1, session, token).await.unwrap());
    assert_eq!(value(&cp, &key).await["new_turns"], 6);
    // Settled once: a repeat counts nothing, and later turns count again.
    assert!(settle_marker(&cp, 1, session, token).await.unwrap());
    assert_eq!(value(&cp, &key).await["new_turns"], 6);
    assert!(
        observed(&cp, 1, session, token, 13, "after-3")
            .await
            .unwrap()
    );
    assert_eq!(value(&cp, &key).await["new_turns"], 7);
}
#[tokio::test]
async fn conflicting_import_does_not_overwrite_or_commit_a_receipt() {
    let cp = cp();
    let session = cp.db.create_test_session().await;
    let key = format!("session:{session}");
    let original = everruns_core::dreaming::DreamStateRow {
        revision: 1,
        value: r#"{"protected":"evidence"}"#.into(),
        session_id: Some(session),
        due_at: Some(10),
    };
    import_row(&cp, 1, session, &key, &original).await.unwrap();
    let other = cp.db.create_test_session().await;
    let conflicting = everruns_core::dreaming::DreamStateRow {
        value: r#"{"protected":"conflict"}"#.into(),
        ..original
    };
    assert!(import_row(&cp, 1, other, &key, &conflicting).await.is_err());
    assert_eq!(value(&cp, &key).await["protected"], "evidence");
    let receipts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM dp_dreaming_imports WHERE session_id=$1")
            .bind(other.uuid())
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(receipts, 0);
}
