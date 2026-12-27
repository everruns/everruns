//! Standalone session record operations. Hosted records remain with the CP.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use axum::Extension;
use axum::extract::{Path, State};
use axum::http::StatusCode;

use crate::gateway::{Gateway, parse};
use crate::install::Caller;
use crate::state::{Command, Response, ShardId};

type ApiError = (StatusCode, String);

pub(crate) async fn delete(
    State(gateway): State<Arc<Gateway>>,
    Extension(_caller): Extension<Caller>,
    Path(session): Path<String>,
) -> Result<StatusCode, ApiError> {
    if gateway.install().is_none() {
        return Err((StatusCode::NOT_FOUND, "this gateway runs no install".into()));
    }
    let session = parse(&session)?;
    gateway.refresh_registry().await;
    let shards: BTreeSet<_> = gateway.topology()?.shards.keys().copied().collect();
    // All voters must decode the tombstones before a destructive stage. A
    // network failure after this point leaves a durable reservation and the
    // same DELETE resumes cleanup; a partial delete never returns success.
    for &shard in &shards {
        require_protocol(&gateway, shard).await?;
    }
    let mut directory = gateway.directory_of(session)?;
    let mut redirected = false;
    let mut marked = false;
    for _ in 0..8 {
        match gateway
            .propose(directory, &Command::DeleteDirectory { session })
            .await?
        {
            Response::Ok | Response::Duplicate => {
                marked = true;
                break;
            }
            Response::Moved { shard } => {
                directory = shard;
                redirected = true;
            }
            Response::NotFound if redirected => {
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    "directory slot handoff is in progress; retry the same DELETE".into(),
                ));
            }
            Response::NotFound => return Err((StatusCode::NOT_FOUND, "session not found".into())),
            response => {
                return Err((
                    StatusCode::CONFLICT,
                    format!("delete refused: {response:?}"),
                ));
            }
        }
    }
    if !marked {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "directory slot keeps moving; retry the same DELETE".into(),
        ));
    }
    gateway.forget(session);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut cleaned = BTreeSet::new();
    loop {
        gateway.refresh_registry().await;
        let current: BTreeSet<_> = gateway.topology()?.shards.keys().copied().collect();
        for shard in current.difference(&cleaned).copied().collect::<Vec<_>>() {
            require_protocol(&gateway, shard).await?;
            let done: bool = gateway
                .call(
                    shard,
                    &format!("/shard/sessions/{session}/delete"),
                    Some(&serde_json::json!({})),
                )
                .await?;
            if !done {
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    "private history retention is incomplete; retry the same DELETE".into(),
                ));
            }
            cleaned.insert(shard);
        }
        gateway.refresh_registry().await;
        if gateway
            .topology()?
            .shards
            .keys()
            .all(|shard| cleaned.contains(shard))
        {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "session deletion is reserved; retry DELETE after shard membership settles".into(),
            ));
        }
    }
    // Direct session reads may use followers. Verify every registered member
    // has applied the irreversible tombstone before acknowledging deletion.
    let http = crate::api::shard_http::ShardHttp::new(
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, error.to_string()))?,
        gateway.link_token(),
    );
    let topology = gateway.topology()?;
    confirm_members(&topology, &http, session).await?;
    gateway.forget(session);
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn require_protocol(gateway: &Gateway, shard: ShardId) -> Result<(), ApiError> {
    let report: crate::inspect::ShardReport = gateway.call(shard, "/shard/inspect", None).await?;
    if report.active_protocol_version < 4 {
        return Err((
            StatusCode::CONFLICT,
            format!(
                "session management needs protocol 4 on every shard; upgrade every voter and finalize each next version through POST /v1/shards/{shard}/protocol/finalize (active {})",
                report.active_protocol_version
            ),
        ));
    }
    Ok(())
}

/// A narrow acknowledgement read. The node's shared listener requires its
/// private fleet token; no public install route exposes this state.
pub(crate) async fn deleted(
    State(node): State<Arc<crate::node::Node>>,
    Path(session): Path<String>,
) -> Result<axum::Json<bool>, ApiError> {
    let session = parse(&session)?;
    Ok(axum::Json({
        let state = node.shared.state.read();
        state.deleted.contains(&session) && !state.sessions.contains_key(&session)
    }))
}

pub(crate) async fn confirm_members(
    topology: &crate::cluster::Topology,
    http: &crate::api::shard_http::ShardHttp,
    session: everruns_contracts::typed_id::SessionId,
) -> Result<(), ApiError> {
    for (&shard, members) in &topology.shards {
        for addr in members.values() {
            let response = http
                .get(format!("http://{addr}/shard/deleted/{session}"))
                .timeout(Duration::from_secs(5))
                .send()
                .await;
            let applied = match response {
                Ok(response) if response.status().is_success() => {
                    response.json::<bool>().await.unwrap_or(false)
                }
                _ => false,
            };
            if !applied {
                return Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!(
                        "session deletion is reserved but not yet applied by every member of shard {shard}; retry the same DELETE"
                    ),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[tokio::test]
    async fn a_lagging_member_keeps_deletion_retryable_until_it_applies_the_tombstone() {
        let applied = Arc::new(AtomicBool::new(false));
        let flag = applied.clone();
        let app = axum::Router::new().route(
            "/shard/deleted/{id}",
            axum::routing::get(move || {
                let flag = flag.clone();
                async move { axum::Json(flag.load(Ordering::SeqCst)) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let topology = crate::cluster::Topology {
            directory_shard: 0,
            shards: [(0, [(1, address)].into())].into(),
        };
        let http = crate::api::shard_http::ShardHttp::new(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            None,
        );
        let session = everruns_contracts::typed_id::SessionId::new();
        assert_eq!(
            confirm_members(&topology, &http, session)
                .await
                .unwrap_err()
                .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        applied.store(true, Ordering::SeqCst);
        assert!(confirm_members(&topology, &http, session).await.is_ok());
        server.abort();
    }
}
