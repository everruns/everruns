use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_feed_flush_publishes_an_immutable_replayable_archive() {
    let root = tempfile::tempdir().unwrap();
    let raw = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let store = guarded(&raw, &catalog).unwrap();
    let records = vec![crate::dp::FeedRecord {
        index: 10,
        ordinal: 0,
        org_id: "synthetic-org".into(),
        at_unix_ms: 100,
        labels: Default::default(),
        record: crate::dp::Record::ConfigApplied { version: 1 },
    }];
    let mut legacy = records.clone();
    legacy[0].index = 5;
    raw.put_feed("shard-0", 1, &legacy).await.unwrap();
    let name = "feed/shard-0/1/00000000000000000010-0000000000-00000000000000000010-0000000000.native1.json";
    let mut unknown = serde_json::to_value(&records).unwrap();
    unknown[0]["unknown_dependency"] = "synthetic-pack-reference".into();
    assert!(
        store
            .put_object(name, serde_json::to_vec(&unknown).unwrap())
            .await
            .is_err()
    );
    assert!(store.get_object(name).await.is_err());
    store.put_feed("shard-0", 1, &records).await.unwrap();
    store.put_feed("shard-0", 1, &records).await.unwrap();
    assert_eq!(
        store.get_object(name).await.unwrap().as_ref(),
        serde_json::to_vec(&records).unwrap()
    );
    let mut conflicting = records.clone();
    conflicting[0].at_unix_ms += 1;
    assert!(store.put_feed("shard-0", 1, &conflicting).await.is_err());
    assert!(store.put_feed("shard-1", 1, &records).await.is_err());
    assert!(store.put_feed("shard-0", 2, &records).await.is_err());
    assert!(store.put_feed("../shard-0", 1, &records).await.is_err());
    let oversized = vec![0; super::super::feed_archive::MAX_BYTES + 1];
    assert!(store.put_object(name, oversized).await.is_err());
    assert_eq!(
        store
            .feed_page("shard-0", 1, None, 256)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        store
            .feed_page("shard-0", 1, Some((5, 0)), 256)
            .await
            .unwrap()
            .len(),
        1,
        "a short legacy page is followed by the selected native archive"
    );
    assert!(
        store
            .feed_page("shard-0", 1, Some((10, 0)), 256)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opaque_apis_cannot_select_sources_mutate_packs_or_complete_uploads_into_root_namespaces() {
    let root = tempfile::tempdir().unwrap();
    let raw = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody")).unwrap();
    let store = guarded(&raw, &catalog).unwrap();
    for name in [
        "shards/0/snapshots/opaque.snap",
        "shards/0/log/i0/opaque.json",
        "shards/0/packrefs/opaque.json",
        ".custody/catalog.db",
        "event-custody/opaque.json",
        "feed/shard-0/1/00000000000000000010-0000000000-00000000000000000010-0000000000.native1.json",
    ] {
        let before = std::fs::read(root.path().join(name)).ok();
        assert!(
            store
                .put_object(name, b"opaque bytes".to_vec())
                .await
                .is_err()
        );
        assert!(store.inner.put_multipart(&store.key(name)).await.is_err());
        assert!(
            std::fs::read(root.path().join(name)).ok() == before,
            "opaque APIs must neither create a source nor modify existing custody metadata"
        );
    }
    assert!(
        store
            .clone()
            .with_archive_encoding(crate::store::ArchiveEncoding::Zstd)
            .is_err(),
        "the separate ordinary native archive backend cannot bypass source custody"
    );
    let id = crate::packs::PackId::new(0, 0, 1);
    let key = store.pack_key(id);
    store
        .inner
        .put(&key, b"immutable synthetic pack bytes".to_vec().into())
        .await
        .unwrap();
    assert!(
        store.inner.delete(&key).await.is_err(),
        "generic deletion is not collector authority"
    );
    assert!(
        store
            .inner
            .put(&key, b"different bytes".to_vec().into())
            .await
            .is_err()
    );
    assert!(
        store.inner.put_multipart(&key).await.is_err(),
        "opaque multipart cannot bypass the immutable pack contract"
    );
    let export = store.key("exports/fixture");
    let mut upload = store.inner.put_multipart(&export).await.unwrap();
    upload
        .put_part(b"generated export".to_vec().into())
        .await
        .unwrap();
    upload.complete().await.unwrap();
    assert!(
        store
            .inner
            .copy_opts(&export, &key, CopyOptions::default())
            .await
            .is_err()
    );
    assert_eq!(
        store
            .inner
            .get(&key)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        b"immutable synthetic pack bytes"
    );
    store.inner.delete(&export).await.unwrap();
    // This proves the managed API boundary, not exclusion of a legacy process
    // retaining a raw file:// handle. Activation still needs that separate fence.
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pin_publication_through_the_ordinary_store_api_protects_an_actual_collector_candidate() {
    let root = tempfile::tempdir().unwrap();
    let raw = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody")).unwrap();
    let store = guarded(&raw, &catalog).unwrap();
    let id = crate::packs::PackId::new(0, 0, 1);
    let key = store.pack_key(id);
    store
        .inner
        .put(&key, b"synthetic body".to_vec().into())
        .await
        .unwrap();
    let objects = LocalObjects::open(&raw).unwrap();
    let name = super::super::relative(&raw, &key).unwrap();
    let mark = objects.durable(&name).unwrap();
    let pin = store.key("packs-pinned/12.json");
    let payload = serde_json::to_vec(&[id]).unwrap();
    store
        .inner
        .put_opts(&pin, payload.clone().into(), PutMode::Create.into())
        .await
        .unwrap();
    assert!(
        matches!(
            store
                .inner
                .put_opts(&pin, payload.into(), PutMode::Create.into())
                .await,
            Err(object_store::Error::AlreadyExists { .. })
        ),
        "preserve the actual ObjectStore create-only result"
    );
    assert!(
        !objects
            .unlink(&catalog.gate().unwrap(), &name, mark)
            .unwrap()
    );
    let result = super::super::collector::packs(
        &catalog,
        &raw,
        std::time::Duration::from_secs(7 * 86400),
        crate::node::now_ms() + 9 * 86_400_000,
    )
    .await
    .unwrap();
    assert_eq!(
        result.deleted, 1,
        "ordinary managed publication must not turn a timed pin into a permanent one"
    );
    let other = tempfile::tempdir().unwrap();
    let wrong = Store::open(
        url::Url::from_directory_path(other.path())
            .unwrap()
            .as_str(),
    )
    .unwrap();
    assert!(
        guarded(&wrong, &catalog).is_err(),
        "same filesystem is not the same native primary root"
    );
}

#[test]
fn a_catalogue_directory_symlink_cannot_claim_ownership_of_a_different_native_root() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    Catalog::create(&first.path().join(".custody")).unwrap();
    std::os::unix::fs::symlink(
        first.path().join(".custody"),
        second.path().join(".custody"),
    )
    .unwrap();
    let alias = Catalog::open(&second.path().join(".custody"));
    let raw = Store::open(
        url::Url::from_directory_path(second.path())
            .unwrap()
            .as_str(),
    )
    .unwrap();
    assert!(
        alias.and_then(|catalog| guarded(&raw, &catalog)).is_err(),
        "lexical parent equality must not authorize a symlinked foreign catalogue"
    );
    assert!(first.path().join(".custody/catalog.db").is_file());
    assert!(!second.path().join("packs").exists());
}

#[tokio::test]
async fn generated_exports_keep_overwrite_and_create_preconditions_without_mutating_history() {
    let root = tempfile::tempdir().unwrap();
    let raw = Store::open(url::Url::from_directory_path(root.path()).unwrap().as_str()).unwrap();
    let catalog = Catalog::create(&root.path().join(".custody")).unwrap();
    let store = guarded(&raw, &catalog).unwrap();
    let key = store.key("exports/synthetic-export");
    store
        .inner
        .put(&key, b"first version".to_vec().into())
        .await
        .unwrap();
    store
        .inner
        .put(&key, b"replacement export".to_vec().into())
        .await
        .unwrap();
    assert!(matches!(
        store
            .inner
            .put_opts(
                &key,
                b"must not replace".to_vec().into(),
                PutMode::Create.into()
            )
            .await,
        Err(object_store::Error::AlreadyExists { .. })
    ));
    assert_eq!(
        store
            .inner
            .get(&key)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        b"replacement export"
    );
    let pack = store.pack_key(crate::packs::PackId::new(0, 0, 1));
    store
        .inner
        .put(&pack, b"immutable history".to_vec().into())
        .await
        .unwrap();
    assert!(
        store
            .inner
            .put(&pack, b"replacement history".to_vec().into())
            .await
            .is_err()
    );
    store.inner.delete(&key).await.unwrap();
    assert!(store.inner.delete(&pack).await.is_err());
}
