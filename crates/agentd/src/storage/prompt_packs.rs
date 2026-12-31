//! Prompt parts stored many to an object (`prompt_parts.rs`,
//! knowledge/execution/llm-request-store.md).
//!
//! Decisions (2026-12-22, the owner asked for fewer small objects; a median
//! part is 1.7 KB, and one production session held 160,000 of them):
//! - A model call's new parts are one object, `sessions/{session}/prompt-packs/
//!   {id}.pack`, and the event that names a part says where it is
//!   (`LlmRequestPart::at`), so a read needs no index and no listing.
//!   The id is taken from the content: writing a call again is harmless.
//! - Parts written before that are one object each and their events name only
//!   digests. Events never change, so [`repack`](crate::repack) joins those
//!   parts in digest order into `sessions/{session}/prompt-sorted/
//!   {first}-{last}.pack`: the names alone say which pack can hold a digest,
//!   and its index says where.
//! - Both kinds are the same file: the parts' bytes, then an index (digest,
//!   offset, length), then its entry count and [`MAGIC`]. One read of the
//!   tail finds the index, so a pack can always be read without its event.
//! - Every part is checked against its digest when read.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashMap;

use bytes::Bytes;
use everruns_contracts::typed_id::SessionId;
use everruns_core::events::RequestPartBytes;
use futures::{StreamExt, TryStreamExt};
use object_store::ObjectStoreExt;
use sha2::Digest as _;

use crate::store::Store;

/// A part's SHA-256.
pub type Digest = [u8; 32];

const MAGIC: &[u8; 4] = b"EPP1";
/// One index entry: digest, offset, length.
const ENTRY: usize = 32 + 4 + 4;
/// The count and [`MAGIC`] at the end.
const TAIL: usize = 4 + 4;
/// The most parts one sorted pack holds, which keeps its index readable in
/// one range of [`INDEX_READ`].
pub const MAX_PARTS: usize = 6_000;
const INDEX_READ: u64 = (MAX_PARTS * ENTRY + TAIL) as u64;
/// Parts this close in a pack are read in one request.
const JOIN_GAP: u32 = 64 << 10;
/// Requests one read runs at once.
const CONCURRENCY: usize = 16;

/// Where a part is: its pack's id, and its bytes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub pack: u64,
    pub offset: u32,
    pub len: u32,
}

impl Place {
    /// The event's form (`LlmRequestPart::at`); the length is the part's.
    pub fn at(&self) -> String {
        format!("{:016x}.{}", self.pack, self.offset)
    }

    /// `<pack>.<offset>.<bytes>`, the place in a part's locator.
    fn parse(text: &str) -> Option<Self> {
        let mut fields = text.split('.');
        let pack = fields.next().filter(|p| p.len() == 16)?;
        let place = Self {
            pack: u64::from_str_radix(pack, 16).ok()?,
            offset: fields.next()?.parse().ok()?,
            len: fields.next()?.parse().ok()?,
        };
        (fields.next().is_none() && place.offset.checked_add(place.len).is_some()).then_some(place)
    }
}

/// A part a reader asks for: `<digest>` or `<digest>@<place>`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Locator {
    pub digest: Digest,
    pub place: Option<Place>,
}

impl Locator {
    pub fn parse(text: &str) -> Option<Self> {
        let (digest, place) = match text.split_once('@') {
            Some((digest, place)) => (digest, Some(place)),
            None => (text, None),
        };
        Some(Self {
            digest: parse_digest(digest)?,
            // An unreadable place is a part looked up by digest.
            place: place.and_then(Place::parse),
        })
    }
}

pub fn parse_digest(text: &str) -> Option<Digest> {
    let mut digest = Digest::default();
    hex::decode_to_slice(text, &mut digest).ok()?;
    Some(digest)
}

pub fn digest_of(bytes: &[u8]) -> Digest {
    sha2::Sha256::digest(bytes).into()
}

/// One index entry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Entry {
    pub digest: Digest,
    pub offset: u32,
    pub len: u32,
}

/// A pack being built.
#[derive(Default)]
pub struct Builder {
    body: Vec<u8>,
    entries: Vec<Entry>,
}

impl Builder {
    pub fn add(&mut self, digest: Digest, bytes: &[u8]) -> anyhow::Result<()> {
        let entry = Entry {
            digest,
            offset: u32::try_from(self.body.len())?,
            len: u32::try_from(bytes.len())?,
        };
        self.body.extend_from_slice(bytes);
        self.entries.push(entry);
        Ok(())
    }

    /// The object's bytes and what it holds.
    pub fn finish(self) -> anyhow::Result<(Vec<u8>, Vec<Entry>)> {
        let Self { mut body, entries } = self;
        for entry in &entries {
            body.extend_from_slice(&entry.digest);
            body.extend_from_slice(&entry.offset.to_le_bytes());
            body.extend_from_slice(&entry.len.to_le_bytes());
        }
        body.extend_from_slice(&u32::try_from(entries.len())?.to_le_bytes());
        body.extend_from_slice(MAGIC);
        // Offsets are 32-bit, the index included.
        u32::try_from(body.len())?;
        Ok((body, entries))
    }
}

/// The index at the end of `tail`, the last bytes of a pack.
pub fn index(tail: &[u8]) -> anyhow::Result<Vec<Entry>> {
    let word = |bytes: &[u8]| -> anyhow::Result<u32> { Ok(u32::from_le_bytes(bytes.try_into()?)) };
    let rest = tail
        .strip_suffix(MAGIC)
        .ok_or_else(|| anyhow::anyhow!("not a prompt pack"))?;
    let (rest, count) = rest
        .split_last_chunk::<4>()
        .ok_or_else(|| anyhow::anyhow!("prompt pack is cut short"))?;
    let size = usize::try_from(u32::from_le_bytes(*count))?
        .checked_mul(ENTRY)
        .filter(|size| *size <= rest.len())
        .ok_or_else(|| anyhow::anyhow!("prompt pack index does not fit"))?;
    rest[rest.len() - size..]
        .as_chunks::<ENTRY>()
        .0
        .iter()
        .map(|entry| {
            Ok(Entry {
                digest: entry[..32].try_into()?,
                offset: word(&entry[32..36])?,
                len: word(&entry[36..])?,
            })
        })
        .collect()
}

/// A pack of parts in digest order, by its name.
#[derive(Debug, Clone)]
pub struct Sorted {
    pub key: object_store::path::Path,
    pub size: u64,
    first: Digest,
    last: Digest,
}

impl Sorted {
    fn of(meta: object_store::ObjectMeta) -> Option<Self> {
        let (first, last) = meta
            .location
            .filename()?
            .strip_suffix(".pack")?
            .split_once('-')?;
        Some(Self {
            first: parse_digest(first)?,
            last: parse_digest(last)?,
            size: meta.size,
            key: meta.location,
        })
    }
}

/// Ranges of one object holding `entries`, near ones joined, each with the
/// entries inside it.
fn runs(mut entries: Vec<Entry>) -> Vec<(u32, u32, Vec<Entry>)> {
    entries.sort_unstable_by_key(|e| e.offset);
    let mut out: Vec<(u32, u32, Vec<Entry>)> = Vec::new();
    for entry in entries {
        let end = entry.offset.saturating_add(entry.len);
        match out.last_mut() {
            Some((_, to, held)) if entry.offset <= to.saturating_add(JOIN_GAP) => {
                *to = end.max(*to);
                held.push(entry);
            }
            _ => out.push((entry.offset, end, vec![entry])),
        }
    }
    out
}

impl Store {
    /// Store `parts` of `session`'s prompts as one object; where each is.
    pub async fn put_prompt_pack(
        &self,
        session: SessionId,
        parts: &[RequestPartBytes],
    ) -> anyhow::Result<HashMap<Digest, Place>> {
        let mut pack = Builder::default();
        for part in parts {
            let digest = parse_digest(&part.digest)
                .ok_or_else(|| anyhow::anyhow!("not a prompt part digest: {}", part.digest))?;
            pack.add(digest, &part.bytes)?;
        }
        let (bytes, entries) = pack.finish()?;
        let [a, b, c, d, e, f, g, h, ..] = digest_of(&bytes);
        let id = u64::from_be_bytes([a, b, c, d, e, f, g, h]);
        self.put(self.prompt_pack_key(session, id), bytes).await?;
        Ok(entries
            .into_iter()
            .map(|e| {
                let place = Place {
                    pack: id,
                    offset: e.offset,
                    len: e.len,
                };
                (e.digest, place)
            })
            .collect())
    }

    fn prompt_pack_key(&self, session: SessionId, id: u64) -> object_store::path::Path {
        self.key(&format!("sessions/{session}/prompt-packs/{id:016x}.pack"))
    }

    /// Store a pack of parts in digest order (`repack.rs`).
    pub async fn put_sorted_prompts(
        &self,
        session: SessionId,
        pack: Builder,
    ) -> anyhow::Result<Option<Sorted>> {
        let (bytes, entries) = pack.finish()?;
        let (Some(first), Some(last)) = (entries.first(), entries.last()) else {
            return Ok(None);
        };
        anyhow::ensure!(
            entries.is_sorted_by(|a, b| a.digest < b.digest),
            "prompt pack is not in digest order"
        );
        let key = self.key(&format!(
            "sessions/{session}/prompt-sorted/{}-{}.pack",
            hex::encode(first.digest),
            hex::encode(last.digest)
        ));
        let sorted = Sorted {
            first: first.digest,
            last: last.digest,
            size: bytes.len() as u64,
            key: key.clone(),
        };
        self.put(key, bytes).await?;
        Ok(Some(sorted))
    }

    /// `session`'s packs of parts in digest order.
    pub async fn sorted_prompts(&self, session: SessionId) -> anyhow::Result<Vec<Sorted>> {
        let prefix = self.key(&format!("sessions/{session}/prompt-sorted"));
        let listed: Vec<_> = self.inner.list(Some(&prefix)).try_collect().await?;
        Ok(listed.into_iter().filter_map(Sorted::of).collect())
    }

    /// What `pack` holds.
    pub async fn sorted_index(&self, pack: &Sorted) -> anyhow::Result<Vec<Entry>> {
        let len = pack.size.min(INDEX_READ);
        let range = (u32::try_from(pack.size - len)?, u32::try_from(len)?);
        index(&self.get_immutable_range(pack.key.clone(), range).await?)
    }

    /// `entries` of the pack at `key`, each checked against its digest; one
    /// that cannot be read or does not match is left out.
    async fn pack_parts(
        &self,
        key: object_store::path::Path,
        entries: Vec<Entry>,
    ) -> Vec<(Digest, Bytes)> {
        let mut out = Vec::with_capacity(entries.len());
        for (from, to, held) in runs(entries) {
            let bytes = match self
                .get_immutable_range(key.clone(), (from, to - from))
                .await
            {
                Ok(bytes) => bytes,
                Err(error) => {
                    tracing::debug!(%key, error = %error.with_causes(), "prompt pack range not read");
                    continue;
                }
            };
            for entry in held {
                let at = (entry.offset - from) as usize;
                let Some(end) = at.checked_add(entry.len as usize) else {
                    continue;
                };
                if end <= bytes.len() && digest_of(&bytes[at..end]) == entry.digest {
                    out.push((entry.digest, bytes.slice(at..end)));
                } else {
                    tracing::warn!(%key, digest = %hex::encode(entry.digest), "prompt part failed SHA-256 verification");
                }
            }
        }
        out
    }

    /// The stored bytes of `wanted` parts of `session`'s prompts, by digest:
    /// from the packs their events name, then from the sorted packs, then
    /// from an object of their own. A part found nowhere is absent.
    pub async fn prompt_parts(
        &self,
        session: SessionId,
        wanted: &[Locator],
    ) -> HashMap<Digest, Bytes> {
        let mut placed: HashMap<u64, Vec<Entry>> = HashMap::new();
        for part in wanted {
            if let Some(place) = part.place {
                placed.entry(place.pack).or_default().push(Entry {
                    digest: part.digest,
                    offset: place.offset,
                    len: place.len,
                });
            }
        }
        let mut found: HashMap<Digest, Bytes> = futures::stream::iter(placed)
            .map(|(pack, entries)| self.pack_parts(self.prompt_pack_key(session, pack), entries))
            .buffer_unordered(CONCURRENCY)
            .flat_map(futures::stream::iter)
            .collect()
            .await;
        let missing = |found: &HashMap<Digest, Bytes>| -> Vec<Digest> {
            wanted
                .iter()
                .map(|part| part.digest)
                .filter(|digest| !found.contains_key(digest))
                .collect()
        };

        let rest = missing(&found);
        if rest.is_empty() {
            return found;
        }
        let packs = self.sorted_prompts(session).await.unwrap_or_else(|error| {
            tracing::warn!(%session, error = %error.with_causes(), "sorted prompt packs not listed");
            Vec::new()
        });
        let covering = packs.into_iter().filter_map(|pack| {
            let held: Vec<Digest> = rest
                .iter()
                .copied()
                .filter(|d| (pack.first..=pack.last).contains(d))
                .collect();
            (!held.is_empty()).then_some((pack, held))
        });
        let sorted: Vec<_> = futures::stream::iter(covering)
            .map(|(pack, held)| async move {
                let entries = match self.sorted_index(&pack).await {
                    Ok(entries) => entries,
                    Err(error) => {
                        tracing::warn!(key = %pack.key, error = %error.with_causes(), "sorted prompt pack not read");
                        return Vec::new();
                    }
                };
                let entries = entries
                    .into_iter()
                    .filter(|e| held.contains(&e.digest))
                    .collect();
                self.pack_parts(pack.key, entries).await
            })
            .buffer_unordered(CONCURRENCY)
            .flat_map(futures::stream::iter)
            .collect()
            .await;
        found.extend(sorted);

        let single: Vec<_> = futures::stream::iter(missing(&found))
            .map(|digest| async move {
                let bytes = self.get_prompt_part(session, &digest).await.ok()?;
                (digest_of(&bytes) == digest).then_some((digest, bytes))
            })
            .buffer_unordered(CONCURRENCY)
            .filter_map(|part| async move { part })
            .collect()
            .await;
        found.extend(single);
        found
    }

    /// Every object's name under the store's prefix.
    #[cfg(test)]
    pub(crate) async fn names(&self) -> Vec<String> {
        let listed: Vec<_> = self.inner.list(None).try_collect().await.unwrap();
        listed
            .into_iter()
            .map(|meta| meta.location.to_string())
            .collect()
    }

    /// Delete the parts of `session` stored one by one that are in `digests`.
    pub(crate) async fn delete_prompt_parts(
        &self,
        session: SessionId,
        digests: &[Digest],
    ) -> anyhow::Result<()> {
        futures::stream::iter(digests)
            .map(|digest| async move {
                match self
                    .inner
                    .delete(&self.prompt_part_key(session, digest))
                    .await
                {
                    Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
                    Err(error) => Err(error),
                }
            })
            .buffer_unordered(CONCURRENCY)
            .try_collect::<Vec<()>>()
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
