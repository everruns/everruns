//! Fixed read-CPU admission. Permits belong to uncancellable blocking tasks.
use std::sync::{Arc, LazyLock};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
static SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(4)));
static OPERATIONS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(4)));
/// Whole read/resolve/flush operations share admission before materialization.
/// Their nested pure decode/hash jobs use SLOTS, never reenter OPERATIONS.
pub(crate) async fn operation_permit() -> anyhow::Result<OwnedSemaphorePermit> {
    Ok(OPERATIONS.clone().acquire_owned().await?)
}
pub(crate) async fn permit() -> anyhow::Result<OwnedSemaphorePermit> {
    Ok(SLOTS.clone().acquire_owned().await?)
}
pub(crate) async fn run<T: Send + 'static>(
    permit: OwnedSemaphorePermit,
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await?
}
pub(crate) async fn spawn<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    run(permit().await?, work).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[tokio::test(flavor = "current_thread")]
    async fn cancelled_waiters_cannot_release_running_cpu_permits_or_block_timers() {
        let slots = Arc::new(Semaphore::new(2));
        let (entered, mut receiver) = tokio::sync::mpsc::channel(2);
        let mut releases = Vec::new();
        let mut tasks = Vec::new();
        for _ in 0..2 {
            let permit = slots.clone().acquire_owned().await.unwrap();
            let entered = entered.clone();
            let (release, wait) = std::sync::mpsc::channel();
            releases.push(release);
            tasks.push(tokio::spawn(run(permit, move || {
                entered.blocking_send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(())
            })));
        }
        receiver.recv().await.unwrap();
        receiver.recv().await.unwrap();
        for task in tasks {
            task.abort();
        }
        // The only async worker can still poll its heartbeat while both CPU
        // tasks remain alive after their outer callers were cancelled.
        tokio::time::timeout(
            Duration::from_millis(100),
            tokio::time::sleep(Duration::from_millis(5)),
        )
        .await
        .unwrap();
        assert_eq!(slots.available_permits(), 0);
        assert!(slots.clone().try_acquire_owned().is_err());
        for release in releases {
            release.send(()).unwrap();
        }
        let _all = tokio::time::timeout(Duration::from_secs(2), slots.acquire_many_owned(2))
            .await
            .unwrap()
            .unwrap();
    }
}
