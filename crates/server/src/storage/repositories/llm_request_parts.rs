// PostgreSQL repository: the parts of model-call prompts, kept apart from
// their `llm.generation` events (knowledge/execution/llm-request-store.md).
//
// Decisions:
// - One row per distinct part of a session's prompts, keyed by
//   (session, SHA-256 of the part's JSON). A part that repeats in every call
//   of a turn is written once; the next call only adds its new messages.
// - With object storage configured, the bytes go to
//   `llm-request-parts/{session}/{digest}` and the row keeps the key; the
//   object is written before its row, so a row never names a missing object.
//   Without it, the bytes are inline in `body` (PostgreSQL compresses them).
//   The blob GC scans only `workspaces/` and `images/`, so it never sees
//   these objects.
// - Parts never change under their key, so parts read from object storage
//   are cached in process (64 MiB, by size): opening the next call of a
//   turn finds most of its parts already here.
// - Rows are never deleted here; they go with their session's cascade, like
//   the events that name them.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use everruns_core::events::RequestPartBytes;
use futures::{StreamExt, TryStreamExt};
use uuid::Uuid;

use super::Database;
use crate::storage::blob_store::BlobMetadata;

/// Object puts or gets one call runs at once.
const BLOB_CONCURRENCY: usize = 16;

/// Bytes of object-stored parts kept in process.
const CACHE_BYTES: u64 = 64 * 1024 * 1024;

fn cache() -> &'static moka::sync::Cache<String, std::sync::Arc<Vec<u8>>> {
    static CACHE: std::sync::OnceLock<moka::sync::Cache<String, std::sync::Arc<Vec<u8>>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        moka::sync::Cache::builder()
            .max_capacity(CACHE_BYTES)
            .weigher(|key: &String, value: &std::sync::Arc<Vec<u8>>| {
                u32::try_from(key.len() + value.len()).unwrap_or(u32::MAX)
            })
            .build()
    })
}

fn blob_key(session_id: Uuid, digest: &str) -> String {
    format!("llm-request-parts/{session_id}/{digest}")
}

impl Database {
    /// Store the parts of `session_id`'s prompts that are not stored yet.
    pub async fn store_llm_request_parts(
        &self,
        session_id: Uuid,
        parts: Vec<RequestPartBytes>,
    ) -> Result<()> {
        if parts.is_empty() {
            return Ok(());
        }
        let digests: Vec<String> = parts.iter().map(|p| p.digest.clone()).collect();
        let known: HashSet<String> = sqlx::query_scalar(
            "SELECT digest FROM llm_request_parts WHERE session_id = $1 AND digest = ANY($2)",
        )
        .bind(session_id)
        .bind(&digests)
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .collect();
        let new: Vec<RequestPartBytes> = parts
            .into_iter()
            .filter(|p| !known.contains(&p.digest))
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        let digests: Vec<String> = new.iter().map(|p| p.digest.clone()).collect();
        let sizes: Vec<i32> = new
            .iter()
            .map(|p| i32::try_from(p.bytes.len()).unwrap_or(i32::MAX))
            .collect();
        let (bodies, keys): (Vec<Option<Vec<u8>>>, Vec<Option<String>>) = match self.blob_store() {
            Some(store) => {
                let keys: Vec<String> = digests.iter().map(|d| blob_key(session_id, d)).collect();
                futures::stream::iter(new.into_iter().zip(keys.iter().cloned()))
                    .map(|(part, key)| {
                        let store = store.clone();
                        async move {
                            let metadata = BlobMetadata::new(
                                "llm_request_part",
                                serde_json::json!({
                                    "session_id": session_id,
                                    "digest": part.digest,
                                }),
                            );
                            store.put(&key, part.bytes, &metadata).await
                        }
                    })
                    .buffer_unordered(BLOB_CONCURRENCY)
                    .try_collect::<Vec<()>>()
                    .await?;
                (vec![None; keys.len()], keys.into_iter().map(Some).collect())
            }
            None => (
                new.into_iter().map(|p| Some(p.bytes)).collect(),
                vec![None; digests.len()],
            ),
        };
        sqlx::query(
            "INSERT INTO llm_request_parts (session_id, digest, size_bytes, body, blob_key) \
             SELECT $1, d, s, b, k FROM UNNEST($2::text[], $3::int[], $4::bytea[], $5::text[]) \
                 AS t(d, s, b, k) \
             ON CONFLICT (session_id, digest) DO NOTHING",
        )
        .bind(session_id)
        .bind(&digests)
        .bind(&sizes)
        .bind(&bodies)
        .bind(&keys)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The stored bytes of `digests` of `session_id`'s prompts. A digest
    /// that is not stored is absent from the result.
    pub async fn llm_request_parts(
        &self,
        session_id: Uuid,
        digests: &[String],
    ) -> Result<HashMap<String, Vec<u8>>> {
        if digests.is_empty() {
            return Ok(HashMap::new());
        }
        let rows: Vec<(String, Option<Vec<u8>>, Option<String>)> = sqlx::query_as(
            "SELECT digest, body, blob_key FROM llm_request_parts \
             WHERE session_id = $1 AND digest = ANY($2)",
        )
        .bind(session_id)
        .bind(digests)
        .fetch_all(&self.pool)
        .await?;
        let mut out = HashMap::with_capacity(rows.len());
        let mut remote = Vec::new();
        for (digest, body, key) in rows {
            match (body, key) {
                (Some(body), _) => {
                    out.insert(digest, body);
                }
                (None, Some(key)) => match cache().get(&key) {
                    Some(bytes) => {
                        out.insert(digest, bytes.as_ref().clone());
                    }
                    None => remote.push((digest, key)),
                },
                (None, None) => {}
            }
        }
        if remote.is_empty() {
            return Ok(out);
        }
        let Some(store) = self.blob_store() else {
            tracing::warn!(
                session_id = %session_id,
                parts = remote.len(),
                "prompt parts are in object storage but none is configured"
            );
            return Ok(out);
        };
        let fetched: Vec<(String, Option<Vec<u8>>)> = futures::stream::iter(remote)
            .map(|(digest, key)| {
                let store = store.clone();
                async move {
                    let bytes = store.get(&key).await?;
                    if let Some(bytes) = &bytes {
                        cache().insert(key, std::sync::Arc::new(bytes.clone()));
                    }
                    anyhow::Ok((digest, bytes))
                }
            })
            .buffer_unordered(BLOB_CONCURRENCY)
            .try_collect()
            .await?;
        out.extend(fetched.into_iter().filter_map(|(d, b)| b.map(|b| (d, b))));
        Ok(out)
    }
}
