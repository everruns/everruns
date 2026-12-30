//! Versioned paths are part of fencing: an old server must reject a native
//! RPC even if a previously cached actor remains alive during listener change.
//! Tokens prove current native ownership; existing shard auth remains required.
use crate::storage::custody::{CustodyOwner, CustodyToken};
use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};
use futures::TryStreamExt;
use std::{io, sync::Arc, time::Duration};

pub(super) const PREFIX: &str = "/raft/custody-v1";
pub(super) const PROTOCOL: &str = "/raft/custody-v1/protocol";
pub(super) const SENDER: &str = "x-everruns-custody-sender";
pub(super) const TARGET: &str = "x-everruns-custody-target";

#[derive(Clone)]
pub(super) struct Client {
    actor: CustodyOwner,
    cached: Arc<tokio::sync::Mutex<Option<CustodyToken>>>,
}
impl Client {
    pub(super) fn new(actor: CustodyOwner) -> Self {
        Self {
            actor,
            cached: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }
    pub(super) async fn headers(
        &self,
        http: &crate::api::shard_http::ShardHttp,
        addr: &str,
        target: u64,
        ttl: Duration,
    ) -> io::Result<(String, String)> {
        let mut cache = self.cached.lock().await;
        let valid = if let Some(token) = *cache {
            token.node_id() == target
                && self
                    .actor
                    .observe_async(token)
                    .await
                    .map_err(io::Error::other)?
        } else {
            false
        };
        if !valid {
            *cache = None;
            let response = http
                .get(format!("http://{addr}{PROTOCOL}"))
                .timeout(ttl)
                .send()
                .await
                .map_err(io::Error::other)?
                .error_for_status()
                .map_err(io::Error::other)?;
            let mut input = response.bytes_stream();
            let mut bytes = Vec::new();
            while let Some(part) = input.try_next().await.map_err(io::Error::other)? {
                if part.len() > CustodyToken::MAX_BYTES.saturating_sub(bytes.len()) {
                    return Err(io::Error::other("native peer token exceeds bound"));
                }
                bytes.extend_from_slice(&part);
            }
            let token = CustodyToken::decode(&bytes).map_err(io::Error::other)?;
            if token.node_id() != target
                || !self
                    .actor
                    .observe_async(token)
                    .await
                    .map_err(io::Error::other)?
            {
                return Err(io::Error::other(
                    "native peer has no matching live custody owner",
                ));
            }
            *cache = Some(token);
        }
        let token = cache
            .as_ref()
            .ok_or_else(|| io::Error::other("native peer proof absent"))?;
        Ok((
            self.actor.token().encode().map_err(io::Error::other)?,
            token.encode().map_err(io::Error::other)?,
        ))
    }
}

pub(super) fn layer(router: axum::Router, actor: Option<CustodyOwner>) -> axum::Router {
    let Some(actor) = actor else { return router };
    let status = actor.clone();
    router
        .route(
            PROTOCOL,
            axum::routing::get(move || {
                let actor = status.clone();
                async move {
                    match actor.try_observe_async(actor.token()).await {
                        Ok(Some(true)) => axum::Json(actor.token()).into_response(),
                        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                    }
                }
            }),
        )
        .layer(axum::middleware::from_fn_with_state(actor, guard))
}

async fn guard(State(actor): State<CustodyOwner>, mut request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if path == PROTOCOL || path == "/raft/protocol" {
        return next.run(request).await;
    }
    if !path.starts_with(PREFIX) {
        return StatusCode::PRECONDITION_FAILED.into_response();
    }
    let tokens = {
        let token = |header: &str| {
            request
                .headers()
                .get(header)
                .and_then(|value| CustodyToken::decode(value.as_bytes()).ok())
        };
        (token(SENDER), token(TARGET))
    };
    let (Some(sender), Some(target)) = tokens else {
        return StatusCode::PRECONDITION_FAILED.into_response();
    };
    if target != actor.token() {
        return StatusCode::PRECONDITION_FAILED.into_response();
    }
    match actor.try_observe_async(sender).await {
        Ok(Some(true)) => {}
        Ok(None) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        _ => return StatusCode::PRECONDITION_FAILED.into_response(),
    }
    request.extensions_mut().insert(sender);
    next.run(request).await
}

pub(super) fn valid_sender(
    sender: Option<axum::Extension<CustodyToken>>,
    vote: &crate::types::Vote,
) -> bool {
    sender.is_none_or(|axum::Extension(token)| vote.leader_id.voted_for() == Some(token.node_id()))
}

#[cfg(test)]
mod tests;
