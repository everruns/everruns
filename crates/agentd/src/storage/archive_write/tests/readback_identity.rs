//! Substitute another fully sealed snapshot at the unpublished readback cut.
//! This models valid-but-wrong data, rather than relying on a CRC failure or
//! timing a physical file mutation against the encoder.
use super::*;
use futures::stream::BoxStream;
use object_store::{
    CopyOptions, GetOptions, GetResult, ListResult, MultipartUpload, ObjectMeta,
    PutMultipartOptions, PutOptions, PutPayload, PutResult, path::Path,
};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug)]
struct SwapStaged {
    inner: Arc<dyn ObjectStore>,
    replacement: bytes::Bytes,
    replaced: AtomicBool,
}
impl std::fmt::Display for SwapStaged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("synthetic staged replacement")
    }
}
#[async_trait::async_trait]
impl ObjectStore for SwapStaged {
    async fn put_opts(
        &self,
        key: &Path,
        payload: PutPayload,
        opts: PutOptions,
    ) -> object_store::Result<PutResult> {
        self.inner.put_opts(key, payload, opts).await
    }
    async fn put_multipart_opts(
        &self,
        key: &Path,
        opts: PutMultipartOptions,
    ) -> object_store::Result<Box<dyn MultipartUpload>> {
        self.inner.put_multipart_opts(key, opts).await
    }
    async fn get_opts(&self, key: &Path, opts: GetOptions) -> object_store::Result<GetResult> {
        if key
            .parts()
            .any(|part| part.as_ref().starts_with(".archive-stage-"))
            && !self.replaced.swap(true, Ordering::SeqCst)
        {
            self.inner
                .put_opts(key, self.replacement.clone().into(), PutOptions::default())
                .await?;
        }
        self.inner.get_opts(key, opts).await
    }
    fn delete_stream(
        &self,
        keys: BoxStream<'static, object_store::Result<Path>>,
    ) -> BoxStream<'static, object_store::Result<Path>> {
        self.inner.delete_stream(keys)
    }
    fn list(&self, prefix: Option<&Path>) -> BoxStream<'static, object_store::Result<ObjectMeta>> {
        self.inner.list(prefix)
    }
    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> object_store::Result<ListResult> {
        self.inner.list_with_delimiter(prefix).await
    }
    async fn copy_opts(
        &self,
        from: &Path,
        to: &Path,
        opts: CopyOptions,
    ) -> object_store::Result<()> {
        self.inner.copy_opts(from, to, opts).await
    }
}

#[tokio::test]
async fn a_valid_but_different_readback_cannot_be_published_or_thin_the_previous_base() {
    let root = tempfile::tempdir().unwrap();
    let store = local(root.path())
        .with_archive_encoding(ArchiveEncoding::Zstd)
        .unwrap();
    let node = tempfile::tempdir().unwrap();
    let (meta, state, file) = snapshot(node.path(), &store, 1024).await;
    store
        .put_snapshot_file(0, "base", 1, 1, 1000, &file, &refs(&state))
        .await
        .unwrap();
    let before = store.snapshot_copies(0).await.unwrap();
    let mut other = state.clone();
    other.sessions.values_mut().next().unwrap().branch = 99;
    let replacement = tempfile::tempdir().unwrap();
    crate::sm::write_snapshot_file(
        replacement.path(),
        &meta,
        &serde_json::to_vec(&other).unwrap(),
    )
    .unwrap();
    let mut input = File::open(replacement.path().join("current.snap")).unwrap();
    let length = input.metadata().unwrap().len();
    let mut encoded = Vec::new();
    crate::storage::archive_codec::encode(&mut input, &mut encoded, length).unwrap();
    let wrapper = Arc::new(SwapStaged {
        inner: store.inner.clone(),
        replacement: encoded.into(),
        replaced: AtomicBool::new(false),
    });
    let mut faulty = store.clone();
    faulty.inner = wrapper.clone();
    let result = faulty
        .put_snapshot_file(0, "attempt", 1, 1, 1000, &file, &refs(&state))
        .await;
    assert!(
        wrapper.replaced.load(Ordering::SeqCst),
        "actual readback cut was exercised"
    );
    assert!(
        result.is_err(),
        "a valid foreign body must not satisfy the original frozen source: {result:?}"
    );
    assert_eq!(store.snapshot_copies(0).await.unwrap(), before);
    assert_eq!(
        store
            .read_snapshot_state(&before[0])
            .await
            .unwrap()
            .sessions
            .values()
            .next()
            .unwrap()
            .branch,
        7
    );
    no_staging(root.path());
}
