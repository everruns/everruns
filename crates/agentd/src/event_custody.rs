//! Immutable event escrow.
//! THREAT[TM-DURABLE-020]: sequence reuse cannot reinterpret acknowledged pointers. Transport Ack is custody, never permission to erase.
//! The manifest binds the original feed position; public session placement,
//! restores and later incarnation numbers cannot reinterpret that position.
use std::collections::BTreeSet;

use everruns_contracts::dataplane::{SessionEventPage, SessionEventRow};
use everruns_contracts::typed_id::SessionId;
use everruns_core::events::Event;
use futures::TryStreamExt;
use object_store::{ObjectStoreExt, PutMode, PutOptions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::deleted_history::{CustodyPage, FeedQuery};
use crate::store::{SegRef, Store};

#[path = "event_custody_write.rs"]
mod write;

pub(crate) const BATCH_RECORDS: usize = 256;
pub(crate) const MAX_MANIFEST_BYTES: usize = 8 << 20;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Seal {
    pub start: (u64, u32),
    pub through: (u64, u32),
    pub manifest_sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Manifest {
    pub version: u8,
    pub source: String,
    pub incarnation: u64,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub index: u64,
    pub ordinal: u32,
    pub org: String,
    pub session: SessionId,
    pub branch: u64,
    pub from: i32,
    pub to: i32,
    pub types: Vec<String>,
    pub segments: Vec<SegRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment_index: Option<String>,
    pub max_public_row_bytes: u64,
}

pub(crate) fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

impl Store {
    /// Create-only, content-addressed publication. Never replace an accepted
    /// position's manifest. Pins are durable before any Raft seal or HTTP send.
    pub(crate) async fn put_event_manifest(&self, manifest: Manifest) -> anyhow::Result<String> {
        let (bytes, digest, pins) = crate::read_cpu::spawn(move || {
            let bytes = serde_json::to_vec(&manifest)?;
            anyhow::ensure!(
                bytes.len() <= MAX_MANIFEST_BYTES,
                "feed manifest exceeds metadata bound"
            );
            let digest = hash(&bytes);
            let packs: BTreeSet<_> = manifest
                .entries
                .iter()
                .flat_map(|entry| entry.segments.iter().filter_map(|seg| seg.pack))
                .collect();
            Ok((bytes, digest, serde_json::to_vec(&packs)?))
        })
        .await?;
        self.put(self.key(&format!("feed-custody/{digest}.json")), pins)
            .await?;
        let key = self.key(&format!("event-custody/{digest}.json"));
        crate::store::count_put(&key);
        match self
            .inner
            .put_opts(
                &key,
                bytes.clone().into(),
                PutOptions::from(PutMode::Create),
            )
            .await
        {
            Ok(_) => (),
            Err(object_store::Error::AlreadyExists { .. }) => {
                anyhow::ensure!(
                    self.event_manifest_bytes(key).await?.as_slice() == bytes.as_slice(),
                    "immutable feed manifest collision"
                );
            }
            Err(error) => return Err(error.into()),
        }
        Ok(digest)
    }

    async fn event_manifest_bytes(&self, key: object_store::path::Path) -> anyhow::Result<Vec<u8>> {
        let mut stream = self.inner.get(&key).await?.into_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.try_next().await? {
            anyhow::ensure!(
                bytes.len().saturating_add(chunk.len()) <= MAX_MANIFEST_BYTES,
                "feed manifest metadata too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    pub(crate) async fn event_manifest(&self, digest: &str) -> anyhow::Result<Manifest> {
        anyhow::ensure!(valid_hash(digest), "invalid feed manifest hash");
        let permit = crate::read_cpu::permit().await?;
        let key = self.key(&format!("event-custody/{digest}.json"));
        let meta = self.inner.head(&key).await?;
        anyhow::ensure!(
            meta.size <= MAX_MANIFEST_BYTES as u64,
            "feed manifest metadata too large"
        );
        let bytes = self.event_manifest_bytes(key).await?;
        let digest = digest.to_owned();
        crate::read_cpu::run(permit, move || {
            anyhow::ensure!(hash(&bytes) == digest, "feed manifest SHA-256 mismatch");
            let manifest: Manifest = serde_json::from_slice(&bytes)?;
            anyhow::ensure!(
                manifest.version == 1 && manifest.entries.len() <= BATCH_RECORDS,
                "unsupported feed manifest"
            );
            Ok(manifest)
        })
        .await
    }
}

pub(crate) fn row(event: Event) -> anyhow::Result<(SessionEventRow, serde_json::Value)> {
    let public = serde_json::to_value(event.clone().into_public())?;
    Ok((
        SessionEventRow {
            id: event.id.to_string(),
            sequence: event
                .sequence
                .ok_or_else(|| anyhow::anyhow!("unsequenced escrow event"))?,
            event_type: event.event_type,
            ts: event.ts,
            context: public["context"].clone(),
            data: public["data"].clone(),
        },
        public,
    ))
}

/// All authority fields are present together. Incomplete context can never
/// fall through to a live session with reused sequence numbers.
impl FeedQuery {
    pub(crate) fn immutable(&self) -> anyhow::Result<bool> {
        let fields = [
            self.feed_source.is_some(),
            self.feed_incarnation.is_some(),
            self.feed_index.is_some(),
            self.feed_ordinal.is_some(),
            self.history_branch.is_some(),
            self.custody_sha256.is_some(),
        ];
        anyhow::ensure!(
            fields.iter().all(|v| *v) || fields.iter().all(|v| !*v),
            "feed escrow context must be complete"
        );
        if let Some(source) = &self.feed_source {
            anyhow::ensure!(
                source.len() <= 64
                    && source
                        .strip_prefix("shard-")
                        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())),
                "invalid feed source"
            );
        }
        if let Some(digest) = &self.custody_sha256 {
            anyhow::ensure!(valid_hash(digest), "invalid feed manifest hash");
        }
        Ok(fields[0])
    }
}

pub(crate) async fn read(
    store: &Store,
    org: &str,
    session: SessionId,
    query: &FeedQuery,
) -> anyhow::Result<Option<CustodyPage>> {
    let permit = crate::read_cpu::operation_permit().await?;
    let (store, org, query) = (store.clone(), org.to_owned(), query.clone());
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        runtime.block_on(read_inner(&store, &org, session, &query))
    })
    .await?
}

async fn read_inner(
    store: &Store,
    org: &str,
    session: SessionId,
    query: &FeedQuery,
) -> anyhow::Result<Option<CustodyPage>> {
    anyhow::ensure!(query.immutable()?, "immutable context required");
    let digest = query
        .custody_sha256
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("immutable manifest context required"))?;
    let manifest = match store.event_manifest(digest).await {
        Ok(manifest) => manifest,
        // An unknown digest has no custody authority. Return a semantic miss
        // over the shard link so the gateway does not retry it as an outage.
        // This applies only to the manifest: missing referenced payloads and
        // every other storage or integrity error must still fail closed.
        Err(error) if crate::store::is_not_found(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    if Some(manifest.source.as_str()) != query.feed_source.as_deref()
        || Some(manifest.incarnation) != query.feed_incarnation
    {
        return Ok(None);
    }
    let Some(entry) = manifest.entries.iter().find(|entry| {
        Some(entry.index) == query.feed_index
            && Some(entry.ordinal) == query.feed_ordinal
            && entry.org == org
            && entry.session == session
            && Some(entry.branch) == query.history_branch
    }) else {
        return Ok(None);
    };
    // Pagination advances only `from`; it cannot widen the original authority.
    anyhow::ensure!(
        query.from >= entry.from && query.to <= entry.to && query.to >= query.from,
        "feed escrow range exceeds the original pointer"
    );
    let requested: Vec<_> = query.types.split(',').filter(|s| !s.is_empty()).collect();
    anyhow::ensure!(
        requested.iter().all(|kind| entry
            .types
            .iter()
            .any(|bound| bound == "*" || bound == kind)),
        "feed escrow types exceed the original pointer"
    );
    let wanted: Vec<_> = if requested.is_empty() {
        entry.types.iter().map(String::as_str).collect()
    } else {
        requested
    };
    let mut result = CustodyPage {
        page: SessionEventPage::default(),
        raw_events: query.raw.then(Vec::new),
        max_row_bytes: Some(entry.max_public_row_bytes),
    };
    let mut bytes = 0usize;
    let mut expected = i64::from(query.from);
    while expected <= i64::from(query.to) {
        let before = expected;
        let window = store.custody_segment_window(entry, expected as i32).await?;
        for seg in window
            .iter()
            .filter(|seg| seg.to >= before as i32 && seg.from <= query.to)
        {
            anyhow::ensure!(
                seg.pack_format == 2 && seg.branch == entry.branch,
                "unchecked escrow segment"
            );
            // Never use Store::load's legacy cover fallback: a missing escrow
            // pack must retry, never resolve through current mutable history.
            let events = store.segment_events(session, *seg).await?;
            for event in events {
                if event
                    .sequence
                    .is_some_and(|sequence| sequence < query.from || sequence > query.to)
                {
                    continue;
                }
                anyhow::ensure!(
                    event.session_id == session && event.sequence.map(i64::from) == Some(expected),
                    "escrow history is not contiguous"
                );
                expected += 1;
                if event.event_type.ends_with(".delta")
                    || (!wanted
                        .iter()
                        .any(|kind| *kind == "*" || *kind == event.event_type))
                {
                    continue;
                }
                let (row, public) = row(event)?;
                let size = serde_json::to_vec(&row)?.len();
                anyhow::ensure!(
                    size as u64 <= entry.max_public_row_bytes,
                    "escrow row exceeds bound"
                );
                let counted = if query.raw {
                    size.max(serde_json::to_vec(&public)?.len())
                } else {
                    size
                };
                if result.page.events.len() >= crate::dp::SESSION_EVENTS_MAX_ROWS
                    || (!result.page.events.is_empty()
                        && bytes.saturating_add(counted) > crate::dp::SESSION_EVENTS_MAX_BYTES)
                {
                    result.page.more = true;
                    return Ok(Some(result));
                }
                bytes = bytes.saturating_add(counted);
                result.page.events.push(row);
                if let Some(raw) = &mut result.raw_events {
                    raw.push(public);
                }
            }
        }
        anyhow::ensure!(expected > before, "escrow index did not advance");
    }
    anyhow::ensure!(
        expected == i64::from(query.to) + 1,
        "escrow history has a gap"
    );
    Ok(Some(result))
}

#[path = "event_custody_restore.rs"]
pub(crate) mod restore;

#[cfg(test)]
#[path = "event_custody_tests.rs"]
mod tests;

#[path = "event_custody_index.rs"]
mod index;
