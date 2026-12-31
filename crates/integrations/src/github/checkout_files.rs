//! `github_checkout_pull_request` without a managed sandbox: copy the pull
//! request's head into the session's files, where the Bashkit shell and the
//! file tools read it.
//!
//! Decision: Bashkit is a virtual shell with no `git clone`, so the head is
//! fetched host-side as one GitHub tarball and unpacked into
//! `/workspace/<repo>`. The token never reaches the shell. What lands is a
//! snapshot of text files, not a repository: no history, no `.git`, binaries
//! and files over the per-file limit are skipped and reported, and the whole
//! copy is capped so a large repository cannot flood the session's storage.
//! Reviewers get the change itself from `get_github_pull_request_diff`.
//!
//! Decision (Bashkit reviewer backfill, 2026-12-11): the copy streams.
//! Download, unpack and write run at once, joined by bounded channels, and
//! files go to the store in batches ([`SessionFileSystem::write_files`]).
//! Before, a checkout held the whole archive and every unpacked file (64 MiB
//! of text for bashkit) and then wrote them one commit each. Fourteen
//! reviews checking out at once ran the 1 GiB data plane v2 executors out of
//! memory; every turn on them died, the checkouts were quarantined after two
//! deaths and ran one at a time for 15 to 25 minutes. Now one checkout holds
//! a few chunks of archive and at most [`BATCHES_IN_FLIGHT`] batches of
//! [`BATCH_BYTES`], whatever the repository's size.

use std::io::Read;
use std::sync::Arc;

use everruns_contracts::runtime::session_files::SessionFileSystem;
use everruns_contracts::runtime::tool_context::ToolContext;
use everruns_contracts::runtime::tools::ToolExecutionResult;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::github::client::GitHubClient;

/// Compressed archive ceiling; GitHub tarballs of big monorepos exceed this.
const MAX_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
/// Larger files are usually generated reports, fixtures or vendored blobs.
/// 256 KiB proved too small: bashkit's Python binding `lib.rs` and its threat
/// model are over 500 KiB, and those are exactly what a reviewer reads.
pub(super) const DEFAULT_MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_FILES: usize = 10_000;
const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
/// Files one batch hands to the store at most.
const BATCH_FILES: usize = 256;
/// Text one batch holds at most (one file over it is a batch of its own).
const BATCH_BYTES: u64 = 2 * 1024 * 1024;
/// Batches unpacked ahead of the writer.
const BATCHES_IN_FLIGHT: usize = 2;
/// Archive chunks downloaded ahead of the unpacker.
const CHUNKS_IN_FLIGHT: usize = 16;
/// Names listed per skip reason, so the model can fetch one it needs.
const LISTED_SKIPS: usize = 20;

/// What unpacking skipped; the files themselves went out in batches.
#[derive(Debug, Default)]
pub(super) struct Snapshot {
    pub files: usize,
    pub bytes: u64,
    pub too_large: Vec<String>,
    pub too_large_count: usize,
    pub binary_count: usize,
    pub filtered_count: usize,
    /// The file or byte cap was reached; later files are missing.
    pub truncated: bool,
}

fn safe_relative(path: &std::path::Path) -> Option<String> {
    let mut parts = Vec::new();
    // The first component is GitHub's `<owner>-<repo>-<sha>/` wrapper.
    for (index, component) in path.components().enumerate() {
        let std::path::Component::Normal(part) = component else {
            return None;
        };
        if index == 0 {
            continue;
        }
        let part = part.to_str()?;
        if part.is_empty() || part.contains('\\') {
            return None;
        }
        parts.push(part);
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn selected(relative: &str, paths: &[String]) -> bool {
    paths.is_empty()
        || paths.iter().any(|prefix| {
            relative == prefix
                || relative
                    .strip_prefix(prefix.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
}

/// Unpack the text files of a GitHub tarball, within the limits, handing
/// them to `batch` a batch at a time. `batch` answering false (the writer is
/// gone) stops the unpacking.
pub(super) fn extract(
    archive: impl Read,
    paths: &[String],
    max_file_bytes: u64,
    mut batch: impl FnMut(Vec<(String, String)>) -> bool,
) -> Result<Snapshot, String> {
    let mut snapshot = Snapshot::default();
    let mut pending: Vec<(String, String)> = Vec::new();
    let mut pending_bytes = 0u64;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let entries = tar
        .entries()
        .map_err(|e| format!("Invalid repository archive: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("Invalid repository archive: {e}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let Some(relative) = entry.path().ok().and_then(|path| safe_relative(&path)) else {
            continue;
        };
        if !selected(&relative, paths) {
            snapshot.filtered_count += 1;
            continue;
        }
        let size = entry.header().size().unwrap_or(u64::MAX);
        if size > max_file_bytes {
            snapshot.too_large_count += 1;
            if snapshot.too_large.len() < LISTED_SKIPS {
                snapshot.too_large.push(relative);
            }
            continue;
        }
        if snapshot.files >= MAX_FILES || snapshot.bytes + size > MAX_TOTAL_BYTES {
            snapshot.truncated = true;
            break;
        }
        let mut content = Vec::with_capacity(size as usize);
        entry
            .read_to_end(&mut content)
            .map_err(|e| format!("Invalid repository archive: {e}"))?;
        match String::from_utf8(content) {
            Ok(text) if !text.contains('\0') => {
                if !pending.is_empty()
                    && (pending.len() >= BATCH_FILES || pending_bytes + size > BATCH_BYTES)
                    && !batch(std::mem::take(&mut pending))
                {
                    return Ok(snapshot);
                }
                if pending.is_empty() {
                    pending_bytes = 0;
                }
                snapshot.files += 1;
                snapshot.bytes += size;
                pending_bytes += size;
                pending.push((relative, text));
            }
            _ => snapshot.binary_count += 1,
        }
    }
    if !pending.is_empty() {
        batch(pending);
    }
    Ok(snapshot)
}

/// The download's chunks as a blocking reader, for the unpacker on a
/// blocking thread.
struct Chunks {
    rx: mpsc::Receiver<Result<Vec<u8>, String>>,
    chunk: Vec<u8>,
    at: usize,
    /// The download's own error, kept so the model reads GitHub's reason
    /// rather than tar's wrapping of it.
    failed: Arc<std::sync::Mutex<Option<String>>>,
}

impl Read for Chunks {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.chunk.len() {
            match self.rx.blocking_recv() {
                Some(Ok(chunk)) => {
                    self.chunk = chunk;
                    self.at = 0;
                }
                Some(Err(e)) => {
                    if let Ok(mut failed) = self.failed.lock() {
                        failed.get_or_insert_with(|| e.clone());
                    }
                    return Err(std::io::Error::other(e));
                }
                None => return Ok(0),
            }
        }
        let n = buf.len().min(self.chunk.len() - self.at);
        buf[..n].copy_from_slice(&self.chunk[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[derive(Default)]
struct Written {
    files: usize,
    failed_count: usize,
    failed: Vec<String>,
}

/// Write batches under `root` as they arrive. What the checkout covers is
/// replaced first, so files the new head deleted do not linger: the whole
/// checkout, or only the requested `paths`, so a narrow follow-up call adds
/// to an earlier full copy instead of wiping it. That happens before the
/// first batch, or at the end when there was none, never before the
/// download worked.
async fn write(
    store: &Arc<dyn SessionFileSystem>,
    context: &ToolContext,
    root: &str,
    paths: &[String],
    mut batches: mpsc::Receiver<Vec<(String, String)>>,
) -> Written {
    let mut written = Written::default();
    let mut cleared = false;
    let clear = || async {
        // Absent on a first checkout; any real failure shows up on the writes.
        if paths.is_empty() {
            let _ = store.delete_file(context.session_id, root, true).await;
        } else {
            for path in paths {
                let _ = store
                    .delete_file(context.session_id, &format!("{root}/{path}"), true)
                    .await;
            }
        }
    };
    while let Some(batch) = batches.recv().await {
        if !cleared {
            clear().await;
            cleared = true;
        }
        let names: Vec<String> = batch.iter().map(|(relative, _)| relative.clone()).collect();
        let batch = batch
            .into_iter()
            .map(|(relative, content)| (format!("{root}/{relative}"), content))
            .collect();
        let results = store.write_files(context.session_id, batch).await;
        for (relative, result) in names.into_iter().zip(results) {
            match result {
                Ok(()) => written.files += 1,
                Err(e) => {
                    written.failed_count += 1;
                    if written.failed.len() < LISTED_SKIPS {
                        written.failed.push(format!("{relative}: {e}"));
                    }
                }
            }
        }
    }
    if !cleared {
        clear().await;
    }
    written
}

/// One commit's files to copy.
pub(super) struct Copy<'a> {
    pub repo: &'a str,
    pub sha: &'a str,
    pub path: &'a str,
    pub paths: &'a [String],
    pub max_file_bytes: u64,
}

/// What a copy wrote and left out.
pub(super) struct CopyReport {
    pub files: usize,
    pub bytes: u64,
    pub truncated: bool,
    snapshot: Snapshot,
    written: Written,
}

impl CopyReport {
    pub(super) fn skipped(&self) -> Value {
        json!({
            "too_large": self.snapshot.too_large_count,
            "too_large_examples": self.snapshot.too_large,
            "binary": self.snapshot.binary_count,
            "outside_paths": self.snapshot.filtered_count,
            "write_failed": self.written.failed_count,
            "write_failed_examples": self.written.failed,
        })
    }
}

/// Copy the text files of one commit into the session's files.
pub(super) async fn copy_commit(
    client: &GitHubClient,
    store: &Arc<dyn SessionFileSystem>,
    context: &ToolContext,
    request: Copy<'_>,
) -> Result<CopyReport, ToolExecutionResult> {
    let (chunk_tx, chunk_rx) = mpsc::channel(CHUNKS_IN_FLIGHT);
    let (batch_tx, batch_rx) = mpsc::channel(BATCHES_IN_FLIGHT);
    let paths = request.paths.to_vec();
    let max_file_bytes = request.max_file_bytes;
    let download_error: Arc<std::sync::Mutex<Option<String>>> = Arc::default();
    let unpack = {
        let failed = download_error.clone();
        tokio::task::spawn_blocking(move || {
            let reader = Chunks {
                rx: chunk_rx,
                chunk: Vec::new(),
                at: 0,
                failed,
            };
            extract(reader, &paths, max_file_bytes, |batch| {
                batch_tx.blocking_send(batch).is_ok()
            })
        })
    };
    let ((), written) = tokio::join!(
        client.tarball_into(request.repo, request.sha, MAX_ARCHIVE_BYTES, chunk_tx),
        write(store, context, request.path, request.paths, batch_rx),
    );
    let snapshot = unpack
        .await
        .map_err(|e| ToolExecutionResult::internal_error_msg(format!("unpack failed: {e}")))?;
    let snapshot = match snapshot {
        Ok(snapshot) => snapshot,
        Err(e) => {
            let reason = download_error
                .lock()
                .ok()
                .and_then(|mut failed| failed.take())
                .unwrap_or(e);
            let partial = if written.files > 0 {
                format!(
                    " The checkout is incomplete: {} files were written before it stopped; \
                     call this again.",
                    written.files
                )
            } else {
                String::new()
            };
            return Err(ToolExecutionResult::tool_error(format!(
                "{reason}{partial}"
            )));
        }
    };
    if written.files == 0 && !written.failed.is_empty() {
        return Err(ToolExecutionResult::tool_error(format!(
            "Could not write the checkout into session files: {}",
            written.failed.join("; ")
        )));
    }
    Ok(CopyReport {
        files: written.files,
        bytes: snapshot.bytes,
        truncated: snapshot.truncated,
        snapshot,
        written,
    })
}

pub(super) struct FileCheckout<'a> {
    pub repo: &'a str,
    pub number: u64,
    pub path: &'a str,
    pub paths: &'a [String],
    pub max_file_bytes: u64,
}

pub(super) async fn checkout_into_files(
    client: &GitHubClient,
    store: &Arc<dyn SessionFileSystem>,
    context: &ToolContext,
    request: FileCheckout<'_>,
) -> Result<Value, ToolExecutionResult> {
    let pull = client
        .pull_request(request.repo, request.number)
        .await
        .map_err(ToolExecutionResult::tool_error)?;
    let report = copy_commit(
        client,
        store,
        context,
        Copy {
            repo: request.repo,
            sha: &pull.head.sha,
            path: request.path,
            paths: request.paths,
            max_file_bytes: request.max_file_bytes,
        },
    )
    .await?;
    let base_sha = &pull.base.sha;
    Ok(json!({
        "repo": request.repo,
        "number": request.number,
        "path": request.path,
        "mode": "files",
        "head_sha": pull.head.sha,
        "head_ref": pull.head.name,
        "base_ref": pull.base.name,
        "base_sha": base_sha,
        "files_written": report.files,
        "bytes_written": report.bytes,
        "skipped": report.skipped(),
        "truncated": report.truncated,
        "hint": format!(
            "Copied the pull request head's text files into {}. This is a snapshot, not a git \
             repository: there is no history, so get the change itself with \
             get_github_pull_request_diff (base {base_sha}). Read and search the files with \
             bash (grep, rg, find, cat) or the file tools. Call this again after a new push.",
            request.path
        ),
    }))
}

/// A GitHub-shaped tarball (one wrapper directory) for tests.
#[cfg(test)]
pub(super) fn test_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    tests::archive(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (path, content) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, format!("acme-app-1111/{path}"), *content)
                .unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    /// Unpack `data` into (batches, snapshot).
    fn unpack(
        data: &[u8],
        paths: &[String],
        max_file_bytes: u64,
    ) -> (Vec<Vec<(String, String)>>, Snapshot) {
        let mut batches = Vec::new();
        let snapshot = extract(data, paths, max_file_bytes, |batch| {
            batches.push(batch);
            true
        })
        .unwrap();
        (batches, snapshot)
    }

    fn names(batches: &[Vec<(String, String)>]) -> Vec<&str> {
        batches.iter().flatten().map(|(p, _)| p.as_str()).collect()
    }

    #[test]
    fn extract_keeps_text_and_reports_what_it_skipped() {
        let big = vec![b'a'; 64];
        let data = archive(&[
            ("AGENTS.md", b"# rules\n"),
            ("src/lib.rs", b"fn main() {}\n"),
            ("assets/logo.png", b"\x89PNG\0\0"),
            ("report.html", &big),
        ]);
        let (batches, snapshot) = unpack(&data, &[], 32);
        assert_eq!(names(&batches), ["AGENTS.md", "src/lib.rs"]);
        assert_eq!(snapshot.files, 2);
        assert_eq!(snapshot.binary_count, 1);
        assert_eq!(snapshot.too_large, ["report.html"]);
        assert!(!snapshot.truncated);
    }

    #[test]
    fn extract_limits_to_requested_paths() {
        let data = archive(&[
            ("AGENTS.md", b"x"),
            ("crates/a/lib.rs", b"x"),
            ("crates/ab/lib.rs", b"x"),
        ]);
        let (batches, snapshot) = unpack(&data, &["crates/a".into(), "AGENTS.md".into()], 1024);
        assert_eq!(names(&batches), ["AGENTS.md", "crates/a/lib.rs"]);
        assert_eq!(snapshot.filtered_count, 1);
    }

    /// The unpacker never holds more than a batch: many files go out in
    /// batches of at most BATCH_FILES, and big ones in batches of at most
    /// BATCH_BYTES (bashkit's checkout held all 64 MiB at once, 2026-12-11).
    #[test]
    fn extract_hands_out_bounded_batches() {
        let many: Vec<(String, Vec<u8>)> = (0..BATCH_FILES * 2 + 3)
            .map(|n| (format!("src/f{n}.rs"), b"fn f() {}\n".to_vec()))
            .collect();
        let big = vec![b'a'; (BATCH_BYTES / 3) as usize];
        let mut files: Vec<(&str, &[u8])> = many
            .iter()
            .map(|(p, c)| (p.as_str(), c.as_slice()))
            .collect();
        for name in ["big/1.txt", "big/2.txt", "big/3.txt", "big/4.txt"] {
            files.push((name, &big));
        }
        let data = archive(&files);
        let (batches, snapshot) = unpack(&data, &[], BATCH_BYTES);
        assert_eq!(snapshot.files, many.len() + 4);
        assert_eq!(names(&batches).len(), many.len() + 4);
        for batch in &batches {
            assert!(batch.len() <= BATCH_FILES, "{} files", batch.len());
            let bytes: usize = batch.iter().map(|(_, c)| c.len()).sum();
            assert!(bytes as u64 <= BATCH_BYTES, "{bytes} bytes");
        }
        assert!(batches.len() >= 4, "{} batches", batches.len());
    }

    /// A writer that goes away stops the unpacking.
    #[test]
    fn extract_stops_when_the_writer_is_gone() {
        let many: Vec<(String, Vec<u8>)> = (0..BATCH_FILES * 3)
            .map(|n| (format!("f{n}"), b"x".to_vec()))
            .collect();
        let files: Vec<(&str, &[u8])> = many
            .iter()
            .map(|(p, c)| (p.as_str(), c.as_slice()))
            .collect();
        let data = archive(&files);
        let mut calls = 0;
        let snapshot = extract(data.as_slice(), &[], 1024, |_| {
            calls += 1;
            false
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert!(snapshot.files <= BATCH_FILES + 1);
    }

    /// A download error is a read error to the unpacker.
    #[test]
    fn chunks_read_across_chunks_and_report_errors() {
        let (tx, rx) = mpsc::channel(4);
        let failed: Arc<std::sync::Mutex<Option<String>>> = Arc::default();
        tx.try_send(Ok(b"ab".to_vec())).unwrap();
        tx.try_send(Ok(b"cd".to_vec())).unwrap();
        tx.try_send(Err("too large".to_string())).unwrap();
        let mut reader = Chunks {
            rx,
            chunk: Vec::new(),
            at: 0,
            failed: failed.clone(),
        };
        let mut out = [0u8; 3];
        assert_eq!(reader.read(&mut out).unwrap(), 2);
        assert_eq!(reader.read(&mut out).unwrap(), 2);
        assert_eq!(&out[..2], b"cd");
        assert!(reader.read(&mut out).is_err());
        assert_eq!(failed.lock().unwrap().as_deref(), Some("too large"));
        drop(tx);
    }

    #[test]
    fn safe_relative_rejects_escapes() {
        use std::path::Path;
        assert_eq!(
            safe_relative(Path::new("w/a/b.rs")).as_deref(),
            Some("a/b.rs")
        );
        assert_eq!(safe_relative(Path::new("w/../etc/passwd")), None);
        assert_eq!(safe_relative(Path::new("/etc/passwd")), None);
        assert_eq!(safe_relative(Path::new("w")), None);
    }
}
