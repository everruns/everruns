//! Session-scoped ownership of host shell process groups. A child commits its
//! identity before exec, closing the host-crash gap between spawn and tracking.
use everruns_contracts::typed_id::SessionId;
use std::io;
use std::ops::{Deref, DerefMut};
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
use tokio::process::{Child, Command};

pub(super) struct OwnedChild {
    child: Child,
    #[cfg(target_os = "linux")]
    settled: bool,
    #[cfg(target_os = "linux")]
    pid: Option<u32>,
    #[cfg(target_os = "linux")]
    marker: PathBuf,
}
impl Deref for OwnedChild {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}
impl DerefMut for OwnedChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}
impl OwnedChild {
    pub(super) fn settled(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.settled = true;
        }
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        {
            if !self.settled {
                let _ = stop_marker(&self.marker);
            } else if let Some(pid) = self.pid {
                // Keep the guard only while background descendants still own
                // the group. It reserves this group ID after the shell exits.
                if let Ok(identity) = read_identity(&self.marker)
                    && !has_descendants(pid, identity[2] as u32).unwrap_or(true)
                {
                    let _ = stop_marker(&self.marker);
                }
            }
        }
    }
}

pub(super) fn spawn(command: &mut Command, session: SessionId) -> io::Result<OwnedChild> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;
        let directory = directory(session)?;
        let closed =
            std::ffi::CString::new(directory.join("closed").as_os_str().as_encoded_bytes())
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "invalid command journal path")
                })?;
        if directory.join("closed").exists() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "thread is closed",
            ));
        }
        let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        let marker = directory.join(format!("{}-{}", boot.trim(), uuid::Uuid::new_v4()));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&marker)?;
        // The lock spans marker creation through the pre-exec handshake.
        // Recovery must not mistake an in-progress write for a failed spawn.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == -1 {
            return Err(io::Error::last_os_error());
        }
        let guard_marker = std::ffi::CString::new(marker.as_os_str().as_encoded_bytes())
            .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
        let (ready_read, ready_write) = std::os::unix::net::UnixStream::pair()?;
        let max_fd = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) }.max(1024);
        // SAFETY: after fork these branches use only async-signal-safe syscalls
        // and allocation-free parsing. The guard closes inherited descriptors
        // (including Rust's exec-error pipe) before acknowledging readiness.
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                let leader = self_identity()?;
                let guard = libc::fork();
                if guard == -1 {
                    return Err(io::Error::last_os_error());
                }
                if guard == 0 {
                    let result = (|| -> io::Result<()> {
                        let guard = self_identity()?;
                        let mut identity = [0u8; 32];
                        for (bytes, value) in identity
                            .as_chunks_mut::<8>()
                            .0
                            .iter_mut()
                            .zip([leader.0, leader.1, guard.0, guard.1])
                        {
                            bytes.copy_from_slice(&value.to_le_bytes());
                        }
                        if libc::write(file.as_raw_fd(), identity.as_ptr().cast(), identity.len())
                            != identity.len() as isize
                            || libc::fsync(file.as_raw_fd()) == -1
                        {
                            return Err(io::Error::last_os_error());
                        }
                        if libc::dup2(ready_write.as_raw_fd(), 0) == -1 {
                            return Err(io::Error::last_os_error());
                        }
                        if libc::syscall(libc::SYS_close_range, 1u32, u32::MAX, 0u32) == -1 {
                            for fd in 1..max_fd {
                                libc::close(fd as i32);
                            }
                        }
                        if libc::write(0, b"!".as_ptr().cast(), 1) != 1 {
                            return Err(io::Error::last_os_error());
                        }
                        libc::close(0);
                        loop {
                            let interval = libc::timespec {
                                tv_sec: 1,
                                tv_nsec: 0,
                            };
                            libc::nanosleep(&interval, std::ptr::null_mut());
                            if !guard_has_members(leader.0 as i32, guard.0 as i32).unwrap_or(true) {
                                let fd = libc::open(
                                    guard_marker.as_ptr(),
                                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
                                );
                                if fd >= 0 {
                                    if libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) == 0 {
                                        libc::unlink(guard_marker.as_ptr());
                                        libc::_exit(0);
                                    }
                                    libc::close(fd);
                                }
                            }
                        }
                    })();
                    let _ = result;
                    libc::_exit(1);
                }
                let mut poll = libc::pollfd {
                    fd: ready_read.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let mut byte = [0u8; 1];
                if libc::poll(&mut poll, 1, 5000) <= 0
                    || libc::read(ready_read.as_raw_fd(), byte.as_mut_ptr().cast(), 1) != 1
                    || byte[0] != b'!'
                {
                    libc::kill(guard, libc::SIGKILL);
                    return Err(io::Error::from_raw_os_error(libc::EIO));
                }
                if libc::access(closed.as_ptr(), libc::F_OK) == 0 {
                    libc::kill(guard, libc::SIGKILL);
                    return Err(io::Error::from_raw_os_error(libc::ECANCELED));
                }
                if libc::flock(file.as_raw_fd(), libc::LOCK_UN) == -1 {
                    libc::kill(guard, libc::SIGKILL);
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        match command.spawn() {
            Ok(child) => Ok(OwnedChild {
                pid: child.id(),
                child,
                marker,
                settled: false,
            }),
            Err(error) => {
                let _ = stop_marker(&marker);
                let _ = std::fs::remove_file(marker);
                Err(error)
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = session;
        command.spawn().map(|child| OwnedChild { child })
    }
}

/// Stop only process groups journaled for this session. A reused PID or a
/// different boot never authorizes a signal. Daemons escaping the group are
/// outside the command ownership contract.
pub fn stop_session_commands(session: SessionId) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        let directory = directory(session)?;
        for entry in std::fs::read_dir(directory)? {
            let path = entry?.path();
            if path.file_name().is_some_and(|name| name == "closed") {
                continue;
            }
            stop_marker(&path)?;
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = session;
    }
    Ok(())
}

/// Fence future commands before cleaning a closed thread's groups.
pub fn close_session_commands(session: SessionId) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        std::fs::write(directory(session)?.join("closed"), [])?;
    }
    stop_session_commands(session)
}
/// Explicit thread reopen re-enables commands under the same identity.
pub fn reopen_session_commands(session: SessionId) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        match std::fs::remove_file(directory(session)?.join("closed")) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = session;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn directory(session: SessionId) -> io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    // THREAT[TM-BASH-035]: the private journal scopes cleanup by session and
    // validates kernel process identity before signaling a process group.
    let root = std::env::temp_dir().join(format!("everruns-command-owners-{}", unsafe {
        libc::geteuid()
    }));
    for directory in [&root, &root.join(session.to_string())] {
        match std::fs::DirBuilder::new().mode(0o700).create(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let metadata = std::fs::symlink_metadata(directory)?;
        if !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.permissions().mode() & 0o077 != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unsafe command ownership directory",
            ));
        }
    }
    Ok(root.join(session.to_string()))
}
#[cfg(target_os = "linux")]
fn start_time(stat: &[u8]) -> Option<u64> {
    let close = stat.iter().rposition(|b| *b == b')')?;
    let field = stat[close + 1..]
        .split(|b| b.is_ascii_whitespace())
        .filter(|f| !f.is_empty())
        .nth(19)?;
    field.iter().try_fold(0u64, |n, b| {
        if b.is_ascii_digit() {
            n.checked_mul(10)?.checked_add(u64::from(b - b'0'))
        } else {
            None
        }
    })
}
#[cfg(target_os = "linux")]
fn stop_marker(path: &Path) -> io::Result<()> {
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    if !path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(boot.trim()))
    {
        return std::fs::remove_file(path);
    }
    let (identity, _lock) = match read_identity_locked(path) {
        Ok(marker) => marker,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        // An incomplete marker cannot have passed the pre-exec handshake.
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            return std::fs::remove_file(path);
        }
        Err(error) => return Err(error),
    };
    let pid = i32::try_from(identity[0])
        .ok()
        .filter(|p| *p > 1)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid command owner"))?;
    let leader = process_matches(pid as u64, identity[1], pid)?;
    let guard = process_matches(identity[2], identity[3], pid)?;
    if !leader && !guard {
        // A missing leader alone is not proof: its old group may have gone
        // away and the ID may since belong to an unrelated session.
        return std::fs::remove_file(path);
    }
    if unsafe { libc::kill(-pid, libc::SIGKILL) } == -1
        && io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    {
        return Err(io::Error::last_os_error());
    }
    std::fs::remove_file(path).or_else(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(e)
        }
    })
}

#[cfg(target_os = "linux")]
fn read_identity(path: &Path) -> io::Result<[u64; 4]> {
    read_identity_locked(path).map(|(identity, _lock)| identity)
}
#[cfg(target_os = "linux")]
fn read_identity_locked(path: &Path) -> io::Result<([u64; 4], std::fs::File)> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    use std::os::fd::AsRawFd;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == -1 {
        return Err(io::Error::last_os_error());
    }
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid command marker",
        ));
    }
    let mut bytes = Vec::with_capacity(33);
    (&file).take(33).read_to_end(&mut bytes)?;
    if bytes.len() != 32 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "incomplete command marker",
        ));
    }
    let mut identity = [0u64; 4];
    for (value, bytes) in identity.iter_mut().zip(bytes.as_chunks::<8>().0.iter()) {
        *value = u64::from_le_bytes(*bytes);
    }
    Ok((identity, file))
}
#[cfg(target_os = "linux")]
fn process_matches(pid: u64, start: u64, group: i32) -> io::Result<bool> {
    if pid <= 1 || pid > i32::MAX as u64 {
        return Ok(false);
    }
    match std::fs::read(format!("/proc/{pid}/stat")) {
        Ok(stat) => Ok(is_live(&stat)
            && start_time(&stat) == Some(start)
            && process_group(&stat) == Some(group)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
#[cfg(target_os = "linux")]
fn process_group(stat: &[u8]) -> Option<i32> {
    let close = stat.iter().rposition(|b| *b == b')')?;
    std::str::from_utf8(
        stat[close + 1..]
            .split(|b| b.is_ascii_whitespace())
            .filter(|f| !f.is_empty())
            .nth(2)?,
    )
    .ok()?
    .parse()
    .ok()
}
#[cfg(target_os = "linux")]
fn has_descendants(group: u32, guard: u32) -> io::Result<bool> {
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == guard || pid == group {
            continue;
        }
        let stat = match std::fs::read(entry.path().join("stat")) {
            Ok(stat) => stat,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if is_live(&stat) && process_group(&stat) == Some(group as i32) {
            return Ok(true);
        }
    }
    Ok(false)
}
#[cfg(target_os = "linux")]
fn is_live(stat: &[u8]) -> bool {
    stat.iter().rposition(|b| *b == b')').is_some_and(|end| {
        stat[end + 1..]
            .split(|b| b.is_ascii_whitespace())
            .find(|s| !s.is_empty())
            != Some(b"Z")
    })
}
// The post-fork guard cannot allocate or take inherited locks. Read Linux's
// fixed getdents64 layout and proc stat files using only stack buffers/syscalls.
#[cfg(target_os = "linux")]
unsafe fn guard_has_members(group: i32, guard: i32) -> io::Result<bool> {
    unsafe {
        let fd = libc::open(
            c"/proc".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        );
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let result = (|| {
            let mut entries = [0u8; 4096];
            loop {
                let count = libc::syscall(
                    libc::SYS_getdents64,
                    fd,
                    entries.as_mut_ptr(),
                    entries.len(),
                );
                if count < 0 {
                    return Err(io::Error::last_os_error());
                }
                if count == 0 {
                    return Ok(false);
                }
                let mut offset = 0usize;
                while offset < count as usize {
                    if offset + 20 > count as usize {
                        return Err(io::Error::from_raw_os_error(libc::EINVAL));
                    }
                    let length =
                        u16::from_ne_bytes([entries[offset + 16], entries[offset + 17]]) as usize;
                    if length < 20 || offset + length > count as usize {
                        return Err(io::Error::from_raw_os_error(libc::EINVAL));
                    }
                    let name = &entries[offset + 19..offset + length];
                    let end = name
                        .iter()
                        .position(|b| *b == 0)
                        .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
                    let name = &name[..end];
                    offset += length;
                    if name.is_empty() || name.len() > 10 || !name.iter().all(u8::is_ascii_digit) {
                        continue;
                    }
                    let pid = name.iter().fold(0u64, |n, b| n * 10 + u64::from(b - b'0'));
                    if pid == guard as u64 {
                        continue;
                    }
                    let mut path = [0u8; 32];
                    path[..6].copy_from_slice(b"/proc/");
                    path[6..6 + name.len()].copy_from_slice(name);
                    path[6 + name.len()..11 + name.len()].copy_from_slice(b"/stat");
                    let stat_fd =
                        libc::open(path.as_ptr().cast(), libc::O_RDONLY | libc::O_CLOEXEC);
                    if stat_fd < 0 {
                        if io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) {
                            continue;
                        }
                        return Err(io::Error::last_os_error());
                    }
                    let mut stat = [0u8; 4096];
                    let count = libc::read(stat_fd, stat.as_mut_ptr().cast(), stat.len());
                    libc::close(stat_fd);
                    if count <= 0 {
                        continue;
                    }
                    let stat = &stat[..count as usize];
                    if is_live(stat) && process_group(stat) == Some(group) {
                        return Ok(true);
                    }
                }
            }
        })();
        libc::close(fd);
        result
    }
}
// Called only after fork: raw syscalls, stack buffers, no locks or allocation.
#[cfg(target_os = "linux")]
unsafe fn self_identity() -> io::Result<(u64, u64)> {
    unsafe {
        let fd = libc::open(c"/proc/self/stat".as_ptr(), libc::O_RDONLY);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut stat = [0u8; 4096];
        let length = libc::read(fd, stat.as_mut_ptr().cast(), stat.len());
        libc::close(fd);
        if length <= 0 {
            return Err(io::Error::last_os_error());
        }
        let start = start_time(&stat[..length as usize])
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        Ok((libc::getpid() as u64, start))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::Stdio;

    async fn background(session: SessionId, duration: &str) -> (OwnedChild, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let witness = root.path().join("pid");
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!(
                "sleep {duration} >/dev/null 2>&1 & echo $! > {}",
                witness.display()
            ))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = spawn(&mut command, session).unwrap();
        assert!(child.wait().await.unwrap().success());
        child.settled();
        let pid = std::fs::read_to_string(&witness).unwrap();
        let witness = root.path().join(pid.trim());
        // Only the PID is needed after the temporary fixture directory closes.
        (child, witness)
    }
    fn alive(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|s| s.rsplit_once(')').unwrap().1.split_whitespace().next() != Some("Z"))
    }
    #[tokio::test]
    async fn exited_shell_keeps_a_guard_for_background_cleanup_without_signaling_a_reused_group() {
        let session = SessionId::new();
        let (child, witness) = background(session, "300").await;
        let pid: u32 = witness
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        let identity = read_identity(&child.marker).unwrap();
        let marker = child.marker.clone();
        drop(child);
        assert!(alive(pid));
        assert!(marker.exists());
        assert!(process_matches(identity[2], identity[3], identity[0] as i32).unwrap());

        // A stale marker's leader can be gone while its numeric group ID now
        // belongs to another session. A current, matching guard is required.
        let forged = directory(SessionId::new())
            .unwrap()
            .join(marker.file_name().unwrap());
        let mut stale = identity;
        stale[2] = u64::from(u32::MAX);
        stale[3] = 0;
        let bytes: Vec<u8> = stale.into_iter().flat_map(u64::to_le_bytes).collect();
        std::fs::write(&forged, bytes).unwrap();
        stop_marker(&forged).unwrap();
        assert!(alive(pid), "an unproven group must not be signaled");
        stop_session_commands(session).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while alive(pid) {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(!marker.exists());
    }
    #[tokio::test]
    async fn detached_completion_releases_its_guard_without_a_host_cleanup() {
        let session = SessionId::new();
        let (child, _) = background(session, "0.5").await;
        let marker = child.marker.clone();
        let identity = read_identity(&marker).unwrap();
        drop(child);
        assert!(marker.exists());
        tokio::time::timeout(std::time::Duration::from_secs(4), async {
            while marker.exists() || alive(identity[2] as u32) {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn startup_handshake_refuses_cleanup_until_the_owner_is_durable() {
        use std::io::{Read, Write};
        use std::os::fd::AsRawFd;
        let session = SessionId::new();
        let (mut controller, barrier) = std::os::unix::net::UnixStream::pair().unwrap();
        controller
            .set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .unwrap();
        let mut command = Command::new("/bin/sleep");
        command
            .arg("300")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        unsafe {
            command.pre_exec(move || {
                let mut byte = [0u8; 1];
                if libc::write(barrier.as_raw_fd(), b"!".as_ptr().cast(), 1) != 1
                    || libc::read(barrier.as_raw_fd(), byte.as_mut_ptr().cast(), 1) != 1
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let spawning = tokio::task::spawn_blocking(move || spawn(&mut command, session));
        let mut byte = [0u8; 1];
        controller.read_exact(&mut byte).unwrap();
        assert_eq!(
            stop_session_commands(session).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        controller.write_all(b"!").unwrap();
        let mut child = spawning.await.unwrap().unwrap();
        assert!(alive(child.id().unwrap()));
        stop_session_commands(session).unwrap();
        assert!(!child.wait().await.unwrap().success());
    }
    #[tokio::test]
    async fn ordinary_completion_releases_its_guard_and_journal() {
        let session = SessionId::new();
        let mut command = Command::new("/bin/true");
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = spawn(&mut command, session).unwrap();
        let marker = child.marker.clone();
        assert!(child.wait().await.unwrap().success());
        child.settled();
        drop(child);
        assert!(!marker.exists());
    }
}
