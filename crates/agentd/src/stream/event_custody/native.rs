//! Bounded typed descriptors for native admission. A hash-named file and an
//! early feed pin alone do not prove the pack/index closure is durable.
use super::{BATCH_RECORDS, MAX_MANIFEST_BYTES, Manifest, hash, valid_hash};
use crate::{packs::PackId, store::SegRef};
use std::collections::BTreeSet;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) enum Proof {
    Index {
        first: i32,
        from: i32,
        to: i32,
        branch: u64,
    },
    Feed {
        shard: u32,
        incarnation: u64,
        first: (u64, u32),
        last: (u64, u32),
    },
}
pub(crate) struct Source {
    pub packs: BTreeSet<PackId>,
    pub data: Data,
}
pub(crate) enum Data {
    Index {
        from: i32,
        to: i32,
        branch: u64,
        previous: Option<String>,
        jumps: Vec<(String, i32, i32)>,
    },
    Feed {
        shard: u32,
        incarnation: u64,
        first: (u64, u32),
        last: (u64, u32),
        indexes: Vec<(String, i32, i32, u64)>,
    },
}

pub(crate) fn descriptor(name: &str, bytes: &[u8]) -> anyhow::Result<Source> {
    let (family, leaf) = name
        .split_once('/')
        .ok_or_else(|| anyhow::anyhow!("invalid native feed key"))?;
    let digest = leaf.strip_suffix(".json").unwrap_or("");
    anyhow::ensure!(
        valid_hash(digest) && bytes.len() <= MAX_MANIFEST_BYTES && hash(bytes) == digest,
        "invalid native feed metadata hash or size"
    );
    let mut packs = BTreeSet::new();
    let data = match family {
        "event-custody-index" => {
            anyhow::ensure!(
                bytes.len() <= super::index::INDEX_BYTES,
                "native index exceeds metadata bound"
            );
            let index: super::index::Index = serde_json::from_slice(bytes)
                .map_err(|_| anyhow::anyhow!("invalid native event index"))?;
            anyhow::ensure!(
                matches!(index.version, 1 | 2) && index.jumps.len() <= 31,
                "unsupported native event index"
            );
            let branch = index
                .segments
                .first()
                .ok_or_else(|| anyhow::anyhow!("empty native index"))?
                .branch;
            segments(
                &index.segments,
                index.from,
                index.to,
                branch,
                super::index::SEGMENTS_PER_INDEX,
                &mut packs,
            )?;
            if let Some(previous) = &index.previous {
                anyhow::ensure!(valid_hash(previous), "invalid native index predecessor");
            }
            if index.version == 2 {
                anyhow::ensure!(
                    index.previous.as_deref()
                        == index.jumps.first().map(|link| link.digest.as_str()),
                    "native index predecessor differs from jump"
                );
            } else {
                anyhow::ensure!(index.jumps.is_empty(), "legacy index has unsupported jumps");
            }
            let mut upper = index.from;
            for link in &index.jumps {
                anyhow::ensure!(
                    valid_hash(&link.digest)
                        && link.from > 0
                        && link.from <= link.to
                        && link.to < upper,
                    "invalid native jump bounds"
                );
                upper = link.from;
            }
            Data::Index {
                from: index.from,
                to: index.to,
                branch,
                previous: index.previous,
                jumps: index
                    .jumps
                    .into_iter()
                    .map(|link| (link.digest, link.from, link.to))
                    .collect(),
            }
        }
        "event-custody" => {
            let manifest: Manifest = serde_json::from_slice(bytes)
                .map_err(|_| anyhow::anyhow!("invalid native feed manifest"))?;
            anyhow::ensure!(
                manifest.version == 1
                    && !manifest.entries.is_empty()
                    && manifest.entries.len() <= BATCH_RECORDS
                    && manifest.incarnation > 0,
                "unsupported native feed manifest"
            );
            let shard: u32 = manifest
                .source
                .strip_prefix("shard-")
                .unwrap_or("")
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid native feed source"))?;
            anyhow::ensure!(
                manifest.source == format!("shard-{shard}"),
                "noncanonical native feed source"
            );
            let mut first = None;
            let mut last = None;
            let mut indexes = Vec::new();
            for entry in manifest.entries {
                let position = (entry.index, entry.ordinal);
                anyhow::ensure!(
                    last.is_none_or(|last| position > last)
                        && entry.from > 0
                        && entry.to >= entry.from,
                    "native feed entries not ordered or bounded"
                );
                first.get_or_insert(position);
                last = Some(position);
                match entry.segment_index {
                    Some(index) => {
                        anyhow::ensure!(
                            valid_hash(&index) && entry.segments.is_empty(),
                            "ambiguous native feed index"
                        );
                        indexes.push((index, entry.from, entry.to, entry.branch));
                    }
                    None => segments(
                        &entry.segments,
                        entry.from,
                        entry.to,
                        entry.branch,
                        65_536,
                        &mut packs,
                    )?,
                }
            }
            Data::Feed {
                shard,
                incarnation: manifest.incarnation,
                first: first.ok_or_else(|| anyhow::anyhow!("empty native feed"))?,
                last: last.ok_or_else(|| anyhow::anyhow!("empty native feed"))?,
                indexes,
            }
        }
        _ => anyhow::bail!("unknown native feed metadata family"),
    };
    anyhow::ensure!(
        packs.len() <= 65_536,
        "native feed pack closure exceeds bound"
    );
    Ok(Source { packs, data })
}
fn segments(
    refs: &[SegRef],
    from: i32,
    to: i32,
    branch: u64,
    limit: usize,
    packs: &mut BTreeSet<PackId>,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        !refs.is_empty() && refs.len() <= limit && from > 0 && to >= from,
        "native event segments exceed bounds"
    );
    let mut next = Some(from);
    for segment in refs {
        anyhow::ensure!(
            next == Some(segment.from)
                && segment.to >= segment.from
                && segment.branch == branch
                && segment.pack_format == 2,
            "native event segments not contiguous and checked"
        );
        packs.insert(
            segment
                .pack
                .ok_or_else(|| anyhow::anyhow!("native feed segment has no pack"))?,
        );
        next = segment.to.checked_add(1);
    }
    anyhow::ensure!(
        refs.last().is_some_and(|segment| segment.to == to),
        "native event segment tail differs"
    );
    Ok(())
}
