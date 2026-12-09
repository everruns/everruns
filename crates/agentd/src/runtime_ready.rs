//! Capability advertisement must not mistake one new gateway for a fully
//! upgraded execution fleet. No cached positive answer survives topology edits.
use super::*;
use futures::{StreamExt, stream};
use serde::Deserialize;
use std::time::Duration;
#[derive(Deserialize)]
struct Ready {
    #[serde(default)]
    injected_runtime: bool,
}
pub(super) async fn fleet(gateway: &Gateway) -> bool {
    let Ok(topology) = gateway.topology() else {
        return false;
    };
    if topology.shards.is_empty() {
        return false;
    }
    let probe = stream::iter(topology.shards.keys().copied())
        .map(|shard| async move {
            let Ok(nodes) = gateway.nodes(shard) else {
                return false;
            };
            for addr in nodes {
                let result = gateway
                    .http
                    .get(format!("http://{addr}/shard/runtime-capabilities"))
                    .timeout(Duration::from_secs(2))
                    .send()
                    .await;
                let Ok(response) = result else {
                    continue;
                };
                if !response.status().is_success() {
                    continue;
                }
                return response
                    .json::<Ready>()
                    .await
                    .is_ok_and(|ready| ready.injected_runtime);
            }
            false
        })
        .buffered(16)
        .all(|ready| async move { ready });
    tokio::time::timeout(Duration::from_secs(5), probe)
        .await
        .unwrap_or(false)
}
