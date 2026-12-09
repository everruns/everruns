//! A real delayed object read crosses a committed Revert before flush resumes.
use super::*;
use futures::stream::BoxStream;
use object_store::path::Path;
use object_store::*;
use std::ops::Range;
#[derive(Debug)]
struct PausedRead {
    inner: Arc<dyn ObjectStore>,
    once: std::sync::atomic::AtomicBool,
    entered: tokio::sync::mpsc::UnboundedSender<()>,
    open: tokio::sync::Semaphore,
}
impl std::fmt::Display for PausedRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("paused flush source")
    }
}
#[async_trait::async_trait]
impl ObjectStore for PausedRead {
    async fn put_opts(
        &self,
        path: &Path,
        bytes: PutPayload,
        options: PutOptions,
    ) -> object_store::Result<PutResult> {
        self.inner.put_opts(path, bytes, options).await
    }
    async fn put_multipart_opts(
        &self,
        path: &Path,
        options: PutMultipartOptions,
    ) -> object_store::Result<Box<dyn MultipartUpload>> {
        self.inner.put_multipart_opts(path, options).await
    }
    async fn get_opts(&self, path: &Path, options: GetOptions) -> object_store::Result<GetResult> {
        if !options.head && !self.once.swap(true, std::sync::atomic::Ordering::SeqCst) {
            self.entered.send(()).unwrap();
            let _open = self.open.acquire().await.unwrap();
        }
        self.inner.get_opts(path, options).await
    }
    async fn get_ranges(
        &self,
        path: &Path,
        ranges: &[Range<u64>],
    ) -> object_store::Result<Vec<bytes::Bytes>> {
        self.inner.get_ranges(path, ranges).await
    }
    fn delete_stream(
        &self,
        locations: BoxStream<'static, object_store::Result<Path>>,
    ) -> BoxStream<'static, object_store::Result<Path>> {
        self.inner.delete_stream(locations)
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
        options: CopyOptions,
    ) -> object_store::Result<()> {
        self.inner.copy_opts(from, to, options).await
    }
}
#[tokio::test(flavor = "current_thread")]
async fn an_inflight_old_branch_compaction_keeps_its_tag_and_cannot_attach_after_revert() {
    use crate::state::{Command, Response, SessionState};
    use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    let id = SessionId::new();
    let mut store = crate::store::Store::open("memory://").unwrap();
    let mut segments = Vec::new();
    for sequence in 1..=16 {
        let mut event = Event::new(
            id,
            EventContext::empty(),
            SessionActivatedData {
                turn_id: TurnId::new(),
                input_message_id: MessageId::new(),
            },
        );
        event.sequence = Some(sequence);
        segments.push(store.put_segment(id, &[event], 8).await.unwrap());
    }
    let (entered, mut received) = tokio::sync::mpsc::unbounded_channel();
    let gate = Arc::new(PausedRead {
        inner: store.inner.clone(),
        once: false.into(),
        entered,
        open: tokio::sync::Semaphore::new(0),
    });
    store.inner = gate.clone();
    let shared = Shared::new(store, 0);
    {
        let mut state = shared.state.write();
        state.active_protocol_version = 4;
        state.sessions.insert(
            id,
            SessionState {
                branch: 8,
                generation: 1,
                offloaded: 16,
                segments,
                ..Default::default()
            },
        );
    }
    let task = tokio::spawn({
        let shared = shared.clone();
        async move { shared.flush(1, Duration::ZERO, 1).await }
    });
    tokio::time::timeout(Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
    {
        let mut state = shared.state.write();
        assert!(matches!(
            state.apply(
                Command::RevertPrepare {
                    session: id,
                    incarnation: 1,
                    generation: 1,
                    current_branch: 8,
                    expected_pending: None,
                    branch: 9
                },
                &mut Vec::new()
            ),
            Response::Ok
        ));
        assert!(matches!(
            state.apply(
                Command::Revert {
                    session: id,
                    image: Box::new(SessionState::default()),
                    branch: 9,
                    now_ms: 1
                },
                &mut Vec::new()
            ),
            Response::Ok
        ));
    }
    gate.open.add_permits(1);
    let flushed = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(flushed.len(), 1);
    assert_eq!(
        flushed[0].seg.branch, 8,
        "old bytes must never be relabeled branch9"
    );
    let mut state = shared.state.write();
    assert!(matches!(
        state.apply(
            Command::Stored {
                session: id,
                seg: flushed[0].seg
            },
            &mut Vec::new()
        ),
        Response::Rejected { .. }
    ));
    assert_eq!(state.sessions[&id].branch, 9);
    assert!(state.sessions[&id].segments.is_empty());
}
