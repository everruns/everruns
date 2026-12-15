//! A session's workspace in the shard (data plane v2 step 6, "a minimal
//! durable workspace"; design in `knowledge/execution/data-plane-v2/fs.md`).
//!
//! Decisions:
//! - A workspace is a path-ordered map of entries plus a version, held in
//!   the session's replicated state and changed only by [`Command::Files`]
//!   commits, so a committed write is on a quorum like an event, moves with
//!   its session, and survives any node.
//! - Contents of 16 KiB and under ride inline in the commit (one Raft
//!   entry); larger contents go to the object store by SHA-256 first
//!   (`blobs/{sha256}`, idempotent) and the commit carries the reference.
//!   Blobs are never deleted here (fs.md, "Deleting bytes").
//! - A commit names an operation id the writer chose; the shard keeps the
//!   reply of recent commits by id, so a retry after a lost acknowledgement
//!   gets the original result instead of a second change.
//! - Writers are fenced: an executor commits under the epoch it holds, and
//!   a commit under an older epoch is refused (`Fenced`), so an executor
//!   that lost its session cannot write into it. A commit without a fence
//!   is the gateway's or the control plane's (starter files, uploads).
//! - Compare-and-set is per path: a write may name the version of the entry
//!   it read, and is refused as a conflict if the entry changed since.
//! - The console's file calls (`/v1/workspaces/{id}/fs`) reach a node as
//!   one change each (`api_files.rs`); create, move and copy refuse an
//!   existing target here, in apply, so two writers cannot both win.
//! - The list leaves memory when its session goes idle (session files
//!   redesign, 2026-12-07): the leader stores it in the object store as one
//!   object and records it with `FilesStored`; a replica then drops the
//!   entries and keeps the header (version, bytes, the stored list). The
//!   next read or commit loads it back first (`Shared::load_files`), so
//!   shard memory grows with sessions in use, not with files owned. As
//!   with events, unloading is a replica's own choice and never changes
//!   what a commit does: every replica applies a commit to the same list.
//! - Limits: [`QUOTA`] bytes per session, [`FILE_MAX`] per file and
//!   [`ENTRIES_MAX`] entries (files and folders).
//! - Not here yet (fs.md step 8): forks and tree nodes in S3.
//!
//! [`Command::Files`]: crate::state::Command::Files

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Contents up to this size ride inline in the commit.
pub const INLINE_MAX: usize = 16 * 1024;
/// Bytes one session's workspace may hold (inline and blobs).
pub const QUOTA: u64 = 1024 * 1024 * 1024;
/// Bytes one file may hold.
pub const FILE_MAX: u64 = 256 * 1024 * 1024;
/// Entries (files and folders) one session's workspace may hold.
pub const ENTRIES_MAX: usize = 10_000;
/// Commits whose replies are kept for retries.
const KEPT_OPS: usize = 256;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Files {
    /// Bumped by every commit that changed something.
    #[serde(default)]
    pub version: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entries: BTreeMap<String, Entry>,
    /// Bytes held, inline and in blobs, against [`QUOTA`].
    #[serde(default)]
    pub bytes: u64,
    /// In-memory ledger of inline content. Rebuilt after snapshot decode.
    #[serde(skip)]
    inline_bytes: Option<u64>,
    /// Recent commits' replies by operation id, oldest first.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub ops: VecDeque<(String, Value)>,
    /// The list as last stored in the object store. While it names the
    /// current version a replica may drop `entries` ([`Files::unloaded`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored: Option<ListRef>,
}

/// A workspace's list in the object store (`Store::put_file_list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListRef {
    /// The workspace version the list is.
    pub version: u64,
    /// Object key, relative to the store's prefix.
    pub key: String,
    /// SHA-256 (hex) of the object's bytes.
    pub sha256: String,
    /// Entries in the list.
    pub count: usize,
    /// The latest commit reply the list holds: a commit that changed
    /// nothing keeps the version but adds a reply, and must be stored too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_op: Option<String>,
}

/// What a stored list object holds: the entries and the kept commit
/// replies, so an unloaded workspace keeps neither in memory.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StoredList {
    pub entries: BTreeMap<String, Entry>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    pub ops: VecDeque<(String, Value)>,
}

impl PartialEq for Files {
    /// Replicas may hold a list loaded or not: equal when they agree on
    /// everything else, and on the entries and replies where both hold
    /// them (an unloaded workspace keeps only its latest reply).
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version
            && self.bytes == other.bytes
            && self.stored == other.stored
            && if self.unloaded() || other.unloaded() {
                self.ops.back() == other.ops.back()
            } else {
                self.entries == other.entries && self.ops == other.ops
            }
    }
}

/// A workspace as a session view shows it (`api::SessionView`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FilesView {
    /// The workspace's version, and entries this replica holds in memory.
    #[serde(default)]
    pub files_version: u64,
    #[serde(default)]
    pub files_resident: usize,
    /// The list is in the object store only, on this replica.
    #[serde(default)]
    pub files_unloaded: bool,
}

impl FilesView {
    pub fn of(files: &Files) -> Self {
        Self {
            files_version: files.version,
            files_resident: files.entries.len(),
            files_unloaded: files.unloaded(),
        }
    }
}

/// Which copy of a workspace a reader holds: its version and its latest
/// commit (a commit that changed nothing still records its reply).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub version: u64,
    #[serde(default)]
    pub last_op: Option<String>,
}

impl Files {
    pub fn mark(&self) -> Mark {
        Mark {
            version: self.version,
            last_op: self.ops.back().map(|(op, _)| op.clone()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.ops.is_empty() && self.version == 0
    }

    /// The entries are in the object store only: load them
    /// ([`load`](Self::load)) before reading or changing them.
    pub fn unloaded(&self) -> bool {
        self.entries.is_empty() && self.stored.as_ref().is_some_and(|list| self.holds(list))
    }

    /// Whether `list` is this workspace as it stands: its version and its
    /// latest reply. A list stored before lists held replies names none,
    /// and holds the workspace at its version; the replies stay in memory.
    fn holds(&self, list: &ListRef) -> bool {
        list.version == self.version
            && list.count > 0
            && (list.last_op.is_none() || list.last_op.as_deref() == self.last_op())
    }

    fn last_op(&self) -> Option<&str> {
        self.ops.back().map(|(op, _)| op.as_str())
    }

    /// The list should be stored before it can be unloaded.
    pub fn wants_storing(&self) -> bool {
        !self.entries.is_empty() && self.stored.as_ref().is_none_or(|list| !self.holds(list))
    }

    /// What a stored list object holds now.
    pub fn to_store(&self) -> StoredList {
        StoredList {
            entries: self.entries.clone(),
            ops: self.ops.clone(),
        }
    }

    /// Record that `list` holds the workspace, if it is still the version
    /// and reply it was stored at. `false`: a commit came after, nothing
    /// changes.
    pub fn record_stored(&mut self, list: ListRef) -> bool {
        if self.unloaded() || self.entries.len() != list.count || !self.holds(&list) {
            return false;
        }
        self.stored = Some(list);
        true
    }

    /// Drop the entries and all but the latest reply, which the object
    /// store holds; the number of entries dropped.
    pub fn unload(&mut self) -> usize {
        if self.wants_storing() || self.unloaded() {
            return 0;
        }
        let dropped = self.entries.len();
        self.entries = BTreeMap::new();
        self.inline_bytes = Some(0);
        // The latest stays: a reader's copy mark (`Mark`) names it. A list
        // that names no reply does not hold them: keep them all.
        if self
            .stored
            .as_ref()
            .is_some_and(|list| list.last_op.is_some())
        {
            while self.ops.len() > 1 {
                self.ops.pop_front();
            }
        }
        dropped
    }

    /// Put back the entries and replies of `list`, read from the object
    /// store. `false` when the workspace is not unloaded at that list any
    /// more, or the object does not match it.
    pub fn load(&mut self, list: &ListRef, stored: StoredList) -> bool {
        if !self.unloaded()
            || self.stored.as_ref() != Some(list)
            || stored.entries.len() != list.count
            || list.last_op.is_some()
                && stored.ops.back().map(|(op, _)| op.as_str()) != list.last_op.as_deref()
        {
            return false;
        }
        self.entries = stored.entries;
        if list.last_op.is_some() {
            self.ops = stored.ops;
        }
        self.recount_inline_bytes();
        true
    }

    /// String bytes retained by inline workspace entries (not blob sizes).
    pub fn inline_bytes(&self) -> u64 {
        self.inline_bytes
            .unwrap_or_else(|| self.count_inline_bytes())
    }

    pub(crate) fn recount_inline_bytes(&mut self) {
        self.inline_bytes = Some(self.count_inline_bytes());
    }

    fn count_inline_bytes(&self) -> u64 {
        self.entries
            .values()
            .map(|entry| inline_len(&entry.content))
            .fold(0, u64::saturating_add)
    }
}

fn inline_len(content: &Content) -> u64 {
    match content {
        Content::Inline { data } => data.len() as u64,
        Content::None | Content::Blob { .. } => 0,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    #[serde(default)]
    pub dir: bool,
    #[serde(default)]
    pub readonly: bool,
    /// `text` or `base64`, as the writer sent it.
    #[serde(default = "text")]
    pub encoding: String,
    #[serde(default)]
    pub content: Content,
    #[serde(default)]
    pub size: u64,
    /// The workspace version that last changed this entry.
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub created_ms: i64,
    #[serde(default)]
    pub updated_ms: i64,
}

fn text() -> String {
    "text".into()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Content {
    #[default]
    None,
    Inline {
        data: String,
    },
    /// In the object store at `blobs/{sha256}`.
    Blob {
        sha256: String,
    },
}

/// One change of a commit. Paths are canonical session paths (`/a/b.md`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Change {
    Put {
        path: String,
        encoding: String,
        content: Content,
        size: u64,
        #[serde(default)]
        readonly: bool,
        /// Only create: an existing entry is left as it is.
        #[serde(default)]
        if_absent: bool,
        /// Only replace the entry at this version (compare-and-set).
        #[serde(default)]
        expected: Option<u64>,
    },
    Delete {
        path: String,
        #[serde(default)]
        recursive: bool,
    },
    Mkdir {
        path: String,
    },
    /// Create a file that must not exist yet (an upload or the console's
    /// "new file"; a create over an existing path is refused, not merged).
    Create {
        path: String,
        encoding: String,
        content: Content,
        size: u64,
        #[serde(default)]
        readonly: bool,
    },
    /// Set or clear a path's read-only mark; its content stays.
    Mark {
        path: String,
        readonly: bool,
    },
    /// Rename a file. The content travels by reference: a blob is not
    /// copied.
    Move {
        from: String,
        to: String,
    },
    /// Copy a file; as with a move, a blob is shared, not copied.
    Copy {
        from: String,
        to: String,
    },
}

/// Why a commit did not apply.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// A path was changed since the version the writer read.
    Conflict(String),
    ReadOnly(String),
    NotADirectory(String),
    /// The path a create, move or copy writes already exists.
    Exists(String),
    /// The path a move, copy or mark reads does not exist.
    Missing(String),
    Quota,
    /// Over a per-file or per-workspace limit other than the byte quota.
    Limit(String),
    Invalid(String),
}

impl Refusal {
    pub fn reply(&self) -> Value {
        match self {
            Refusal::Conflict(path) => json!({ "refused": "conflict", "path": path }),
            Refusal::ReadOnly(path) => json!({ "refused": "read_only", "path": path }),
            Refusal::NotADirectory(path) => json!({ "refused": "not_a_directory", "path": path }),
            Refusal::Exists(path) => json!({ "refused": "exists", "path": path }),
            Refusal::Missing(path) => json!({ "refused": "missing", "path": path }),
            Refusal::Quota => json!({ "refused": "quota" }),
            Refusal::Limit(reason) => json!({ "refused": "limit", "reason": reason }),
            Refusal::Invalid(reason) => json!({ "refused": "invalid", "reason": reason }),
        }
    }
}

fn parent(path: &str) -> Option<&str> {
    let at = path.rfind('/')?;
    Some(if at == 0 { "/" } else { &path[..at] })
}

fn valid(path: &str) -> Result<(), Refusal> {
    if !path.starts_with('/') || path == "/" || path.ends_with('/') || path.contains("//") {
        return Err(Refusal::Invalid(format!("not a file path: {path}")));
    }
    if path.split('/').any(|part| part == "." || part == "..") {
        return Err(Refusal::Invalid(format!("not a canonical path: {path}")));
    }
    Ok(())
}

/// Only paths touched by one commit need an old copy for rollback. Cloning
/// the entire workspace on every write held the shard state lock for O(files).
struct Journal {
    entries: BTreeMap<String, Option<Entry>>,
    bytes: u64,
    inline_bytes: Option<u64>,
}

impl Journal {
    fn new(files: &Files) -> Self {
        Self {
            entries: BTreeMap::new(),
            bytes: files.bytes,
            inline_bytes: files.inline_bytes,
        }
    }

    fn record(&mut self, files: &Files, path: &str) {
        if !self.entries.contains_key(path) {
            self.entries
                .insert(path.to_owned(), files.entries.get(path).cloned());
        }
    }

    fn rollback(self, files: &mut Files) {
        for (path, previous) in self.entries {
            match previous {
                Some(entry) => {
                    files.entries.insert(path, entry);
                }
                None => {
                    files.entries.remove(&path);
                }
            }
        }
        files.bytes = self.bytes;
        files.inline_bytes = self.inline_bytes;
    }
}

impl Files {
    /// The reply of an earlier commit with this operation id.
    pub fn replay(&self, op: &str) -> Option<Value> {
        self.ops
            .iter()
            .rev()
            .find(|(id, _)| id == op)
            .map(|(_, reply)| reply.clone())
    }

    fn remember(&mut self, op: String, reply: Value) {
        self.ops.push_back((op, reply));
        while self.ops.len() > KEPT_OPS {
            self.ops.pop_front();
        }
    }

    /// Apply a commit whole or not at all, and remember its reply.
    pub fn commit(&mut self, op: String, changes: Vec<Change>, now_ms: i64) -> Value {
        if let Some(reply) = self.replay(&op) {
            return reply;
        }
        // The shard loads an unloaded list before it applies a commit
        // (`Shared::load_for_apply`); this only guards against applying one
        // to an empty map.
        assert!(
            !self.unloaded(),
            "a workspace commit reached a replica that has not loaded the list"
        );
        if self.inline_bytes.is_none() {
            self.recount_inline_bytes();
        }
        let mut journal = Journal::new(self);
        let version = self.version + 1;
        let mut results = Vec::with_capacity(changes.len());
        let mut failed = None;
        for change in changes {
            match self.apply(change, version, now_ms, &mut journal) {
                Ok(result) => results.push(result),
                Err(refusal) => {
                    failed = Some(refusal);
                    break;
                }
            }
        }
        if failed.is_none() && self.entries.len() > ENTRIES_MAX {
            failed = Some(Refusal::Limit(format!(
                "a workspace holds at most {ENTRIES_MAX} files and folders"
            )));
        }
        let reply = match failed {
            Some(refusal) => {
                journal.rollback(self);
                refusal.reply()
            }
            None => {
                let changed = results.iter().any(|r| r["changed"] == true);
                if changed {
                    self.version = version;
                }
                json!({ "version": self.version, "results": results })
            }
        };
        self.remember(op, reply.clone());
        reply
    }

    fn mkdirs(
        &mut self,
        path: &str,
        version: u64,
        now_ms: i64,
        journal: &mut Journal,
    ) -> Result<bool, Refusal> {
        let mut changed = false;
        let mut at = String::new();
        for part in path.trim_start_matches('/').split('/') {
            at.push('/');
            at.push_str(part);
            match self.entries.get(&at) {
                Some(entry) if entry.dir => {}
                Some(_) => return Err(Refusal::NotADirectory(at)),
                None => {
                    journal.record(self, &at);
                    self.entries.insert(
                        at.clone(),
                        Entry {
                            dir: true,
                            readonly: false,
                            encoding: text(),
                            content: Content::None,
                            size: 0,
                            version,
                            created_ms: now_ms,
                            updated_ms: now_ms,
                        },
                    );
                    changed = true;
                }
            }
        }
        Ok(changed)
    }

    /// The file a move or copy reads, once `to` is free for it.
    fn source(&self, from: &str, to: &str) -> Result<Entry, Refusal> {
        valid(from)?;
        valid(to)?;
        let source = self
            .entries
            .get(from)
            .cloned()
            .ok_or_else(|| Refusal::Missing(from.to_owned()))?;
        if source.dir {
            return Err(Refusal::Invalid(format!("not a file: {from}")));
        }
        if self.entries.contains_key(to) {
            return Err(Refusal::Exists(to.to_owned()));
        }
        Ok(source)
    }

    fn apply(
        &mut self,
        change: Change,
        version: u64,
        now_ms: i64,
        journal: &mut Journal,
    ) -> Result<Value, Refusal> {
        match change {
            Change::Mkdir { path } => {
                valid(&path)?;
                let changed = self.mkdirs(&path, version, now_ms, journal)?;
                Ok(json!({ "path": path, "changed": changed }))
            }
            Change::Put {
                path,
                encoding,
                content,
                size,
                readonly,
                if_absent,
                expected,
            } => {
                valid(&path)?;
                if size > FILE_MAX {
                    return Err(Refusal::Limit(format!(
                        "a file holds at most {FILE_MAX} bytes: {path}"
                    )));
                }
                if let Content::Inline { data } = &content
                    && data.len() > INLINE_MAX
                {
                    return Err(Refusal::Invalid(format!(
                        "inline content over {INLINE_MAX} bytes: {path}"
                    )));
                }
                let existing = self.entries.get(&path).cloned();
                if let Some(existing) = &existing {
                    if if_absent {
                        return Ok(json!({ "path": path, "changed": false, "created": false }));
                    }
                    if existing.dir {
                        return Err(Refusal::NotADirectory(path));
                    }
                    if existing.readonly {
                        return Err(Refusal::ReadOnly(path));
                    }
                    if expected.is_some_and(|v| v != existing.version) {
                        return Err(Refusal::Conflict(path));
                    }
                } else if expected.is_some() {
                    return Err(Refusal::Conflict(path));
                }
                if let Some(dir) = parent(&path).filter(|dir| *dir != "/") {
                    self.mkdirs(dir, version, now_ms, journal)?;
                }
                let freed = existing.as_ref().map_or(0, |e| e.size);
                let bytes = self.bytes - freed + size;
                if bytes > QUOTA {
                    return Err(Refusal::Quota);
                }
                self.bytes = bytes;
                let freed_inline = existing.as_ref().map_or(0, |e| inline_len(&e.content));
                self.inline_bytes = Some(
                    self.inline_bytes
                        .unwrap_or_default()
                        .saturating_sub(freed_inline)
                        .saturating_add(inline_len(&content)),
                );
                let created_ms = existing.as_ref().map_or(now_ms, |e| e.created_ms);
                journal.record(self, &path);
                self.entries.insert(
                    path.clone(),
                    Entry {
                        dir: false,
                        readonly,
                        encoding,
                        content,
                        size,
                        version,
                        created_ms,
                        updated_ms: now_ms,
                    },
                );
                Ok(json!({ "path": path, "changed": true, "created": existing.is_none() }))
            }
            Change::Create {
                path,
                encoding,
                content,
                size,
                readonly,
            } => {
                valid(&path)?;
                if self.entries.contains_key(&path) {
                    return Err(Refusal::Exists(path));
                }
                self.apply(
                    Change::Put {
                        path,
                        encoding,
                        content,
                        size,
                        readonly,
                        if_absent: false,
                        expected: None,
                    },
                    version,
                    now_ms,
                    journal,
                )
            }
            Change::Mark { path, readonly } => {
                valid(&path)?;
                let entry = self
                    .entries
                    .get(&path)
                    .ok_or_else(|| Refusal::Missing(path.clone()))?;
                let changed = entry.readonly != readonly;
                if changed {
                    journal.record(self, &path);
                    if let Some(entry) = self.entries.get_mut(&path) {
                        entry.readonly = readonly;
                        entry.version = version;
                        entry.updated_ms = now_ms;
                    }
                }
                Ok(json!({ "path": path, "changed": changed }))
            }
            Change::Move { from, to } | Change::Copy { from, to } if from == to => {
                valid(&from)?;
                Err(Refusal::Exists(to))
            }
            Change::Move { from, to } => {
                let source = self.source(&from, &to)?;
                if source.readonly {
                    return Err(Refusal::ReadOnly(from));
                }
                if let Some(dir) = parent(&to).filter(|dir| *dir != "/") {
                    self.mkdirs(dir, version, now_ms, journal)?;
                }
                journal.record(self, &from);
                journal.record(self, &to);
                self.entries.remove(&from);
                self.entries.insert(
                    to.clone(),
                    Entry {
                        version,
                        updated_ms: now_ms,
                        ..source
                    },
                );
                Ok(json!({ "path": to, "changed": true }))
            }
            Change::Copy { from, to } => {
                let source = self.source(&from, &to)?;
                if let Some(dir) = parent(&to).filter(|dir| *dir != "/") {
                    self.mkdirs(dir, version, now_ms, journal)?;
                }
                let bytes = self.bytes + source.size;
                if bytes > QUOTA {
                    return Err(Refusal::Quota);
                }
                self.bytes = bytes;
                self.inline_bytes = Some(
                    self.inline_bytes
                        .unwrap_or_default()
                        .saturating_add(inline_len(&source.content)),
                );
                journal.record(self, &to);
                self.entries.insert(
                    to.clone(),
                    Entry {
                        readonly: false,
                        version,
                        created_ms: now_ms,
                        updated_ms: now_ms,
                        ..source
                    },
                );
                Ok(json!({ "path": to, "changed": true }))
            }
            Change::Delete { path, recursive } => {
                valid(&path)?;
                let Some(entry) = self.entries.get(&path).cloned() else {
                    return Ok(json!({ "path": path, "changed": false }));
                };
                if entry.readonly {
                    return Ok(json!({ "path": path, "changed": false, "read_only": true }));
                }
                let prefix = format!("{path}/");
                let below: Vec<String> = self
                    .entries
                    .range(prefix.clone()..)
                    .take_while(|(p, _)| p.starts_with(&prefix))
                    .map(|(p, _)| p.clone())
                    .collect();
                if entry.dir && !below.is_empty() && !recursive {
                    return Ok(json!({ "path": path, "changed": false, "not_empty": true }));
                }
                if below.iter().any(|p| self.entries[p].readonly) {
                    return Ok(json!({ "path": path, "changed": false, "read_only": true }));
                }
                for p in below.iter().chain(std::iter::once(&path)) {
                    journal.record(self, p);
                    if let Some(gone) = self.entries.remove(p) {
                        self.bytes -= gone.size;
                        self.inline_bytes = Some(
                            self.inline_bytes
                                .unwrap_or_default()
                                .saturating_sub(inline_len(&gone.content)),
                        );
                    }
                }
                Ok(json!({ "path": path, "changed": true }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(path: &str, data: &str) -> Change {
        Change::Put {
            path: path.into(),
            encoding: "text".into(),
            content: Content::Inline { data: data.into() },
            size: data.len() as u64,
            readonly: false,
            if_absent: false,
            expected: None,
        }
    }

    #[test]
    fn a_commit_applies_whole_or_not_at_all() {
        let mut files = Files::default();
        files.commit("a".into(), vec![put("/x/a.md", "a")], 1);
        assert!(files.entries["/x"].dir);
        let before = files.clone();
        let reply = files.commit(
            "b".into(),
            vec![put("/x/b.md", "b"), put("/x/a.md/c", "c")],
            2,
        );
        assert_eq!(reply["refused"], "not_a_directory");
        assert_eq!(
            files.entries, before.entries,
            "nothing of a refused commit stays"
        );
        assert_eq!(files.version, before.version);
    }

    #[test]
    fn a_failed_batch_restores_only_touched_paths_and_accounting() {
        let mut files = Files::default();
        files.commit("seed".into(), vec![put("/a", "one"), put("/b", "two")], 1);
        let before = files.clone();
        let reply = files.commit(
            "batch".into(),
            vec![
                put("/new/deep", "new"),
                put("/a", "first"),
                put("/a", "second"),
                Change::Move {
                    from: "/b".into(),
                    to: "/moved".into(),
                },
                Change::Mark {
                    path: "/a".into(),
                    readonly: true,
                },
                put("/moved/child", "invalid"),
            ],
            2,
        );
        assert_eq!(reply["refused"], "not_a_directory");
        assert_eq!(files.entries, before.entries);
        assert_eq!(files.bytes, before.bytes);
        assert_eq!(files.inline_bytes(), before.inline_bytes());
        assert_eq!(files.version, before.version);
        assert_eq!(files.replay("batch"), Some(reply));
    }

    #[test]
    fn a_retried_commit_gets_its_first_reply() {
        let mut files = Files::default();
        let first = files.commit("op".into(), vec![put("/a", "1")], 1);
        files.commit("other".into(), vec![put("/a", "2")], 2);
        let again = files.commit("op".into(), vec![put("/a", "1")], 3);
        assert_eq!(first, again);
        assert_eq!(
            files.entries["/a"].content,
            Content::Inline { data: "2".into() }
        );
    }

    #[test]
    fn a_write_based_on_an_old_version_conflicts() {
        let mut files = Files::default();
        files.commit("1".into(), vec![put("/a", "1")], 1);
        let read = files.entries["/a"].version;
        files.commit("2".into(), vec![put("/a", "2")], 2);
        let mut stale = put("/a", "3");
        if let Change::Put { expected, .. } = &mut stale {
            *expected = Some(read);
        }
        assert_eq!(
            files.commit("3".into(), vec![stale], 3)["refused"],
            "conflict"
        );
    }

    #[test]
    fn read_only_entries_stay() {
        let mut files = Files::default();
        files.commit(
            "seed".into(),
            vec![Change::Put {
                path: "/h/index.md".into(),
                encoding: "text".into(),
                content: Content::Inline { data: "#".into() },
                size: 1,
                readonly: true,
                if_absent: true,
                expected: None,
            }],
            1,
        );
        assert_eq!(
            files.commit("w".into(), vec![put("/h/index.md", "x")], 2)["refused"],
            "read_only"
        );
        let gone = files.commit(
            "d".into(),
            vec![Change::Delete {
                path: "/h".into(),
                recursive: true,
            }],
            3,
        );
        assert_eq!(gone["results"][0]["changed"], false);
        assert!(files.entries.contains_key("/h/index.md"));
    }

    fn blob(path: &str, size: u64) -> Change {
        Change::Put {
            path: path.into(),
            encoding: "base64".into(),
            content: Content::Blob {
                sha256: "00".into(),
            },
            size,
            readonly: false,
            if_absent: false,
            expected: None,
        }
    }

    #[test]
    fn the_quota_holds() {
        let mut files = Files::default();
        for n in 0..(QUOTA / FILE_MAX) {
            let reply = files.commit(format!("q{n}"), vec![blob(&format!("/{n}"), FILE_MAX)], 1);
            assert!(reply["refused"].is_null(), "{reply}");
        }
        assert_eq!(files.bytes, QUOTA);
        let over = files.commit("over".into(), vec![blob("/one-more", 1)], 1);
        assert_eq!(over["refused"], "quota");
        assert_eq!(files.bytes, QUOTA);
    }

    #[test]
    fn a_file_over_the_per_file_limit_is_refused() {
        let mut files = Files::default();
        let reply = files.commit("big".into(), vec![blob("/big", FILE_MAX + 1)], 1);
        assert_eq!(reply["refused"], "limit");
        assert!(reply["reason"].as_str().unwrap().contains("/big"));
        assert!(files.entries.is_empty());
        assert_eq!(files.bytes, 0);
    }

    #[test]
    fn the_entry_limit_holds_counting_folders() {
        let mut files = Files::default();
        // One folder plus ENTRIES_MAX - 1 files fills it exactly.
        let fill: Vec<_> = (1..ENTRIES_MAX)
            .map(|n| put(&format!("/d/{n}"), "x"))
            .collect();
        let reply = files.commit("fill".into(), fill, 1);
        assert!(reply["refused"].is_null(), "{reply}");
        assert_eq!(files.entries.len(), ENTRIES_MAX);
        let before = files.clone();
        let reply = files.commit("over".into(), vec![put("/one-more", "x")], 2);
        assert_eq!(reply["refused"], "limit");
        assert_eq!(
            files.entries.len(),
            ENTRIES_MAX,
            "a refused commit leaves nothing"
        );
        assert_eq!(files.version, before.version);
        assert_eq!(files.bytes, before.bytes);
        // Replacing a file adds no entry.
        let reply = files.commit("edit".into(), vec![put("/d/1", "y")], 3);
        assert!(reply["refused"].is_null(), "{reply}");
    }

    #[test]
    fn a_stored_list_unloads_and_loads_back_only_at_its_version() {
        let mut files = Files::default();
        files.commit(
            "a".into(),
            vec![put("/a.md", "alpha"), put("/x/b.md", "beta")],
            1,
        );
        files.commit("a2".into(), vec![put("/y.md", "y")], 2);
        assert!(files.wants_storing());
        assert_eq!(files.unload(), 0, "never before the list is stored");
        let list = stored_ref(&files, "fs/lists/s/1");
        let object = files.to_store();
        assert!(files.record_stored(list.clone()));
        let held = files.clone();
        assert!(!files.wants_storing());
        assert_eq!(files.unload(), held.entries.len());
        assert!(files.unloaded());
        assert_eq!(files.inline_bytes(), 0);
        assert_eq!(files.ops.len(), 1, "only the latest reply stays");
        assert_eq!(files.bytes, held.bytes, "the header stays");
        assert_eq!(files.mark(), held.mark());
        assert_eq!(files, held, "a replica with the list loaded agrees");

        assert!(
            !files.load(&list, StoredList::default()),
            "a short list is refused"
        );
        assert!(files.load(&list, object));
        assert_eq!(files.entries, held.entries);
        assert_eq!(files.ops, held.ops, "the replies come back");
        assert_eq!(files.inline_bytes(), held.inline_bytes());

        // A commit after storing makes the stored list stale.
        files.commit("b".into(), vec![put("/c.md", "gamma")], 3);
        assert!(files.wants_storing());
        assert_eq!(files.unload(), 0);
        assert!(
            !files.record_stored(list),
            "a list of an older version is ignored"
        );
    }

    #[test]
    fn a_commit_that_changes_nothing_after_storing_stores_again() {
        let mut files = Files::default();
        files.commit("a".into(), vec![put("/a.md", "alpha")], 1);
        let list = stored_ref(&files, "k1");
        assert!(files.record_stored(list.clone()));
        assert!(!files.wants_storing());
        let version = files.version;
        files.commit(
            "b".into(),
            vec![Change::Delete {
                path: "/missing".into(),
                recursive: false,
            }],
            2,
        );
        assert_eq!(files.version, version, "nothing changed");
        assert!(files.wants_storing(), "but the new reply is not stored");
        assert_eq!(files.unload(), 0);
        assert!(!files.record_stored(list), "the old list lacks the reply");
        assert!(files.record_stored(stored_ref(&files, "k2")));
        assert_eq!(files.unload(), 1);
        assert_eq!(files.mark().last_op.as_deref(), Some("b"));
    }

    #[test]
    fn a_list_stored_before_lists_held_replies_still_loads() {
        let mut files = Files::default();
        files.commit("a".into(), vec![put("/a.md", "alpha")], 1);
        files.commit("b".into(), vec![put("/b.md", "beta")], 2);
        let legacy = ListRef {
            last_op: None,
            ..stored_ref(&files, "old")
        };
        assert!(files.record_stored(legacy.clone()));
        let held = files.clone();
        assert_eq!(files.unload(), 2);
        assert!(files.unloaded());
        assert_eq!(files.ops, held.ops, "replies stay in memory");
        let object = StoredList {
            entries: held.entries.clone(),
            ops: VecDeque::new(),
        };
        assert!(files.load(&legacy, object));
        assert_eq!(files, held);
    }

    fn stored_ref(files: &Files, key: &str) -> ListRef {
        ListRef {
            version: files.version,
            key: key.into(),
            sha256: "ab".into(),
            count: files.entries.len(),
            last_op: files.ops.back().map(|(op, _)| op.clone()),
        }
    }

    #[test]
    #[should_panic(expected = "has not loaded the list")]
    fn a_commit_to_an_unloaded_list_never_applies_to_an_empty_map() {
        let mut files = Files::default();
        files.commit("a".into(), vec![put("/a.md", "alpha")], 1);
        files.record_stored(stored_ref(&files, "k"));
        files.unload();
        files.commit("b".into(), vec![put("/b.md", "beta")], 2);
    }

    #[test]
    fn deleting_a_directory_frees_its_bytes() {
        let mut files = Files::default();
        files.commit("1".into(), vec![put("/d/a", "aaa"), put("/d/e/b", "bb")], 1);
        assert_eq!(files.bytes, 5);
        let reply = files.commit(
            "2".into(),
            vec![Change::Delete {
                path: "/d".into(),
                recursive: false,
            }],
            2,
        );
        assert_eq!(reply["results"][0]["not_empty"], true);
        files.commit(
            "3".into(),
            vec![Change::Delete {
                path: "/d".into(),
                recursive: true,
            }],
            3,
        );
        assert!(files.entries.is_empty());
        assert_eq!(files.bytes, 0);
    }

    #[test]
    fn create_move_and_copy_refuse_an_existing_target() {
        let mut files = Files::default();
        files.commit("1".into(), vec![put("/a.md", "a"), put("/b.md", "b")], 1);
        let create = |path: &str| Change::Create {
            path: path.into(),
            encoding: "text".into(),
            content: Content::Inline { data: "c".into() },
            size: 1,
            readonly: false,
        };
        assert_eq!(
            files.commit("2".into(), vec![create("/a.md")], 2)["refused"],
            "exists"
        );
        let moved = Change::Move {
            from: "/a.md".into(),
            to: "/b.md".into(),
        };
        assert_eq!(
            files.commit("3".into(), vec![moved], 3)["refused"],
            "exists"
        );
        let copied = Change::Copy {
            from: "/gone.md".into(),
            to: "/c.md".into(),
        };
        assert_eq!(
            files.commit("4".into(), vec![copied], 4)["refused"],
            "missing"
        );
        assert_eq!(files.entries.len(), 2);
    }

    #[test]
    fn a_move_keeps_the_content_and_a_copy_counts_its_bytes() {
        let mut files = Files::default();
        files.commit("1".into(), vec![put("/a.md", "abc")], 1);
        files.commit(
            "2".into(),
            vec![Change::Move {
                from: "/a.md".into(),
                to: "/x/b.md".into(),
            }],
            2,
        );
        assert!(!files.entries.contains_key("/a.md"));
        assert!(files.entries["/x"].dir);
        assert_eq!(
            files.entries["/x/b.md"].content,
            Content::Inline { data: "abc".into() }
        );
        assert_eq!(files.bytes, 3);
        files.commit(
            "3".into(),
            vec![Change::Copy {
                from: "/x/b.md".into(),
                to: "/c.md".into(),
            }],
            3,
        );
        assert_eq!(files.bytes, 6);
        assert_eq!(
            files.entries["/c.md"].content,
            files.entries["/x/b.md"].content
        );
    }

    #[test]
    fn inline_memory_ledger_survives_restore_and_file_changes() {
        let mut files = Files::default();
        files.commit(
            "1".into(),
            vec![
                put("/a", "abc"),
                Change::Put {
                    path: "/blob".into(),
                    encoding: "text".into(),
                    content: Content::Blob { sha256: "x".into() },
                    size: 100,
                    readonly: false,
                    if_absent: false,
                    expected: None,
                },
            ],
            1,
        );
        assert_eq!(files.inline_bytes(), 3);
        assert_eq!(files.bytes, 103);
        let saved = serde_json::to_value(&files).unwrap();
        assert!(saved.get("inline_bytes").is_none());
        let mut restored: Files = serde_json::from_value(saved).unwrap();
        assert_eq!(restored.inline_bytes(), 3);

        restored.commit("2".into(), vec![put("/a", "xy")], 2);
        assert_eq!(restored.inline_bytes(), 2);
        restored.commit(
            "3".into(),
            vec![Change::Copy {
                from: "/a".into(),
                to: "/c".into(),
            }],
            3,
        );
        assert_eq!(restored.inline_bytes(), 4);
        restored.commit(
            "4".into(),
            vec![Change::Move {
                from: "/c".into(),
                to: "/d".into(),
            }],
            4,
        );
        assert_eq!(restored.inline_bytes(), 4);
        restored.commit(
            "5".into(),
            vec![Change::Delete {
                path: "/a".into(),
                recursive: false,
            }],
            5,
        );
        assert_eq!(restored.inline_bytes(), 2);
        restored.commit(
            "6".into(),
            vec![Change::Delete {
                path: "/d".into(),
                recursive: false,
            }],
            6,
        );
        assert_eq!(restored.inline_bytes(), 0);
        assert_eq!(
            restored.bytes, 100,
            "blob sizes are not resident inline bytes"
        );
    }

    #[test]
    fn a_read_only_file_can_be_unmarked_but_not_moved() {
        let mut files = Files::default();
        files.commit("1".into(), vec![put("/a.md", "a")], 1);
        let mark = |readonly| Change::Mark {
            path: "/a.md".into(),
            readonly,
        };
        files.commit("2".into(), vec![mark(true)], 2);
        assert!(files.entries["/a.md"].readonly);
        let moved = Change::Move {
            from: "/a.md".into(),
            to: "/b.md".into(),
        };
        assert_eq!(
            files.commit("3".into(), vec![moved.clone()], 3)["refused"],
            "read_only"
        );
        files.commit("4".into(), vec![mark(false)], 4);
        assert_eq!(
            files.commit("5".into(), vec![moved], 5)["results"][0]["changed"],
            true
        );
        assert_eq!(
            files.commit("6".into(), vec![mark(true)], 6)["refused"],
            "missing"
        );
    }
}
