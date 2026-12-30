use super::*;
use crate::storage::custody::{catalog::WalPublication, publication, snapshot};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn linked_but_uncommitted_wal_is_neither_visible_nor_a_resume_receipt() {
    let root = tempfile::tempdir().unwrap();
    let raw = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let managed = guarded(&raw, &catalog).unwrap();
    let entries = vec![crate::types::Entry {
        log_id: openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), 0),
        payload: openraft::EntryPayload::Normal(crate::state::Command::FeedAcked {
            through: (7, 0),
        }),
    }];
    let encoded = publication::encode(&entries).unwrap();
    let key = raw.log_key(0, 0, 0, 0);
    let name = super::super::relative(&raw, &key).unwrap();
    let mut gate = catalog.gate().unwrap();
    gate.stage_log(WalPublication {
        name: &name,
        sha256: encoded.sha256,
        bytes: encoded.payload.content_length(),
        entries: &entries,
        entry_hashes: &encoded.entry_hashes,
    })
    .unwrap();
    LocalObjects::open(&raw)
        .unwrap()
        .publish(&gate, &name, &encoded.payload, encoded.sha256)
        .unwrap();
    drop(gate); // crash after linking and before the live metadata transaction
    assert_eq!(raw.shipped(0, 0).await.unwrap(), [(0, 0)]);
    assert!(managed.shipped(0, 0).await.unwrap().is_empty());
    assert!(managed.get_log(0, 0, 0, 0).await.is_err());
    assert!(managed.inner.head(&key).await.is_err());
    let prefix = managed.key("shards/0/log/i0");
    assert!(
        managed
            .inner
            .list_with_delimiter(Some(&prefix))
            .await
            .unwrap()
            .objects
            .is_empty()
    );
    for item in managed.inner.list(None).collect::<Vec<_>>().await {
        assert!(
            !super::super::relative(&managed, &item.unwrap().location)
                .unwrap()
                .starts_with(".custody/")
        );
    }
    let root_listing = managed.inner.list_with_delimiter(None).await.unwrap();
    assert!(
        !root_listing
            .common_prefixes
            .iter()
            .any(|key| key == &managed.key(".custody"))
    );
    assert!(
        root_listing
            .common_prefixes
            .iter()
            .any(|key| key == &managed.key("shards"))
    );
    let outside = Path::from("outside-the-managed-store");
    let refused = managed.inner.list(Some(&outside)).collect::<Vec<_>>().await;
    assert!(matches!(
        refused.as_slice(),
        [Err(object_store::Error::NotSupported { .. })]
    ));
    assert!(
        managed
            .inner
            .list_with_delimiter(Some(&outside))
            .await
            .is_err()
    );

    // The normal exact retry completes a previously linked publication. It
    // never guesses completion from listing and never overwrites the source.
    publication::log(&catalog, &raw, 0, 0, entries.clone())
        .await
        .unwrap();
    assert_eq!(managed.shipped(0, 0).await.unwrap(), [(0, 0)]);
    assert_eq!(
        managed.get_log(0, 0, 0, 0).await.unwrap().as_ref(),
        serde_json::to_vec(&entries).unwrap()
    );
    let listed = managed
        .inner
        .list_with_delimiter(Some(&prefix))
        .await
        .unwrap();
    assert_eq!(listed.objects.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_archives_and_sidecars_are_hidden_until_verified_base_selection() {
    let root = tempfile::tempdir().unwrap();
    let local = tempfile::tempdir().unwrap();
    let raw = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let managed = guarded(&raw, &catalog).unwrap();
    let log = openraft::LogId::new(openraft::CommittedLeaderId::new(1, 1), 9);
    let state = crate::state::ShardState {
        last_applied: Some(log),
        clock_ms: 10,
        ..Default::default()
    };
    let meta = crate::sm::Meta {
        last_log_id: Some(log),
        last_membership: Default::default(),
        snapshot_id: "visibility".into(),
    };
    let gate = catalog.gate().unwrap();
    let context = snapshot::prepare(&gate, 0, &state, 100, 10, 1 << 20).unwrap();
    drop(gate);
    let captured = context.write(local.path(), &meta).unwrap();
    let prepared = raw
        .stage_compressed_snapshot(0, 9, 10, &captured.file)
        .await
        .unwrap();
    let target = prepared.target(&raw, 0, &meta.snapshot_id);
    let ticket = catalog
        .gate()
        .unwrap()
        .stage_base(&raw, &target, &captured, 100)
        .unwrap();
    let physical = raw
        .publish_compressed_snapshot(0, &meta.snapshot_id, &ticket.packs, prepared)
        .await
        .unwrap();
    let sidecar = raw.pack_refs_key(0, &physical.key);
    assert_eq!(raw.snapshot_copies(0).await.unwrap().len(), 1);
    assert!(raw.inner.head(&sidecar).await.is_ok());
    assert!(managed.snapshot_copies(0).await.unwrap().is_empty());
    assert!(managed.inner.head(&physical.key).await.is_err());
    assert!(managed.inner.head(&sidecar).await.is_err());
    assert!(
        managed
            .inner
            .list(Some(&managed.key("shards/0/packrefs")))
            .collect::<Vec<_>>()
            .await
            .is_empty()
    );

    catalog
        .gate()
        .unwrap()
        .base_live(&ticket, &physical, &raw)
        .unwrap();
    assert_eq!(managed.snapshot_copies(0).await.unwrap().len(), 1);
    assert!(managed.inner.head(&physical.key).await.is_ok());
    assert!(managed.inner.head(&sidecar).await.is_ok());
    assert_eq!(
        managed
            .inner
            .list(Some(&managed.key("shards/0/packrefs")))
            .collect::<Vec<_>>()
            .await
            .len(),
        1
    );
}
