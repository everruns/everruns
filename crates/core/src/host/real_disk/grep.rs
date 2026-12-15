//! Incremental disk grep: candidate names, one file and the response have
//! separate budgets. Work-limit refusals never masquerade as complete totals.
use super::*;
use crate::host::grep_limits::MAX_FILE_BYTES;
use crate::session_file::build_grep_search_result;
use crate::session_path::GrepPathPattern;
use ignore::WalkBuilder;
use regex::Regex;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const MAX_SCAN_BYTES: usize = 64 * 1024 * 1024;
const MAX_WALK_ENTRIES: usize = 100_000;
const MAX_PATH_BYTES: usize = 4 * 1024 * 1024;
const MAX_FILE_MATCHES: usize = 10_000;
const MAX_RESULT_BYTES: usize = 4 * 1024 * 1024;
const MAX_SCAN_TIME: Duration = Duration::from_secs(30);

struct ScanBudget {
    bytes: usize,
    entries: usize,
    path_bytes: usize,
    deadline: Instant,
    cancel: CancellationToken,
}

impl ScanBudget {
    fn new(cancel: CancellationToken) -> Self {
        Self {
            bytes: 0,
            entries: 0,
            path_bytes: 0,
            deadline: Instant::now() + MAX_SCAN_TIME,
            cancel,
        }
    }

    fn check(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            return Err(AgentLoopError::refused("Grep scan cancelled"));
        }
        if Instant::now() >= self.deadline {
            return Err(AgentLoopError::refused(
                "Grep scan exceeds time budget; narrow the path pattern",
            ));
        }
        Ok(())
    }

    fn account(value: &mut usize, added: usize, maximum: usize, name: &str) -> Result<()> {
        *value = value.saturating_add(added);
        if *value > maximum {
            return Err(AgentLoopError::refused(format!(
                "Grep scan exceeds {name} budget ({maximum}); narrow the path pattern"
            )));
        }
        Ok(())
    }
}

pub(super) async fn search(
    root: PathBuf,
    regex: Regex,
    path_pattern: Option<GrepPathPattern>,
    options: GrepOptions,
    cancel: CancellationToken,
) -> Result<GrepSearchResult> {
    // Dropping the caller future cancels an already running blocking worker.
    let _cancel_on_drop = cancel.clone().drop_guard();
    tokio::task::spawn_blocking(move || {
        scan(
            &root,
            &regex,
            path_pattern.as_ref(),
            &options,
            &mut ScanBudget::new(cancel),
        )
    })
    .await
    .map_err(|error| AgentLoopError::tool(format!("grep walk join failed: {error}")))?
}

fn scan(
    root: &Path,
    regex: &Regex,
    path_pattern: Option<&GrepPathPattern>,
    options: &GrepOptions,
    budget: &mut ScanBudget,
) -> Result<GrepSearchResult> {
    budget.check()?;
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .follow_links(false)
        .build();
    // Only names are retained, under an independent memory bound. Sort full
    // relative paths, not directory traversal order (a.txt precedes a/x.txt).
    let mut paths = Vec::new();
    for entry in walker {
        budget.check()?;
        ScanBudget::account(&mut budget.entries, 1, MAX_WALK_ENTRIES, "walk entries")?;
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        let Some(relative) = relative.to_str() else {
            continue;
        };
        let relative = relative.replace(std::path::MAIN_SEPARATOR, "/");
        if path_pattern.is_some_and(|matcher| !matcher.is_match(&relative)) {
            continue;
        }
        ScanBudget::account(
            &mut budget.path_bytes,
            relative.len() + 1,
            MAX_PATH_BYTES,
            "candidate paths",
        )?;
        paths.push(relative);
    }
    paths.sort_unstable();
    let mut result = build_grep_search_result(Vec::new(), regex, options);
    let mut offset = options.offset;
    let mut limit = options.limit;
    let max_bytes = options.max_bytes.min(MAX_RESULT_BYTES);
    for relative in paths {
        budget.check()?;
        let Some(bytes) = read_file(root, &relative, budget)? else {
            continue;
        };
        if !SessionFile::is_text_content(&bytes) {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let mut count = 0;
        for line in text.lines() {
            budget.check()?;
            if regex.is_match(line) {
                count += 1;
                if count > MAX_FILE_MATCHES {
                    return Err(AgentLoopError::refused(format!(
                        "Grep file exceeds match budget ({MAX_FILE_MATCHES}); narrow the regex or path pattern"
                    )));
                }
            }
        }
        let skip = offset.min(count);
        offset -= skip;
        let selected = count.saturating_sub(skip).min(limit);
        limit -= selected;
        result.total_matches = result.total_matches.saturating_add(count);
        if selected == 0 {
            continue;
        }
        // The per-file builder owns context merging and UTF-8-safe truncation.
        // Only the first global item may be shortened to fit the byte budget.
        let file_options = GrepOptions {
            offset: skip,
            limit: selected,
            max_bytes: if result.byte_truncated {
                0
            } else if result.returned_matches == 0 {
                max_bytes
            } else {
                usize::MAX
            },
            ..options.clone()
        };
        let file =
            build_grep_search_result(vec![(format!("/{relative}"), text)], regex, &file_options);
        append(&mut result, file, max_bytes)?;
    }
    budget.check()?;
    // Mount combiners request complete results with an unbounded byte budget.
    // Refuse at our independent memory ceiling rather than handing them a
    // partial result whose truncation metadata they might discard when merging.
    if options.max_bytes > MAX_RESULT_BYTES && result.byte_truncated {
        return Err(AgentLoopError::refused(
            "Grep result exceeds memory budget; use a narrower path filter or bounded max_bytes with pagination",
        ));
    }
    let next = options.offset.saturating_add(result.returned_matches);
    result.next_offset = (next < result.total_matches).then_some(next);
    Ok(result)
}

fn append(result: &mut GrepSearchResult, file: GrepSearchResult, max_bytes: usize) -> Result<()> {
    result.bytes_total = result.bytes_total.saturating_add(file.bytes_total);
    for item in file.matches {
        if !accept(result, &item, max_bytes)? {
            break;
        }
        result.returned_matches += 1;
        result.matches.push(item);
    }
    for block in file.blocks {
        if !accept(result, &block, max_bytes)? {
            break;
        }
        result.returned_matches += block.match_line_numbers.len();
        result.blocks.push(block);
    }
    result.byte_truncated |= file.byte_truncated;
    Ok(())
}

fn accept(
    result: &mut GrepSearchResult,
    item: &impl serde::Serialize,
    max_bytes: usize,
) -> Result<bool> {
    if result.byte_truncated {
        return Ok(false);
    }
    let bytes = serde_json::to_vec(item)
        .map_err(|error| AgentLoopError::tool(format!("grep serialization failed: {error}")))?
        .len()
        .saturating_add(1);
    if bytes > max_bytes.saturating_sub(result.bytes_returned) {
        result.byte_truncated = true;
        return Ok(false);
    }
    result.bytes_returned += bytes;
    Ok(true)
}

fn read_file(root: &Path, relative: &str, budget: &mut ScanBudget) -> Result<Option<Vec<u8>>> {
    // THREAT[TM-FS-016]: recheck the captured root and every component before
    // opening. As elsewhere in this provider, ancestor-swap TOCTOU needs OS isolation.
    let mut path = root.to_path_buf();
    for segment in std::iter::once(None).chain(Path::new(relative).components().map(Some)) {
        if let Some(segment) = segment {
            let Component::Normal(segment) = segment else {
                return Ok(None);
            };
            path.push(segment);
        }
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            return Ok(None);
        };
        if metadata.file_type().is_symlink() {
            return Ok(None);
        }
    }
    let mut open = OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A swapped final symlink or FIFO must not escape or block the worker.
        open.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let Ok(file) = open.open(path) else {
        return Ok(None);
    };
    read_bounded(file, budget)
}

fn read_bounded(file: File, budget: &mut ScanBudget) -> Result<Option<Vec<u8>>> {
    let Ok(metadata) = file.metadata() else {
        return Ok(None);
    };
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES as u64 {
        return Ok(None);
    }
    read_contents(file, budget)
}

fn read_contents(reader: impl Read, budget: &mut ScanBudget) -> Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    // Metadata is only a hint: growth after stat cannot allocate without bound.
    let read = reader
        .take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes);
    ScanBudget::account(
        &mut budget.bytes,
        bytes.len(),
        MAX_SCAN_BYTES,
        "input bytes",
    )?;
    budget.check()?;
    if read.is_err() || bytes.len() > MAX_FILE_BYTES {
        return Ok(None);
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests;
