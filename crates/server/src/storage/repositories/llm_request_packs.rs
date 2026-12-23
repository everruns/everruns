// PostgreSQL repository: prompt parts stored many to an object
// (knowledge/execution/llm-request-store.md, "Fewer objects").
//
// Decisions (2026-12-22, the owner asked for fewer small objects; the
// store held 4.2 million, 1.8 KB on average):
// - The new parts of one call are one object,
//   `llm-request-parts/{session}/packs/{id}.ndjson`: one part per line. A
//   part's row says where it is in `blob_key`: `{object}#{offset}+{bytes}`. A
//   key without `#` is a part with an object of its own, as before.
// - A part is compact JSON, so it never holds a line break, and its digest
//   is the SHA-256 of its line: an object can be read without its rows.
// - `repack_llm_request_parts` joins the old objects the same way, in the
//   order they were stored, which is the order calls read them. A row moves
//   to the new object only after that object was read back whole. The old
//   objects stay unless the operator asks to delete them.

use std::collections::HashMap;
use std::ops::Range;

use anyhow::{Context, Result, ensure};
use everruns_core::events::RequestPartBytes;
use futures::{StreamExt, TryStreamExt};
use uuid::Uuid;

use super::Database;
use super::llm_request_parts::BLOB_CONCURRENCY;
use crate::storage::blob_store::{BlobMetadata, SharedBlobStore, content_sha256};

/// Bytes of old parts one object takes.
const PACK_BYTES: usize = 8 << 20;
/// Parts this close in an object are read in one request.
const JOIN_GAP: u64 = 64 << 10;

/// Where a part's bytes are: an object, and the range of it that is the
/// part (none: all of it).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PartPlace {
    pub object: String,
    pub range: Option<Range<u64>>,
}

impl PartPlace {
    pub fn parse(blob_key: &str) -> Self {
        let packed = || {
            let (object, at) = blob_key.rsplit_once('#')?;
            let (offset, bytes) = at.split_once('+')?;
            let offset: u64 = offset.parse().ok()?;
            let end = offset.checked_add(bytes.parse().ok()?)?;
            Some(Self {
                object: object.to_owned(),
                range: Some(offset..end),
            })
        };
        packed().unwrap_or_else(|| Self {
            object: blob_key.to_owned(),
            range: None,
        })
    }
}

fn part_prefix(session_id: Uuid) -> String {
    format!("llm-request-parts/{session_id}/")
}

/// Store `parts` of `session_id`'s prompts as one object; each part's
/// `blob_key`, in order.
pub(super) async fn put_pack(
    store: &SharedBlobStore,
    session_id: Uuid,
    parts: &[RequestPartBytes],
) -> Result<Vec<String>> {
    let (bytes, ranges) = lines(parts);
    let object = pack_key(session_id, &bytes);
    let metadata = BlobMetadata::new(
        "llm_request_parts",
        serde_json::json!({ "session_id": session_id, "parts": parts.len() }),
    );
    store.put(&object, bytes, &metadata).await?;
    Ok(keys(&object, &ranges))
}

fn lines(parts: &[RequestPartBytes]) -> (Vec<u8>, Vec<Range<usize>>) {
    let mut bytes = Vec::with_capacity(parts.iter().map(|p| p.bytes.len() + 1).sum());
    let ranges = parts
        .iter()
        .map(|part| {
            let start = bytes.len();
            bytes.extend_from_slice(&part.bytes);
            bytes.push(b'\n');
            start..start + part.bytes.len()
        })
        .collect();
    (bytes, ranges)
}

/// Named by content: storing the same parts again is the same object.
fn pack_key(session_id: Uuid, bytes: &[u8]) -> String {
    let id = content_sha256(bytes);
    format!("{}packs/{}.ndjson", part_prefix(session_id), &id[..32])
}

fn keys(object: &str, ranges: &[Range<usize>]) -> Vec<String> {
    ranges
        .iter()
        .map(|range| format!("{object}#{}+{}", range.start, range.len()))
        .collect()
}

/// Read `wanted` parts (digest, `blob_key`) of object storage, near ones of
/// one object together. A part whose object is gone is left out.
pub(super) async fn read_parts(
    store: &SharedBlobStore,
    wanted: Vec<(String, String)>,
) -> Result<Vec<(String, String, Vec<u8>)>> {
    type Part = (Range<u64>, String, String);
    let mut packed: HashMap<String, Vec<Part>> = HashMap::new();
    let mut reads: Vec<(String, Option<Range<u64>>, Vec<Part>)> = Vec::new();
    for (digest, key) in wanted {
        match PartPlace::parse(&key) {
            PartPlace {
                object,
                range: Some(range),
            } => packed.entry(object).or_default().push((range, digest, key)),
            PartPlace { object, .. } => reads.push((object, None, vec![(0..0, digest, key)])),
        }
    }
    for (object, mut parts) in packed {
        parts.sort_by_key(|(range, ..)| range.start);
        let mut runs: Vec<(Range<u64>, Vec<Part>)> = Vec::new();
        for part in parts {
            match runs.last_mut() {
                Some((run, held)) if part.0.start <= run.end.saturating_add(JOIN_GAP) => {
                    run.end = run.end.max(part.0.end);
                    held.push(part);
                }
                _ => runs.push((part.0.clone(), vec![part])),
            }
        }
        reads.extend(
            runs.into_iter()
                .map(|(run, held)| (object.clone(), Some(run), held)),
        );
    }
    let read: Vec<Vec<(String, String, Vec<u8>)>> = futures::stream::iter(reads)
        .map(|(object, run, held)| async move {
            let bytes = match &run {
                None => store.get(&object).await?,
                Some(run) => match store.get_stream(&object, Some(run.clone())).await? {
                    None => None,
                    Some(mut body) => {
                        let mut bytes = Vec::new();
                        while let Some(chunk) = body.next().await {
                            bytes.extend_from_slice(&chunk?);
                        }
                        Some(bytes)
                    }
                },
            };
            let (Some(bytes), Some(run)) = (&bytes, &run) else {
                return Ok(match (bytes, held.into_iter().next()) {
                    (Some(bytes), Some((_, digest, key))) => vec![(digest, key, bytes)],
                    _ => Vec::new(),
                });
            };
            held.into_iter()
                .map(|(range, digest, key)| {
                    let from = usize::try_from(range.start - run.start)?;
                    let to = usize::try_from(range.end - run.start)?;
                    let part = bytes
                        .get(from..to)
                        .with_context(|| format!("{object} is shorter than its parts"))?;
                    Ok((digest, key, part.to_vec()))
                })
                .collect::<Result<Vec<_>>>()
        })
        .buffer_unordered(BLOB_CONCURRENCY)
        .try_collect()
        .await?;
    Ok(read.into_iter().flatten().collect())
}

/// What [`Database::repack_llm_request_parts`] did to one session.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PromptRepack {
    /// The session looked at: the next call starts after it. `None` once
    /// no session is left.
    pub cursor: Option<Uuid>,
    /// Parts with an object of their own that joined others.
    pub parts: usize,
    pub bytes: u64,
    /// Objects written for them.
    pub written: usize,
    /// Parts left as they are: their object is gone or is not what its
    /// digest says.
    pub kept: usize,
    /// Old objects deleted.
    pub deleted: usize,
}

impl Database {
    /// Join the prompt parts of the first session after `cursor` that have
    /// an object of their own. With `delete_originals`, delete each of the
    /// session's old objects whose part reads back from its new one.
    /// Resumable and safe to run again, beside a running server.
    pub async fn repack_llm_request_parts(
        &self,
        cursor: Option<Uuid>,
        dry_run: bool,
        delete_originals: bool,
    ) -> Result<PromptRepack> {
        let store = self
            .blob_store()
            .cloned()
            .context("no object storage is configured")?;
        // One session at a time off the primary key, never a scan for all.
        let session: Option<Uuid> = sqlx::query_scalar(
            "SELECT session_id FROM llm_request_parts \
             WHERE session_id > COALESCE($1, '00000000-0000-0000-0000-000000000000'::uuid) \
             ORDER BY session_id LIMIT 1",
        )
        .bind(cursor)
        .fetch_optional(&self.pool)
        .await?;
        let Some(session) = session else {
            return Ok(PromptRepack::default());
        };
        let mut done = PromptRepack {
            cursor: Some(session),
            ..Default::default()
        };
        let mut rows: Vec<(String, String, i32)> = sqlx::query_as(
            "SELECT digest, blob_key, size_bytes FROM llm_request_parts \
             WHERE session_id = $1 AND blob_key IS NOT NULL AND strpos(blob_key, '#') = 0 \
             ORDER BY created_at, digest",
        )
        .bind(session)
        .fetch_all(&self.pool)
        .await?;
        while !rows.is_empty() {
            let mut bytes = 0;
            let count = rows
                .iter()
                .take_while(|(_, _, size)| {
                    bytes += usize::try_from(*size).unwrap_or(0);
                    bytes <= PACK_BYTES
                })
                .count()
                .max(1);
            let rest = rows.split_off(count);
            let group = std::mem::replace(&mut rows, rest);
            if dry_run {
                done.parts += group.len();
                done.bytes += group
                    .iter()
                    .map(|r| u64::try_from(r.2).unwrap_or(0))
                    .sum::<u64>();
                done.written += 1;
            } else {
                self.repack_group(&store, session, group, &mut done).await?;
            }
        }
        if delete_originals && !dry_run {
            done.deleted = self.delete_repacked(&store, session).await?;
        }
        Ok(done)
    }

    async fn repack_group(
        &self,
        store: &SharedBlobStore,
        session: Uuid,
        group: Vec<(String, String, i32)>,
        done: &mut PromptRepack,
    ) -> Result<()> {
        let wanted = group
            .iter()
            .map(|(d, k, _)| (d.clone(), k.clone()))
            .collect();
        let mut found: HashMap<String, Vec<u8>> = read_parts(store, wanted)
            .await?
            .into_iter()
            .map(|(digest, _, bytes)| (digest, bytes))
            .collect();
        let mut old_keys = Vec::with_capacity(group.len());
        let mut parts = Vec::with_capacity(group.len());
        for (digest, key, _) in group {
            match found.remove(&digest) {
                Some(bytes) if content_sha256(&bytes) == digest => {
                    old_keys.push(key);
                    parts.push(RequestPartBytes { digest, bytes });
                }
                _ => {
                    tracing::warn!(session_id = %session, %digest, "prompt part is missing or damaged; left alone");
                    done.kept += 1;
                }
            }
        }
        if parts.is_empty() {
            return Ok(());
        }
        let new_keys = put_pack(store, session, &parts).await?;
        let (bytes, _) = lines(&parts);
        let object = pack_key(session, &bytes);
        ensure!(
            store.get(&object).await?.as_ref() == Some(&bytes),
            "{object} does not hold what was written"
        );
        let digests: Vec<String> = parts.into_iter().map(|p| p.digest).collect();
        sqlx::query(
            "UPDATE llm_request_parts p SET blob_key = t.new \
             FROM UNNEST($2::text[], $3::text[], $4::text[]) AS t(digest, old, new) \
             WHERE p.session_id = $1 AND p.digest = t.digest AND p.blob_key = t.old",
        )
        .bind(session)
        .bind(&digests)
        .bind(&old_keys)
        .bind(&new_keys)
        .execute(&self.pool)
        .await?;
        done.parts += digests.len();
        done.bytes += (bytes.len() - digests.len()) as u64;
        done.written += 1;
        Ok(())
    }

    /// Delete `session`'s objects of one part each whose row names a range
    /// of another object that holds the same part.
    async fn delete_repacked(&self, store: &SharedBlobStore, session: Uuid) -> Result<usize> {
        let prefix = part_prefix(session);
        let old: Vec<String> = store
            .list_with_prefix(&prefix, None)
            .await?
            .into_iter()
            .filter_map(|object| {
                let digest = object.key.strip_prefix(&prefix)?;
                (digest.len() == 64 && !digest.contains('/')).then(|| digest.to_owned())
            })
            .collect();
        let mut deleted = 0;
        for digests in old.chunks(2_000) {
            let moved: Vec<(String, String)> = sqlx::query_as(
                "SELECT digest, blob_key FROM llm_request_parts \
                 WHERE session_id = $1 AND digest = ANY($2) AND strpos(blob_key, '#') > 0",
            )
            .bind(session)
            .bind(digests)
            .fetch_all(&self.pool)
            .await?;
            let gone: Vec<String> = read_parts(store, moved)
                .await?
                .into_iter()
                .filter(|(digest, _, bytes)| content_sha256(bytes) == *digest)
                .map(|(digest, ..)| format!("{prefix}{digest}"))
                .collect();
            deleted += gone.len();
            futures::stream::iter(gone)
                .map(|key| async move { store.delete(&key).await })
                .buffer_unordered(BLOB_CONCURRENCY)
                .try_collect::<Vec<()>>()
                .await?;
        }
        Ok(deleted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::blob_store::ObjectStoreBlobStore;
    use std::sync::Arc;

    fn part(text: &str) -> RequestPartBytes {
        let bytes = serde_json::to_vec(text).unwrap();
        RequestPartBytes {
            digest: content_sha256(&bytes),
            bytes,
        }
    }

    #[test]
    fn a_blob_key_names_an_object_or_a_range_of_one() {
        let whole = PartPlace::parse("llm-request-parts/s/abc");
        assert_eq!(whole.range, None);
        let packed = PartPlace::parse("llm-request-parts/s/packs/a.ndjson#10+5");
        assert_eq!(packed.object, "llm-request-parts/s/packs/a.ndjson");
        assert_eq!(packed.range, Some(10..15));
        // Not a range: the key is an object's name as it is.
        assert_eq!(PartPlace::parse("a#b").object, "a#b");
        assert_eq!(PartPlace::parse("a#1+18446744073709551615").range, None);
    }

    #[tokio::test]
    async fn parts_of_one_call_are_one_object_of_lines() {
        let store: SharedBlobStore = Arc::new(ObjectStoreBlobStore::in_memory());
        let session = Uuid::nil();
        let parts = [
            part("one"),
            part("two\nlines"),
            part(&"x".repeat(200_000)),
            part("last"),
        ];
        let keys = put_pack(&store, session, &parts).await.unwrap();
        let listed = store
            .list_with_prefix("llm-request-parts/", None)
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);

        // Each line is one part, and its hash is the part's digest.
        let whole = store.get(&listed[0].key).await.unwrap().unwrap();
        let digests: Vec<String> = whole
            .split_inclusive(|b| *b == b'\n')
            .map(|line| content_sha256(&line[..line.len() - 1]))
            .collect();
        assert_eq!(digests, parts.each_ref().map(|p| p.digest.clone()));

        // Near and far parts, a part of its own and one that is gone.
        let single = part("single");
        let metadata = BlobMetadata::new("llm_request_part", serde_json::Value::Null);
        store
            .put("own", single.bytes.clone(), &metadata)
            .await
            .unwrap();
        let mut wanted: Vec<_> = [0, 1, 3]
            .map(|n: usize| (parts[n].digest.clone(), keys[n].clone()))
            .into();
        wanted.push((single.digest.clone(), "own".into()));
        wanted.push(("gone".into(), "nowhere".into()));
        wanted.push(("gone too".into(), "nowhere#0+4".into()));
        let read: HashMap<_, _> = read_parts(&store, wanted)
            .await
            .unwrap()
            .into_iter()
            .map(|(digest, _, bytes)| (digest, bytes))
            .collect();
        assert_eq!(read.len(), 4);
        for part in [&parts[0], &parts[1], &parts[3], &single] {
            assert_eq!(read[&part.digest], part.bytes);
        }
    }
}
