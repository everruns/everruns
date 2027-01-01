//! Same-volume COW primitive for a quiesced migration. No byte-copy fallback.
//! Publication is create-only; error/drop can remove only the exact private
//! staging inode this call created, never a source or replacement destination.
use std::{
    ffi::CString,
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
};

struct Pending {
    parent: File,
    name: CString,
    file: File,
}
impl Drop for Pending {
    fn drop(&mut self) {
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: owned live directory fd, NUL-terminated relative name and a
        // correctly sized output. No symlink following or unchecked unlink.
        let found = unsafe {
            libc::fstatat(
                self.parent.as_raw_fd(),
                self.name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if found != 0 {
            return;
        }
        // SAFETY: successful fstatat initialized the output above.
        let stat = unsafe { stat.assume_init() };
        #[cfg(target_os = "macos")]
        let device = stat.st_dev as u64;
        #[cfg(not(target_os = "macos"))]
        let device = stat.st_dev;
        if let Ok(meta) = self.file.metadata()
            && device == meta.dev()
            && stat.st_ino == meta.ino()
        {
            // SAFETY: the inode identity above is the owned staging file.
            // Its parent is private throughout the caller's migration lease.
            unsafe {
                libc::unlinkat(self.parent.as_raw_fd(), self.name.as_ptr(), 0);
            }
        }
    }
}
#[cfg(target_os = "macos")]
fn opened(parent: &File, name: &CString, writable: bool) -> io::Result<File> {
    // SAFETY: both arguments are owned and live through openat.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            (if writable {
                libc::O_RDWR
            } else {
                libc::O_RDONLY
            }) | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[cfg(test)]
pub(super) fn cow_file(source: &File, parent: &File, leaf: &str) -> anyhow::Result<File> {
    cow_file_sync(source, parent, leaf, true)
}

fn cow_file_sync(
    source: &File,
    parent: &File,
    leaf: &str,
    sync_parent: bool,
) -> anyhow::Result<File> {
    anyhow::ensure!(
        !leaf.is_empty() && !matches!(leaf, "." | "..") && !leaf.contains('/'),
        "migration destination is not a single object leaf"
    );
    let leaf = CString::new(leaf)?;
    let before = source.metadata()?;
    let target = parent.metadata()?;
    // SAFETY: geteuid has no arguments or pointer preconditions.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        target.uid() == uid && target.mode() & 0o077 == 0,
        "migration target directory must be owned and private"
    );
    anyhow::ensure!(
        before.is_file() && target.is_dir() && before.dev() == target.dev(),
        "migration COW requires a regular source on the target volume"
    );
    let temporary = CString::new(format!(".migration-clone-{}", uuid::Uuid::new_v4()))?;
    #[cfg(target_os = "linux")]
    let pending = {
        // SAFETY: private owned directory, relative fresh name, mode used with CREATE.
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                temporary.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let pending = Pending {
            parent: parent.try_clone()?,
            name: temporary,
            file: unsafe { File::from_raw_fd(fd) },
        };
        // FICLONE is atomic COW cloning; unsupported filesystems fail closed.
        // SAFETY: both fds are live regular files, destination exclusively owned.
        if unsafe {
            libc::ioctl(
                pending.file.as_raw_fd(),
                0x40049409 as libc::c_ulong,
                source.as_raw_fd(),
            )
        } != 0
        {
            return Err(io::Error::last_os_error().into());
        }
        pending
    };
    #[cfg(target_os = "macos")]
    let pending = {
        // CLONE_NOOWNERCOPY: the new private file belongs to the migration uid.
        // SAFETY: live source/directory fds and an owned NUL-terminated fresh name.
        if unsafe {
            libc::fclonefileat(
                source.as_raw_fd(),
                parent.as_raw_fd(),
                temporary.as_ptr(),
                2,
            )
        } != 0
        {
            return Err(io::Error::last_os_error().into());
        }
        Pending {
            parent: parent.try_clone()?,
            // APFS preserves source mode. A read-only immutable source must
            // first yield an owned read descriptor; fchmod below changes only
            // this private clone before its writable descriptor is opened.
            file: opened(parent, &temporary, false)?,
            name: temporary,
        }
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    anyhow::bail!("migration COW is not qualified on this platform");
    anyhow::ensure!(
        pending.file.metadata()?.ino() != before.ino(),
        "COW unexpectedly aliases the source inode"
    );
    pending
        .file
        .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    pending
        .file
        .set_times(std::fs::FileTimes::new().set_modified(before.modified()?))?;
    pending.file.sync_all()?;
    let after = source.metadata()?;
    anyhow::ensure!(
        after.dev() == before.dev()
            && after.ino() == before.ino()
            && after.len() == before.len()
            && after.mtime() == before.mtime()
            && after.mtime_nsec() == before.mtime_nsec(),
        "migration source changed while cloning"
    );
    #[cfg(target_os = "macos")]
    let result = {
        let writable = opened(parent, &pending.name, true)?;
        let held = pending.file.metadata()?;
        let next = writable.metadata()?;
        anyhow::ensure!(
            (held.dev(), held.ino()) == (next.dev(), next.ino()),
            "owned COW clone changed before writable open"
        );
        writable
    };
    #[cfg(not(target_os = "macos"))]
    let result = pending.file.try_clone()?;
    // SAFETY: both names live in the private held directory. linkat never
    // replaces an existing destination; the only unlink is the owned temp.
    if unsafe {
        libc::linkat(
            parent.as_raw_fd(),
            pending.name.as_ptr(),
            parent.as_raw_fd(),
            leaf.as_ptr(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    if sync_parent {
        parent.sync_all()?;
    }
    drop(pending);
    if sync_parent {
        parent.sync_all()?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::os::unix::fs::OpenOptionsExt;
    #[test]
    fn cow_preserves_source_and_mtime_and_never_replaces_destination() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let source = dir.path().join("source");
        let expected = vec![19; 256 << 10];
        std::fs::write(&source, &expected).unwrap();
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o400)).unwrap();
        let source = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&source)
            .unwrap();
        let parent = File::open(dir.path()).unwrap();
        let result = cow_file(&source, &parent, "clone");
        #[cfg(target_os = "linux")]
        if let Err(error) = &result {
            // The ordinary CI root may lack reflink. This still tests refusal,
            // not a silently substituted byte copy. XFS positive qualification
            // is a separate required migration gate.
            if error.downcast_ref::<io::Error>().is_some_and(|e| {
                matches!(
                    e.raw_os_error(),
                    Some(libc::EOPNOTSUPP | libc::ENOTTY | libc::EXDEV)
                )
            }) {
                assert!(!dir.path().join("clone").exists());
                assert_eq!(std::fs::read(dir.path().join("source")).unwrap(), expected);
                return;
            }
        }
        let mut clone = result.unwrap();
        assert_eq!(source.metadata().unwrap().mode() & 0o777, 0o400);
        assert_eq!(clone.metadata().unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            clone.metadata().unwrap().modified().unwrap(),
            source.metadata().unwrap().modified().unwrap()
        );
        let mut bytes = Vec::new();
        clone.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, expected);
        clone.seek(SeekFrom::Start(0)).unwrap();
        clone.write_all(b"changed").unwrap();
        clone.sync_all().unwrap();
        assert_eq!(std::fs::read(dir.path().join("source")).unwrap(), expected);
        assert!(cow_file(&source, &parent, "clone").is_err());
        assert!(
            std::fs::read(dir.path().join("clone"))
                .unwrap()
                .starts_with(b"changed")
        );
        assert!(cow_file(&source, &parent, "../escape").is_err());
        assert!(!std::fs::read_dir(dir.path()).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".migration-clone-")
        }));
    }
}

/// Bounded quiesced metadata walk. It does not establish writer exclusion; the
/// migration caller must retain the stock-process lease throughout and must
/// never expose the partial target. Source bytes are cloned by the qualified
/// primitive above, not read/copied through userspace.
#[derive(Debug, Default)]
pub(super) struct TreeCopy {
    pub files: u64,
    pub directories: u64,
    pub logical_bytes: u64,
}
pub(super) fn cow_tree_into(
    source: &std::path::Path,
    target: &std::path::Path,
    skip_root: &[&str],
    max_files: u64,
    max_bytes: u64,
) -> anyhow::Result<TreeCopy> {
    let source = source.canonicalize()?;
    let target = target.canonicalize()?;
    anyhow::ensure!(
        source != target
            && max_files > 0
            && max_files <= 200_000
            && max_bytes > 0
            && max_bytes <= (200u64 << 30),
        "migration tree bounds or target invalid"
    );
    let source_fd = File::open(&source)?;
    let target_fd = File::open(&target)?;
    let tm = target_fd.metadata()?;
    // SAFETY: geteuid has no pointer or caller preconditions.
    let uid = unsafe { libc::geteuid() };
    anyhow::ensure!(
        tm.is_dir() && tm.uid() == uid && tm.mode() & 0o077 == 0,
        "migration tree target must be private and owned"
    );
    if target.starts_with(&source) {
        anyhow::ensure!(
            target.parent() == Some(source.as_path())
                && target
                    .file_name()
                    .is_some_and(|n| skip_root.iter().any(|s| n == std::ffi::OsStr::new(s))),
            "nested migration target must be explicitly excluded at source root"
        );
    }
    super::filesystem::require_native(&source_fd)?;
    anyhow::ensure!(
        source_fd.metadata()?.dev() == target_fd.metadata()?.dev(),
        "migration tree must stay on the qualified volume"
    );
    let mut result = TreeCopy::default();
    walk(
        &source,
        &target,
        skip_root,
        0,
        max_files,
        max_bytes,
        &mut result,
    )?;
    target_fd.sync_all()?;
    Ok(result)
}
fn walk(
    source: &std::path::Path,
    target: &std::path::Path,
    skip: &[&str],
    depth: usize,
    max_files: u64,
    max_bytes: u64,
    result: &mut TreeCopy,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        depth <= 32 && result.directories <= 20_000,
        "migration directory bound exceeded"
    );
    let before = std::fs::symlink_metadata(source)?;
    anyhow::ensure!(
        before.is_dir() && !before.file_type().is_symlink(),
        "migration directory is not a real directory"
    );
    let directory = File::open(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        if depth == 0 && skip.iter().any(|x| name == std::ffi::OsStr::new(x)) {
            continue;
        }
        let src = entry.path();
        let meta = std::fs::symlink_metadata(&src)?;
        anyhow::ensure!(
            !meta.file_type().is_symlink(),
            "migration tree contains a symlink"
        );
        if meta.is_dir() {
            result.directories = result
                .directories
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("directory counter overflow"))?;
            let dest = target.join(&name);
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&dest)?;
            walk(&src, &dest, skip, depth + 1, max_files, max_bytes, result)?;
        } else {
            anyhow::ensure!(
                meta.is_file(),
                "migration tree contains a nonregular object"
            );
            result.files = result
                .files
                .checked_add(1)
                .filter(|n| *n <= max_files)
                .ok_or_else(|| anyhow::anyhow!("migration file bound exceeded"))?;
            result.logical_bytes = result
                .logical_bytes
                .checked_add(meta.len())
                .filter(|n| *n <= max_bytes)
                .ok_or_else(|| anyhow::anyhow!("migration logical-byte bound exceeded"))?;
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(&src)?;
            let opened = file.metadata()?;
            anyhow::ensure!(
                opened.dev() == meta.dev()
                    && opened.ino() == meta.ino()
                    && opened.len() == meta.len(),
                "migration source changed during open"
            );
            let leaf = name
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("migration object name is not UTF-8"))?;
            // The whole private tree is unpublished until this walk returns.
            // Each file still fsyncs data/attributes. One bottom-up directory
            // fsync below durably publishes all its links and temp unlinks;
            // two parent fsyncs per file add no tree-level crash guarantee.
            cow_file_sync(&file, &directory, leaf, false)?;
        }
    }
    let after = std::fs::symlink_metadata(source)?;
    anyhow::ensure!(
        after.is_dir()
            && before.dev() == after.dev()
            && before.ino() == after.ino()
            && before.mtime() == after.mtime()
            && before.mtime_nsec() == after.mtime_nsec(),
        "migration directory changed; no stable source selection"
    );
    directory.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tree_tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, symlink};
    #[test]
    fn quiesced_tree_is_independent_bounded_and_never_recurses_into_target_or_old_archives() {
        let source = tempfile::tempdir().unwrap();
        std::fs::create_dir(source.path().join("packs")).unwrap();
        std::fs::write(source.path().join("packs/one"), b"preserved").unwrap();
        std::fs::create_dir(source.path().join("shards")).unwrap();
        std::fs::write(
            source.path().join("shards/old"),
            b"old history stays at source",
        )
        .unwrap();
        let target = source.path().join("new");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&target)
            .unwrap();
        let result = cow_tree_into(source.path(), &target, &["new", "shards"], 10, 4096);
        #[cfg(target_os = "linux")]
        if let Err(error) = &result
            && error.downcast_ref::<io::Error>().is_some_and(|e| {
                matches!(
                    e.raw_os_error(),
                    Some(libc::EOPNOTSUPP | libc::ENOTTY | libc::EXDEV)
                )
            })
        {
            assert_eq!(
                std::fs::read(source.path().join("packs/one")).unwrap(),
                b"preserved"
            );
            assert!(!target.join("packs/one").exists());
            return;
        }
        let result = result.unwrap();
        assert_eq!(result.files, 1);
        assert_eq!(result.logical_bytes, 9);
        assert!(!target.join("shards").exists());
        std::fs::write(target.join("packs/one"), b"new").unwrap();
        assert_eq!(
            std::fs::read(source.path().join("packs/one")).unwrap(),
            b"preserved"
        );
        assert!(cow_tree_into(source.path(), &target, &["shards"], 10, 4096).is_err());
    }
    #[test]
    fn symlink_and_byte_limit_fail_without_touching_source() {
        for link in [false, true] {
            let source = tempfile::tempdir().unwrap();
            let target = tempfile::tempdir().unwrap();
            std::fs::set_permissions(target.path(), std::fs::Permissions::from_mode(0o700))
                .unwrap();
            if link {
                symlink("/", source.path().join("reject")).unwrap();
            } else {
                std::fs::write(source.path().join("keep"), b"1234").unwrap();
            }
            assert!(cow_tree_into(source.path(), target.path(), &[], 10, 3).is_err());
            assert_eq!(std::fs::read_dir(source.path()).unwrap().count(), 1);
        }
    }
}

#[cfg(test)]
mod offline_tree {
    use super::*;
    #[test]
    fn offline_verified_nonhistory_tree_cow_is_bounded() {
        let Some(root) = std::env::var_os("EVERRUNS_OFFLINE_COW_ROOT") else {
            return;
        };
        let root = std::path::PathBuf::from(root).canonicalize().unwrap();
        assert!(root.metadata().unwrap().mode() & 0o077 == 0);
        let receipt: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join("full-restore-receipt.json")).unwrap())
                .unwrap();
        assert_eq!(receipt["returncode"], 0);
        let target = root.join("native-data-clone");
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&target)
            .unwrap();
        let started = std::time::Instant::now();
        let source = root.join("legacy-full");
        let copied = cow_tree_into(&source, &target, &["shards"], 100_000, 50 << 30).unwrap();
        println!(
            "{}",
            serde_json::json!({"kind":"offline-cow-data-only","files":copied.files,"directories":copied.directories,"logical_bytes":copied.logical_bytes,"elapsed_ms":started.elapsed().as_millis(),"source_payload_reads":0,"history_original_preserved":true,"native_activation":false})
        );
    }
}
