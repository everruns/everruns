//! The install's runtime and exclusive local data-directory lifetime.

use everruns_contracts::error_causes::WithCauses as _;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

const LEASE: &str = "serve.lock";

fn data_lease(data: &Path) -> anyhow::Result<File> {
    std::fs::create_dir_all(data)?;
    let lease = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(data.join(LEASE))?;
    let metadata = lease.metadata()?;
    anyhow::ensure!(
        metadata.is_file()
            && metadata.nlink() == 1
            && metadata.permissions().mode() & 0o777 == 0o600,
        "standalone serve.lock must be a private, singly linked regular file (0600)"
    );
    // THREAT[TM-FS-026]: keep this inode permanently; unlinking a lock file
    // would let a second opener acquire a different inode beside its owner.
    lease.try_lock().map_err(|error| {
        anyhow::anyhow!("standalone data directory is already in use or cannot be locked: {error}")
    })?;
    Ok(lease)
}

struct State {
    stop: Mutex<Option<oneshot::Sender<()>>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    runtime: OnceLock<tokio::runtime::Id>,
}

impl State {
    fn request_stop(&self) {
        if let Some(stop) = self.stop.lock().take() {
            let _ = stop.send(());
        }
    }

    fn inside_runtime(&self) -> bool {
        self.runtime
            .get()
            .is_some_and(|id| Handle::try_current().is_ok_and(|current| current.id() == *id))
    }

    fn close(&self) {
        self.request_stop();
        // Retain this mutex through join: a cancelled async close cannot
        // let Drop pass its still-running blocking closer and reopen data.
        let mut thread = self.thread.lock();
        if let Some(thread) = thread.take()
            && thread.join().is_err()
        {
            tracing::error!("standalone runtime owner stopped with a panic");
        }
    }

    fn close_on_thread(state: Arc<Self>, done: oneshot::Sender<()>) {
        if let Err(error) = std::thread::Builder::new()
            .name("agentd-install-close".into())
            .spawn(move || {
                state.close();
                let _ = done.send(());
            })
        {
            // Stop is already signalled. The owner still retains the lease
            // until its runtime and blocking writes have actually stopped.
            tracing::error!(error = %error.with_causes(), "could not join standalone runtime owner");
        }
    }
}

pub(super) struct Owner(Arc<State>);

impl Owner {
    pub(super) async fn start(data: &Path) -> anyhow::Result<(Self, Handle)> {
        Self::start_with(data, || {}).await
    }

    // The hook holds startup after lease acquisition for cancellation tests.
    async fn start_with(
        data: &Path,
        before_runtime: impl FnOnce() + Send + 'static,
    ) -> anyhow::Result<(Self, Handle)> {
        // Acquire before keys, listeners, Node, or executor startup. The OS
        // owner retains the lease through runtime teardown, including Drop
        // from one of its own workers where synchronous join would deadlock.
        let lease = data_lease(data)?;
        let (ready, started) = oneshot::channel();
        let (stop, stopping) = oneshot::channel();
        let owner = Self(Arc::new(State {
            stop: Mutex::new(Some(stop)),
            thread: Mutex::new(None),
            runtime: OnceLock::new(),
        }));
        let state = owner.0.clone();
        let thread = std::thread::Builder::new()
            .name("agentd-install-owner".into())
            .spawn(move || {
                let _lease = lease;
                before_runtime();
                match tokio::runtime::Builder::new_multi_thread()
                    .thread_name("agentd-install")
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => {
                        let handle = runtime.handle().clone();
                        let _ = state.runtime.set(handle.id());
                        drop(state);
                        if ready.send(Ok(handle)).is_ok() {
                            runtime.block_on(async {
                                let _ = stopping.await;
                            });
                        }
                        // Outside async context: cancel all nested/accepted HTTP
                        // tasks, then wait for blocking disk work before unlock.
                        drop(runtime);
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            })?;
        *owner.0.thread.lock() = Some(thread);
        let handle = started.await??;
        Ok((owner, handle))
    }

    pub(super) fn stop(&self) {
        self.0.request_stop();
    }

    pub(super) async fn shutdown(&self) {
        self.stop();
        if self.0.inside_runtime() {
            // Its blocking pool cannot join its own runtime owner: teardown
            // waits for that same pool. An OS reaper avoids this cycle.
            let (done, closed) = oneshot::channel();
            State::close_on_thread(self.0.clone(), done);
            let _ = closed.await;
        } else {
            let state = self.0.clone();
            let _ = tokio::task::spawn_blocking(move || state.close()).await;
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.stop();
        if self.0.inside_runtime() {
            let (done, _closed) = oneshot::channel();
            State::close_on_thread(self.0.clone(), done);
        } else {
            self.0.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Stopped(Arc<AtomicBool>);
    impl Drop for Stopped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_joins_detached_children_and_blocking_writes() {
        let data = tempfile::tempdir().unwrap();
        let (owner, runtime) = Owner::start(data.path()).await.unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = stopped.clone();
        let (ready, started) = oneshot::channel();
        runtime
            .spawn(async move {
                tokio::spawn(async move {
                    let _stopped = Stopped(flag);
                    let _ = ready.send(());
                    std::future::pending::<()>().await;
                });
            })
            .await
            .unwrap();
        started.await.unwrap();
        let written = Arc::new(AtomicBool::new(false));
        let flag = written.clone();
        let (ready, started) = oneshot::channel();
        runtime.spawn_blocking(move || {
            let _ = ready.send(());
            std::thread::sleep(std::time::Duration::from_millis(20));
            flag.store(true, Ordering::SeqCst);
        });
        started.await.unwrap();
        owner.shutdown().await;
        assert!(stopped.load(Ordering::SeqCst));
        assert!(written.load(Ordering::SeqCst));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn dropping_after_cancelled_shutdown_still_joins_the_closer() {
        let data = tempfile::tempdir().unwrap();
        let (owner, runtime) = Owner::start(data.path()).await.unwrap();
        let written = Arc::new(AtomicBool::new(false));
        let flag = written.clone();
        let (ready, started) = oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        runtime.spawn_blocking(move || {
            let _ = ready.send(());
            wait.recv().unwrap();
            flag.store(true, Ordering::SeqCst);
        });
        started.await.unwrap();
        tokio::select! {
            _ = owner.shutdown() => panic!("shutdown passed an in-flight write"),
            _ = tokio::time::sleep(std::time::Duration::from_millis(10)) => {}
        }
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            release.send(()).unwrap();
        });
        drop(owner);
        assert!(written.load(Ordering::SeqCst));
        let (next, _) = Owner::start(data.path()).await.unwrap();
        next.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_keeps_the_lease_until_blocking_writes_finish() {
        let data = tempfile::tempdir().unwrap();
        let (owner, runtime) = Owner::start(data.path()).await.unwrap();
        let inode = std::fs::metadata(data.path().join(LEASE)).unwrap().ino();
        let (ready, started) = oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        runtime.spawn_blocking(move || {
            let _ = ready.send(());
            wait.recv().unwrap();
        });
        started.await.unwrap();
        owner.stop();
        assert!(
            Owner::start(data.path()).await.is_err(),
            "unfinished I/O retains local ownership"
        );
        release.send(()).unwrap();
        owner.shutdown().await;
        let (next, _) = Owner::start(data.path()).await.unwrap();
        next.shutdown().await;
        assert_eq!(
            std::fs::metadata(data.path().join(LEASE)).unwrap().ino(),
            inode
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn drop_from_its_own_runtime_never_joins_itself_or_releases_early() {
        let data = tempfile::tempdir().unwrap();
        let (owner, runtime) = Owner::start(data.path()).await.unwrap();
        let (ready, started) = oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        runtime.spawn_blocking(move || {
            let _ = ready.send(());
            wait.recv().unwrap();
        });
        started.await.unwrap();
        let (done, dropped) = oneshot::channel();
        runtime.spawn(async move {
            drop(owner);
            let _ = done.send(());
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), dropped)
            .await
            .unwrap()
            .unwrap();
        assert!(Owner::start(data.path()).await.is_err());
        release.send(()).unwrap();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Ok((next, _)) = Owner::start(data.path()).await {
                next.shutdown().await;
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "self-drop owner did not release after quiescence"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancelled_startup_joins_before_releasing_the_data_lease() {
        let data = tempfile::tempdir().unwrap();
        let (ready, started) = oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let mut starting = Box::pin(Owner::start_with(data.path(), move || {
            let _ = ready.send(());
            wait.recv().unwrap();
        }));
        tokio::select! {
            _ = &mut starting => panic!("startup passed its observed pause"),
            _ = started => {}
        }
        assert!(
            Owner::start(data.path()).await.is_err(),
            "startup already owns the data directory"
        );
        std::thread::spawn(move || {
            release.send(()).unwrap();
        });
        drop(starting);
        let (next, _) = Owner::start(data.path()).await.unwrap();
        next.shutdown().await;
    }

    #[tokio::test]
    async fn lease_refuses_symlinks_hardlinks_and_public_files_without_unlinking() {
        use std::os::unix::fs::symlink;
        let data = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let sentinel = other.path().join("sentinel");
        std::fs::write(&sentinel, b"preserved").unwrap();
        symlink(&sentinel, data.path().join(LEASE)).unwrap();
        assert!(Owner::start(data.path()).await.is_err());
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"preserved");
        std::fs::remove_file(data.path().join(LEASE)).unwrap();
        std::fs::set_permissions(&sentinel, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::hard_link(&sentinel, data.path().join(LEASE)).unwrap();
        assert!(Owner::start(data.path()).await.is_err());
        std::fs::remove_file(data.path().join(LEASE)).unwrap();
        std::fs::write(data.path().join(LEASE), b"public").unwrap();
        std::fs::set_permissions(
            data.path().join(LEASE),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        assert!(Owner::start(data.path()).await.is_err());
        assert_eq!(std::fs::read(data.path().join(LEASE)).unwrap(), b"public");
    }
}
