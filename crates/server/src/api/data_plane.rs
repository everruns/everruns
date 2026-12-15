//! The control plane's `/dp/v1` routes (the data plane calls them, with
//! the link's token), the org token keys, and the org token exchange.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use everruns_contracts::dataplane::{
    AllowanceGrant, AllowanceRequest, FeedAck, FeedBatch, LinkCapabilities,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::state::ApiState;
use crate::auth::middleware::{AuthUser, ResolvedOrg};
use crate::domains::data_plane::{self as dp_domain, ControlPlane, org_internal};

type Reply<T> = Result<Json<T>, (StatusCode, String)>;

pub fn routes(state: ApiState) -> Router {
    Router::new()
        .route("/dp/v1/capabilities", get(capabilities))
        .route(
            everruns_contracts::dataplane::MUTABLE_RECONCILE_PATH,
            post(mutable_reconcile).layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            everruns_contracts::dataplane::FEED_MUTABLE_PATH,
            get(capabilities)
                .post(feed_mutable)
                .layer(axum::extract::DefaultBodyLimit::max(
                    everruns_contracts::dataplane::FEED_INGEST_MAX_BYTES,
                )),
        )
        .route(
            "/dp/v1/feed",
            post(feed).layer(axum::extract::DefaultBodyLimit::max(
                everruns_contracts::dataplane::FEED_INGEST_MAX_BYTES,
            )),
        )
        .route(
            "/dp/v1/feed/health",
            post(feed_health).layer(axum::extract::DefaultBodyLimit::max(
                everruns_contracts::dataplane::FEED_HEALTH_MAX_BYTES,
            )),
        )
        .route("/dp/v1/tenants/{org}/allowances", post(allowances))
        .route("/.well-known/jwks.json", get(jwks))
        .route("/v1/platform/auth/token", post(token))
        .with_state(state)
}

fn control_plane(state: &ApiState) -> Result<Arc<ControlPlane>, (StatusCode, String)> {
    state.data_plane().map_err(internal)
}

fn internal(error: impl std::fmt::Display) -> (StatusCode, String) {
    tracing::warn!(%error, "data plane call failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "the control plane could not answer".into(),
    )
}

/// The link's token: a data plane must send it.
///
/// Decision: a control plane with no link token configured refuses every
/// `/dp/v1` call instead of serving it to anyone. These routes sit under the
/// public API, so an unconfigured server would otherwise take feed batches,
/// allowance requests and lookups from the internet.
fn bearer(headers: &HeaderMap) -> &str {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
}

async fn require_link(
    cp: &ControlPlane,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, String)> {
    if cp.link.token.is_none() && !cp.db.dp_has_link_credentials().await.map_err(internal)? {
        return Err((
            StatusCode::NOT_FOUND,
            "this control plane has no data plane link".into(),
        ));
    }
    dp_domain::credentials::token_plane(cp, bearer(headers))
        .await
        .map_err(internal)?
        .ok_or((
            StatusCode::UNAUTHORIZED,
            "the data plane token is missing or wrong".into(),
        ))
}

fn check_link(token: Option<&str>, headers: &HeaderMap) -> Result<(), (StatusCode, String)> {
    let Some(token) = token else {
        return Err((
            StatusCode::NOT_FOUND,
            "this control plane has no data plane link".into(),
        ));
    };
    let sent = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    let same = sent.len() == token.len()
        && sent
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
    if same {
        Ok(())
    } else {
        Err((
            StatusCode::UNAUTHORIZED,
            "the data plane token is missing or wrong".into(),
        ))
    }
}

async fn capabilities(
    State(state): State<ApiState>,
    headers: HeaderMap,
) -> Reply<LinkCapabilities> {
    let cp = control_plane(&state)?;
    // THREAT[TM-API-034]: discovery sits on the public API listener too.
    if check_link(cp.link.token.as_deref(), &headers).is_err()
        && !dp_domain::credentials::known_token(&cp, bearer(&headers))
            .await
            .map_err(internal)?
    {
        if cp.link.token.is_none() && !cp.db.dp_has_link_credentials().await.map_err(internal)? {
            return Err((
                StatusCode::NOT_FOUND,
                "this control plane has no data plane link".into(),
            ));
        }
        return Err((
            StatusCode::UNAUTHORIZED,
            "the data plane token is missing or wrong".into(),
        ));
    }
    Ok(Json(LinkCapabilities::control_plane()))
}

async fn feed(
    state: State<ApiState>,
    headers: HeaderMap,
    Json(batch): Json<FeedBatch>,
) -> Reply<FeedAck> {
    if batch
        .records
        .iter()
        .any(|record| record.record.needs_mutable_endpoint())
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "stamped mutable feed requires its negotiated endpoint".into(),
        ));
    }
    feed_mutable(state, headers, Json(batch)).await
}

async fn feed_mutable(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(mut batch): Json<FeedBatch>,
) -> Reply<FeedAck> {
    let cp = control_plane(&state)?;
    let plane = require_link(&cp, &headers).await?;
    if !dp_domain::credentials::same_plane(&cp, &plane, &batch.data_plane)
        .await
        .map_err(internal)?
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            "the data plane token is missing or wrong".into(),
        ));
    }
    if batch.source.is_empty() || batch.source.len() > 1024 {
        return Err((StatusCode::BAD_REQUEST, "invalid feed source".into()));
    }
    let cursor = cp
        .db
        .dp_feed_cursor(&batch.source, &plane)
        .await
        .map_err(internal)?;
    batch.data_plane = plane;
    let budgets = crate::domains::budgets::BudgetService::new(state.db.clone());
    dp_domain::feed::ingest_authenticated(&cp, &budgets, state.event_listeners(), batch, cursor)
        .await
        .map(Json)
        .map_err(internal)
}

async fn feed_health(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(mut part): Json<everruns_contracts::dataplane::FeedHealthPart>,
) -> Reply<everruns_contracts::dataplane::FeedHealthPartAck> {
    let cp = control_plane(&state)?;
    let plane = require_link(&cp, &headers).await?;
    if !dp_domain::credentials::same_plane(&cp, &plane, &part.data_plane)
        .await
        .map_err(internal)?
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            "the data plane token is missing or wrong".into(),
        ));
    }
    if part.source.is_empty() || part.source.len() > 1024 {
        return Err((StatusCode::BAD_REQUEST, "invalid feed source".into()));
    }
    let cursor = cp
        .db
        .dp_feed_cursor(&part.source, &plane)
        .await
        .map_err(internal)?;
    part.data_plane = plane;
    // Validation errors are explicit and preserve the primary cursor.
    dp_domain::feed_health::validate(&part)
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let ack = cp
        .db
        .dp_enqueue_health(&part, &cursor)
        .await
        .map_err(internal)?;
    dp_domain::feed_worker::wake_workers();
    Ok(Json(ack))
}

async fn allowances(
    State(state): State<ApiState>,
    Path(org): Path<String>,
    headers: HeaderMap,
    Json(request): Json<AllowanceRequest>,
) -> Reply<AllowanceGrant> {
    let cp = control_plane(&state)?;
    let plane = require_link(&cp, &headers).await?;
    let org_id = org_internal(&org).ok_or((StatusCode::NOT_FOUND, format!("no org {org}")))?;
    dp_domain::allowances::answer_authenticated(&cp, org_id, &request, &plane)
        .await
        .map_err(internal)?
        .map(Json)
        .ok_or((
            StatusCode::NOT_FOUND,
            format!("org {org} is not on a data plane"),
        ))
}

async fn jwks(State(state): State<ApiState>) -> Result<impl IntoResponse, (StatusCode, String)> {
    let cp = control_plane(&state)?;
    let keys = dp_domain::tokens::jwks(&cp).await.map_err(internal)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(keys)))
}

#[derive(Deserialize, Default)]
struct TokenRequest {
    /// The org's public id; the request's org (`X-Org-Id` or the org
    /// cookie) when absent, which is how the edge exchanges a console
    /// session or an API key without knowing the org.
    #[serde(default)]
    org: Option<String>,
}

/// `POST /v1/platform/auth/token`: exchange the caller's credential for an org token
/// of an org they belong to that runs on a data plane.
async fn token(
    State(state): State<ApiState>,
    user: AuthUser,
    resolved: Result<ResolvedOrg, crate::auth::middleware::AuthError>,
    Json(body): Json<TokenRequest>,
) -> Reply<Value> {
    let org = match body.org {
        Some(org) => org,
        None => {
            resolved
                .map_err(|_| {
                    (
                        StatusCode::BAD_REQUEST,
                        "name the organization (org, or the X-Org-Id header)".to_string(),
                    )
                })?
                .public_id
        }
    };
    let membership = user
        .get_org(&org)
        .ok_or((StatusCode::NOT_FOUND, "Organization not found".to_string()))?;
    let cp = control_plane(&state)?;
    if cp
        .db
        .dp_org(membership.org_id)
        .await
        .map_err(internal)?
        .is_none()
    {
        return Err((
            StatusCode::CONFLICT,
            "the organization does not run on a data plane".into(),
        ));
    }
    let (token, exp) = dp_domain::tokens::issue(&cp, membership.org_id, &user.id.to_string())
        .await
        .map_err(internal)?;
    Ok(Json(json!({
        "token": token,
        "token_type": "Bearer",
        "expires_at_unix": exp,
        "org": org,
    })))
}

/// The calls of the injected servers this control plane serves
/// (`injected/hosted.rs`, `domains/data_plane/calls.rs`), as the org's
/// internal caller with the org's feature flags, for an org on a data
/// plane only.
pub struct InjectedCalls(pub ApiState);

#[async_trait::async_trait]
impl crate::injected::hosted::CallRunner for InjectedCalls {
    async fn answer(
        &self,
        org: everruns_contracts::typed_id::OrgId,
        call: &'static dp_domain::calls::Call,
        params: Value,
    ) -> anyhow::Result<dp_domain::calls::Answer> {
        let state = &self.0;
        let cp = control_plane(state).map_err(|(_, message)| anyhow::anyhow!(message))?;
        let org_id = everruns_core::organization::org_internal_id_from_public(org);
        anyhow::ensure!(
            cp.db.dp_org(org_id).await?.is_some(),
            "org {org} is not on a data plane"
        );
        let flags = crate::services::org_feature_flags::resolve_org_feature_flags(
            &state.db,
            org_id,
            &crate::records::FeatureFlagPolicy::current(),
        )
        .await?;
        let ctx = state.internal_ctx(org_id, flags);
        dp_domain::calls::answer(&cp, &ctx, call, params).await
    }
}

async fn mutable_reconcile(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(authority): Json<everruns_contracts::dataplane::MutableAuthority>,
) -> Reply<everruns_contracts::dataplane::MutableAuthority> {
    let cp = control_plane(&state)?;
    let plane = require_link(&cp, &headers).await?;
    let org =
        org_internal(&authority.org).ok_or((StatusCode::BAD_REQUEST, "invalid org".into()))?;
    let placed = cp
        .db
        .dp_org(org)
        .await
        .map_err(internal)?
        .ok_or((StatusCode::NOT_FOUND, "org not placed".into()))?;
    if !dp_domain::credentials::same_plane(&cp, &plane, &placed.data_plane_id)
        .await
        .map_err(internal)?
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            "mutable recovery is not from the org's plane".into(),
        ));
    }
    dp_domain::mutable_recovery::reconcile(&cp, org, Some(&authority))
        .await
        .map(Json)
        .map_err(internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bearer(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        headers
    }

    #[test]
    fn a_control_plane_without_a_link_token_serves_no_data_plane_call() {
        let refused = check_link(None, &HeaderMap::new()).unwrap_err();
        assert_eq!(refused.0, StatusCode::NOT_FOUND);
        assert!(check_link(None, &bearer("anything")).is_err());
    }

    #[test]
    fn a_data_plane_call_needs_the_links_own_token() {
        assert!(check_link(Some("s3cret"), &bearer("s3cret")).is_ok());
        for headers in [HeaderMap::new(), bearer("s3cre"), bearer("s3cret!")] {
            let refused = check_link(Some("s3cret"), &headers).unwrap_err();
            assert_eq!(refused.0, StatusCode::UNAUTHORIZED);
        }
    }
}
