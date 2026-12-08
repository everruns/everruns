//! Actual durable multipart recovery, ownership, and independent-plane identity.
use super::*;
use crate::domains::data_plane::feed_health as production_feed_health;
use everruns_contracts::dataplane::{
    FeedHealthPart, HEALTH_PART_ORGS, HealthOrgDigest, HealthPopulationDigest, OrgHealth,
};

fn health(index: u64, orgs: Vec<OrgHealth>) -> FeedRecord {
    let mut row = record(
        index,
        serde_json::from_value(serde_json::json!({
            "type":"Health","sessions":1025,"running_turns":1,"lag_ms":0,
            "minute_unix_ms":1_800_000_000_000_i64,"orgs":orgs
        }))
        .unwrap(),
    );
    row.org_id.clear();
    row
}
fn population() -> Vec<OrgHealth> {
    (0..=HEALTH_PART_ORGS)
        .map(|i| OrgHealth {
            org_id: if i == 0 {
                org_public(ORG)
            } else if i == HEALTH_PART_ORGS {
                org_public(3)
            } else {
                format!("unknown-{i}")
            },
            sessions: 1,
            agents_working: 1,
            ..Default::default()
        })
        .collect()
}
fn parts(index: u64, orgs: Vec<OrgHealth>) -> (Vec<FeedHealthPart>, FeedHealthPart) {
    let mut root = HealthPopulationDigest::new();
    for org in &orgs {
        root.push(org);
    }
    let mut finalize = FeedHealthPart {
        data_plane: "dp-1".into(),
        source: "shard-0".into(),
        incarnation: 1,
        record: health(index, vec![]),
        org_count: orgs.len() as u64,
        population_sha256: root.finish(),
        part_index: None,
        part_sha256: None,
    };
    let rows = orgs
        .chunks(HEALTH_PART_ORGS)
        .enumerate()
        .map(|(index, orgs)| {
            let mut part = finalize.clone();
            part.part_index = Some(index as u32);
            let mut digest = HealthOrgDigest::new();
            for org in orgs {
                digest.push(org);
            }
            part.part_sha256 = Some(digest.finish());
            if let Record::Health { orgs: values, .. } = &mut part.record.record {
                *values = orgs.to_vec();
            }
            part
        })
        .collect();
    // Keep the explicit empty header for zero-population finalization.
    if let Record::Health { orgs, .. } = &mut finalize.record.record {
        orgs.clear();
    }
    (rows, finalize)
}
async fn sibling(cp: &ControlPlane) {
    sqlx::query("INSERT INTO organizations(org_id,public_id,name) VALUES(3,$1,'Health sibling') ON CONFLICT DO NOTHING")
        .bind(org_public(3)).execute(cp.db.pool()).await.unwrap();
    enable_org(cp, 3, "dp-1").await.unwrap();
}
async fn pending(cp: &ControlPlane) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM dp_feed_health_inbox")
        .fetch_one(cp.db.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn parts_are_durable_before_primary_ack_and_recovery_counts_each_org_once() {
    let (cp, _, _) = control_plane().await;
    sibling(&cp).await;
    let cursor = cp.db.dp_feed_cursor("shard-0", "dp-1").await.unwrap();
    let (parts, finalize) = parts(10, population());
    for part in &parts {
        production_feed_health::validate(part).unwrap();
    }
    let ack = cp.db.dp_enqueue_health(&parts[0], &cursor).await.unwrap();
    assert_eq!(ack.feed.stored_through, (0, 0));
    assert_eq!(ack.next_part, 1);
    assert!(!ack.complete);
    cp.db.dp_enqueue_health(&parts[0], &cursor).await.unwrap();
    assert_eq!(pending(&cp).await, 1);
    assert!(cp.db.dp_enqueue_health(&finalize, &cursor).await.is_err());
    let budgets = BudgetService::new(cp.db.clone());
    let ahead = FeedBatch {
        data_plane: "dp-1".into(),
        source: "shard-0".into(),
        incarnation: 1,
        records: vec![record(11, usage("after-health", 1))],
    };
    assert!(
        feed::ingest_authenticated(&cp, &budgets, &[], ahead, cursor.clone())
            .await
            .is_err()
    );
    assert!(production_feed_health::process_one(&cp).await.unwrap());
    assert_eq!(pending(&cp).await, 0);
    // Completed bodies can be discarded before the full population arrives;
    // durable receipts still deduplicate a retry and allow final verification.
    cp.db.dp_enqueue_health(&parts[0], &cursor).await.unwrap();
    assert_eq!(pending(&cp).await, 0);
    cp.db.dp_enqueue_health(&parts[1], &cursor).await.unwrap();
    cp.db
        .dp_upsert_data_plane("dp-2", "http://unused", "http://unused")
        .await
        .unwrap();
    sqlx::query("UPDATE dp_orgs SET data_plane_id='dp-2' WHERE org_id=3")
        .execute(cp.db.pool())
        .await
        .unwrap();
    let ack = cp.db.dp_enqueue_health(&finalize, &cursor).await.unwrap();
    assert!(ack.complete);
    assert_eq!(ack.feed.stored_through, (10, 0));
    assert_eq!(pending(&cp).await, 1);
    assert!(production_feed_health::process_one(&cp).await.unwrap());
    cp.db.dp_enqueue_health(&finalize, &cursor).await.unwrap();
    assert_eq!(pending(&cp).await, 0);
    let rows:Vec<(i64,i32,i64,i64)>=sqlx::query_as("SELECT org_id,dp_reports,dp_sessions,dp_agents_working FROM monitoring_minutes WHERE minute=to_timestamp(1800000000) ORDER BY org_id")
        .fetch_all(cp.db.pool()).await.unwrap();
    assert!(rows.contains(&(0, 1, 1025, 2)));
    assert!(rows.contains(&(ORG, 1, 1, 1)));
    assert!(
        rows.contains(&(3, 1, 1, 1)),
        "accepted old placement remains valid after move: {rows:?}"
    );
    let capacity: (i64, i64) =
        sqlx::query_as("SELECT pending_records,pending_bytes FROM dp_feed_inbox_capacity")
            .fetch_one(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(capacity, (0, 0));
}

#[tokio::test]
async fn empty_population_has_explicit_finalize_and_bad_parts_do_not_advance() {
    let (cp, _, _) = control_plane().await;
    let cursor = cp.db.dp_feed_cursor("shard-0", "dp-1").await.unwrap();
    let (_, empty) = parts(2, vec![]);
    production_feed_health::validate(&empty).unwrap();
    assert!(
        cp.db
            .dp_enqueue_health(&empty, &cursor)
            .await
            .unwrap()
            .complete
    );
    assert!(production_feed_health::process_one(&cp).await.unwrap());
    let (parts, _) = parts(3, population());
    let mut bad = parts[0].clone();
    bad.part_sha256 = Some("0".repeat(64));
    assert!(production_feed_health::validate(&bad).is_err());
    bad = parts[0].clone();
    bad.population_sha256 = bad.population_sha256.to_uppercase();
    assert!(
        production_feed_health::validate(&bad).is_err(),
        "noncanonical root must fail before immutable assembly admission"
    );
    bad = parts[0].clone();
    bad.part_index = Some(1);
    assert!(production_feed_health::validate(&bad).is_err());
    let through: (i64, i64) = sqlx::query_as(
        "SELECT stored_index,stored_ordinal FROM dp_feed_sources WHERE source=$1 AND incarnation=1",
    )
    .bind(&cursor)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(through, (2, 0));
}

#[tokio::test]
async fn health_capacity_failure_rolls_back_metadata_and_cursor_together() {
    let (cp, _, _) = control_plane().await;
    let cursor = cp.db.dp_feed_cursor("shard-0", "dp-1").await.unwrap();
    let (parts, _) = parts(7, population());
    sqlx::query("UPDATE dp_feed_inbox_capacity SET pending_bytes=1073741820")
        .execute(cp.db.pool())
        .await
        .unwrap();
    assert!(cp.db.dp_enqueue_health(&parts[0], &cursor).await.is_err());
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_feed_health_assemblies")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM dp_feed_sources WHERE source=$1 AND stored_index>0",
    )
    .bind(cursor)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(n, 0);
    assert_eq!(pending(&cp).await, 0);
}

#[tokio::test]
async fn same_raw_shard_on_two_planes_has_independent_reports_and_counters() {
    let (cp, _, _) = control_plane().await;
    cp.db
        .dp_upsert_data_plane("dp-2", "http://unused", "http://unused")
        .await
        .unwrap();
    let budgets = BudgetService::new(cp.db.clone());
    let a = cp.db.dp_feed_cursor("shard-0", "dp-1").await.unwrap();
    let b = cp.db.dp_feed_cursor("shard-0", "dp-2").await.unwrap();
    assert_ne!(a, b);
    for (plane, cursor) in [("dp-1", a.clone()), ("dp-2", b.clone())] {
        feed::ingest_authenticated(
            &cp,
            &budgets,
            &[],
            FeedBatch {
                data_plane: plane.into(),
                source: "shard-0".into(),
                incarnation: 1,
                records: vec![health(1, vec![])],
            },
            cursor,
        )
        .await
        .unwrap();
    }
    for _ in 0..8 {
        feed_worker::process_one(&cp, &[], false).await.unwrap();
    }
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT shard,data_plane FROM monitoring_shard_minutes ORDER BY data_plane")
            .fetch_all(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(
        rows,
        vec![(a.clone(), "dp-1".into()), (b.clone(), "dp-2".into())]
    );
    let mut counters = crate::storage::ShardBatchCounters::default();
    counters.entry(ORG, chrono::Utc::now()).turns_completed = 1;
    cp.db
        .monitoring_add_shard_counters(&a, "dp-1", &counters)
        .await
        .unwrap();
    cp.db
        .monitoring_add_shard_counters(&b, "dp-2", &counters)
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT shard) FROM monitoring_shard_minutes WHERE turns_completed>0",
    )
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    // Monetary columns are in the org totals, while the distinct shard receipts
    // remain separate; latest labels resolve to the same local display name.
    assert_eq!(n, 2);
    let latest = cp.db.monitoring_shards_latest().await.unwrap();
    assert_eq!(latest.len(), 2);
    assert!(
        latest
            .iter()
            .all(|row| row.label.as_deref() == Some("shard-0"))
    );
}

#[tokio::test]
async fn later_report_cannot_win_while_first_population_body_is_locked() {
    let (cp, _, _) = control_plane().await;
    sibling(&cp).await;
    let cursor = cp.db.dp_feed_cursor("shard-0", "dp-1").await.unwrap();
    for (index, org) in [(10, ORG), (11, 3)] {
        let (parts, finalize) = parts(
            index,
            vec![OrgHealth {
                org_id: org_public(org),
                sessions: 1,
                agents_working: 1,
                ..Default::default()
            }],
        );
        cp.db.dp_enqueue_health(&parts[0], &cursor).await.unwrap();
        cp.db.dp_enqueue_health(&finalize, &cursor).await.unwrap();
    }
    let mut held = everruns_durable::begin_transaction(cp.db.pool())
        .await
        .unwrap();
    let first: i64 =
        sqlx::query_scalar("SELECT id FROM dp_feed_health_inbox ORDER BY id LIMIT 1 FOR UPDATE")
            .fetch_one(&mut *held)
            .await
            .unwrap();
    // A second real connection/worker skips the locked first report. Admission
    // already selected its identity, so the later report cannot win the minute.
    assert!(production_feed_health::process_one(&cp).await.unwrap());
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM monitoring_shard_minutes")
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
    everruns_durable::commit_transaction(held).await.unwrap();
    assert!(production_feed_health::process_one(&cp).await.unwrap());
    let rows: Vec<i64> =
        sqlx::query_scalar("SELECT org_id FROM monitoring_minutes WHERE org_id<>0")
            .fetch_all(cp.db.pool())
            .await
            .unwrap();
    assert_eq!(rows, vec![ORG]);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_feed_health_inbox WHERE id=$1")
        .bind(first)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn health_finalize_does_not_pass_legacy_history_and_retires_done_receipts() {
    let (cp, _, _) = control_plane().await;
    let cursor = cp.db.dp_feed_cursor("shard-0", "dp-1").await.unwrap();
    let (parts, finalize) = parts(
        2,
        vec![OrgHealth {
            org_id: org_public(ORG),
            sessions: 1,
            ..Default::default()
        }],
    );
    cp.db.dp_enqueue_health(&parts[0], &cursor).await.unwrap();
    sqlx::query("INSERT INTO dp_feed_inbox(source,incarnation,record_index,record_ordinal,data_plane,shard,org_id,scope,body,bytes,needs_effects,ack_blocking) VALUES($1,1,1,0,'dp-1','shard-0',$2,$3,'{}',2,FALSE,TRUE)")
        .bind(&cursor).bind(ORG).bind(format!("org:{ORG}")).execute(cp.db.pool()).await.unwrap();
    assert!(cp.db.dp_enqueue_health(&finalize, &cursor).await.is_err());
    let through: i64 = sqlx::query_scalar(
        "SELECT stored_index FROM dp_feed_sources WHERE source=$1 AND incarnation=1",
    )
    .bind(&cursor)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(through, 0);
    sqlx::query("UPDATE dp_feed_inbox SET completed=TRUE,core_done=TRUE WHERE source=$1")
        .bind(&cursor)
        .execute(cp.db.pool())
        .await
        .unwrap();
    assert!(
        cp.db
            .dp_enqueue_health(&finalize, &cursor)
            .await
            .unwrap()
            .complete
    );
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM dp_feed_inbox WHERE source=$1")
        .bind(cursor)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn jsonb_header_roundtrip_accepts_semantically_equal_numeric_representation() {
    let (cp, _, _) = control_plane().await;
    let cursor = cp.db.dp_feed_cursor("shard-0", "dp-1").await.unwrap();
    let (mut parts, mut finalize) = parts(4, population());
    for part in parts.iter_mut().chain(std::iter::once(&mut finalize)) {
        if let Record::Health { cpu_peak_cores, .. } = &mut part.record.record {
            *cpu_peak_cores = -0.0;
        }
    }
    cp.db.dp_enqueue_health(&parts[0], &cursor).await.unwrap();
    cp.db.dp_enqueue_health(&parts[0], &cursor).await.unwrap();
    cp.db.dp_enqueue_health(&parts[1], &cursor).await.unwrap();
    assert!(
        cp.db
            .dp_enqueue_health(&finalize, &cursor)
            .await
            .unwrap()
            .complete
    );
}

#[tokio::test]
async fn legacy_null_header_writer_cannot_steal_an_admitted_minute() {
    let (cp, _, _) = control_plane().await;
    let cursor = cp.db.dp_feed_cursor("shard-0", "dp-1").await.unwrap();
    let (parts, _) = parts(
        5,
        vec![OrgHealth {
            org_id: org_public(ORG),
            sessions: 1,
            ..Default::default()
        }],
    );
    cp.db.dp_enqueue_health(&parts[0], &cursor).await.unwrap();
    let legacy = crate::storage::ShardMinuteReport {
        shard: cursor.clone(),
        data_plane: "dp-1".into(),
        minute: chrono::DateTime::from_timestamp_millis(1_800_000_000_000).unwrap(),
        sessions: 999,
        ..Default::default()
    };
    // This is the old worker's exact repository entry point. Its header
    // carries no logical owner marker and must retry during a mixed rollout.
    assert!(cp.db.monitoring_record_shard_report(&legacy).await.is_err());
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM monitoring_shard_minutes WHERE shard=$1")
        .bind(&cursor)
        .fetch_one(cp.db.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
    assert!(production_feed_health::process_one(&cp).await.unwrap());
    let report: (i64, Option<String>) = sqlx::query_as(
        "SELECT sessions,population_report_id FROM monitoring_shard_minutes WHERE shard=$1",
    )
    .bind(cursor)
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(report.0, 1025);
    assert!(report.1.is_some());
}
