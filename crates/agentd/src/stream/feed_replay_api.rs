//! Feed replay on a node: `POST /install/v1/feed/replay`, and the request to a
//! shard's leader behind it.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;

use crate::gateway_dp::leader_only;
use crate::node::Node;

type ApiError = (StatusCode, String);

/// Archive what `source` delivered but still holds, so that a replay from
/// the archive misses nothing. Any node serves a replay; only the source's
/// leader holds records (`feed_hold.rs`). A source that is no longer a shard
/// here holds none. A shard that can't be asked fails the replay: its answer
/// would leave records out without saying so.
async fn archive_delivered(node: &Node, source: &str, incarnation: u64) -> Result<(), ApiError> {
    if source == node.source() && node.is_leader() {
        return node
            .archive_delivered(incarnation)
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()));
    }
    let Some(shard) = source
        .strip_prefix("shard-")
        .and_then(|shard| shard.parse().ok())
    else {
        return Ok(());
    };
    let Some(gateway) = node.gateway.get() else {
        return Ok(());
    };
    match gateway.nodes(shard) {
        Err((StatusCode::NOT_FOUND, _)) => return Ok(()),
        Err(error) => return Err(error),
        Ok(_) => {}
    }
    let body = serde_json::json!({ "incarnation": incarnation });
    gateway
        .call(shard, "/shard/feed/archive", Some(&body))
        .await
}

#[derive(serde::Deserialize)]
pub(crate) struct FeedArchive {
    incarnation: u64,
}

pub(crate) async fn shard_feed_archive(
    State(node): State<Arc<Node>>,
    Json(archive): Json<FeedArchive>,
) -> Result<Json<()>, ApiError> {
    leader_only(&node)?;
    node.archive_delivered(archive.incarnation)
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(()))
}

/// `POST /install/v1/feed/replay`: resend archived feed records.
pub(crate) async fn replay(
    State(node): State<Arc<Node>>,
    Json(replay): Json<crate::dp::FeedReplay>,
) -> Result<Json<serde_json::Value>, ApiError> {
    archive_delivered(&node, &replay.source, replay.incarnation).await?;
    let resent = node
        .replay_feed(&replay.source, replay.incarnation, replay.from_index)
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "command_id": replay.command_id,
        "resent": resent,
    })))
}
