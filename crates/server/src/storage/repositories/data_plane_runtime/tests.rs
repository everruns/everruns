//! Real repository lease/CAS proofs; no model or background worker is mocked.
use super::*;
use crate::storage::{DpSessionSummary, StorageBackend};
#[tokio::test]
async fn refresh_receipts_are_bounded_leased_and_bound_to_the_original_placement() {
    let db = StorageBackend::test_database();
    for plane in ["runtime-old", "runtime-new"] {
        db.dp_upsert_data_plane(plane, "https://example.test", "https://example.test")
            .await
            .unwrap();
    }
    db.dp_insert_org(2, "runtime-old", "key", &[0; 32])
        .await
        .unwrap();
    db.dp_set_org_enabled(2).await.unwrap();
    for _ in 0..4 {
        let row = db
            .create_session(crate::storage::test_database::test_session_row(2))
            .await
            .unwrap();
        db.dp_upsert_session_summary(DpSessionSummary {
            session_id: &row.id.to_string(),
            org_id: 2,
            data_plane_id: "runtime-old",
            agent_id: "test",
            session_version: 1,
            title: "",
            status: "idle",
            turns: 0,
            cost_micros: 0,
            created_at: chrono::Utc::now(),
            last_activity_at: chrono::Utc::now(),
        })
        .await
        .unwrap();
    }
    let (a, b) = tokio::join!(
        db.dp_claim_runtime_refresh(2),
        db.dp_claim_runtime_refresh(2)
    );
    let mut jobs = a.unwrap();
    let other = b.unwrap();
    assert_eq!(jobs.len(), 2);
    assert_eq!(other.len(), 2);
    jobs.extend(other);
    assert_eq!(jobs.len(), 4);
    assert_eq!(
        jobs.iter()
            .map(|job| &job.session_id)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        4
    );
    assert!(db.dp_claim_runtime_refresh(16).await.unwrap().is_empty());
    let job = &jobs[0];
    let stale = RuntimeRefresh {
        session_id: job.session_id.clone(),
        data_plane_id: job.data_plane_id.clone(),
        org_id: job.org_id,
        claim_token: uuid::Uuid::new_v4(),
    };
    assert!(!db.dp_finish_runtime_refresh(&stale, None).await.unwrap());
    assert!(db.dp_finish_runtime_refresh(job, None).await.unwrap());
    assert!(db.dp_claim_runtime_refresh(16).await.unwrap().is_empty());
    let moved = &jobs[1];
    sqlx::query("UPDATE dp_session_summaries SET data_plane_id='runtime-new' WHERE session_id=$1")
        .bind(&moved.session_id)
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("UPDATE dp_orgs SET data_plane_id='runtime-new' WHERE org_id=2")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(!db.dp_finish_runtime_refresh(moved, None).await.unwrap());
    let replacement = db.dp_claim_runtime_refresh(16).await.unwrap();
    assert_eq!(replacement.len(), 1);
    assert_eq!(replacement[0].data_plane_id, "runtime-new");
    let replacement = &replacement[0];
    sqlx::query("UPDATE dp_runtime_refresh SET lease_until=now()-interval '1 second' WHERE session_id=$1 AND data_plane_id=$2").bind(&replacement.session_id).bind(&replacement.data_plane_id).execute(db.pool()).await.unwrap();
    assert!(
        !db.dp_finish_runtime_refresh(replacement, None)
            .await
            .unwrap(),
        "an expired lease cannot complete before replacement either"
    );
    let retry = db.dp_claim_runtime_refresh(16).await.unwrap();
    assert_eq!(retry.len(), 1);
    assert_ne!(replacement.claim_token, retry[0].claim_token);
    assert!(
        !db.dp_finish_runtime_refresh(replacement, None)
            .await
            .unwrap()
    );
    assert!(
        db.dp_finish_runtime_refresh(&retry[0], Some("awaiting adapter"))
            .await
            .unwrap()
    );
    assert!(
        db.dp_claim_runtime_refresh(16).await.unwrap().is_empty(),
        "failures back off"
    );
    // The backoff doubles per consecutive failure; success resets it.
    // The session also keeps its row for the plane it moved from.
    let plane = retry[0].data_plane_id.clone();
    let wait = |db: StorageBackend, id: String| {
        let plane = plane.clone();
        async move {
            sqlx::query_as::<_, (i32, f64)>("SELECT failures, extract(epoch from retry_after-now())::float8 FROM dp_runtime_refresh WHERE session_id=$1 AND data_plane_id=$2")
            .bind(id)
            .bind(plane)
            .fetch_one(db.pool())
            .await
            .unwrap()
        }
    };
    let id = retry[0].session_id.clone();
    let (failures, secs) = wait(db.clone(), id.clone()).await;
    assert_eq!(failures, 1);
    assert!((55.0..=60.0).contains(&secs), "{secs}");
    sqlx::query(
        "UPDATE dp_runtime_refresh SET retry_after=now() WHERE session_id=$1 AND data_plane_id=$2",
    )
    .bind(&id)
    .bind(&plane)
    .execute(db.pool())
    .await
    .unwrap();
    let again = db.dp_claim_runtime_refresh(16).await.unwrap();
    assert_eq!(again.len(), 1);
    assert!(
        db.dp_finish_runtime_refresh(&again[0], Some("still awaiting"))
            .await
            .unwrap()
    );
    let (failures, secs) = wait(db.clone(), id.clone()).await;
    assert_eq!(failures, 2);
    assert!((115.0..=120.0).contains(&secs), "{secs}");
    sqlx::query(
        "UPDATE dp_runtime_refresh SET retry_after=now() WHERE session_id=$1 AND data_plane_id=$2",
    )
    .bind(&id)
    .bind(&plane)
    .execute(db.pool())
    .await
    .unwrap();
    let last = db.dp_claim_runtime_refresh(16).await.unwrap();
    assert!(db.dp_finish_runtime_refresh(&last[0], None).await.unwrap());
    assert_eq!(wait(db.clone(), id).await.0, 0);
}

#[tokio::test]
async fn negotiated_runtime_floor_survives_temporary_capacity_loss_and_rename() {
    let db = StorageBackend::test_database();
    db.dp_upsert_data_plane(
        "runtime-floor",
        "https://example.test",
        "https://example.test",
    )
    .await
    .unwrap();
    assert_eq!(
        db.dp_runtime_protocol_floor("runtime-floor").await.unwrap(),
        0
    );
    assert!(
        db.dp_record_runtime_protocol("runtime-floor", 5)
            .await
            .unwrap()
    );
    assert!(
        db.dp_record_runtime_protocol("runtime-floor", 4)
            .await
            .unwrap()
    );
    assert_eq!(
        db.dp_runtime_protocol_floor("runtime-floor").await.unwrap(),
        5
    );
    db.dp_rename_data_plane("runtime-floor", "runtime-renamed")
        .await
        .unwrap();
    assert_eq!(
        db.dp_runtime_protocol_floor("runtime-renamed")
            .await
            .unwrap(),
        5
    );
    db.dp_upsert_data_plane(
        "runtime-existing",
        "https://example.test",
        "https://example.test",
    )
    .await
    .unwrap();
    db.dp_record_runtime_protocol("runtime-existing", 4)
        .await
        .unwrap();
    db.dp_rename_data_plane("runtime-renamed", "runtime-existing")
        .await
        .unwrap();
    assert_eq!(
        db.dp_runtime_protocol_floor("runtime-existing")
            .await
            .unwrap(),
        5
    );
    db.dp_upsert_data_plane(
        "runtime-lower",
        "https://example.test",
        "https://example.test",
    )
    .await
    .unwrap();
    db.dp_record_runtime_protocol("runtime-lower", 4)
        .await
        .unwrap();
    db.dp_rename_data_plane("runtime-lower", "runtime-existing")
        .await
        .unwrap();
    assert_eq!(
        db.dp_runtime_protocol_floor("runtime-existing")
            .await
            .unwrap(),
        5
    );
}

#[tokio::test]
async fn sql_writers_cannot_lower_protocol_or_replace_runtime_authority_with_monetary_policy() {
    let db = StorageBackend::test_database();
    db.dp_upsert_data_plane(
        "runtime-sql",
        "https://example.test",
        "https://example.test",
    )
    .await
    .unwrap();
    db.dp_insert_org(2, "runtime-sql", "key", &[0; 32])
        .await
        .unwrap();
    db.dp_record_runtime_protocol("runtime-sql", 5)
        .await
        .unwrap();
    assert!(
        sqlx::query(
            "UPDATE data_planes SET runtime_protocol_floor=4 WHERE data_plane_id='runtime-sql'"
        )
        .execute(db.pool())
        .await
        .is_err()
    );
    let runtime =
        everruns_contracts::dataplane::ConfigChange::RuntimePolicy(Default::default()).to_value();
    db.dp_put_item(2, "policy", "runtime", 1, Some(&runtime))
        .await
        .unwrap();
    let legacy = everruns_contracts::dataplane::ConfigChange::Policy(Default::default()).to_value();
    assert!(
        db.dp_put_item(2, "policy", "runtime", 2, Some(&legacy))
            .await
            .is_err()
    );
    assert!(
        db.dp_put_item(2, "policy", "runtime", 2, None)
            .await
            .is_err()
    );
    assert_eq!(
        db.dp_item(2, "policy", "runtime")
            .await
            .unwrap()
            .unwrap()
            .body,
        Some(runtime)
    );
    db.dp_put_item(2, "policy", "policy", 1, Some(&legacy))
        .await
        .unwrap();
}
