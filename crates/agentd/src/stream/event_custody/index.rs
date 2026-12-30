//! Bounded immutable segment-index pages keep one giant pointer progressing.
//! A root keeps a hash, never every descriptor of a coalesced event range.
use super::{Entry, SegRef, Store, hash, valid_hash};
use object_store::{PutMode, PutOptions};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(super) const SEGMENTS_PER_INDEX: usize = 128;
pub(super) const INDEX_BYTES: usize = 128 << 10;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Link {
    pub(super) digest: String,
    pub(super) from: i32,
    pub(super) to: i32,
}
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Index {
    pub(super) version: u8,
    pub(super) from: i32,
    pub(super) to: i32,
    pub(super) previous: Option<String>,
    pub(super) segments: Vec<SegRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) jumps: Vec<Link>,
}

impl Store {
    pub(crate) async fn put_event_index(
        &self,
        previous: Option<String>,
        segments: Vec<SegRef>,
    ) -> anyhow::Result<String> {
        anyhow::ensure!(
            !segments.is_empty() && segments.len() <= SEGMENTS_PER_INDEX,
            "custody segment index exceeds page bound"
        );
        let (Some(first), Some(last)) = (segments.first(), segments.last()) else {
            anyhow::bail!("custody segment index is empty");
        };
        let (from, to) = (first.from, last.to);
        let mut jumps = Vec::new();
        if let Some(previous) = &previous {
            let ancestor = self.event_index(previous).await?;
            anyhow::ensure!(
                ancestor.to.checked_add(1) == Some(from),
                "custody index predecessor gap"
            );
            jumps.push(Link {
                digest: previous.clone(),
                from: ancestor.from,
                to: ancestor.to,
            });
            // Binary lifting. Each level covers twice as many prior pages;
            // <=31 levels suffice for positive i32 event positions.
            for level in 1..31 {
                let ancestor = self.event_index(&jumps[level - 1].digest).await?;
                let Some(link) = ancestor.jumps.get(level - 1) else {
                    break;
                };
                anyhow::ensure!(
                    link.to < jumps[level - 1].from && valid_hash(&link.digest),
                    "invalid custody jump"
                );
                jumps.push(link.clone());
            }
        }
        let index = Index {
            version: 2,
            from,
            to,
            previous,
            segments,
            jumps,
        };
        let bytes = serde_json::to_vec(&index)?;
        anyhow::ensure!(
            bytes.len() <= INDEX_BYTES,
            "custody index byte bound exceeded"
        );
        let digest = hash(&bytes);
        // Pin each bounded page before publication. A root is sealed only
        // after all its pages and the final checked pack have been stored.
        let packs: BTreeSet<_> = index.segments.iter().filter_map(|seg| seg.pack).collect();
        self.put(
            self.key(&format!("feed-custody/{digest}.json")),
            serde_json::to_vec(&packs)?,
        )
        .await?;
        let key = self.key(&format!("event-custody-index/{digest}.json"));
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
                    self.event_manifest_bytes(key).await? == bytes,
                    "custody index collision"
                );
            }
            Err(error) => return Err(error.into()),
        }
        Ok(digest)
    }

    async fn event_index(&self, digest: &str) -> anyhow::Result<Index> {
        anyhow::ensure!(valid_hash(digest), "invalid custody segment-index hash");
        let permit = crate::storage::read_cpu::permit().await?;
        let bytes = self
            .event_manifest_bytes(self.key(&format!("event-custody-index/{digest}.json")))
            .await?;
        anyhow::ensure!(
            bytes.len() <= INDEX_BYTES,
            "custody index byte bound exceeded"
        );
        let digest = digest.to_owned();
        crate::storage::read_cpu::run(permit, move || {
            anyhow::ensure!(
                hash(&bytes) == digest,
                "custody segment-index SHA-256 mismatch"
            );
            let index: Index = serde_json::from_slice(&bytes)?;
            anyhow::ensure!(
                matches!(index.version, 1 | 2) && index.jumps.len() <= 31,
                "unsupported custody index"
            );
            Ok(index)
        })
        .await
    }

    /// One bounded128-reference window. Hash-bound binary jumps seek in
    /// O(log pages) object reads with <=31 links retained, across independent
    /// HTTP pages/callers. Version1 indexes retain their legacy linear fallback.
    pub(crate) async fn custody_segment_window(
        &self,
        entry: &Entry,
        from: i32,
    ) -> anyhow::Result<Vec<SegRef>> {
        Ok(self.custody_segment_window_counted(entry, from).await?.0)
    }

    async fn custody_segment_window_counted(
        &self,
        entry: &Entry,
        from: i32,
    ) -> anyhow::Result<(Vec<SegRef>, usize)> {
        if !entry.segments.is_empty() {
            return Ok((entry.segments.clone(), 0));
        }
        let mut reads = 0;
        let mut next = entry.segment_index.clone();
        let mut expected_to = entry.to;
        while let Some(digest) = next {
            let index = self.event_index(&digest).await?;
            reads += 1;
            anyhow::ensure!(
                matches!(index.version, 1 | 2)
                    && !index.segments.is_empty()
                    && index.segments.len() <= SEGMENTS_PER_INDEX
                    && index.from >= entry.from
                    && index.to == expected_to
                    && index.from <= index.to,
                "custody segment-index bounds changed"
            );
            let mut expected = index.from;
            for seg in &index.segments {
                anyhow::ensure!(
                    seg.from == expected
                        && seg.to >= seg.from
                        && seg.to <= index.to
                        && seg.branch == entry.branch
                        && seg.pack.is_some()
                        && seg.pack_format == 2,
                    "custody segment-index is not contiguous and checked"
                );
                expected = seg.to.saturating_add(1);
            }
            let last = index
                .segments
                .last()
                .ok_or_else(|| anyhow::anyhow!("custody segment index is empty"))?;
            anyhow::ensure!(last.to == index.to, "custody index tail mismatch");
            if from >= index.from {
                anyhow::ensure!(from <= index.to, "custody index misses requested range");
                return Ok((index.segments, reads));
            }
            if index.version == 2 {
                anyhow::ensure!(
                    index.jumps.len() <= 31
                        && index.previous.as_deref()
                            == index.jumps.first().map(|link| link.digest.as_str()),
                    "custody jump predecessor changed"
                );
                let mut upper = index.from;
                for link in &index.jumps {
                    anyhow::ensure!(
                        valid_hash(&link.digest)
                            && link.from >= entry.from
                            && link.from <= link.to
                            && link.to < upper,
                        "custody jump bounds changed"
                    );
                    upper = link.from;
                }
                let link = index
                    .jumps
                    .iter()
                    .rev()
                    .find(|link| link.to >= from)
                    .ok_or_else(|| anyhow::anyhow!("custody jump misses requested range"))?;
                expected_to = link.to;
                next = Some(link.digest.clone());
            } else {
                expected_to = index.from - 1;
                next = index.previous;
            }
        }
        anyhow::bail!("custody segment-index has a gap")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packs::{PackBuilder, PackId};
    use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
    use everruns_core::events::{Event, EventContext, SessionActivatedData};
    #[tokio::test]
    async fn every_independent_page_seek_is_logarithmic_and_root_bound() {
        let store = Store::open("memory://").unwrap();
        let session = SessionId::new();
        let mut pack = PackBuilder::new(PackId::new(1, 2, 3));
        let mut refs = Vec::new();
        for sequence in 1..=4096 {
            let mut event = Event::new(
                session,
                EventContext::empty(),
                SessionActivatedData {
                    turn_id: TurnId::new(),
                    input_message_id: MessageId::new(),
                },
            );
            event.sequence = Some(sequence);
            refs.push(pack.add(&[event], 9).unwrap());
        }
        store.put_pack(pack).await.unwrap();
        let mut previous = None;
        for chunk in refs.chunks(SEGMENTS_PER_INDEX) {
            previous = Some(
                store
                    .put_event_index(previous, chunk.to_vec())
                    .await
                    .unwrap(),
            );
        }
        let entry = Entry {
            index: 1,
            ordinal: 0,
            org: "org".into(),
            session,
            branch: 9,
            from: 1,
            to: 4096,
            types: vec!["*".into()],
            segments: Vec::new(),
            segment_index: previous.clone(),
            max_public_row_bytes: 1024,
        };
        let mut total = 0;
        for from in (1..=4096).step_by(128) {
            let (window, reads) = store
                .custody_segment_window_counted(&entry, from)
                .await
                .unwrap();
            assert!(window.len() <= 128);
            assert!(window[0].from <= from && window.last().unwrap().to >= from);
            assert!(reads <= 6, "page at{from} required{reads} object reads");
            total += reads;
        }
        assert!(total <= 32 * 6, "no repeated linear walk:{total}");
        store
            .put(
                store.key(&format!("event-custody-index/{}.json", previous.unwrap())),
                b"{}".to_vec(),
            )
            .await
            .unwrap();
        assert!(store.custody_segment_window(&entry, 1).await.is_err());
    }
}
