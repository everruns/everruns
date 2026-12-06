//! `AGENTD_STORE_THROTTLE_MS`: an object store that waits before every call,
//! as a throttled S3 makes its callers wait (step 10's load runs ask for it
//! on top of real S3, and locally on the file store).
//!
//! Decision: our own wrapper, not `object_store::throttle::ThrottledStore`.
//! That one panics on a local file read (`unimplemented!` for a file
//! payload), which killed executor tasks mid-turn in the first local run
//! and left their slots held for good.
//!
//! Test fleets may also set `AGENTD_STORE_FAULTS` when built with the
//! `store-faults` feature. Rules are consumed in order:
//! `put:<key-prefix>:503|429|lost_ack:<count>` or
//! `get:<key-prefix>:503|429:<count>`. `lost_ack` stores the object and then
//! reports failure, as a PUT whose response was lost. The production binary
//! does not enable this feature.

#[cfg(any(test, feature = "store-faults"))]
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;
#[cfg(any(test, feature = "store-faults"))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use futures::StreamExt;
use futures::stream::BoxStream;
use object_store::path::Path;
use object_store::{
    CopyOptions, GetOptions, GetResult, ListResult, MultipartUpload, ObjectMeta, ObjectStore,
    PutMultipartOptions, PutOptions, PutPayload, PutResult, RenameOptions, Result,
};

#[derive(Debug)]
pub struct Slow {
    inner: Arc<dyn ObjectStore>,
    wait: Duration,
    #[cfg(any(test, feature = "store-faults"))]
    faults: parking_lot::Mutex<VecDeque<FaultRule>>,
}

#[cfg(any(test, feature = "store-faults"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Method {
    Put,
    Get,
}

#[cfg(any(test, feature = "store-faults"))]
#[derive(Debug, Clone, Copy)]
enum Failure {
    Unavailable,
    SlowDown,
    LostAck,
}

#[cfg(any(test, feature = "store-faults"))]
impl Failure {
    fn error(self) -> object_store::Error {
        let message = match self {
            Self::Unavailable => "503 Service Unavailable",
            Self::SlowDown => "429 SlowDown",
            Self::LostAck => "PUT response lost after store succeeded",
        };
        object_store::Error::Generic {
            store: "injected S3",
            source: Box::new(std::io::Error::other(message)),
        }
    }
}

#[cfg(any(test, feature = "store-faults"))]
#[derive(Debug)]
struct FaultRule {
    method: Method,
    prefix: String,
    failure: Failure,
    remaining: usize,
}

#[cfg(any(test, feature = "store-faults"))]
static INJECTED_FAULTS: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "store-faults")]
pub(crate) fn injected_faults() -> u64 {
    INJECTED_FAULTS.load(Ordering::Relaxed)
}

impl Slow {
    pub fn new(inner: Arc<dyn ObjectStore>, wait: Duration) -> Self {
        Self {
            inner,
            wait,
            #[cfg(any(test, feature = "store-faults"))]
            faults: parking_lot::Mutex::default(),
        }
    }

    #[cfg(any(test, feature = "store-faults"))]
    pub fn with_faults(self, spec: &str) -> anyhow::Result<Self> {
        let mut rules = VecDeque::new();
        for rule in spec.split(',') {
            let parts: Vec<_> = rule.split(':').collect();
            anyhow::ensure!(parts.len() == 4, "invalid object-store fault rule {rule:?}");
            let method = match parts[0] {
                "put" => Method::Put,
                "get" => Method::Get,
                _ => anyhow::bail!("invalid object-store fault method {:?}", parts[0]),
            };
            let failure = match parts[2] {
                "503" => Failure::Unavailable,
                "429" => Failure::SlowDown,
                "lost_ack" if method == Method::Put => Failure::LostAck,
                _ => anyhow::bail!("invalid object-store fault mode {:?}", parts[2]),
            };
            let remaining = parts[3].parse::<usize>()?;
            anyhow::ensure!(remaining > 0, "object-store fault count must be positive");
            rules.push_back(FaultRule {
                method,
                prefix: parts[1].to_owned(),
                failure,
                remaining,
            });
        }
        *self.faults.lock() = rules;
        Ok(self)
    }

    #[cfg(any(test, feature = "store-faults"))]
    fn take_fault(&self, method: Method, location: &Path) -> Option<Failure> {
        let mut rules = self.faults.lock();
        let rule = rules.front_mut()?;
        // A file:// or s3:// URL may add a path before the store's own keys.
        // Match at a path component boundary so a relative key prefix works
        // with both local fleet stores and bucket prefixes.
        let key = location.to_string();
        let matches_prefix = key
            .match_indices(&rule.prefix)
            .any(|(at, _)| at == 0 || key.as_bytes()[at - 1] == b'/');
        if rule.method != method || !matches_prefix {
            return None;
        }
        let failure = rule.failure;
        rule.remaining -= 1;
        INJECTED_FAULTS.fetch_add(1, Ordering::Relaxed);
        if rule.remaining == 0 {
            rules.pop_front();
        }
        Some(failure)
    }
}

impl std::fmt::Display for Slow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Slow({}, {:?})", self.inner, self.wait)
    }
}

#[async_trait::async_trait]
impl ObjectStore for Slow {
    async fn put_opts(
        &self,
        location: &Path,
        payload: PutPayload,
        opts: PutOptions,
    ) -> Result<PutResult> {
        tokio::time::sleep(self.wait).await;
        #[cfg(any(test, feature = "store-faults"))]
        let fault = self.take_fault(Method::Put, location);
        #[cfg(any(test, feature = "store-faults"))]
        if let Some(failure @ (Failure::Unavailable | Failure::SlowDown)) = fault {
            return Err(failure.error());
        }
        let result = self.inner.put_opts(location, payload, opts).await;
        #[cfg(any(test, feature = "store-faults"))]
        if matches!(fault, Some(Failure::LostAck)) && result.is_ok() {
            return Err(Failure::LostAck.error());
        }
        result
    }

    async fn put_multipart_opts(
        &self,
        location: &Path,
        opts: PutMultipartOptions,
    ) -> Result<Box<dyn MultipartUpload>> {
        tokio::time::sleep(self.wait).await;
        self.inner.put_multipart_opts(location, opts).await
    }

    async fn get_opts(&self, location: &Path, options: GetOptions) -> Result<GetResult> {
        tokio::time::sleep(self.wait).await;
        #[cfg(any(test, feature = "store-faults"))]
        if let Some(failure) = self.take_fault(Method::Get, location) {
            return Err(failure.error());
        }
        self.inner.get_opts(location, options).await
    }

    async fn get_ranges(&self, location: &Path, ranges: &[Range<u64>]) -> Result<Vec<Bytes>> {
        tokio::time::sleep(self.wait).await;
        self.inner.get_ranges(location, ranges).await
    }

    fn delete_stream(
        &self,
        locations: BoxStream<'static, Result<Path>>,
    ) -> BoxStream<'static, Result<Path>> {
        let wait = self.wait;
        let locations = locations
            .then(move |location| async move {
                tokio::time::sleep(wait).await;
                location
            })
            .boxed();
        self.inner.delete_stream(locations)
    }

    fn list(&self, prefix: Option<&Path>) -> BoxStream<'static, Result<ObjectMeta>> {
        let wait = self.wait;
        let inner = self.inner.list(prefix);
        futures::stream::once(async move {
            tokio::time::sleep(wait).await;
            inner
        })
        .flatten()
        .boxed()
    }

    fn list_with_offset(
        &self,
        prefix: Option<&Path>,
        offset: &Path,
    ) -> BoxStream<'static, Result<ObjectMeta>> {
        let wait = self.wait;
        let inner = self.inner.list_with_offset(prefix, offset);
        futures::stream::once(async move {
            tokio::time::sleep(wait).await;
            inner
        })
        .flatten()
        .boxed()
    }

    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> Result<ListResult> {
        tokio::time::sleep(self.wait).await;
        self.inner.list_with_delimiter(prefix).await
    }

    async fn copy_opts(&self, from: &Path, to: &Path, options: CopyOptions) -> Result<()> {
        tokio::time::sleep(self.wait).await;
        self.inner.copy_opts(from, to, options).await
    }

    async fn rename_opts(&self, from: &Path, to: &Path, options: RenameOptions) -> Result<()> {
        tokio::time::sleep(self.wait).await;
        self.inner.rename_opts(from, to, options).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::ObjectStoreExt;

    /// The file store answers reads with a file payload, which the
    /// crate's throttle wrapper panics on; this one reads it.
    #[tokio::test]
    async fn a_slow_file_store_reads_writes_and_lists() {
        let dir = tempfile::tempdir().unwrap();
        let file = object_store::local::LocalFileSystem::new_with_prefix(dir.path()).unwrap();
        let store = Slow::new(Arc::new(file), Duration::from_millis(5));
        let path = Path::from("a/b");
        store
            .put(&path, PutPayload::from_static(b"hello"))
            .await
            .unwrap();
        let started = std::time::Instant::now();
        let got = store.get(&path).await.unwrap().bytes().await.unwrap();
        assert_eq!(&got[..], b"hello");
        assert!(started.elapsed() >= Duration::from_millis(5));
        let listed: Vec<_> = store.list(Some(&Path::from("a"))).collect().await;
        assert_eq!(listed.len(), 1);
    }

    #[tokio::test]
    async fn a_lost_put_reply_still_leaves_the_object_in_the_store() {
        let inner = Arc::new(object_store::memory::InMemory::new());
        let store = Slow::new(inner.clone(), Duration::ZERO)
            .with_faults("put:objects/:503:1,put:objects/:429:1,put:objects/:lost_ack:1")
            .unwrap();
        let path = Path::from("objects/result");
        for message in ["503 Service Unavailable", "429 SlowDown", "response lost"] {
            let error = store
                .put(&path, PutPayload::from_static(b"stored"))
                .await
                .unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
        let got = inner.get(&path).await.unwrap().bytes().await.unwrap();
        assert_eq!(&got[..], b"stored");
    }
}
