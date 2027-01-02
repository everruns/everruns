// Harness preset HTTP routes (read-only; harnesses are code presets)
// Routes use ResolvedOrg: org derived from auth context (API key or cookie)
// Policy enforcement happens at the service layer via #[policy] macro.

use crate::api::state::ApiState;
use crate::auth::ResolvedOrg;
use crate::domains::common::Command;
use crate::domains::harnesses::record::Harness;
use crate::storage::StorageBackend;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};

use super::common::{
    ApiResult, ApiResultExt, ErrorResponse, ListResponse, ResourceWithCounts, UrlBuilder, WithUrls,
};
use std::collections::HashMap;

async fn add_harness_counts(
    db: &StorageBackend,
    org_id: i64,
    harness: Harness,
) -> Result<ResourceWithCounts<Harness>, (StatusCode, Json<ErrorResponse>)> {
    let session_count = async {
        db.count_sessions_for_harness(org_id, harness.id)
            .await
            .log_internal_error_json("count harness sessions")
    };
    let session_count = session_count.await?;

    Ok(ResourceWithCounts {
        session_count,
        inner: harness,
    })
}

async fn add_harnesses_counts(
    db: &StorageBackend,
    org_id: i64,
    harnesses: Vec<Harness>,
) -> Result<Vec<ResourceWithCounts<Harness>>, (StatusCode, Json<ErrorResponse>)> {
    let harness_ids = harnesses
        .iter()
        .map(|harness| harness.id)
        .collect::<Vec<_>>();
    let session_counts = async {
        db.count_sessions_for_harnesses(org_id, &harness_ids)
            .await
            .log_internal_error_json("count harness sessions")
    };
    let session_counts = session_counts.await?;
    let session_counts = session_counts.into_iter().collect::<HashMap<_, _>>();

    Ok(harnesses
        .into_iter()
        .map(|harness| ResourceWithCounts {
            session_count: session_counts.get(&harness.id).copied().unwrap_or(0) as u64,
            inner: harness,
        })
        .collect())
}

/// Harness preset routes: list and show. Harnesses are code presets; there
/// is nothing to create, change or delete.
pub fn routes(state: ApiState) -> Router {
    Router::new()
        .route("/v1/platform/harnesses", get(list_harnesses))
        .route("/v1/platform/harnesses/{harness}", get(get_harness))
        .with_state(state)
}

/// GET /v1/platform/harnesses
#[utoipa::path(
    get,
    path = "/v1/platform/harnesses",
    responses(
        (status = 200, description = "The harness presets", body = ListResponse<WithUrls<ResourceWithCounts<Harness>>>),
        (status = 403, description = "Forbidden"),
        (status = 500, description = "Internal server error")
    ),
    tag = "harnesses"
)]
pub async fn list_harnesses(
    org: ResolvedOrg,
    State(state): State<ApiState>,
) -> ApiResult<ListResponse<WithUrls<ResourceWithCounts<Harness>>>> {
    let harnesses = crate::domains::harnesses::ListHarnesses {}
        .run(&state.ctx(&org))
        .await?;

    let harnesses = add_harnesses_counts(&state.db, org.org_id, harnesses).await?;
    let urls = UrlBuilder::from_auth_config(&state.auth.config);
    Ok(Json(ListResponse::new(harnesses).with_urls(&urls)))
}

/// GET /v1/platform/harnesses/{harness}
///
/// Shows one preset by name: `base`, `conversation`, `worker` or `coding`.
#[utoipa::path(
    get,
    path = "/v1/platform/harnesses/{harness}",
    params(
        ("harness" = String, Path, description = "Preset name: base, conversation, worker or coding")
    ),
    responses(
        (status = 200, description = "Harness preset", body = WithUrls<ResourceWithCounts<Harness>>),
        (status = 400, description = "Unknown harness name", body = ErrorResponse),
        (status = 403, description = "Forbidden"),
        (status = 500, description = "Internal server error")
    ),
    tag = "harnesses"
)]
pub async fn get_harness(
    org: ResolvedOrg,
    State(state): State<ApiState>,
    Path(name): Path<String>,
) -> ApiResult<WithUrls<ResourceWithCounts<Harness>>> {
    let harness = crate::domains::harnesses::GetHarness { id: name }
        .run(&state.ctx(&org))
        .await?;
    let harness = add_harness_counts(&state.db, org.org_id, harness).await?;
    let urls = UrlBuilder::from_auth_config(&state.auth.config);
    Ok(Json(urls.wrap(harness)))
}
