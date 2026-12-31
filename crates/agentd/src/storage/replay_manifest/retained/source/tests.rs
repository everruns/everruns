use super::*;
use std::time::Duration;

#[tokio::test]
async fn cancelled_preparation_wakes_a_pending_blocking_wal_reader() {
    let (waiting, reached) = tokio::sync::oneshot::channel();
    let (release, fallback) = tokio::sync::oneshot::channel::<()>();
    let tail = futures::stream::once(async move {
        let _ = waiting.send(());
        let _ = fallback.await;
        Err(std::io::Error::other("bounded test fallback"))
    });
    let input = futures::stream::iter([Ok(bytes::Bytes::from_static(b"[1"))])
        .chain(tail)
        .boxed();
    let token = tokio_util::sync::CancellationToken::new();
    let cancel_on_drop = token.clone().drop_guard();
    let stream = tokio_util::io::StreamReader::new(Box::pin(cancellable(input, token)));
    let input = tokio_util::io::SyncIoBridge::new(stream);
    let mut worker = tokio::task::spawn_blocking(move || {
        crate::restore_points::log_reader::read(
            std::io::BufReader::new(input),
            std::marker::PhantomData::<Vec<u64>>,
            3,
        )
    });
    reached.await.unwrap(); // The first bytes were consumed; the next read is pending.
    drop(cancel_on_drop);
    match tokio::time::timeout(Duration::from_secs(3), &mut worker).await {
        Ok(result) => assert!(
            result.unwrap().is_err(),
            "cancelled input must not publish a value"
        ),
        Err(_) => {
            // Even a regression must not leave an unabortable blocking worker
            // behind when the test runtime shuts down.
            let _ = release.send(());
            let _ = tokio::time::timeout(Duration::from_secs(3), worker)
                .await
                .unwrap();
            panic!("cancellation failed to wake the retained WAL reader");
        }
    }
}

mod workspace;
