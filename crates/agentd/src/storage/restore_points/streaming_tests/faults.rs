use super::*;
use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use object_store::*;
use std::{
    fmt,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
};
#[derive(Clone, Copy, Debug)]
enum Mode {
    Once,
    Corrupt,
    Hold,
    Short,
}
#[derive(Debug)]
struct Faults {
    inner: Arc<dyn ObjectStore>,
    mode: Mode,
    calls: AtomicUsize,
    started: Arc<tokio::sync::Notify>,
    dropped: Arc<tokio::sync::Notify>,
}
impl fmt::Display for Faults {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("synthetic archive stream")
    }
}
struct Observed {
    stream: BoxStream<'static, Result<Bytes>>,
    dropped: Arc<tokio::sync::Notify>,
}
impl futures::Stream for Observed {
    type Item = Result<Bytes>;
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().stream.as_mut().poll_next(cx)
    }
}
impl Drop for Observed {
    fn drop(&mut self) {
        self.dropped.notify_one();
    }
}
#[async_trait]
impl ObjectStore for Faults {
    async fn put_opts(&self, k: &Path, b: PutPayload, o: PutOptions) -> Result<PutResult> {
        self.inner.put_opts(k, b, o).await
    }
    async fn put_multipart_opts(
        &self,
        k: &Path,
        o: PutMultipartOptions,
    ) -> Result<Box<dyn MultipartUpload>> {
        self.inner.put_multipart_opts(k, o).await
    }
    async fn get_opts(&self, k: &Path, o: GetOptions) -> Result<GetResult> {
        let result = self.inner.get_opts(k, o).await?;
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if matches!(self.mode, Mode::Once) && call > 0 {
            return Ok(result);
        }
        let (mut meta, mut range, attributes, extensions) = (
            result.meta.clone(),
            result.range.clone(),
            result.attributes.clone(),
            result.extensions.clone(),
        );
        let mut bytes = result.bytes().await?.to_vec();
        let stream: BoxStream<'static, Result<Bytes>> = match self.mode {
            Mode::Once => {
                bytes.truncate(bytes.len() / 2);
                futures::stream::iter(vec![
                    Ok(Bytes::from(bytes)),
                    Err(Error::Generic {
                        store: "synthetic read interruption",
                        source: Box::new(std::io::Error::other("fixed")),
                    }),
                ])
                .boxed()
            }
            Mode::Short => {
                meta.size += 1;
                range.end += 1;
                futures::stream::iter(vec![Ok(Bytes::from(bytes))]).boxed()
            }
            Mode::Corrupt => {
                *bytes.last_mut().unwrap() ^= 1;
                futures::stream::iter(vec![Ok(Bytes::from(bytes))]).boxed()
            }
            Mode::Hold => {
                let started = self.started.clone();
                // All valid bytes are available, but EOF is not. Neither state
                // nor a seeded current.snap may be published just from length.
                futures::stream::once(async move { Ok(Bytes::from(bytes)) })
                    .chain(futures::stream::once(async move {
                        started.notify_one();
                        std::future::pending::<Result<Bytes>>().await
                    }))
                    .boxed()
            }
        };
        Ok(GetResult {
            payload: GetResultPayload::Stream(Box::pin(Observed {
                stream,
                dropped: self.dropped.clone(),
            })),
            meta,
            range,
            attributes,
            extensions,
        })
    }
    fn delete_stream(
        &self,
        k: BoxStream<'static, Result<Path>>,
    ) -> BoxStream<'static, Result<Path>> {
        self.inner.delete_stream(k)
    }
    fn list(&self, k: Option<&Path>) -> BoxStream<'static, Result<ObjectMeta>> {
        self.inner.list(k)
    }
    async fn list_with_delimiter(&self, k: Option<&Path>) -> Result<ListResult> {
        self.inner.list_with_delimiter(k).await
    }
    async fn copy_opts(&self, a: &Path, b: &Path, o: CopyOptions) -> Result<()> {
        self.inner.copy_opts(a, b, o).await
    }
    async fn rename_opts(&self, a: &Path, b: &Path, o: RenameOptions) -> Result<()> {
        self.inner.rename_opts(a, b, o).await
    }
}
async fn setup(mode: Mode, compressed: bool) -> (Store, SnapshotCopy, Arc<Faults>) {
    let mut store = Store::open("memory://").unwrap();
    let (_, meta, body) = fixture(1024);
    let copy = publish(&store, &meta, &body).await;
    if compressed {
        store
            .inner
            .put(
                &copy.key,
                Bytes::from(transport(&sealed(&meta, &body))).into(),
            )
            .await
            .unwrap();
    }
    let faults = Arc::new(Faults {
        inner: store.inner.clone(),
        mode,
        calls: AtomicUsize::new(0),
        started: Arc::new(tokio::sync::Notify::new()),
        dropped: Arc::new(tokio::sync::Notify::new()),
    });
    store.inner = faults.clone();
    (store, copy, faults)
}
#[tokio::test]
async fn transport_interruption_retries_but_corrupt_content_is_final() {
    for compressed in [false, true] {
        let (store, copy, faults) = setup(Mode::Once, compressed).await;
        assert!(store.read_snapshot_state(&copy).await.is_ok());
        assert_eq!(faults.calls.load(Ordering::SeqCst), 2);
        let (store, copy, faults) = setup(Mode::Corrupt, compressed).await;
        assert!(store.read_snapshot_state(&copy).await.is_err());
        assert_eq!(faults.calls.load(Ordering::SeqCst), 1);
        let (store, copy, faults) = setup(Mode::Short, compressed).await;
        assert!(
            store.read_snapshot_state(&copy).await.is_err(),
            "valid content still requires exact object length"
        );
        assert_eq!(faults.calls.load(Ordering::SeqCst), 1);
    }
}
#[tokio::test]
async fn abort_waiting_for_eof_stops_state_and_seed_without_publication() {
    for compressed in [false, true] {
        for seed in [false, true] {
            let (store, copy, faults) = setup(Mode::Hold, compressed).await;
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("seed");
            let output = target.clone();
            let task = tokio::spawn(async move {
                if seed {
                    crate::restore::seed(&store, 0, 1, 1, &output)
                        .await
                        .map(|_| ())
                } else {
                    store.read_snapshot_state(&copy).await.map(|_| ())
                }
            });
            tokio::time::timeout(Duration::from_secs(2), faults.started.notified())
                .await
                .unwrap();
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            tokio::time::timeout(Duration::from_secs(2), faults.dropped.notified())
                .await
                .unwrap();
            assert!(!target.exists());
            assert_eq!(faults.calls.load(Ordering::SeqCst), 1);
        }
    }
}
