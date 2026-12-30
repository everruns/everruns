//! Bounded, immutable pages of typed pack references, captured during encoding.
//!
//! A prerequisite, not a GC root or a shipping protocol: no normal writer calls
//! this API and the collector does not read this namespace. A caller must still
//! establish durable custody, all-writer coverage and expiration before using
//! these pages to authorize deletion. In particular, legacy multipart text is
//! refused rather than misrepresented as an empty closure.
//!
//! Only typed `PackId`s are covered. Workspace lists, blobs, legacy segments,
//! arbitrary JSON and their policies are NOT implicitly covered. Cross-page
//! duplicates are intentional: memory is one page, not a fleet-sized set.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

use futures::TryStreamExt;
use object_store::path::Path;
use object_store::{ObjectStoreExt, PutMode, PutOptions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::packs::PackId;
use crate::store::Store;

pub(crate) mod capture;
pub mod retained;

/// Capture a typed command before any multipart encoding hides its refs.
pub fn encode_command<W: std::io::Write>(
    command: &crate::state::Command,
    output: W,
    limits: Limits,
) -> anyhow::Result<Prepared> {
    capture::encode(command, output, limits)
}

/// Capture a typed snapshot, refusing any unfinished legacy assembly.
pub fn encode_state<W: std::io::Write>(
    state: &crate::state::ShardState,
    output: W,
    limits: Limits,
) -> anyhow::Result<Prepared> {
    capture::encode(state, output, limits)
}

/// Capture a typed WAL range. This does not reconstruct multipart commands.
pub fn encode_entries<W: std::io::Write>(
    entries: &[crate::types::Entry],
    output: W,
    limits: Limits,
) -> anyhow::Result<Prepared> {
    capture::encode(entries, output, limits)
}

const VERSION: u32 = 1;
const PAGE_REFS: usize = 128;
const PAGE_BYTES: usize = 32 << 10;
const MAX_PAGES: u32 = 32_768;

/// Explicit operation budget, never an excuse to publish a partial closure.
#[derive(Clone, Copy)]
pub struct Limits {
    pub pages: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self { pages: MAX_PAGES }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageRef {
    sha256: [u8; 32],
    bytes: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    version: u32,
    previous: Option<PageRef>,
    #[serde(serialize_with = "page_packs")]
    packs: Vec<PackId>,
}

fn page_packs<S: serde::Serializer>(packs: &[PackId], serializer: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    struct Id<'a>(&'a PackId);
    impl Serialize for Id<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.collect_str(self.0)
        }
    }
    // Manifest pages are metadata, not another source traversal. In particular
    // do not reenter the PackId capture while flushing the current page.
    let mut sequence = serializer.serialize_seq(Some(packs.len()))?;
    for pack in packs {
        sequence.serialize_element(&Id(pack))?;
    }
    sequence.end()
}

/// Binds the pack closure to the exact JSON emitted by the producer.
/// This is not evidence that that JSON was committed, shipped or retained.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    version: u32,
    source_sha256: [u8; 32],
    source_bytes: u64,
    tail: Option<PageRef>,
    pages: u32,
    references: u64,
}

impl Manifest {
    pub(crate) fn source_binding(&self) -> ([u8; 32], u64) {
        (self.source_sha256, self.source_bytes)
    }

    /// References counted once per page; not a globally distinct pack count.
    pub fn references(&self) -> u64 {
        self.references
    }

    pub fn pages(&self) -> u32 {
        self.pages
    }

    pub fn verify_source(&self, bytes: &[u8]) -> anyhow::Result<()> {
        anyhow::ensure!(
            bytes.len() as u64 == self.source_bytes
                && <[u8; 32]>::from(Sha256::digest(bytes)) == self.source_sha256,
            "manifest source differs"
        );
        Ok(())
    }

    /// One page per call. Exhausting a caller's time budget can resume later;
    /// it never converts a large valid closure into an unknown/empty root.
    pub fn cursor(&self, limits: Limits) -> anyhow::Result<Cursor> {
        anyhow::ensure!(
            limits.pages <= MAX_PAGES,
            "manifest budget exceeds hard limit"
        );
        anyhow::ensure!(
            self.version == VERSION
                && self.pages <= limits.pages
                && self.pages as u64 <= self.references
                && self.references <= u64::from(self.pages) * PAGE_REFS as u64
                && (self.pages == 0) == self.tail.is_none(),
            "invalid or over-budget manifest"
        );
        Ok(Cursor {
            next: self.tail.clone(),
            pages: self.pages,
            references: self.references,
        })
    }
}

/// Private unlinked spool; neither the encoded source nor all refs are held.
/// Dropping it abandons the preparation without publishing a root.
pub struct Prepared {
    spool: std::sync::Mutex<File>,
    manifest: Manifest,
}

impl Prepared {
    pub(crate) fn source_binding(&self) -> ([u8; 32], u64) {
        self.manifest.source_binding()
    }

    /// Visit a private preparation without publishing pages. No source bytes or
    /// complete reference vector are buffered. Discard visited refs on error;
    /// this enumeration alone is not custody or authority to collect.
    pub fn visit(self, visit: impl FnMut(PackId) -> anyhow::Result<()>) -> anyhow::Result<()> {
        self.visit_ref(visit)
    }

    /// Retry the same frozen encoding without serializing its state again.
    /// One bounded page at a time; the private cursor cannot race another
    /// archive attempt sharing this witness.
    pub(crate) fn visit_ref(
        &self,
        mut visit: impl FnMut(PackId) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let mut spool = self
            .spool
            .lock()
            .map_err(|_| anyhow::anyhow!("manifest cursor poisoned"))?;
        spool.seek(SeekFrom::Start(0))?;
        let mut previous = None;
        let mut references = 0;
        for _ in 0..self.manifest.pages {
            let mut length = [0; 4];
            spool.read_exact(&mut length)?;
            let length = u32::from_le_bytes(length) as usize;
            anyhow::ensure!(length <= PAGE_BYTES, "manifest spool page too large");
            let mut bytes = vec![0; length];
            spool.read_exact(&mut bytes)?;
            let page: Page = serde_json::from_slice(&bytes)
                .map_err(|_| anyhow::anyhow!("invalid manifest spool schema"))?;
            anyhow::ensure!(
                page.version == VERSION && !page.packs.is_empty() && page.packs.len() <= PAGE_REFS,
                "invalid manifest spool page"
            );
            anyhow::ensure!(page.previous == previous, "manifest spool chain differs");
            previous = Some(page_ref(&bytes)?);
            references += page.packs.len() as u64;
            for pack in page.packs {
                visit(pack)?;
            }
        }
        let mut extra = [0];
        anyhow::ensure!(
            spool.read(&mut extra)? == 0
                && previous == self.manifest.tail
                && references == self.manifest.references,
            "manifest spool length or count differs"
        );
        Ok(())
    }

    /// Publish pages create-only, verifying bytes even after an ambiguous
    /// previous write. A root is returned only after every page is readable.
    /// Interrupted writes may leave unselected pages: no TTL or GC is added.
    pub async fn publish(self, store: &Store) -> anyhow::Result<Manifest> {
        let mut spool = self
            .spool
            .into_inner()
            .map_err(|_| anyhow::anyhow!("manifest cursor poisoned"))?;
        spool.seek(SeekFrom::Start(0))?;
        let mut previous = None;
        for _ in 0..self.manifest.pages {
            let mut length = [0; 4];
            spool.read_exact(&mut length)?;
            let length = u32::from_le_bytes(length) as usize;
            anyhow::ensure!(length <= PAGE_BYTES, "manifest spool page too large");
            let mut bytes = vec![0; length];
            spool.read_exact(&mut bytes)?;
            let page: Page = serde_json::from_slice(&bytes)
                .map_err(|_| anyhow::anyhow!("invalid manifest spool schema"))?;
            anyhow::ensure!(page.previous == previous, "manifest spool chain differs");
            let reference = page_ref(&bytes)?;
            let key = page_key(store, &reference);
            crate::store::count_put(&key);
            match store
                .inner
                .put_opts(
                    &key,
                    bytes.into(),
                    PutOptions {
                        mode: PutMode::Create,
                        ..Default::default()
                    },
                )
                .await
            {
                // Different backends map create-only conflicts differently.
                // Neither status proves a match: sealed readback below does.
                Ok(_)
                | Err(object_store::Error::AlreadyExists { .. })
                | Err(object_store::Error::Precondition { .. }) => {}
                Err(error) => return Err(error.into()),
            }
            read_page(store, &reference).await?;
            previous = Some(reference);
        }
        let mut extra = [0];
        anyhow::ensure!(
            spool.read(&mut extra)? == 0 && previous == self.manifest.tail,
            "manifest spool length differs"
        );
        Ok(self.manifest)
    }
}

pub struct Cursor {
    next: Option<PageRef>,
    pages: u32,
    references: u64,
}

impl Cursor {
    /// No cursor advancement on I/O, checksum, schema or count failure.
    /// A returned page alone is not permission to sweep: visit through EOF.
    pub async fn next(&mut self, store: &Store) -> anyhow::Result<Option<Vec<PackId>>> {
        let Some(reference) = &self.next else {
            anyhow::ensure!(self.pages == 0 && self.references == 0, "short manifest");
            return Ok(None);
        };
        anyhow::ensure!(self.pages > 0, "long manifest");
        let page = read_page(store, reference).await?;
        let remaining = self
            .references
            .checked_sub(page.packs.len() as u64)
            .ok_or_else(|| anyhow::anyhow!("manifest reference count differs"))?;
        let pages = self.pages - 1;
        anyhow::ensure!(
            (pages == 0) == page.previous.is_none()
                && u64::from(pages) <= remaining
                && remaining <= u64::from(pages) * PAGE_REFS as u64,
            "manifest chain count differs"
        );
        self.next = page.previous;
        self.pages = pages;
        self.references = remaining;
        Ok(Some(page.packs))
    }
}

fn page_ref(bytes: &[u8]) -> anyhow::Result<PageRef> {
    anyhow::ensure!(bytes.len() <= PAGE_BYTES, "manifest page too large");
    Ok(PageRef {
        sha256: Sha256::digest(bytes).into(),
        bytes: bytes.len() as u32,
    })
}

fn page_key(store: &Store, reference: &PageRef) -> Path {
    store.key(&format!(
        "replay-manifests/v1/pages/{}",
        hex::encode(reference.sha256)
    ))
}

async fn read_page(store: &Store, reference: &PageRef) -> anyhow::Result<Page> {
    // THREAT[TM-DOS-066]: bound actual streamed bytes, not only backend metadata.
    anyhow::ensure!(
        reference.bytes as usize <= PAGE_BYTES,
        "manifest page too large"
    );
    let result = store.inner.get(&page_key(store, reference)).await?;
    anyhow::ensure!(
        result.meta.size == u64::from(reference.bytes),
        "manifest page size differs"
    );
    let mut stream = result.into_stream();
    let mut bytes = Vec::with_capacity(reference.bytes as usize);
    while let Some(chunk) = stream.try_next().await? {
        anyhow::ensure!(
            bytes.len() + chunk.len() <= reference.bytes as usize,
            "manifest page grew"
        );
        bytes.extend_from_slice(&chunk);
    }
    anyhow::ensure!(
        page_ref(&bytes)? == *reference,
        "manifest page seal differs"
    );
    let page: Page = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid manifest page schema"))?;
    anyhow::ensure!(
        page.version == VERSION
            && !page.packs.is_empty()
            && page.packs.len() <= PAGE_REFS
            && page.packs.windows(2).all(|pair| pair[0] < pair[1]),
        "invalid manifest page"
    );
    Ok(page)
}

#[cfg(test)]
mod tests;
