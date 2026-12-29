//! Only the writer's exact retirement key can authorize deletion.
use super::*;

async fn fixture(store: Store, unretire: bool) {
    let session = SessionId::new();
    let live = SegRef::legacy(1, 5, 1);
    let garbage = SegRef::legacy(6, 9, 1);
    let hour = now_ms() / HOUR_MS;
    let name = store
        .segment_key(session, live)
        .filename()
        .unwrap()
        .to_owned();
    for seg in [live, garbage] {
        store
            .put(store.segment_key(session, seg), b"[]".to_vec())
            .await
            .unwrap();
        store
            .put(store.messages_key(session, seg), b"[]".to_vec())
            .await
            .unwrap();
    }
    let foreign = [
        store.key(&format!("retired/{hour:010}/staging/{session}/{name}")),
        store.key(&format!("retired/{hour}/{session}/{name}")),
        store.key(&format!("retired/{hour:010}/{session}/1-5@1.json")),
        store.key(&format!(
            "retired/{hour:010}/{session}/0000000001-0000000005@01.json"
        )),
        store.key(&format!("retired/{hour:010}/unknown-root.json")),
    ];
    for key in &foreign {
        store.put(key.clone(), Vec::new()).await.unwrap();
    }
    if unretire {
        store.retire_segments(session, &[live]).await.unwrap();
        let removed = store
            .unretire(&std::collections::HashSet::from([(session, live)]))
            .await
            .unwrap();
        assert_eq!(removed, 1, "restore may remove only the canonical mark");
        assert!(store.get(store.segment_key(session, live)).await.is_ok());
    } else {
        store.retire_segments(session, &[garbage]).await.unwrap();
        let swept = store
            .collect(0, true, Duration::from_secs(3600), now_ms() + 3 * HOUR_MS)
            .await
            .unwrap();
        assert_eq!(
            swept.segments, 1,
            "foreign marks cannot retire a live segment"
        );
        assert!(store.get(store.segment_key(session, live)).await.is_ok());
        assert!(store.get(store.messages_key(session, live)).await.is_ok());
        for key in [
            store.segment_key(session, garbage),
            store.messages_key(session, garbage),
        ] {
            assert!(
                matches!(
                    store.inner.head(&key).await,
                    Err(object_store::Error::NotFound { .. })
                ),
                "canonical orphan must be physically absent"
            );
        }
        let again = store
            .collect(0, true, Duration::from_secs(3600), now_ms() + 3 * HOUR_MS)
            .await
            .unwrap();
        assert_eq!(
            again.segments, 0,
            "unknown roots must not stall ordinary reclaim"
        );
    }
    for key in &foreign {
        assert!(
            store.get(key.clone()).await.is_ok(),
            "unknown metadata must remain untouched"
        );
    }
}

#[tokio::test]
async fn collection_owns_only_canonical_retirement_marks() {
    fixture(Store::open("memory:///").unwrap(), false).await;
    fixture(Store::open("memory:///qualified-prefix").unwrap(), false).await;
    let dir = tempfile::tempdir().unwrap();
    let url = url::Url::from_directory_path(dir.path()).unwrap();
    fixture(Store::open(url.as_ref()).unwrap(), false).await;
}

#[tokio::test]
async fn restore_unretires_only_canonical_marks() {
    fixture(Store::open("memory:///").unwrap(), true).await;
    fixture(Store::open("memory:///qualified-prefix").unwrap(), true).await;
    let dir = tempfile::tempdir().unwrap();
    let url = url::Url::from_directory_path(dir.path()).unwrap();
    fixture(Store::open(url.as_ref()).unwrap(), true).await;
}
