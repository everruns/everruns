//! Retry transport failures; a permanent adapter refusal is not an outage.
use super::{Duration, store_failed, store_succeeded};
use everruns_contracts::error_causes::WithCauses as _;

pub(crate) async fn retry<T, F, Fut>(op: F) -> anyhow::Result<T>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = object_store::Result<T>>,
{
    let mut delay = Duration::from_millis(50);
    for attempt in 0.. {
        let result = op().await;
        match &result {
            Ok(_) | Err(object_store::Error::NotFound { .. }) => store_succeeded(),
            Err(object_store::Error::NotSupported { .. }) => {}
            Err(_) => store_failed(),
        }
        match result {
            Ok(value) => return Ok(value),
            Err(
                error @ (object_store::Error::NotFound { .. }
                | object_store::Error::NotSupported { .. }),
            ) => return Err(error.into()),
            Err(error) if attempt >= 5 => return Err(error.into()),
            Err(error) => {
                tracing::debug!(error = %error.with_causes(), "object store retry");
                tokio::time::sleep(delay).await;
                delay *= 2;
            }
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn unsupported_mutation_is_a_single_prompt_refusal_not_repeated_transport_failure() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let result = super::retry::<(), _, _>(|| async {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(object_store::Error::NotSupported {
                source: Box::new(std::io::Error::other("synthetic adapter refusal")),
            })
        })
        .await;
        assert!(result.is_err());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
