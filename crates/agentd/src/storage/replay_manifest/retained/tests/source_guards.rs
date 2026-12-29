use super::*;
use crate::sm::Meta;
use bytes::Bytes;
use object_store::ObjectStoreExt;

async fn base(
    legacy: bool,
    compressed: bool,
) -> (Store, crate::restore_points::SnapshotCopy, Vec<u8>) {
    let store = Store::open("memory:///projection").unwrap();
    let id = row(0, Command::FeedAcked { through: (0, 0) }).log_id;
    let state = ShardState {
        last_applied: Some(id),
        active_protocol_version: crate::protocol::MAX_PROTOCOL_VERSION,
        sessions: std::collections::HashMap::from([(
            SessionId::new(),
            SessionState {
                definition: std::sync::Arc::new(
                    serde_json::json!({"fixture": "x".repeat(128 << 10)}),
                ),
                ..Default::default()
            },
        )]),
        ..Default::default()
    };
    let meta = Meta {
        last_log_id: Some(id),
        last_membership: Default::default(),
        snapshot_id: "projection".into(),
    };
    let body = Bytes::from(serde_json::to_vec(&state).unwrap());
    let parts = if legacy {
        let mut header = serde_json::to_vec(&meta).unwrap();
        header.push(b'\n');
        [Bytes::from(header), body]
    } else {
        crate::sm::archived_parts(&meta, body).unwrap()
    };
    store
        .put_snapshot(0, "projection", 0, 0, 0, parts)
        .await
        .unwrap();
    let copy = store.snapshot_copies(0).await.unwrap().remove(0);
    let plain = store.get(copy.key.clone()).await.unwrap().to_vec();
    if compressed {
        let mut encoded = Vec::new();
        crate::storage::archive_codec::encode(&plain[..], &mut encoded, plain.len() as u64)
            .unwrap();
        store.inner.put(&copy.key, encoded.into()).await.unwrap();
    }
    (store, copy, plain)
}
fn tip(last_index: u64) -> crate::restore::ShippedTip {
    crate::restore::ShippedTip {
        incarnation: 0,
        last_index,
    }
}

#[tokio::test]
async fn minimum_shipped_witness_does_not_hide_newer_observed_entries() {
    let (store, copy, _) = base(false, false).await;
    let entries = vec![
        row(1, Command::FeedAcked { through: (0, 0) }),
        row(
            2,
            Command::Import {
                session: SessionId::new(),
                image: Box::new(image(300)),
            },
        ),
    ];
    store
        .put_log(0, 0, 1, 2, serde_json::to_vec(&entries).unwrap())
        .await
        .unwrap();
    use futures::TryStreamExt;
    let before = store
        .inner
        .list(None)
        .try_collect::<Vec<_>>()
        .await
        .unwrap()
        .len();
    let observed = observe(&store, 0, &copy, tip(1), read_budget())
        .await
        .unwrap();
    assert_eq!(observed.last_index, 2);
    assert_eq!(
        observed.roots.len(),
        2,
        "a successful-shipment witness is a minimum, not a maximum"
    );
    assert_eq!(observed.roots[1].packs.len(), 300);
    assert_eq!(
        store
            .inner
            .list(None)
            .try_collect::<Vec<_>>()
            .await
            .unwrap()
            .len(),
        before,
        "read-only preparation must not create orphan metadata"
    );
}

#[tokio::test]
async fn legacy_source_seal_binds_original_bytes_not_canonical_reserialization() {
    let (store, copy, _) = base(true, false).await;
    let rows = vec![row(1, Command::FeedAcked { through: (0, 0) })];
    let pretty = serde_json::to_vec_pretty(&rows).unwrap();
    let canonical = serde_json::to_vec(&rows).unwrap();
    assert_ne!(pretty, canonical);
    store
        .put_object(
            "shards/0/log/i0/00000000000000000001-00000000000000000001.json",
            pretty.clone(),
        )
        .await
        .unwrap();
    let observed = observe(&store, 0, &copy, tip(1), read_budget())
        .await
        .unwrap();
    use sha2::Digest;
    assert_eq!(observed.ranges.len(), 1);
    assert_eq!(observed.ranges[0].bytes, pretty.len() as u64);
    assert_eq!(
        observed.ranges[0].sha256,
        <[u8; 32]>::from(sha2::Sha256::digest(&pretty))
    );
    assert_ne!(
        observed.ranges[0].sha256,
        <[u8; 32]>::from(sha2::Sha256::digest(&canonical))
    );
}

#[tokio::test]
async fn projection_verifies_ignored_body_fields_transport_and_eof() {
    for legacy in [false, true] {
        for compressed in [false, true] {
            let (store, copy, plain) = base(legacy, compressed).await;
            let observed = observe(&store, 0, &copy, tip(0), read_budget())
                .await
                .unwrap();
            assert!(observed.roots.is_empty() && observed.ranges.is_empty());
            use sha2::Digest;
            assert_eq!(
                observed.base_sha256,
                <[u8; 32]>::from(sha2::Sha256::digest(&plain))
            );
            let mut limited = read_budget();
            limited.snapshot_bytes = 1;
            assert!(observe(&store, 0, &copy, tip(0), limited).await.is_err());
            let mut trailing = plain.clone();
            trailing.push(b'x');
            store.inner.put(&copy.key, trailing.into()).await.unwrap();
            assert!(
                observe(&store, 0, &copy, tip(0), read_budget())
                    .await
                    .is_err()
            );
            let mut changed = plain;
            let index = changed.windows(8).position(|s| s == b"xxxxxxxx").unwrap();
            changed[index] = b'y'; // Ignored by projection; still inside the sealed body.
            store.inner.put(&copy.key, changed.into()).await.unwrap();
            let result = observe(&store, 0, &copy, tip(0), read_budget()).await;
            assert_eq!(
                result.is_ok(),
                legacy,
                "legacy headers have no cryptographic body seal"
            );
        }
    }
}

#[tokio::test]
async fn source_gaps_unknown_legacy_and_budgets_return_no_partial_result() {
    for case in 0..9 {
        let (store, copy, _) = base(false, false).await;
        let entries = vec![row(1, Command::FeedAcked { through: (0, 0) })];
        store
            .put_log(0, 0, 1, 1, serde_json::to_vec(&entries).unwrap())
            .await
            .unwrap();
        let mut limit = read_budget();
        let mut expected = tip(1);
        match case {
            0 => expected = tip(2), // Independent tail missing, not a quiet wall-clock gap.
            1 => {
                store
                    .put_log(
                        0,
                        0,
                        3,
                        3,
                        serde_json::to_vec(&[row(3, Command::FeedAcked { through: (0, 0) })])
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                expected = tip(3);
            }
            2 => limit.ranges = 0,
            3 => limit.wal_bytes = 1,
            4 => limit.rows = 0,
            5 => {
                store
                    .put_object("shards/0/log/i0/unknown", b"[]".to_vec())
                    .await
                    .unwrap();
            }
            6 => {
                store
                    .put_object(
                        "shards/0/log/i0/1-1.json",
                        serde_json::to_vec(&entries).unwrap(),
                    )
                    .await
                    .unwrap();
            }
            7 => {
                let raw = serde_json::to_string(&entries).unwrap();
                assert!(raw.contains("feed_acked"));
                store
                    .put_object(
                        "shards/0/log/i0/00000000000000000001-00000000000000000001.json",
                        raw.replace("feed_acked", "unknown_future").into_bytes(),
                    )
                    .await
                    .unwrap();
            }
            8 => {
                store.put_log(0, 0, 1, 1, b"[]".to_vec()).await.unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            observe(&store, 0, &copy, expected, limit).await.is_err(),
            "case {case} produced a partial closure"
        );
    }
}

#[tokio::test]
async fn malformed_projection_errors_do_not_expose_source_values() {
    let (store, copy, mut plain) = base(true, false).await;
    assert_eq!(plain.pop(), Some(b'}'));
    plain.extend_from_slice(b",\"parts\":\"private-synthetic-marker\"}");
    store.inner.put(&copy.key, plain.into()).await.unwrap();
    let error = observe(&store, 0, &copy, tip(0), read_budget())
        .await
        .err()
        .expect("malformed projection accepted");
    assert_eq!(
        error.to_string(),
        "retained base projection or integrity failed"
    );
}
