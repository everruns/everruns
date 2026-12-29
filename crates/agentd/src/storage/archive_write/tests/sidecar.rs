use super::*;

#[tokio::test]
async fn oversized_equivalent_sidecar_is_refused_before_publication() {
    let root = tempfile::tempdir().unwrap();
    let store = local(root.path())
        .with_archive_encoding(ArchiveEncoding::Zstd)
        .unwrap();
    let node = tempfile::tempdir().unwrap();
    let (_, state, file) = snapshot(node.path(), &store, 16).await;
    let packs = refs(&state);
    store
        .put_snapshot_file(0, "base", 1, 1, 1000, &file, &packs)
        .await
        .unwrap();
    let before = store.snapshot_copies(0).await.unwrap();
    let sidecar = store.pack_refs_key(0, &before[0].key);
    let mut padded = serde_json::to_vec(&packs).unwrap();
    padded.resize(padded.len() + (128 << 10), b' ');
    // Valid equivalent JSON must not authorize an arbitrarily large readback.
    store.inner.put(&sidecar, padded.into()).await.unwrap();
    let result = store
        .put_snapshot_file(0, "base", 1, 1, 1000, &file, &packs)
        .await;
    assert!(result.is_err(), "oversized sidecar was accepted");
    assert!(result.unwrap_err().to_string().contains("sidecar"));
    assert_eq!(store.snapshot_copies(0).await.unwrap(), before);
    no_staging(root.path());
}
