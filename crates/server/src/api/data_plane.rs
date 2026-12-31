//! The org token keys and the org token exchange, plus the injected
//! calls this server answers for orgs on a data plane.
//!
//! Decision: the server serves no `/dp/v1` routes. Nodes deliver their feed,
//! Health and spend questions to their own install (`node --install`), and
//! the server reads the install's public `/v1/stream` (`stream_pull.rs`).

use everruns_contracts::error_causes::WithCauses;

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::api::state::ApiState;
use crate::auth::middleware::{AuthUser, ResolvedOrg};
use crate::domains::data_plane::{self as dp_domain, ControlPlane};

type Reply<T> = Result<Json<T>, (StatusCode, String)>;

pub fn routes(state: ApiState) -> Router {
    Router::new()
        .route("/.well-known/jwks.json", get(jwks))
        .route("/v1/platform/auth/token", post(token))
        .with_state(state)
}

fn control_plane(state: &ApiState) -> Result<Arc<ControlPlane>, (StatusCode, String)> {
    state.data_plane().map_err(internal)
}

fn internal<Kind>(error: impl WithCauses<Kind>) -> (StatusCode, String) {
    tracing::warn!(error = %error.with_causes(), "data plane call failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "the control plane could not answer".into(),
    )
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
