//! Import storage with existing Raft commands, including during rolling upgrades.

use std::time::{Duration, Instant};

use axum::http::StatusCode;
use everruns_contracts::session_commands::{STORAGE_BATCH_MAX_BYTES, STORAGE_BATCH_MAX_OPERATIONS};
use everruns_contracts::typed_id::{EventId, SessionId};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::gateway::Gateway;
use crate::session_storage::StorageOp;
use crate::state::{Command, Response};

type ApiError = (StatusCode, String);

#[derive(Deserialize)]
struct Batch {
    operations: Vec<StorageOp>,
}

fn commands(session: SessionId, body: Value) -> Result<Vec<Command>, ApiError> {
    // THREAT[TM-DOS-001]: bound encoded bytes and operation count before proposing.
    if crate::payload::encoded_len(&body) > STORAGE_BATCH_MAX_BYTES {
        return Err(bad_request("storage batch exceeds 1 MiB"));
    }
    let batch: Batch = serde_json::from_value(body).map_err(bad_request)?;
    if batch.operations.is_empty() || batch.operations.len() > STORAGE_BATCH_MAX_OPERATIONS {
        return Err(bad_request("a storage batch needs 1 to 128 operations"));
    }
    // Validate the whole request first. Only idempotent sets are accepted, so
    // retrying a lost reply or a moved/frozen session cannot consume a value.
    for op in &batch.operations {
        if !matches!(op, StorageOp::SetValue { .. } | StorageOp::SetSecret { .. }) {
            return Err(bad_request("storage imports accept only set operations"));
        }
        if let Some(reason) = crate::session_storage::refused(session, op) {
            return Err(bad_request(reason));
        }
    }
    Ok(batch
        .operations
        .into_iter()
        .map(|op| Command::Platform {
            session,
            action: crate::platform::Op::Storage(op),
            now_ms: crate::node::now_ms(),
            seed: EventId::new(),
        })
        .collect())
}

fn bad_request(error: impl std::fmt::Display) -> ApiError {
    (StatusCode::BAD_REQUEST, error.to_string())
}

/// Called only after the authenticated namespace route verifies session ownership.
pub(crate) async fn apply(
    gateway: &Gateway,
    session: SessionId,
    body: Value,
) -> Result<Value, ApiError> {
    // No new replicated variant: every previous-release voter already decodes
    // Chain and Platform::Storage. Only the gateway needs the new HTTP envelope.
    let commands = commands(session, body)?;
    let count = commands.len();
    let command = Command::Chain { commands };
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let shard = gateway.locate(session).await?;
        let Response::Batch { responses } = gateway.propose(shard, &command).await? else {
            return Err((
                StatusCode::BAD_GATEWAY,
                "unexpected storage batch reply".into(),
            ));
        };
        if responses.len() != count {
            return Err((
                StatusCode::BAD_GATEWAY,
                "incomplete storage batch reply".into(),
            ));
        }
        let failed = responses
            .into_iter()
            .find(|response| !matches!(response, Response::Value { value } if value.as_bool() == Some(true)));
        match failed {
            None => return Ok(json!(true)),
            Some(Response::Moved { .. } | Response::NotFound) if Instant::now() < deadline => {
                gateway.forget(session);
            }
            Some(Response::Frozen) if Instant::now() < deadline => {}
            Some(Response::Rejected { reason }) => return Err((StatusCode::CONFLICT, reason)),
            Some(other) => return Err((StatusCode::CONFLICT, format!("{other:?}"))),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn imports_validate_all_operations_and_keep_the_old_raft_format() {
        let session = SessionId::new();
        let ops = commands(
            session,
            json!({ "operations": [
                { "kind": "set_value", "key": "a", "value": "b" },
                { "kind": "set_value", "key": "c", "value": "d" },
            ]}),
        )
        .unwrap();
        assert_eq!(ops.len(), 2);
        assert!(ops.iter().all(|op| matches!(op, Command::Platform { .. })));
        for operations in [
            json!([]),
            json!([{ "kind": "delete_value", "key": "a" }]),
            json!([{ "kind": "set_value", "key": "a", "value": "b" },
                { "kind": "set_value", "key": "", "value": "d" }]),
            json!([{ "kind": "set_secret", "name": "token", "sealed": "plaintext" }]),
            json!(vec![
                json!({ "kind": "set_value", "key": "k", "value": "v" });
                129
            ]),
            json!(vec![
                json!({ "kind": "set_value", "key": "k", "value": "v".repeat(256 * 1024) });
                4
            ]),
        ] {
            assert!(commands(session, json!({ "operations": operations })).is_err());
        }
    }
}
