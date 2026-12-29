use super::*;
fn row(index: u64) -> crate::types::Entry {
    crate::types::Entry {
        log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), index),
        payload: openraft::EntryPayload::Normal(Command::Reserve {
            session: SessionId::new(),
            now_ms: index as i64 * 1000,
        }),
    }
}
#[tokio::test]
async fn store_only_tail_requires_an_independent_shipment_witness_and_quiet_time_is_valid() {
    use object_store::ObjectStoreExt;
    let store = Store::open("memory://").unwrap();
    for i in 1..=4 {
        store
            .put_log(0, 0, i, i, serde_json::to_vec(&vec![row(i)]).unwrap())
            .await
            .unwrap();
    }
    // Witness was obtained after successful shipment, before losing the tail.
    let witness = ShippedTip {
        incarnation: 0,
        last_index: 4,
    };
    store
        .inner
        .delete(&store.key("shards/0/log/i0/00000000000000000004-00000000000000000004.json"))
        .await
        .unwrap();
    assert_eq!(
        state_at(&store, 0, None).await.unwrap().last,
        3,
        "listing alone has no invisible-tail witness"
    );
    assert!(
        state_at_known_tip(&store, 0, witness)
            .await
            .unwrap_err()
            .to_string()
            .contains("known shipped tail missing")
    );
    // A prepared root is an intent, not a committed shipment watermark.
    store
        .put(
            store.key("history-custody/wal/synthetic-prepared.json"),
            b"[]".to_vec(),
        )
        .await
        .unwrap();
    assert_eq!(
        state_at(&store, 0, Some(100_000)).await.unwrap().last,
        3,
        "quiet wall time needs no fabricated entry"
    );
    assert_eq!(
        state_at_known_tip(
            &store,
            0,
            ShippedTip {
                incarnation: 0,
                last_index: 3
            }
        )
        .await
        .unwrap()
        .last,
        3
    );
}
#[tokio::test]
async fn a_missing_middle_range_is_visible_without_a_tail_witness() {
    use object_store::ObjectStoreExt;
    let store = Store::open("memory://").unwrap();
    for i in 1..=4 {
        store
            .put_log(0, 0, i, i, serde_json::to_vec(&vec![row(i)]).unwrap())
            .await
            .unwrap();
    }
    store
        .inner
        .delete(&store.key("shards/0/log/i0/00000000000000000003-00000000000000000003.json"))
        .await
        .unwrap();
    assert!(
        state_at(&store, 0, None)
            .await
            .unwrap_err()
            .to_string()
            .contains("hole: 3 to 3")
    );
}
