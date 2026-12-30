//! The object store: session history segments and shard snapshots.
//!
//! Decision: a session's events are immutable once committed, so its history
//! is kept as segments (`sessions/<id>/<from>-<to>.json`, inclusive
//! sequences) in one fleet-wide bucket. The content of a range is the same on
//! every replica, so any replica may write any segment and any replica may
//! read one another wrote. That lets a shard snapshot carry only per-session
//! metadata (segment lists), lets a replica unload an idle session's events
//! and page them back from the bucket, and lets a move hand over a session
//! without copying its history.
//!
//! Next to each segment, `<from>-<to>.messages.json` holds only the events
//! a turn's context is rebuilt from ([`is_context`]): an executor reads
//! those for earlier turns instead of the whole log.
//!
//! Any S3-compatible store works (`s3://bucket/prefix`, configured by the
//! usual `AWS_*` variables); `file:///path` serves local runs and tests.

use std::sync::Arc;
use std::time::Duration;

use everruns_contracts::typed_id::SessionId;
use everruns_core::events::Event;
use futures::TryStreamExt;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload};
use serde::{Deserialize, Serialize};

/// Events the engine rebuilds a turn's context from: the messages
/// (Everruns projects model input from exactly these three) and
/// `session.started`, whose presence tells the runtime the session began.
pub fn is_context(event_type: &str) -> bool {
    use everruns_contracts::runtime::events::{
        INPUT_MESSAGE, OUTPUT_MESSAGE_COMPLETED, SESSION_STARTED, TOOL_COMPLETED,
    };
    matches!(
        event_type,
        INPUT_MESSAGE | OUTPUT_MESSAGE_COMPLETED | TOOL_COMPLETED | SESSION_STARTED
    )
}

/// One stored segment: the session's events `from..=to`, of history
/// branch `branch` (0 until the session is first restored).
///
/// Decision: a restored session (a rebuilt shard, or a one-org restore;
/// `restore.rs`) writes events at sequences its earlier history may have
/// used for events the restore left out, so a segment's name carries the
/// session's history branch (`SessionState::branch`). A name then always
/// holds the same events, whoever reads it (caches included), and a
/// restore point of the earlier branch still reads the history it saw.
///
/// A segment written since segment packs (`packs.rs`) sits in a pack, at
/// `events` (every event) and `context` (its context events, [`is_context`])
/// byte ranges; one without a pack is a legacy pair of objects of its own.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, Hash, Default)]
pub struct SegRef {
    pub from: i32,
    pub to: i32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub branch: u64,
    #[serde(rename = "p", default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<crate::packs::PackId>,
    /// `(offset, length)` of the segment's events in its pack.
    #[serde(rename = "e", default, skip_serializing_if = "is_empty_range")]
    pub events: (u32, u32),
    /// `(offset, length)` of its context events in its pack.
    #[serde(rename = "c", default, skip_serializing_if = "is_empty_range")]
    pub context: (u32, u32),
    /// Version 2 records SHA-256 for each independently fetched range.
    #[serde(rename = "v", default, skip_serializing_if = "is_zero_u8")]
    pub pack_format: u8,
    #[serde(rename = "eh", default, skip_serializing_if = "Option::is_none")]
    pub events_sha256: Option<RangeDigest>,
    #[serde(rename = "ch", default, skip_serializing_if = "Option::is_none")]
    pub context_sha256: Option<RangeDigest>,
}

impl Serialize for SegRef {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        if self.pack.is_none() {
            crate::storage::replay_manifest::capture::record_legacy()
                .map_err(serde::ser::Error::custom)?;
        }
        let count = 2
            + usize::from(!is_zero(&self.branch))
            + usize::from(self.pack.is_some())
            + usize::from(!is_empty_range(&self.events))
            + usize::from(!is_empty_range(&self.context))
            + usize::from(!is_zero_u8(&self.pack_format))
            + usize::from(self.events_sha256.is_some())
            + usize::from(self.context_sha256.is_some());
        let mut fields = serializer.serialize_struct("SegRef", count)?;
        fields.serialize_field("from", &self.from)?;
        fields.serialize_field("to", &self.to)?;
        if !is_zero(&self.branch) {
            fields.serialize_field("branch", &self.branch)?;
        }
        if let Some(pack) = self.pack {
            fields.serialize_field("p", &pack)?;
        }
        if !is_empty_range(&self.events) {
            fields.serialize_field("e", &self.events)?;
        }
        if !is_empty_range(&self.context) {
            fields.serialize_field("c", &self.context)?;
        }
        if !is_zero_u8(&self.pack_format) {
            fields.serialize_field("v", &self.pack_format)?;
        }
        if let Some(hash) = self.events_sha256 {
            fields.serialize_field("eh", &hash)?;
        }
        if let Some(hash) = self.context_sha256 {
            fields.serialize_field("ch", &hash)?;
        }
        fields.end()
    }
}

/// SHA-256 of one pack range, kept compact in replicated segment references.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RangeDigest([u8; 32]);

impl RangeDigest {
    pub(crate) fn of(bytes: &[u8]) -> Self {
        use sha2::Digest;
        Self(sha2::Sha256::digest(bytes).into())
    }

    fn verify(self, bytes: &[u8]) -> bool {
        self == Self::of(bytes)
    }
}

impl Serialize for RangeDigest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex::encode(self.0))
    }
}

impl<'de> Deserialize<'de> for RangeDigest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        let mut bytes = [0; 32];
        hex::decode_to_slice(value, &mut bytes).map_err(serde::de::Error::custom)?;
        Ok(Self(bytes))
    }
}

impl SegRef {
    /// A legacy segment (objects of its own) over `from..=to`.
    pub fn legacy(from: i32, to: i32, branch: u64) -> Self {
        Self {
            from,
            to,
            branch,
            ..Default::default()
        }
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_zero_u8(n: &u8) -> bool {
    *n == 0
}

fn is_empty_range(range: &(u32, u32)) -> bool {
    *range == (0, 0)
}

// Verify the exact ranged GET before decoding events during normal reads or restore.
fn verify_pack_range(
    seg: SegRef,
    range: (u32, u32),
    expected: Option<RangeDigest>,
    bytes: &[u8],
    kind: &str,
) -> anyhow::Result<()> {
    match seg.pack_format {
        0 => anyhow::ensure!(
            seg.events_sha256.is_none() && seg.context_sha256.is_none(),
            "legacy pack reference unexpectedly has checksums"
        ),
        2 => {
            anyhow::ensure!(
                seg.events_sha256.is_some() && seg.context_sha256.is_some(),
                "pack reference is missing a checksum"
            );
            anyhow::ensure!(
                bytes.len() == range.1 as usize && expected.is_some_and(|hash| hash.verify(bytes)),
                "pack {:?} {kind} range failed SHA-256 verification",
                seg.pack
            );
        }
        version => anyhow::bail!("unsupported pack reference format {version}"),
    }
    Ok(())
}

#[derive(Clone)]
pub struct Store {
    pub(crate) inner: Arc<dyn ObjectStore>,
    prefix: Path,
    /// Immutable objects (segments, blobs) read recently, when enabled.
    cache: Option<Arc<ByteCache>>,
    /// The backend lists keys in lexicographic order (S3, GCS, Azure,
    /// memory); a local directory does not.
    pub(crate) sorted_listing: bool,
    pub(crate) archive_encoding: ArchiveEncoding,
    pub(crate) native_custody: bool,
    #[cfg(unix)]
    pub(crate) native_profile: Option<Arc<crate::NativePrimary>>,
    /// Separate durable backend for the opt-in local archive publication path.
    pub(crate) local_archives: Option<Arc<object_store::local::LocalFileSystem>>,
}

pub use crate::storage::archive_write::ArchiveEncoding;

/// A bounded cache of immutable objects, least recently used out first.
///
/// Decision (design.md, "Executors"): affinity alone doesn't keep a session
/// warm, because Engine rebuilds its stored view per epoch; an executor
/// keeps the history segments and workspace blobs it read across
/// activations. Every cached key names immutable content (a segment's
/// range, a blob's hash), so nothing is ever invalidated.
pub struct ByteCache {
    capacity: usize,
    inner: parking_lot::Mutex<CacheInner>,
    pub hits: std::sync::atomic::AtomicU64,
    pub misses: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
struct CacheInner {
    map: std::collections::HashMap<String, (bytes::Bytes, u64)>,
    order: std::collections::BTreeMap<u64, String>,
    tick: u64,
    size: usize,
}

impl ByteCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            inner: Default::default(),
            hits: Default::default(),
            misses: Default::default(),
        }
    }

    fn get(&self, key: &str) -> Option<bytes::Bytes> {
        use std::sync::atomic::Ordering::Relaxed;
        let mut inner = self.inner.lock();
        inner.tick += 1;
        let tick = inner.tick;
        let found = inner.map.get_mut(key).map(|(bytes, at)| {
            let old = std::mem::replace(at, tick);
            (bytes.clone(), old)
        });
        match found {
            Some((bytes, old)) => {
                inner.order.remove(&old);
                inner.order.insert(tick, key.to_string());
                self.hits.fetch_add(1, Relaxed);
                Some(bytes)
            }
            None => {
                self.misses.fetch_add(1, Relaxed);
                None
            }
        }
    }

    fn put(&self, key: &str, bytes: bytes::Bytes) {
        if bytes.len() > self.capacity / 4 {
            return;
        }
        let mut inner = self.inner.lock();
        inner.tick += 1;
        let tick = inner.tick;
        if let Some((old, at)) = inner.map.insert(key.to_string(), (bytes.clone(), tick)) {
            inner.size -= old.len();
            inner.order.remove(&at);
        }
        inner.size += bytes.len();
        inner.order.insert(tick, key.to_string());
        while inner.size > self.capacity {
            let Some((_, oldest)) = inner.order.pop_first() else {
                break;
            };
            if let Some((gone, _)) = inner.map.remove(&oldest) {
                inner.size -= gone.len();
            }
        }
    }
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Store({})", self.inner)
    }
}

/// Test fleet's object-store delay and deterministic faults (`store_throttle.rs`).
fn throttled(inner: Arc<dyn ObjectStore>) -> anyhow::Result<Arc<dyn ObjectStore>> {
    let ms: u64 = std::env::var("AGENTD_STORE_THROTTLE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    #[cfg(feature = "store-faults")]
    let faults = std::env::var("AGENTD_STORE_FAULTS")
        .ok()
        .filter(|value| !value.is_empty());
    #[cfg(feature = "store-faults")]
    if ms == 0 && faults.is_none() {
        return Ok(inner);
    }
    #[cfg(not(feature = "store-faults"))]
    if ms == 0 {
        return Ok(inner);
    }
    let wrapper = crate::storage::store_throttle::Slow::new(inner, Duration::from_millis(ms));
    #[cfg(feature = "store-faults")]
    let wrapper = match faults {
        Some(spec) => wrapper.with_faults(&spec)?,
        None => wrapper,
    };
    Ok(Arc::new(wrapper))
}

/// Faults consumed by this process's test-fleet store wrappers.
#[cfg(feature = "store-faults")]
pub fn injected_faults() -> u64 {
    crate::storage::store_throttle::injected_faults()
}

/// An owned deterministic test fault queue. Cloned Stores keep the same queue;
/// a different fleet cannot satisfy this handle's consumption assertion.
#[cfg(any(test, feature = "store-faults"))]
#[derive(Clone, Debug)]
pub struct StoreFaults(Arc<crate::storage::store_throttle::Slow>);

#[cfg(any(test, feature = "store-faults"))]
impl StoreFaults {
    #[cfg(test)]
    pub(crate) fn clear(&self) {
        self.0.clear_faults();
    }

    pub fn remaining(&self) -> usize {
        self.0.remaining_faults()
    }
}

impl Store {
    /// Attach an instance-scoped test fault queue without process environment.
    /// Normal binaries do not expose this feature-only fixture hook.
    #[cfg(any(test, feature = "store-faults"))]
    pub fn with_test_faults(mut self, spec: &str) -> anyhow::Result<(Self, StoreFaults)> {
        #[cfg(unix)]
        if let Some(profile) = self.native_profile.take() {
            let (profile, faults) = (*profile).clone().with_source_faults(spec)?;
            return Ok((profile.view()?, faults));
        }
        let wrapper = Arc::new(
            crate::storage::store_throttle::Slow::new(self.inner, Duration::ZERO)
                .with_faults(spec)?,
        );
        self.inner = wrapper.clone();
        Ok((self, StoreFaults(wrapper)))
    }

    /// Open file, memory or S3 storage. On Unix, the explicit
    /// `native-v1+file:///new-private-dir` profile adds native recovery custody.
    pub fn open(url: &str) -> anyhow::Result<Self> {
        #[cfg(unix)]
        if url.starts_with("native-v1+") {
            return crate::NativePrimary::open_or_initialize(url)?.view();
        }
        let parsed = url::Url::parse(url)?;
        if parsed.scheme() == "file" {
            std::fs::create_dir_all(parsed.path())?;
        }
        let options = std::env::vars()
            .filter(|(key, _)| key.starts_with("AWS_"))
            .map(|(key, value)| (key.to_ascii_lowercase(), value));
        let sorted_listing = parsed.scheme() != "file";
        let (inner, prefix) = object_store::parse_url_opts(&parsed, options)?;
        let inner: Arc<dyn ObjectStore> = Arc::from(inner);
        Ok(Self {
            inner: throttled(inner)?,
            prefix,
            cache: None,
            sorted_listing,
            archive_encoding: ArchiveEncoding::Plain,
            native_custody: false,
            #[cfg(unix)]
            native_profile: None,
            local_archives: (parsed.scheme() == "file")
                .then(|| Arc::new(object_store::local::LocalFileSystem::new().with_fsync(true))),
        })
    }

    /// Keep up to `bytes` of immutable objects read through this store.
    pub fn with_cache(mut self, bytes: usize) -> Self {
        self.cache = Some(Arc::new(ByteCache::new(bytes)));
        #[cfg(unix)]
        if let Some(profile) = self.native_profile.take() {
            self.native_profile = Some(Arc::new((*profile).clone().with_view_cache(&self)));
        }
        self
    }

    #[cfg(unix)]
    pub(crate) fn reuse_cache_from(mut self, source: &Self) -> Self {
        self.cache = source.cache.clone();
        self
    }

    /// Cache hits and misses so far (zero without a cache).
    pub fn cache_stats(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering::Relaxed;
        self.cache
            .as_ref()
            .map_or((0, 0), |c| (c.hits.load(Relaxed), c.misses.load(Relaxed)))
    }

    /// Where blob `sha256` of `owner` lives: `orgs/<owner>/blobs/<sha256>`,
    /// or `blobs/<sha256>` for a session with no tenant.
    ///
    /// Decision (session files redesign, 2026-12-07): blobs are kept per org,
    /// so one org's content is never named, deduplicated or served through
    /// another's, and an org's objects can be listed, exported or moved by
    /// prefix. Blobs written before this stay at `blobs/` and are read from
    /// there when the org's copy is missing ([`get_blob`](Self::get_blob));
    /// nothing is copied or deleted (data rule).
    fn blob_key(&self, owner: Option<&str>, sha256: &str) -> anyhow::Result<Path> {
        Ok(self.key(&format!("{}blobs/{sha256}", org_root(owner)?)))
    }

    /// Store `bytes` for `owner` (the session's tenant) by their SHA-256
    /// (hex), which names them. Idempotent.
    pub async fn put_blob(&self, owner: Option<&str>, bytes: Vec<u8>) -> anyhow::Result<String> {
        use sha2::Digest;
        let sha256 = hex::encode(sha2::Sha256::digest(&bytes));
        self.put(self.blob_key(owner, &sha256)?, bytes).await?;
        Ok(sha256)
    }

    /// Store the list of `session`'s workspace at `version` for `owner`
    /// (`files.rs`, "The list leaves memory"): one object, named by the
    /// session, the version and the SHA-256 of its bytes, never replaced or
    /// deleted (data rule; a restore point may name it).
    pub async fn put_file_list(
        &self,
        owner: Option<&str>,
        session: SessionId,
        version: u64,
        list: &crate::files::StoredList,
    ) -> anyhow::Result<crate::files::ListRef> {
        use sha2::Digest;
        let bytes = serde_json::to_vec(list)?;
        let sha256 = hex::encode(sha2::Sha256::digest(&bytes));
        let key = format!(
            "{}fs/lists/{session}/{version:020}-{sha256}.json",
            org_root(owner)?
        );
        self.put(self.key(&key), bytes).await?;
        Ok(crate::files::ListRef {
            version,
            key,
            sha256,
            count: list.entries.len(),
            last_op: list.ops.back().map(|(op, _)| op.clone()),
        })
    }

    /// What `list` holds, checked against its digest, count and latest
    /// reply.
    pub async fn get_file_list(
        &self,
        list: &crate::files::ListRef,
    ) -> anyhow::Result<crate::files::StoredList> {
        use sha2::Digest;
        let bytes = self.get(self.key(&list.key)).await?;
        let fault = |why: String| {
            anyhow::Error::new(ListFault(format!("workspace list {}: {why}", list.key)))
        };
        if hex::encode(sha2::Sha256::digest(&bytes)) != list.sha256 {
            return Err(fault("failed SHA-256 verification".into()));
        }
        // Lists stored before they held replies are a bare entry map.
        let stored = serde_json::from_slice::<crate::files::StoredList>(&bytes)
            .or_else(|_| {
                serde_json::from_slice(&bytes).map(|entries| crate::files::StoredList {
                    entries,
                    ops: Default::default(),
                })
            })
            .map_err(|e| fault(e.to_string()))?;
        if stored.entries.len() != list.count {
            return Err(fault(format!(
                "holds {} entries, not {}",
                stored.entries.len(),
                list.count
            )));
        }
        if list.last_op.is_some()
            && stored.ops.back().map(|(op, _)| op.as_str()) != list.last_op.as_deref()
        {
            return Err(fault("latest reply does not match".into()));
        }
        Ok(stored)
    }

    /// One part of `session`'s model-call prompts stored as an object of its
    /// own, as they were before prompt packs (`prompt_packs.rs`), through
    /// the cache.
    pub async fn get_prompt_part(
        &self,
        session: SessionId,
        digest: &crate::prompt_packs::Digest,
    ) -> anyhow::Result<bytes::Bytes> {
        self.get_immutable(self.prompt_part_key(session, digest))
            .await
    }

    pub(crate) fn prompt_part_key(
        &self,
        session: SessionId,
        digest: &crate::prompt_packs::Digest,
    ) -> Path {
        self.key(&format!(
            "sessions/{session}/prompt/{}",
            hex::encode(digest)
        ))
    }

    /// Write `bytes` at `name` under the store's prefix (exports).
    pub async fn put_object(&self, name: &str, bytes: Vec<u8>) -> anyhow::Result<()> {
        self.put(self.key(name), bytes).await
    }

    /// Upload a generated export from a file without retaining the archive
    /// in memory. Fixed-size non-final parts satisfy S3-compatible minimums.
    pub async fn put_object_file(
        &self,
        name: &str,
        mut file: tokio::fs::File,
    ) -> anyhow::Result<()> {
        use tokio::io::{AsyncReadExt, AsyncSeekExt};

        const PART_BYTES: usize = 8 << 20;
        let key = self.key(name);
        let mut delay = Duration::from_millis(50);
        for attempt in 0..=5 {
            file.rewind().await?;
            let result = async {
                let mut upload = self.inner.put_multipart(&key).await?;
                let transfer = async {
                    loop {
                        let mut part = Vec::with_capacity(PART_BYTES);
                        let len = (&mut file)
                            .take(PART_BYTES as u64)
                            .read_to_end(&mut part)
                            .await?;
                        if len == 0 {
                            break;
                        }
                        upload.put_part(part.into()).await?;
                    }
                    upload.complete().await?;
                    Ok::<(), anyhow::Error>(())
                }
                .await;
                if transfer.is_err() {
                    let _ = upload.abort().await;
                }
                transfer
            }
            .await;
            match result {
                Ok(()) => {
                    store_succeeded();
                    return Ok(());
                }
                Err(error)
                    if matches!(
                        error.downcast_ref::<object_store::Error>(),
                        Some(object_store::Error::NotSupported { .. })
                    ) =>
                {
                    return Err(error);
                }
                Err(error) if attempt == 5 => {
                    store_failed();
                    return Err(error);
                }
                Err(error) => {
                    store_failed();
                    tracing::debug!(%error, "multipart export retry");
                    tokio::time::sleep(delay).await;
                    delay *= 2;
                }
            }
        }
        unreachable!()
    }

    /// The object at `name` (exports).
    pub async fn get_object(&self, name: &str) -> anyhow::Result<bytes::Bytes> {
        self.get(self.key(name)).await
    }

    /// Delivered feed records of `source` (one shard incarnation), kept so a
    /// restored control plane can ask for them again (feed replay).
    pub async fn put_feed(
        &self,
        source: &str,
        incarnation: u64,
        records: &[crate::dp::FeedRecord],
    ) -> anyhow::Result<()> {
        let (Some(first), Some(last)) = (records.first(), records.last()) else {
            return Ok(());
        };
        let name = format!(
            "feed/{source}/{incarnation}/{:020}-{:010}-{:020}-{:010}.json",
            first.index, first.ordinal, last.index, last.ordinal
        );
        self.put(self.key(&name), serde_json::to_vec(records)?)
            .await
    }

    /// `owner`'s blob named `sha256`; for an org, a blob written before
    /// blobs were kept per org is read from where it was written.
    pub async fn get_blob(
        &self,
        owner: Option<&str>,
        sha256: &str,
    ) -> anyhow::Result<bytes::Bytes> {
        use sha2::Digest;
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            anyhow::bail!("not a blob name: {sha256}");
        }
        let permit = crate::storage::read_cpu::permit().await?;
        let bytes = match self.get_immutable(self.blob_key(owner, sha256)?).await {
            Err(error) if owner.is_some() && is_not_found(&error) => {
                self.get_immutable(self.blob_key(None, sha256)?).await?
            }
            other => other?,
        };
        let sha256 = sha256.to_owned();
        crate::storage::read_cpu::run(permit, move || {
            anyhow::ensure!(
                hex::encode(sha2::Sha256::digest(&bytes)) == sha256,
                "blob {sha256} failed SHA-256 verification"
            );
            Ok(bytes)
        })
        .await
    }

    /// `get` for content that never changes under its key, through the cache.
    async fn get_immutable(&self, key: Path) -> anyhow::Result<bytes::Bytes> {
        let Some(cache) = &self.cache else {
            return self.get(key).await;
        };
        if let Some(bytes) = cache.get(key.as_ref()) {
            return Ok(bytes);
        }
        let bytes = self.get(key.clone()).await?;
        cache.put(key.as_ref(), bytes.clone());
        Ok(bytes)
    }

    /// [`get_immutable`](Self::get_immutable) for the byte range
    /// `(offset, length)` of an immutable object (a pack's entry).
    pub(crate) async fn get_immutable_range(
        &self,
        key: Path,
        (offset, len): (u32, u32),
    ) -> anyhow::Result<bytes::Bytes> {
        let range = u64::from(offset)..u64::from(offset) + u64::from(len);
        let fetch =
            || async { retry(|| async { self.inner.get_range(&key, range.clone()).await }).await };
        let Some(cache) = &self.cache else {
            return fetch().await;
        };
        let name = format!("{key}#{offset}+{len}");
        if let Some(bytes) = cache.get(&name) {
            return Ok(bytes);
        }
        let bytes = fetch().await?;
        cache.put(&name, bytes.clone());
        Ok(bytes)
    }

    pub(crate) fn key(&self, rest: &str) -> Path {
        Path::from(format!("{}/{rest}", self.prefix).trim_start_matches('/'))
    }

    pub(crate) fn segment_key(&self, session: SessionId, seg: SegRef) -> Path {
        self.key(&format!("sessions/{session}/{}.json", seg_name(seg)))
    }

    pub(crate) fn messages_key(&self, session: SessionId, seg: SegRef) -> Path {
        self.key(&format!(
            "sessions/{session}/{}.messages.json",
            seg_name(seg)
        ))
    }

    /// Write `events` (dense, `from..=to`) as one segment of history
    /// branch `branch`, and its context events beside it. Idempotent.
    pub async fn put_segment(
        &self,
        session: SessionId,
        events: &[Event],
        branch: u64,
    ) -> anyhow::Result<SegRef> {
        let seg = SegRef::legacy(
            events.first().and_then(|e| e.sequence).unwrap_or(0),
            events.last().and_then(|e| e.sequence).unwrap_or(0),
            branch,
        );
        // The messages first: a segment that exists has its messages.
        let messages: Vec<&Event> = events
            .iter()
            .filter(|e| is_context(&e.event_type))
            .collect();
        self.put(
            self.messages_key(session, seg),
            serde_json::to_vec(&messages)?,
        )
        .await?;
        self.put(self.segment_key(session, seg), serde_json::to_vec(events)?)
            .await?;
        Ok(seg)
    }

    /// The context events ([`is_context`]) among `from..=to`, read from the
    /// messages beside each covering segment (or from the segment itself,
    /// for one stored before messages were).
    pub async fn load_context(
        &self,
        session: SessionId,
        segments: &[SegRef],
        from: i32,
        to: i32,
    ) -> anyhow::Result<Vec<Event>> {
        if to < from {
            return Ok(Vec::new());
        }
        let mut chain = segments.to_vec();
        for attempt in 0.. {
            match self.read_context(session, &chain, from, to).await {
                Ok(events) => return Ok(events),
                Err(error) if attempt < 3 && is_not_found(&error) => {
                    chain = cover(self.segments_of(session).await?, &chain, from, to);
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!()
    }

    async fn read_context(
        &self,
        session: SessionId,
        segments: &[SegRef],
        from: i32,
        to: i32,
    ) -> anyhow::Result<Vec<Event>> {
        let segments: Vec<_> = segments
            .iter()
            .filter(|s| s.to >= from && s.from <= to)
            .collect();
        let covered = segments.first().is_some_and(|s| s.from <= from)
            && segments.windows(2).all(|w| w[1].from <= w[0].to + 1)
            && segments.last().is_some_and(|s| s.to >= to);
        if !covered {
            anyhow::bail!("segments of {session} do not cover {from}..={to}");
        }
        let mut out = Vec::new();
        for seg in segments {
            let last = out_last(&out);
            let events = self
                .segment_context_in(session, *seg, from.max(last.saturating_add(1)), to)
                .await?;
            out.extend(events);
        }
        Ok(out)
    }

    /// The events `from..=to` of `session`, read from the segments that
    /// cover them (`segments` is contiguous from sequence 1). A legacy
    /// segment that is gone is read from whatever stored legacy segments
    /// cover the range now.
    pub async fn load(
        &self,
        session: SessionId,
        segments: &[SegRef],
        from: i32,
        to: i32,
    ) -> anyhow::Result<Vec<Event>> {
        if to < from {
            return Ok(Vec::new());
        }
        let mut chain = segments.to_vec();
        for attempt in 0.. {
            match self.read_range(session, &chain, from, to).await {
                Ok(events) => return Ok(events),
                Err(error) if attempt < 3 && is_not_found(&error) => {
                    chain = cover(self.segments_of(session).await?, &chain, from, to);
                }
                Err(error) => return Err(error),
            }
        }
        unreachable!()
    }

    async fn read_range(
        &self,
        session: SessionId,
        segments: &[SegRef],
        from: i32,
        to: i32,
    ) -> anyhow::Result<Vec<Event>> {
        let mut out = Vec::new();
        for seg in segments.iter().filter(|s| s.to >= from && s.from <= to) {
            let last = out_last(&out);
            let events = self
                .segment_events_in(session, *seg, from.max(last.saturating_add(1)), to)
                .await?;
            out.extend(events);
        }
        let expected = (to - from + 1) as usize;
        if out.len() != expected {
            anyhow::bail!(
                "segments of {session} hold {} of events {from}..={to}",
                out.len()
            );
        }
        Ok(out)
    }

    /// Every event of one segment, from its pack or its own object.
    pub(crate) async fn segment_events(
        &self,
        session: SessionId,
        seg: SegRef,
    ) -> anyhow::Result<Vec<Event>> {
        self.segment_events_in(session, seg, i32::MIN, i32::MAX)
            .await
    }

    /// The events `from..=to` of one segment, decoding only those
    /// ([`decode_range`]).
    pub(crate) async fn segment_events_in(
        &self,
        session: SessionId,
        seg: SegRef,
        from: i32,
        to: i32,
    ) -> anyhow::Result<Vec<Event>> {
        let permit = crate::storage::read_cpu::permit().await?;
        let bytes = match seg.pack {
            Some(pack) => {
                self.get_immutable_range(self.pack_key(pack), seg.events)
                    .await?
            }
            None => self.get_immutable(self.segment_key(session, seg)).await?,
        };
        crate::storage::read_cpu::run(permit, move || {
            if seg.pack.is_some() {
                verify_pack_range(seg, seg.events, seg.events_sha256, &bytes, "events")?;
            }
            decode_range(&bytes, from, to)
        })
        .await
    }

    /// Context decoding shares the bounded CPU lane, with no state guard.
    #[cfg(test)]
    pub(crate) async fn segment_context(
        &self,
        session: SessionId,
        seg: SegRef,
    ) -> anyhow::Result<Vec<Event>> {
        self.segment_context_in(session, seg, i32::MIN, i32::MAX)
            .await
    }

    /// The context events `from..=to` of one segment, decoding only those.
    pub(crate) async fn segment_context_in(
        &self,
        session: SessionId,
        seg: SegRef,
        from: i32,
        to: i32,
    ) -> anyhow::Result<Vec<Event>> {
        let permit = crate::storage::read_cpu::permit().await?;
        if let Some(pack) = seg.pack {
            let bytes = self
                .get_immutable_range(self.pack_key(pack), seg.context)
                .await?;
            return crate::storage::read_cpu::run(permit, move || {
                verify_pack_range(seg, seg.context, seg.context_sha256, &bytes, "context")?;
                decode_range(&bytes, from, to)
            })
            .await;
        }
        match self.get_immutable(self.messages_key(session, seg)).await {
            Ok(bytes) => {
                crate::storage::read_cpu::run(permit, move || decode_range(&bytes, from, to)).await
            }
            Err(error) if is_not_found(&error) => {
                // Release before calling another operation on the same lane.
                drop(permit);
                let events = self.segment_events_in(session, seg, from, to).await?;
                crate::storage::read_cpu::spawn(move || {
                    Ok(events
                        .into_iter()
                        .filter(|e| is_context(&e.event_type))
                        .collect())
                })
                .await
            }
            Err(error) => Err(error),
        }
    }

    /// Every segment of `session` in the store.
    async fn segments_of(&self, session: SessionId) -> anyhow::Result<Vec<SegRef>> {
        let prefix = self.key(&format!("sessions/{session}"));
        let metas: Vec<_> = self.inner.list(Some(&prefix)).try_collect().await?;
        Ok(metas
            .iter()
            .filter_map(|meta| parse_segment(meta.location.filename()?))
            .collect())
    }

    pub(crate) async fn put(&self, key: Path, bytes: Vec<u8>) -> anyhow::Result<()> {
        let payload = PutPayload::from(bytes);
        retry(|| async {
            count_put(&key);
            self.inner.put(&key, payload.clone()).await.map(|_| ())
        })
        .await
    }

    /// Delete every object under `rest` (the whole store with ""). For
    /// scratch prefixes only (`store_check.rs`).
    pub(crate) async fn delete_prefix(&self, rest: &str) -> anyhow::Result<usize> {
        let root = if rest.is_empty() {
            self.prefix.clone()
        } else {
            self.key(rest)
        };
        let listed: Vec<_> = self.inner.list(Some(&root)).try_collect().await?;
        for meta in &listed {
            self.inner.delete(&meta.location).await?;
        }
        Ok(listed.len())
    }

    pub(crate) async fn get(&self, key: Path) -> anyhow::Result<bytes::Bytes> {
        retry(|| async { self.inner.get(&key).await?.bytes().await }).await
    }
}

/// Events built from stored segments by this process, ever.
///
/// Decision (2026-12-17): tests bound a read by what it decodes, not by how
/// long it took. A long session's turn once decoded its whole history (about
/// 200 MB for 36,000 events) and was OOM-killed only on prod, where sessions
/// are long; timings on a laptop-sized log never showed it. One relaxed add
/// per event built costs nothing next to the decode itself.
pub static EVENTS_DECODED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The events `from..=to` of a stored JSON array of events.
///
/// Decision (2026-12-17): a compaction run used to rewrite most of a long
/// session into one segment (a 36,000-event session held one of about
/// 200 MB), and decoding a segment whole to read a few of its events took an
/// executor past its 1 GiB limit before the turn could start. Each element
/// is borrowed raw and only its `sequence` read; an event outside the range
/// is never built, so a read costs the segment's bytes plus the events it
/// returns. An element without a sequence is kept, as a whole decode kept it.
pub(crate) fn decode_range(bytes: &[u8], from: i32, to: i32) -> anyhow::Result<Vec<Event>> {
    #[derive(Deserialize)]
    struct Sequence {
        #[serde(default)]
        sequence: Option<i32>,
    }
    let raw: Vec<&serde_json::value::RawValue> = serde_json::from_slice(bytes)?;
    let mut out = Vec::new();
    for element in raw {
        let Sequence { sequence } = serde_json::from_str(element.get())?;
        if sequence.is_some_and(|seq| seq < from || seq > to) {
            continue;
        }
        out.push(serde_json::from_str(element.get())?);
    }
    EVENTS_DECODED.fetch_add(out.len() as u64, std::sync::atomic::Ordering::Relaxed);
    Ok(out)
}

fn out_last(out: &[Event]) -> i32 {
    out.last().and_then(|e| e.sequence).unwrap_or(i32::MIN)
}

/// A stored workspace list that is not the one its reference names: no
/// retry will read another.
#[derive(Debug)]
pub struct ListFault(pub String);

impl std::fmt::Display for ListFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ListFault {}

/// The prefix an org's objects live under, `orgs/<org>/`, or nothing for a
/// session with no tenant (`Store::put_blob`).
fn org_root(owner: Option<&str>) -> anyhow::Result<String> {
    let Some(org) = owner else {
        return Ok(String::new());
    };
    anyhow::ensure!(
        !org.is_empty()
            && org.len() <= 128
            && org
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        "not an org id: {org:?}"
    );
    Ok(format!("orgs/{org}/"))
}

pub(crate) fn is_not_found(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<object_store::Error>(),
        Some(object_store::Error::NotFound { .. })
    )
}

/// A segment's file name, without its suffix: `<from>-<to>`, then
/// `@<inc>` for a segment of an incarnation.
fn seg_name(seg: SegRef) -> String {
    if seg.branch == 0 {
        format!("{:010}-{:010}", seg.from, seg.to)
    } else {
        format!("{:010}-{:010}@{}", seg.from, seg.to, seg.branch)
    }
}

/// `0000000001-0000000022.json` (or `...@2.json`) as a segment.
pub(crate) fn parse_segment(name: &str) -> Option<SegRef> {
    let (from, rest) = name.strip_suffix(".json")?.split_once('-')?;
    let (to, branch) = match rest.split_once('@') {
        Some((to, branch)) => (to, branch.parse().ok()?),
        None => (rest, 0),
    };
    Some(SegRef::legacy(from.parse().ok()?, to.parse().ok()?, branch))
}

/// A chain of `stored` segments covering `from..=to`, standing in for
/// `chain` (a session's own list, which named a segment that is gone): at
/// each step the segment that starts at or before the next needed sequence
/// and reaches furthest, among those of the incarnation `chain` reads that
/// sequence from. Another incarnation's segment over the same sequences
/// may hold events a rebuild lost.
fn cover(mut stored: Vec<SegRef>, chain: &[SegRef], from: i32, to: i32) -> Vec<SegRef> {
    stored.sort_by_key(|s| s.from);
    let (mut out, mut next) = (Vec::new(), from);
    while next <= to {
        let branch = chain
            .iter()
            .find(|s| s.from <= next && s.to >= next)
            .map(|s| s.branch);
        let Some(best) = stored
            .iter()
            .filter(|s| {
                s.from <= next && s.to >= next && branch.is_none_or(|branch| s.branch == branch)
            })
            .max_by_key(|s| s.to)
        else {
            break;
        };
        out.push(*best);
        next = best.to + 1;
    }
    out
}

/// What an object write was for, by where it goes: the request counts
/// `agentd_store_puts_total` reports, for knowing what a run costs.
pub const PUT_KINDS: [&str; 10] = [
    "log",
    "snapshot",
    "segment",
    "prompt",
    "feed",
    "blob",
    "retired",
    "incarnation",
    "file_list",
    "other",
];

/// Object writes this process made, by [`PUT_KINDS`], retries included
/// (each is a billed request).
static PUTS: [std::sync::atomic::AtomicU64; PUT_KINDS.len()] =
    [const { std::sync::atomic::AtomicU64::new(0) }; PUT_KINDS.len()];

/// The kind of an object write to `key`, an index into [`PUT_KINDS`].
fn put_kind(key: &Path) -> usize {
    let parts: Vec<String> = key.parts().map(|p| p.as_ref().to_owned()).collect();
    // The store's prefix comes first; the first known root names the kind.
    for (i, part) in parts.iter().enumerate() {
        let kind = match part.as_str() {
            "shards" => match parts.get(i + 2).map(String::as_str) {
                Some("log") => "log",
                Some("snapshots") | Some("packrefs") => "snapshot",
                Some("incarnations") => "incarnation",
                _ => continue,
            },
            "sessions" => match parts.get(i + 2).map(String::as_str) {
                Some("prompt" | "prompt-packs" | "prompt-sorted") => "prompt",
                _ => "segment",
            },
            "packs" => "segment",
            "feed" => "feed",
            "blobs" => "blob",
            "fs" => "file_list",
            "retired" => "retired",
            _ => continue,
        };
        return PUT_KINDS
            .iter()
            .position(|k| *k == kind)
            .unwrap_or(PUT_KINDS.len() - 1);
    }
    PUT_KINDS.len() - 1
}

/// Count one object write to `key`.
pub(crate) fn count_put(key: &Path) {
    PUTS[put_kind(key)].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Object writes so far, by kind.
pub fn puts() -> Vec<(&'static str, u64)> {
    PUT_KINDS
        .iter()
        .zip(&PUTS)
        .map(|(kind, n)| (*kind, n.load(std::sync::atomic::Ordering::Relaxed)))
        .collect()
}

/// Health of this process's object store, from its own calls.
///
/// Decision: an outage is store-wide, not one object's: calls keep failing
/// (not with "not found") and none has succeeded since, for a while. A
/// session whose own object is missing or unreadable while other calls
/// succeed is that session's problem and must not pass for an outage, or a
/// turn that can never load would be retried forever instead of sealed
/// (`Engine::activate`, `SessionHosting::event_store_down`).
static STORE_OK_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
static STORE_ERR_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
static STORE_ERR_STREAK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Consecutive failed calls, with none succeeding since, that mark an outage.
const OUTAGE_STREAK: u32 = 8;
/// An outage is over once no call has failed for this long.
const OUTAGE_QUIET_MS: i64 = 30_000;

fn store_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn store_succeeded() {
    use std::sync::atomic::Ordering::Relaxed;
    STORE_OK_MS.store(store_now_ms(), Relaxed);
    STORE_ERR_STREAK.store(0, Relaxed);
}

fn store_failed() {
    use std::sync::atomic::Ordering::Relaxed;
    STORE_ERR_MS.store(store_now_ms(), Relaxed);
    STORE_ERR_STREAK.fetch_add(1, Relaxed);
}

/// Whether this process's object store looks down as a whole (above).
pub fn outage() -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let (ok, err) = (STORE_OK_MS.load(Relaxed), STORE_ERR_MS.load(Relaxed));
    STORE_ERR_STREAK.load(Relaxed) >= OUTAGE_STREAK
        && err >= ok
        && store_now_ms() - err < OUTAGE_QUIET_MS
}

/// Retry transient store failures a few times; a missing object is final.
mod retry;
pub(crate) use retry::retry;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_file_export_uploads_in_parts_with_the_same_bytes() {
        use std::io::{Seek, Write};

        let store = Store::open("memory://").unwrap();
        let expected: Vec<u8> = (0..(8 << 20) + 7).map(|n| (n % 251) as u8).collect();
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&expected).unwrap();
        file.rewind().unwrap();
        store
            .put_object_file("exports/example", tokio::fs::File::from_std(file))
            .await
            .unwrap();
        assert_eq!(store.get_object("exports/example").await.unwrap(), expected);
    }

    #[tokio::test]
    async fn object_store_retries_throttling_service_errors_and_lost_put_replies() {
        let inner = Arc::new(object_store::memory::InMemory::new());
        let faulty = crate::storage::store_throttle::Slow::new(inner, Duration::ZERO)
            .with_faults(
                "put:blobs/:503:1,put:blobs/:429:1,put:blobs/:lost_ack:1,get:blobs/:503:1,get:blobs/:429:1",
            )
            .unwrap();
        let store = Store {
            inner: Arc::new(faulty),
            prefix: Path::from(""),
            cache: None,
            sorted_listing: true,
            archive_encoding: Default::default(),
            native_custody: false,
            #[cfg(unix)]
            native_profile: None,
            local_archives: None,
        };
        let bytes = b"retry-safe blob";
        let name = store.put_blob(None, bytes.to_vec()).await.unwrap();
        assert_eq!(store.get_blob(None, &name).await.unwrap().as_ref(), bytes);
    }

    #[tokio::test]
    async fn a_blob_with_bytes_other_than_its_name_is_rejected() {
        let store = Store::open("memory://").unwrap();
        let name = store.put_blob(None, b"original".to_vec()).await.unwrap();
        store
            .inner
            .put(
                &store.blob_key(None, &name).unwrap(),
                PutPayload::from("corrupt"),
            )
            .await
            .unwrap();
        assert!(store.get_blob(None, &name).await.is_err());
    }

    #[tokio::test]
    async fn blobs_are_kept_per_org_and_old_shared_ones_still_read() {
        let store = Store::open("memory://").unwrap();
        let name = store
            .put_blob(Some("org_a"), b"a's notes".to_vec())
            .await
            .unwrap();
        let listed = |prefix: &'static str| {
            let store = store.clone();
            async move {
                use futures::TryStreamExt;
                let path = Path::from(prefix);
                store
                    .inner
                    .list(Some(&path))
                    .map_ok(|m| m.location.to_string())
                    .try_collect::<Vec<_>>()
                    .await
                    .unwrap()
            }
        };
        assert_eq!(
            listed("orgs/org_a/blobs").await,
            vec![format!("orgs/org_a/blobs/{name}")]
        );
        assert!(
            listed("blobs").await.is_empty(),
            "nothing lands in the shared prefix"
        );
        assert_eq!(
            store.get_blob(Some("org_a"), &name).await.unwrap().as_ref(),
            b"a's notes"
        );
        assert!(
            store.get_blob(Some("org_b"), &name).await.is_err(),
            "another org cannot read it by name"
        );

        // Written before blobs were kept per org: still readable by its org.
        let old = store.put_blob(None, b"older".to_vec()).await.unwrap();
        assert_eq!(
            store.get_blob(Some("org_a"), &old).await.unwrap().as_ref(),
            b"older"
        );

        // A list goes under the org too, and reads back whole.
        let mut entries = std::collections::BTreeMap::new();
        entries.insert(
            "/a.md".to_string(),
            serde_json::from_value::<crate::files::Entry>(serde_json::json!({
                "content": {"kind": "inline", "data": "alpha"}, "size": 5
            }))
            .unwrap(),
        );
        let session = SessionId::new();
        let stored = crate::files::StoredList {
            entries,
            ops: [("op1".to_string(), serde_json::json!({"version": 7}))].into(),
        };
        let list = store
            .put_file_list(Some("org_a"), session, 7, &stored)
            .await
            .unwrap();
        assert!(
            list.key
                .starts_with(&format!("orgs/org_a/fs/lists/{session}/"))
        );
        assert_eq!((list.version, list.count), (7, 1));
        assert_eq!(list.last_op.as_deref(), Some("op1"));
        assert_eq!(store.get_file_list(&list).await.unwrap(), stored);
        let forged = crate::files::ListRef {
            count: 2,
            ..list.clone()
        };
        assert!(store.get_file_list(&forged).await.is_err());
        let other_reply = crate::files::ListRef {
            last_op: Some("op2".into()),
            ..list.clone()
        };
        assert!(store.get_file_list(&other_reply).await.is_err());

        for bad in ["", "../x", "a/b", "org a"] {
            assert!(
                store.put_blob(Some(bad), b"x".to_vec()).await.is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_missing_object_is_not_an_outage_but_calls_failing_together_are() {
        use std::sync::atomic::Ordering::Relaxed;
        STORE_ERR_STREAK.store(0, Relaxed);
        store_succeeded();
        for _ in 0..20 {
            // NotFound counts as an answer: the store is up.
            store_succeeded();
        }
        assert!(!outage());
        for _ in 0..OUTAGE_STREAK - 1 {
            store_failed();
        }
        assert!(!outage(), "a few failures are not an outage yet");
        store_failed();
        assert!(outage());
        store_succeeded();
        assert!(!outage(), "one success ends it");
    }

    #[test]
    fn object_writes_count_by_kind() {
        let kind = |key: &str| PUT_KINDS[put_kind(&Path::from(key))];
        assert_eq!(kind("live/shards/3/log/i2/1-9.json"), "log");
        assert_eq!(kind("shards/3/snapshots/i2-n9-t1-x.snap"), "snapshot");
        assert_eq!(kind("runs/r1/shards/0/incarnations/2"), "incarnation");
        assert_eq!(kind("live/sessions/s1/1-9.messages.json"), "segment");
        assert_eq!(kind("live/sessions/s1/prompt-packs/00ff.pack"), "prompt");
        assert_eq!(kind("live/sessions/s1/prompt-sorted/a-b.pack"), "prompt");
        assert_eq!(kind("live/packs/3/i0/1-17.pack"), "segment");
        assert_eq!(kind("shards/3/packrefs/i0-n9-t1-x.json"), "snapshot");
        assert_eq!(kind("feed/0/1/a.json"), "feed");
        assert_eq!(kind("blobs/abc"), "blob");
        assert_eq!(kind("live/orgs/org_a/blobs/abc"), "blob");
        assert_eq!(kind("orgs/org_a/fs/lists/s1/1-ab.json"), "file_list");
        assert_eq!(kind("retired/0000000001/s1/1-9.json"), "retired");
        assert_eq!(kind("exports/org.json"), "other");
    }

    fn seg(from: i32, to: i32) -> SegRef {
        SegRef::legacy(from, to, 0)
    }

    #[test]
    fn a_pruned_range_is_read_from_the_segments_that_cover_it() {
        assert_eq!(
            parse_segment("0000000001-0000000022.json"),
            Some(seg(1, 22))
        );
        assert_eq!(parse_segment("current.json"), None);
        assert_eq!(parse_segment("0000000001-0000000022.messages.json"), None);
        // A compacted 1..=30 and an overlapping re-flush of 25..=40.
        let stored = vec![seg(25, 40), seg(1, 30), seg(31, 35)];
        assert_eq!(
            cover(stored.clone(), &[], 1, 40),
            vec![seg(1, 30), seg(25, 40)]
        );
        assert_eq!(cover(stored.clone(), &[], 32, 33), vec![seg(25, 40)]);
        // A gap leaves the chain short; the length check reports it.
        assert_eq!(cover(vec![seg(1, 10)], &[], 1, 20), vec![seg(1, 10)]);
    }

    #[test]
    fn a_rebuilt_shards_segments_never_stand_in_for_an_earlier_incarnations() {
        let old = |from, to| SegRef::legacy(from, to, 1);
        let new = |from, to| SegRef::legacy(from, to, 2);
        assert_eq!(
            parse_segment("0000000001-0000000022@2.json"),
            Some(new(1, 22))
        );
        assert_eq!(parse_segment("0000000001-0000000022@2.messages.json"), None);
        // The session reads 1..=80 from incarnation 1 and 81.. from 2; the
        // lost incarnation 1 also wrote 81..=200, which must not be read.
        let chain = vec![old(1, 80), new(81, 120)];
        let stored = vec![old(1, 40), old(41, 80), old(81, 200), new(81, 120)];
        assert_eq!(
            cover(stored, &chain, 1, 120),
            vec![old(1, 40), old(41, 80), new(81, 120)]
        );
    }
}

pub(crate) mod feed_replay;

#[cfg(test)]
mod fault_uploads;

#[cfg(test)]
mod segment_wire_compatibility {
    use super::*;
    #[derive(Serialize)]
    struct PriorLayout {
        from: i32,
        to: i32,
        #[serde(default, skip_serializing_if = "is_zero")]
        branch: u64,
        #[serde(rename = "p", default, skip_serializing_if = "Option::is_none")]
        pack: Option<crate::packs::PackId>,
        #[serde(rename = "e", default, skip_serializing_if = "is_empty_range")]
        events: (u32, u32),
        #[serde(rename = "c", default, skip_serializing_if = "is_empty_range")]
        context: (u32, u32),
        #[serde(rename = "v", default, skip_serializing_if = "is_zero_u8")]
        pack_format: u8,
        #[serde(rename = "eh", default, skip_serializing_if = "Option::is_none")]
        events_sha256: Option<RangeDigest>,
        #[serde(rename = "ch", default, skip_serializing_if = "Option::is_none")]
        context_sha256: Option<RangeDigest>,
    }
    #[test]
    fn capture_hook_preserves_every_optional_field_combination_byte_for_byte() {
        for mask in 0..128 {
            let enabled = |bit| mask & (1 << bit) != 0;
            let seg = SegRef {
                from: 1,
                to: 5,
                branch: if enabled(0) { 7 } else { 0 },
                pack: enabled(1).then_some(crate::packs::PackId {
                    shard: 1,
                    inc: 2,
                    writer: 3,
                    stamp: 4,
                }),
                events: if enabled(2) { (12, 30) } else { (0, 0) },
                context: if enabled(3) { (42, 20) } else { (0, 0) },
                pack_format: if enabled(4) { 2 } else { 0 },
                events_sha256: enabled(5).then_some(RangeDigest::of(b"synthetic events")),
                context_sha256: enabled(6).then_some(RangeDigest::of(b"synthetic context")),
            };
            let prior = PriorLayout {
                from: seg.from,
                to: seg.to,
                branch: seg.branch,
                pack: seg.pack,
                events: seg.events,
                context: seg.context,
                pack_format: seg.pack_format,
                events_sha256: seg.events_sha256,
                context_sha256: seg.context_sha256,
            };
            let bytes = serde_json::to_vec(&seg).unwrap();
            assert_eq!(bytes, serde_json::to_vec(&prior).unwrap());
            assert_eq!(seg, serde_json::from_slice::<SegRef>(&bytes).unwrap());
        }
    }
}
