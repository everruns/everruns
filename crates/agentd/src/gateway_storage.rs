//! Standalone single-key session storage. The shard read returns one bounded
//! value; writes use the existing replicated storage command.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::Lookup;
use crate::gateway::{Gateway, parse};

type ApiError = (StatusCode, String);

fn standalone(gateway: &Gateway) -> Result<(), ApiError> {
    // Hosted storage goes through the control plane's policy and secret
    // sealing. A shard gateway must not expose a parallel write path.
    gateway
        .install()
        .map(|_| ())
        .ok_or((StatusCode::NOT_FOUND, "this gateway runs no install".into()))
}

pub fn routes() -> Router<Arc<Gateway>> {
    Router::new().route(
        "/v1/sessions/{session}/storage/values/{key}",
        get(storage_value)
            .put(put_storage_value)
            .delete(delete_storage_value),
    )
}

/// Read one value without serializing the session's entire storage map.
async fn storage_value(
    State(gateway): State<Arc<Gateway>>,
    Path((session, key)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    standalone(&gateway)?;
    let session = parse(&session)?;
    let gw = gateway.clone();
    let value = gateway
        .with_shard(session, move |shard| {
            let gw = gw.clone();
            let key = key.clone();
            async move {
                gw.call::<Lookup<Option<String>>>(
                    shard,
                    &format!(
                        "/shard/sessions/{session}/storage/value?{}",
                        url::form_urlencoded::Serializer::new(String::new())
                            .append_pair("key", &key)
                            .finish()
                    ),
                    None,
                )
                .await
            }
        })
        .await?
        .ok_or((StatusCode::NOT_FOUND, "Storage value not found".into()))?;
    Ok(Json(json!({ "value": value })))
}

#[derive(Deserialize)]
struct StorageValueBody {
    value: String,
}

/// Set a string value in the session's authority storage.
async fn put_storage_value(
    State(gateway): State<Arc<Gateway>>,
    Path((session, key)): Path<(String, String)>,
    Json(body): Json<StorageValueBody>,
) -> Result<Json<Value>, ApiError> {
    standalone(&gateway)?;
    let session = parse(&session)?;
    let op = json!({ "kind": "set_value", "key": key, "value": body.value });
    Ok(Json(
        gateway.session_command(session, "storage", &op).await?,
    ))
}

/// Delete a value. A repeat delete reports 404 after the first succeeds.
async fn delete_storage_value(
    State(gateway): State<Arc<Gateway>>,
    Path((session, key)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    standalone(&gateway)?;
    let session = parse(&session)?;
    let op = json!({ "kind": "delete_value", "key": key });
    let deleted = gateway.session_command(session, "storage", &op).await?;
    if deleted == true {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err((StatusCode::NOT_FOUND, "Storage value not found".into()))
    }
}
