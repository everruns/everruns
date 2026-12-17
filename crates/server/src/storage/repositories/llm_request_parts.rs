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

/// What one [`Database::move_inline_prompts`] batch did.
#[derive(Debug, Default, Clone)]
pub struct PromptMoveBatch {
    /// The last event looked at: the next batch starts after it. `None`
    /// once no event is left.
    pub cursor: Option<Uuid>,
    /// Events whose prompt moved to the request store.
    pub moved: usize,
    /// Events left inline: they did not parse, or their prompt would not
    /// read back exactly as stored.
    pub kept: usize,
    /// JSON bytes of the moved events before and after.
    pub bytes_before: u64,
    pub bytes_after: u64,
}

/// Session setting that lets the events table take a prompt move (migration
/// `events_prompt_move`).
const PROMPT_MOVE_SETTING: &str = "SELECT set_config('app.prompt_move', 'true', true)";

impl Database {
    /// Move the inline prompts among the next `limit` `llm.generation`
    /// events after `cursor` (by event id) to the session's request store, as new
    /// events are stored (knowledge/execution/llm-request-store.md, "Old
    /// events").
    ///
    /// Decisions (2026-12-15, the owner asked to move them):
    /// - Nothing is lost: an event is rewritten only after its parts are
    ///   stored and only if reading it back from them gives the exact
    ///   messages, tools and provider body it had; otherwise it stays
    ///   inline and counts as kept.
    /// - The events table stays append-only for everything else: the
    ///   rewrite runs under `app.prompt_move`, and its trigger accepts only
    ///   this change to an `llm.generation` row.
    /// - Resumable and safe to run again: a moved event no longer matches.
    pub async fn move_inline_prompts(
        &self,
        cursor: Option<Uuid>,
        limit: i64,
        dry_run: bool,
    ) -> Result<PromptMoveBatch> {
        // One window of `limit` `llm.generation` events after `cursor`, read
        // off idx_events_llm_generation in id order, then filtered. Filtering
        // inside the window (not with LIMIT over the filtered set) keeps the
        // planner off a plan that collects and sorts every `llm.generation`
        // row per batch: it estimated the `data` filters to match one row,
        // and on prod each batch took minutes (2026-12-17). A run now reads
        // each row once, and the cursor moves past rows that do not match.
        let rows: Vec<(Uuid, Uuid, Option<serde_json::Value>)> = sqlx::query_as(
            r#"
            WITH window_ids AS (
                SELECT id FROM events
                WHERE event_type = 'llm.generation'
                  AND id > COALESCE($1, '00000000-0000-0000-0000-000000000000'::uuid)
                ORDER BY id
                LIMIT $2
            )
            SELECT e.id, e.session_id,
                   CASE WHEN (e.data->'request' IS NULL OR e.data->'request' = 'null'::jsonb)
                         AND ((jsonb_typeof(e.data->'messages') = 'array'
                               AND jsonb_array_length(e.data->'messages') > 0)
                              OR e.data ? 'tools' OR e.data ? 'request_body')
                        THEN e.data END
            FROM window_ids w JOIN events e ON e.id = w.id
            ORDER BY e.id
            "#,
        )
        .bind(cursor)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        let mut batch = PromptMoveBatch {
            cursor: rows.last().map(|(id, ..)| *id),
            ..Default::default()
        };
        let rows = rows
            .into_iter()
            .filter_map(|(id, session_id, data)| Some((id, session_id, data?)));
        for (id, session_id, data) in rows {
            let Some((slim, parts)) = slim_with_parts(&data) else {
                batch.kept += 1;
                continue;
            };
            batch.bytes_before += json_size(&data);
            batch.bytes_after += json_size(&slim);
            batch.moved += 1;
            if dry_run {
                continue;
            }
            self.store_llm_request_parts(session_id, parts).await?;
            let mut tx = self.pool.begin().await?;
            sqlx::query(PROMPT_MOVE_SETTING).execute(&mut *tx).await?;
            sqlx::query("UPDATE events SET data = $2 WHERE id = $1")
                .bind(id)
                .bind(&slim)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        Ok(batch)
    }
}

fn json_size(value: &serde_json::Value) -> u64 {
    serde_json::to_vec(value).map_or(0, |bytes| bytes.len() as u64)
}

/// An inline `llm.generation` payload without its prompt, and the parts that
/// hold it; `None` when it does not parse or would not read back exactly.
fn slim_with_parts(data: &serde_json::Value) -> Option<(serde_json::Value, Vec<RequestPartBytes>)> {
    let generation: everruns_core::events::LlmGenerationData =
        serde_json::from_value(data.clone()).ok()?;
    let (request, parts) = generation.split_request()?;
    let mut slim = data.clone();
    slim["request"] = serde_json::to_value(&request).ok()?;
    everruns_core::events::slim_generation_value(&mut slim);
    let stored = everruns_core::events::parse_parts(
        parts.iter().map(|p| (p.digest.clone(), p.bytes.as_slice())),
    );
    let mut back = slim.clone();
    if !everruns_core::events::hydrate_generation_value(&mut back, &stored) {
        return None;
    }
    // A call that offered no tools reads back with an empty list.
    let empty = serde_json::Value::Array(Vec::new());
    let tools = |v: &serde_json::Value| {
        v.get("tools")
            .filter(|t| !t.is_null())
            .unwrap_or(&empty)
            .clone()
    };
    let same = |key: &str| back.get(key) == data.get(key);
    (same("messages") && tools(&back) == tools(data) && same("request_body"))
        .then_some((slim, parts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_core::RuntimeMessage;
    use everruns_core::events::LlmGenerationData;
    use serde_json::json;

    fn inline_generation() -> serde_json::Value {
        let data = LlmGenerationData::success(
            vec![
                RuntimeMessage::system("be brief"),
                RuntimeMessage::user("hi"),
            ],
            vec![],
            Some("done".into()),
            vec![],
            "m".into(),
            Some("openai".into()),
            None,
            Some(10),
            None,
        );
        let mut value = serde_json::to_value(data).unwrap();
        value["request_body"] =
            json!({"model": "m", "messages": [{"role": "user", "content": "hi"}]});
        value
    }

    #[test]
    fn an_old_inline_prompt_moves_and_reads_back_exactly() {
        let data = inline_generation();
        let (slim, parts) = slim_with_parts(&data).expect("moves");
        assert_eq!(slim["messages"], json!([]));
        assert!(slim.get("request_body").is_none());
        assert!(slim["request"].is_object());
        // Everything but the prompt is as it was.
        assert_eq!(slim["output"], data["output"]);
        assert_eq!(slim["metadata"], data["metadata"]);
        let stored = everruns_core::events::parse_parts(
            parts.iter().map(|p| (p.digest.clone(), p.bytes.as_slice())),
        );
        let mut back = slim.clone();
        assert!(everruns_core::events::hydrate_generation_value(
            &mut back, &stored
        ));
        assert_eq!(back["messages"], data["messages"]);
        assert_eq!(back["request_body"], data["request_body"]);
    }

    #[test]
    fn a_prompt_that_would_not_read_back_stays_inline() {
        let mut data = inline_generation();
        // A field the typed event does not know is lost on the way through
        // the store, so the event is kept as it is.
        data["messages"][1]["legacy_field"] = json!("x");
        assert!(slim_with_parts(&data).is_none());
        // Not a generation payload at all.
        assert!(slim_with_parts(&json!({"messages": "nope"})).is_none());
    }
}
