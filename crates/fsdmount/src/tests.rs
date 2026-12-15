#![allow(clippy::unwrap_used, clippy::expect_used)]

//! [`Fs`] against an in-memory service. The real service is exercised in
//! `crates/agentd-testkit/tests/fsd_mount.rs`.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

#[derive(Default)]
struct Fake {
    files: Mutex<BTreeMap<String, (Vec<u8>, bool)>>,
    dirs: Mutex<Vec<String>>,
    trees: AtomicUsize,
    writes: AtomicUsize,
    fail: Mutex<Option<RemoteError>>,
}

impl Fake {
    fn with(files: &[(&str, &str)]) -> Self {
        let fake = Fake::default();
        for (path, body) in files {
            fake.files
                .lock()
                .unwrap()
                .insert(path.to_string(), (body.as_bytes().to_vec(), false));
        }
        fake
    }

    fn body(&self, path: &str) -> Option<String> {
        self.files
            .lock()
            .unwrap()
            .get(path)
            .map(|(b, _)| String::from_utf8_lossy(b).into_owned())
    }

    fn failed(&self) -> Result<(), RemoteError> {
        match self.fail.lock().unwrap().clone() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Remote for Fake {
    fn tree(&self) -> Result<Vec<TreeEntry>, RemoteError> {
        self.failed()?;
        self.trees.fetch_add(1, Ordering::SeqCst);
        let mut out: Vec<TreeEntry> = self
            .files
            .lock()
            .unwrap()
            .iter()
            .map(|(path, (body, readonly))| TreeEntry {
                path: path.clone(),
                dir: false,
                readonly: *readonly,
                size: body.len() as u64,
                version: 1,
                updated_ms: 1_700_000_000_000,
            })
            .collect();
        out.extend(
            self.dirs
                .lock()
                .unwrap()
                .iter()
                .map(|d| TreeEntry::folder(d)),
        );
        Ok(out)
    }

    fn read(&self, path: &str) -> Result<Bytes, RemoteError> {
        self.failed()?;
        self.files
            .lock()
            .unwrap()
            .get(path)
            .map(|(b, _)| Bytes::copy_from_slice(b))
            .ok_or(RemoteError {
                status: Some(404),
                message: "not found".into(),
            })
    }

    fn write(&self, path: &str, bytes: Bytes) -> Result<(), RemoteError> {
        self.failed()?;
        self.writes.fetch_add(1, Ordering::SeqCst);
        let mut files = self.files.lock().unwrap();
        if files.get(path).is_some_and(|(_, ro)| *ro) {
            return Err(RemoteError {
                status: Some(403),
                message: "read-only".into(),
            });
        }
        files.insert(path.into(), (bytes.to_vec(), false));
        Ok(())
    }

    fn delete(&self, path: &str, _recursive: bool) -> Result<(), RemoteError> {
        self.failed()?;
        let removed = self.files.lock().unwrap().remove(path).is_some();
        let mut dirs = self.dirs.lock().unwrap();
        let had = dirs.len();
        dirs.retain(|d| d != path);
        if removed || dirs.len() != had {
            Ok(())
        } else {
            Err(RemoteError {
                status: Some(404),
                message: "not found".into(),
            })
        }
    }

    fn mkdir(&self, path: &str) -> Result<(), RemoteError> {
        self.failed()?;
        self.dirs.lock().unwrap().push(path.into());
        Ok(())
    }

    fn rename(&self, from: &str, to: &str, no_replace: bool) -> Result<(), RemoteError> {
        self.failed()?;
        let mut files = self.files.lock().unwrap();
        if no_replace && files.contains_key(to) {
            return Err(RemoteError {
                status: Some(409),
                message: "already exists".into(),
            });
        }
        let body = files.remove(from).ok_or(RemoteError {
            status: Some(404),
            message: "not found".into(),
        })?;
        files.insert(to.into(), body);
        Ok(())
    }
}

fn names(nodes: &[Node]) -> Vec<&str> {
    nodes.iter().map(|n| n.path.as_str()).collect()
}

#[test]
fn lists_files_and_implied_folders() {
    let fs = Fs::new(Fake::with(&[
        ("/notes.md", "hi"),
        ("/outputs/a/report.txt", "r"),
    ]));
    assert_eq!(names(&fs.readdir(ROOT).unwrap()), ["/notes.md", "/outputs"]);
    let outputs = fs.lookup(ROOT, "outputs").unwrap();
    assert!(outputs.dir);
    let a = fs.lookup(outputs.ino, "a").unwrap();
    assert_eq!(
        names(&fs.readdir(a.ino).unwrap()),
        ["/outputs/a/report.txt"]
    );
    assert_eq!(fs.lookup(ROOT, "notes.md").unwrap().size, 2);
    assert_eq!(fs.lookup(ROOT, "missing").unwrap_err(), libc::ENOENT);
    let note = fs.lookup(ROOT, "notes.md").unwrap();
    assert_eq!(fs.readdir(note.ino).unwrap_err(), libc::ENOTDIR);
}

#[test]
fn inodes_are_stable_across_listings() {
    let fs = Fs::new(Fake::with(&[("/a.txt", "1")]));
    let first = fs.lookup(ROOT, "a.txt").unwrap().ino;
    fs.invalidate();
    assert_eq!(fs.lookup(ROOT, "a.txt").unwrap().ino, first);
    assert_eq!(fs.getattr(first).unwrap().path, "/a.txt");
}

#[test]
fn listing_is_cached_until_this_mount_changes_something() {
    let fs = Fs::new(Fake::with(&[("/a.txt", "1")]));
    fs.readdir(ROOT).unwrap();
    fs.lookup(ROOT, "a.txt").unwrap();
    fs.lookup(ROOT, "b.txt").unwrap_err();
    assert_eq!(fs.remote.trees.load(Ordering::SeqCst), 1);
    let (_, fh) = fs.create(ROOT, "b.txt").unwrap();
    fs.release(fh).unwrap();
    // The new file shows at once: the listing was dropped.
    assert!(fs.lookup(ROOT, "b.txt").is_ok());
    assert_eq!(fs.remote.trees.load(Ordering::SeqCst), 2);
}

#[test]
fn others_writes_show_after_the_ttl() {
    let fs = Fs::new(Fake::with(&[]));
    assert!(fs.readdir(ROOT).unwrap().is_empty());
    fs.remote
        .write("/from-tool.txt", Bytes::from_static(b"x"))
        .unwrap();
    std::thread::sleep(TREE_TTL + Duration::from_millis(50));
    assert_eq!(names(&fs.readdir(ROOT).unwrap()), ["/from-tool.txt"]);
}

#[test]
fn reads_whole_file_once_per_open() {
    let fs = Fs::new(Fake::with(&[("/a.txt", "hello world")]));
    let ino = fs.lookup(ROOT, "a.txt").unwrap().ino;
    let fh = fs.open(ino, false).unwrap();
    assert_eq!(fs.read(fh, 0, 5).unwrap(), b"hello");
    assert_eq!(fs.read(fh, 6, 100).unwrap(), b"world");
    assert!(fs.read(fh, 100, 10).unwrap().is_empty());
    fs.release(fh).unwrap();
    // Nothing changed, nothing stored.
    assert_eq!(fs.remote.writes.load(Ordering::SeqCst), 0);
}

#[test]
fn writes_are_stored_whole_on_flush_and_release() {
    let fs = Fs::new(Fake::with(&[("/a.txt", "hello world")]));
    let ino = fs.lookup(ROOT, "a.txt").unwrap().ino;
    let fh = fs.open(ino, false).unwrap();
    fs.write(fh, 6, b"there").unwrap();
    // Not stored yet, but the writer sees the open size.
    assert_eq!(fs.remote.body("/a.txt").unwrap(), "hello world");
    fs.write(fh, 11, b"!").unwrap();
    assert_eq!(fs.getattr(ino).unwrap().size, 12);
    fs.flush(fh).unwrap();
    assert_eq!(fs.remote.body("/a.txt").unwrap(), "hello there!");
    // A second flush with no change stores nothing.
    fs.flush(fh).unwrap();
    assert_eq!(fs.remote.writes.load(Ordering::SeqCst), 1);
    fs.write(fh, 0, b"J").unwrap();
    fs.release(fh).unwrap();
    assert_eq!(fs.remote.body("/a.txt").unwrap(), "Jello there!");
    assert_eq!(fs.read(fh, 0, 1).unwrap_err(), libc::EBADF);
}

#[test]
fn open_with_truncate_and_truncate_without_handle() {
    let fs = Fs::new(Fake::with(&[("/a.txt", "old contents")]));
    let ino = fs.lookup(ROOT, "a.txt").unwrap().ino;
    let fh = fs.open(ino, true).unwrap();
    fs.write(fh, 0, b"new").unwrap();
    fs.release(fh).unwrap();
    assert_eq!(fs.remote.body("/a.txt").unwrap(), "new");
    fs.truncate(ino, None, 1).unwrap();
    assert_eq!(fs.remote.body("/a.txt").unwrap(), "n");
    fs.truncate(ino, None, 0).unwrap();
    assert_eq!(fs.remote.body("/a.txt").unwrap(), "");
}

#[test]
fn create_stores_an_empty_file_at_once() {
    let fs = Fs::new(Fake::with(&[]));
    let (node, fh) = fs.create(ROOT, "new.txt").unwrap();
    assert_eq!((node.size, node.dir), (0, false));
    assert_eq!(fs.remote.body("/new.txt").unwrap(), "");
    fs.write(fh, 0, b"abc").unwrap();
    fs.release(fh).unwrap();
    assert_eq!(fs.remote.body("/new.txt").unwrap(), "abc");
    assert_eq!(fs.create(ROOT, "..").unwrap_err(), libc::EINVAL);
    assert_eq!(fs.create(ROOT, "a/b").unwrap_err(), libc::EINVAL);
}

#[test]
fn read_only_files_refuse_truncate_and_report_the_service_error() {
    let fake = Fake::with(&[("/attachments/in.pdf", "pdf")]);
    fake.files
        .lock()
        .unwrap()
        .get_mut("/attachments/in.pdf")
        .unwrap()
        .1 = true;
    let fs = Fs::new(fake);
    let dir = fs.lookup(ROOT, "attachments").unwrap();
    let node = fs.lookup(dir.ino, "in.pdf").unwrap();
    assert!(node.readonly);
    assert_eq!(fs.open(node.ino, true).unwrap_err(), libc::EACCES);
    let fh = fs.open(node.ino, false).unwrap();
    fs.write(fh, 0, b"x").unwrap();
    assert_eq!(fs.release(fh).unwrap_err(), libc::EACCES);
    assert_eq!(fs.remote.body("/attachments/in.pdf").unwrap(), "pdf");
}

#[test]
fn folders_mkdir_rmdir() {
    let fs = Fs::new(Fake::with(&[("/full/a.txt", "a")]));
    let made = fs.mkdir(ROOT, "empty").unwrap();
    assert!(made.dir);
    assert_eq!(fs.mkdir(ROOT, "empty").unwrap_err(), libc::EEXIST);
    assert_eq!(fs.rmdir(ROOT, "full").unwrap_err(), libc::ENOTEMPTY);
    assert_eq!(fs.unlink(ROOT, "full").unwrap_err(), libc::EISDIR);
    let full = fs.lookup(ROOT, "full").unwrap();
    assert_eq!(fs.rmdir(full.ino, "a.txt").unwrap_err(), libc::ENOTDIR);
    fs.rmdir(ROOT, "empty").unwrap();
    assert_eq!(fs.lookup(ROOT, "empty").unwrap_err(), libc::ENOENT);
    fs.unlink(full.ino, "a.txt").unwrap();
    assert!(fs.remote.body("/full/a.txt").is_none());
}

#[test]
fn rename_moves_files_replaces_targets_and_refuses_folders() {
    let fs = Fs::new(Fake::with(&[
        ("/a.txt", "a"),
        ("/b.txt", "b"),
        ("/d/x", "x"),
    ]));
    let a = fs.lookup(ROOT, "a.txt").unwrap().ino;
    let fh = fs.open(a, false).unwrap();
    assert_eq!(
        fs.rename_with(ROOT, "a.txt", ROOT, "b.txt", true),
        Err(libc::EEXIST)
    );
    assert_eq!(fs.remote.body("/b.txt").as_deref(), Some("b"));
    let old = fs.open(fs.stat("/b.txt").unwrap().ino, false).unwrap();
    fs.write(old, 0, b"another").unwrap();
    fs.rename(ROOT, "a.txt", ROOT, "b.txt").unwrap();
    fs.release(old).unwrap();
    assert_eq!(fs.remote.body("/b.txt").unwrap(), "a");
    assert!(fs.remote.body("/a.txt").is_none());
    // Same inode, and the open handle writes to the new path.
    assert_eq!(fs.lookup(ROOT, "b.txt").unwrap().ino, a);
    fs.write(fh, 1, b"!").unwrap();
    fs.release(fh).unwrap();
    assert_eq!(fs.remote.body("/b.txt").unwrap(), "a!");
    assert_eq!(fs.rename(ROOT, "d", ROOT, "e").unwrap_err(), libc::EXDEV);
    assert_eq!(
        fs.rename(ROOT, "b.txt", ROOT, "d").unwrap_err(),
        libc::EISDIR
    );
}

#[test]
fn service_errors_become_errnos() {
    let cases = [
        (Some(404), "", libc::ENOENT),
        (Some(401), "", libc::EACCES),
        (Some(413), "", libc::EFBIG),
        (Some(409), "", libc::EBUSY),
        (Some(400), "session files are full: quota", libc::ENOSPC),
        (Some(400), "a file is at most 256 MiB", libc::EFBIG),
        (Some(400), "bad path", libc::EINVAL),
        (None, "connection refused", libc::EIO),
        (Some(500), "boom", libc::EIO),
    ];
    for (status, message, errno) in cases {
        let error = RemoteError {
            status,
            message: message.into(),
        };
        assert_eq!(error.errno(), errno, "{status:?} {message}");
    }
    let fs = Fs::new(Fake::with(&[("/a.txt", "a")]));
    *fs.remote.fail.lock().unwrap() = Some(RemoteError {
        status: None,
        message: "timeout".into(),
    });
    assert_eq!(fs.readdir(ROOT).unwrap_err(), libc::EIO);
}

#[test]
fn failed_rename_does_not_unlink_the_destination() {
    let fs = Fs::new(Fake::with(&[("/tmp", "new"), ("/dest", "old")]));
    // The source disappears after lookup, before the server handles the move.
    fs.stat("/tmp").unwrap();
    fs.remote.delete("/tmp", false).unwrap();
    assert_eq!(fs.rename(ROOT, "tmp", ROOT, "dest"), Err(libc::ENOENT));
    assert_eq!(fs.remote.body("/dest").as_deref(), Some("old"));
}

#[test]
fn oversized_writes_and_truncates_fail_before_loading_or_allocating() {
    let fs = Fs::new(Fake::with(&[("/a", "old")]));
    let ino = fs.stat("/a").unwrap().ino;
    let fh = fs.open(ino, false).unwrap();
    let limit = 256 * 1024 * 1024;
    for offset in [limit, u64::MAX] {
        assert_eq!(fs.write(fh, offset, b"x"), Err(libc::EFBIG));
    }
    assert_eq!(fs.truncate(ino, Some(fh), limit + 1), Err(libc::EFBIG));
    assert_eq!(fs.truncate(ino, None, u64::MAX), Err(libc::EFBIG));
    assert!(fs.lock().handles[&fh].data.is_none());
    fs.release(fh).unwrap();
    assert_eq!(fs.remote.writes.load(Ordering::SeqCst), 0);
}

#[test]
fn reopening_shares_clean_bytes_but_edits_are_private_and_flush_can_retry() {
    let fs = Fs::new(Fake::with(&[("/a", "old")]));
    let ino = fs.stat("/a").unwrap().ino;
    let fh = fs.open(ino, false).unwrap();
    assert_eq!(fs.read(fh, 0, 3).unwrap(), b"old");
    fs.release(fh).unwrap();
    let fh = fs.open(ino, false).unwrap();
    let reader = fs.open(ino, false).unwrap();
    *fs.remote.fail.lock().unwrap() = Some(RemoteError {
        status: None,
        message: "offline".into(),
    });
    fs.write(fh, 0, b"new").unwrap();
    assert_eq!(fs.read(reader, 0, 3).unwrap(), b"old");
    assert_eq!(fs.flush(fh), Err(libc::EIO));
    *fs.remote.fail.lock().unwrap() = None;
    fs.release(fh).unwrap();
    fs.release(reader).unwrap();
    let fh = fs.open(ino, false).unwrap();
    assert_eq!(fs.read(fh, 0, 3).unwrap(), b"new");
}

#[test]
fn aggregate_budget_is_released_on_close_and_cache_expires() {
    let fs = Fs::new(Fake::with(&[("/a", "old")]));
    let ino = fs.stat("/a").unwrap().ino;
    let fh = fs.open(ino, false).unwrap();
    fs.read(fh, 0, 3).unwrap();
    assert_eq!(fs.lock().buffered, 3);
    fs.release(fh).unwrap();
    assert_eq!(fs.lock().buffered, 0);
    fs.remote.write("/a", Bytes::from_static(b"new")).unwrap();
    fs.lock().tree.as_mut().unwrap().at -= TREE_TTL;
    let fh = fs.open(ino, false).unwrap();
    assert_eq!(fs.read(fh, 0, 3).unwrap(), b"new");
    let mut state = State::default();
    state.charge(0, OPEN_BYTES_MAX).unwrap();
    assert_eq!(state.charge(0, 1), Err(libc::ENOMEM));
    assert_eq!(state.buffered, OPEN_BYTES_MAX);
}
