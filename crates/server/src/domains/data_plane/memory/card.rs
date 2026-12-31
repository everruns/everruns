//! Conditional Memory Card projection for a freshly resolved session mount.
//! Nothing is cached on the controller: the revision reflects the bounded
//! current listing and the actual bytes the portable card would read.
use super::*;
use crate::domains::session_files::memory_mounts::MemoryMount;
use everruns_contracts::runtime::memory::{MemoryCardProjection, MemoryStoreKey};
use everruns_core::builtins::agent_memory::{
    MAX_FILES_SCANNED, MAX_SEARCH_FILE_BYTES, MemoryCardPlan,
};
use everruns_core::session_file::SessionFile;
use futures::TryStreamExt;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

// A pathological tree falls back to the same capped directory walk on this
// side of the RPC, not thousands of remote calls. Directory rows are included
// so orphaned files cannot slip into a projection that ordinary listing hides.
const MAX_TREE_ROWS: i64 = 10_000;
const MAX_FALLBACK_DIRECTORIES: usize = 256;

fn files_from_tree(rows: Vec<(String, bool)>) -> (Vec<String>, bool) {
    let mut children = BTreeMap::<String, Vec<(String, bool)>>::new();
    for (path, directory) in rows {
        if path == "/" {
            continue;
        }
        let (parent, _) = path.rsplit_once('/').unwrap_or(("", ""));
        children
            .entry(if parent.is_empty() {
                "/".into()
            } else {
                parent.into()
            })
            .or_default()
            .push((path, directory));
    }
    let mut pending = vec!["/".to_owned()];
    let mut files = Vec::new();
    while let Some(dir) = pending.pop() {
        if files.len() > MAX_FILES_SCANNED {
            break;
        }
        let Some(mut entries) = children.remove(&dir) else {
            continue;
        };
        entries.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        for (path, directory) in entries {
            if directory {
                pending.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    let more = files.len() > MAX_FILES_SCANNED;
    files.truncate(MAX_FILES_SCANNED);
    (files, more)
}

fn text(bytes: &[u8]) -> Option<&str> {
    (bytes.len() <= MAX_SEARCH_FILE_BYTES && SessionFile::is_text_content(bytes))
        .then(|| std::str::from_utf8(bytes).ok())
        .flatten()
}

fn scope_digest(session: SessionId, mount: &MemoryMount) -> Sha256 {
    let mut digest = Sha256::new();
    digest.update(b"everruns-memory-card-v1");
    digest.update(session.uuid().as_bytes());
    digest.update(mount.org_id.to_be_bytes());
    digest.update(mount.memory_id.as_bytes());
    digest.update(mount.mount_path.as_bytes());
    digest.update([u8::from(mount.readonly)]);
    digest
}

fn hash_field(digest: &mut Sha256, value: &[u8]) {
    digest.update((value.len() as u64).to_be_bytes());
    digest.update(value);
}

// Work against a single current PostgreSQL snapshot. Hashes are computed in
// the database, so a matching revision transfers no file bodies and skips all
// Markdown parsing. No timestamp-only revision or unchecked client cache.
async fn project(
    ctx: &Ctx,
    session: SessionId,
    key: MemoryStoreKey,
    mount: &MemoryMount,
    previous: Option<&str>,
) -> anyhow::Result<MemoryCardProjection> {
    let mut tx = everruns_durable::begin_transaction(ctx.db.pool()).await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;
    let tree: Vec<(String, bool)> = sqlx::query_as(
        "SELECT path, is_directory FROM memory_files WHERE memory_id=$1 ORDER BY path LIMIT $2",
    )
    .bind(mount.memory_id)
    .bind(MAX_TREE_ROWS + 1)
    .fetch_all(&mut *tx)
    .await?;
    let (files, more) = if tree.len() as i64 > MAX_TREE_ROWS {
        capped_walk(&mut tx, mount).await?
    } else {
        files_from_tree(tree)
    };
    let mut digest = scope_digest(session, mount);
    digest.update([u8::from(more)]);
    digest.update((files.len() as u64).to_be_bytes());
    for path in &files {
        hash_field(&mut digest, path.as_bytes());
    }
    let mut plan = MemoryCardPlan::new(key, files, more);
    let paths = plan.paths().to_vec();
    let max_bytes = MAX_SEARCH_FILE_BYTES as i64;
    let hashes: Vec<(String, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT path, CASE WHEN octet_length(COALESCE(content, ''::bytea)) <= $3
         THEN sha256(COALESCE(content, ''::bytea)) ELSE NULL END
         FROM memory_files WHERE memory_id=$1 AND path=ANY($2) AND NOT is_directory
         ORDER BY path COLLATE \"C\"",
    )
    .bind(mount.memory_id)
    .bind(&paths)
    .bind(max_bytes)
    .fetch_all(&mut *tx)
    .await?;
    digest.update((hashes.len() as u64).to_be_bytes());
    for (path, hash) in hashes {
        hash_field(&mut digest, path.as_bytes());
        hash_field(&mut digest, hash.as_deref().unwrap_or_default());
    }
    let revision = hex::encode(digest.finalize());
    if previous == Some(revision.as_str()) {
        everruns_durable::commit_transaction(tx).await?;
        return Ok(MemoryCardProjection {
            revision,
            summary: None,
        });
    }
    {
        let mut rows = sqlx::query_as::<_, (String, Option<Vec<u8>>)>(
            "SELECT path, CASE WHEN octet_length(COALESCE(content, ''::bytea)) <= $3
             THEN COALESCE(content, ''::bytea) ELSE NULL END
             FROM memory_files WHERE memory_id=$1 AND path=ANY($2) AND NOT is_directory
             ORDER BY path COLLATE \"C\"",
        )
        .bind(mount.memory_id)
        .bind(&paths)
        .bind(max_bytes)
        .fetch(&mut *tx);
        while let Some((path, bytes)) = rows.try_next().await? {
            plan.ingest(&path, bytes.as_deref().and_then(text));
        }
    }
    everruns_durable::commit_transaction(tx).await?;
    // An undated hand-written entry gets a fresh timestamp on every parse.
    // Never acknowledge a content-only revision for such a projection.
    let revision = if plan.stable_dates() {
        revision
    } else {
        format!("volatile-{}", uuid::Uuid::new_v4())
    };
    Ok(MemoryCardProjection {
        revision,
        summary: Some(plan.finish(!mount.readonly)),
    })
}

// Preserve the legacy directory walk for very large stores without fetching
// unbounded directory listings or raw file bodies. A pathological directory
// fanout is refused explicitly rather than claiming a complete card.
async fn capped_walk(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    mount: &MemoryMount,
) -> anyhow::Result<(Vec<String>, bool)> {
    let mut pending = vec!["/".to_owned()];
    let mut files = Vec::new();
    let mut visited = 0;
    while let Some(dir) = pending.pop() {
        if files.len() > MAX_FILES_SCANNED {
            break;
        }
        visited += 1;
        anyhow::ensure!(
            visited <= MAX_FALLBACK_DIRECTORIES,
            "Memory Card directory walk exceeds budget"
        );
        let pattern = if dir == "/" {
            "^/[^/]+$".into()
        } else {
            format!("^{}/[^/]+$", regex::escape(&dir))
        };
        let paths: Vec<String> = sqlx::query_scalar(
            "SELECT path FROM memory_files WHERE memory_id=$1 AND path ~ $2 AND NOT is_directory
             ORDER BY path COLLATE \"C\" LIMIT $3",
        )
        .bind(mount.memory_id)
        .bind(&pattern)
        .bind((MAX_FILES_SCANNED + 1) as i64)
        .fetch_all(&mut **tx)
        .await?;
        files.extend(paths);
        if files.len() > MAX_FILES_SCANNED {
            break;
        }
        let dirs: Vec<String> = sqlx::query_scalar(
            "SELECT path FROM memory_files WHERE memory_id=$1 AND path ~ $2 AND is_directory
             ORDER BY path COLLATE \"C\" LIMIT $3",
        )
        .bind(mount.memory_id)
        .bind(&pattern)
        .bind((MAX_FALLBACK_DIRECTORIES + 1) as i64)
        .fetch_all(&mut **tx)
        .await?;
        anyhow::ensure!(
            pending.len() + dirs.len() + visited <= MAX_FALLBACK_DIRECTORIES,
            "Memory Card directory walk exceeds budget"
        );
        pending.extend(dirs);
    }
    files.sort();
    let more = files.len() > MAX_FILES_SCANNED;
    files.truncate(MAX_FILES_SCANNED);
    Ok((files, more))
}

pub(super) async fn answer(
    ctx: &Ctx,
    session: SessionId,
    path: &str,
    params: &Value,
    mounts: &[MemoryMount],
) -> Result<Value, String> {
    let key = path
        .strip_prefix("/memory/")
        .and_then(|name| MemoryStoreKey::parse(name).ok())
        .filter(|key| key.mount_path() == path)
        .ok_or("not a Memory Card store")?;
    let mount = mounts
        .iter()
        .find(|m| m.mount_path == path && m.org_id == ctx.org_id())
        .ok_or("this session has no such Memory store")?;
    let previous = params["revision"].as_str();
    let projection = project(ctx, session, key, mount, previous)
        .await
        .map_err(|e| e.to_string())?;
    // THREAT[TM-TENANT-013]: re-resolve the current binding before returning even an unchanged
    // revision. In particular, a channel's speaker can change mid-request.
    let current = MemoryMountRouter::new(ctx.db.clone())
        .mounts_for(session.uuid())
        .await;
    if !current.iter().any(|m| {
        m.mount_path == mount.mount_path
            && m.org_id == mount.org_id
            && m.memory_id == mount.memory_id
            && m.readonly == mount.readonly
    }) {
        return Err("this session's Memory store changed".into());
    }
    metrics::counter!("everruns_memory_card_projections_total", "outcome" =>
        if projection.summary.is_some() { "changed" } else { "unchanged" })
    .increment(1);
    serde_json::to_value(projection).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_walk_skips_orphans_and_matches_original_directory_cap() {
        let rows = vec![
            ("/top.md".into(), false),
            ("/missing/orphan.md".into(), false),
            ("/a".into(), true),
            ("/a/old.md".into(), false),
            ("/z".into(), true),
        ];
        let (files, more) = files_from_tree(rows.clone());
        assert_eq!(files, ["/a/old.md", "/top.md"]);
        assert!(!more);
        let mut rows = rows;
        for i in 0..MAX_FILES_SCANNED + 1 {
            rows.push((format!("/z/{i:04}.md"), false));
        }
        let (files, more) = files_from_tree(rows);
        assert!(more);
        assert_eq!(files.len(), MAX_FILES_SCANNED);
        assert_eq!(files[0], "/top.md");
        assert!(files.iter().skip(1).all(|path| path.starts_with("/z/")));
    }

    #[test]
    fn projected_text_obeys_portable_encoding_and_byte_budget() {
        assert_eq!(text(b"hello"), Some("hello"));
        assert!(text(b"binary\0").is_none());
        assert!(text(&[0xff]).is_none());
        assert!(text(&vec![b'a'; MAX_SEARCH_FILE_BYTES + 1]).is_none());
    }
}
