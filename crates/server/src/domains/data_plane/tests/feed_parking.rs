//! The feed past a record that cannot be stored (`feed.rs`, `park`), on a
//! real database: it holds the feed while it may still store, and once it
//! has failed for long enough it is parked and the records behind it are
//! stored.

use super::*;
use everruns_contracts::dataplane::SubagentOrigin;

/// A subagent record naming a harness id that does not parse: it fails on
/// its own content, every time.
fn unstorable(index: u64) -> FeedRecord {
    record(
        index,
        Record::Subagent {
            session_id: everruns_contracts::typed_id::SessionId::new().to_string(),
            origin: SubagentOrigin {
                parent_session_id: everruns_contracts::typed_id::SessionId::new().to_string(),
                detached: false,
                harness_id: "not-a-harness-id".into(),
                agent_id: None,
                title: None,
                locale: None,
                parent_ancestors: None,
            },
        },
    )
}

#[tokio::test]
async fn a_record_that_keeps_failing_is_parked_and_the_feed_moves_on() {
    let (cp, _, _) = control_plane().await;
    let budgets = BudgetService::new(cp.db.clone());
    let batch = FeedBatch {
        data_plane: "dp-1".into(),
        source: "shard-park".into(),
        incarnation: 1,
        records: vec![
            record(1, usage("park-a1", 1_000)),
            unstorable(2),
            record(3, usage("park-a3", 2_000)),
        ],
    };

    // Fresh failures hold the feed at the record before, however often it
    // is sent.
    for _ in 0..12 {
        let ack = feed::ingest(&cp, &budgets, &[], batch.clone())
            .await
            .unwrap();
        assert_eq!(ack.stored_through, (1, 0));
    }
    let (attempts, parked): (i32, bool) = sqlx::query_as(
        "SELECT attempts, parked_at IS NOT NULL FROM dp_feed_failures
          WHERE source = 'shard-park' AND record_index = 2",
    )
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(attempts, 12);
    assert!(
        !parked,
        "a record is not parked before it has failed for long enough"
    );

    // Failing for longer than the park window: the next failure parks it and
    // the record behind it is stored.
    sqlx::query(
        "UPDATE dp_feed_failures SET first_failed_at = now() - interval '1 hour'
          WHERE source = 'shard-park'",
    )
    .execute(cp.db.pool())
    .await
    .unwrap();
    let ack = feed::ingest(&cp, &budgets, &[], batch.clone())
        .await
        .unwrap();
    assert_eq!(ack.stored_through, (3, 0));
    let (kind, error, parked): (String, String, bool) = sqlx::query_as(
        "SELECT kind, error, parked_at IS NOT NULL FROM dp_feed_failures
          WHERE source = 'shard-park' AND record_index = 2",
    )
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(kind, "Subagent");
    assert!(!error.is_empty());
    assert!(parked, "the failure is kept, marked parked");
    let journaled: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM usage_journal WHERE org_id = $1 AND source_type = 'data_plane'
          AND source_id IN ($2, $3)",
    )
    .bind(ORG)
    .bind(format!("{ORG}:park-a1"))
    .bind(format!("{ORG}:park-a3"))
    .fetch_one(cp.db.pool())
    .await
    .unwrap();
    assert_eq!(
        journaled, 2,
        "the records on both sides of the parked one are stored"
    );
}
