//! Wrapping-key authenticated org/session recovery; only the gateway holds
//! private fleet credentials for ReadIndex and quorum CAS.
use crate::api::Lookup;
use crate::dp::{MutableAuthority, MutableRecoveryStep};
use crate::gateway::Gateway;
use crate::node::Node;
use crate::state::{Command, Response};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use everruns_contracts::typed_id::SessionId;
use std::sync::Arc;
type Error = (StatusCode, String);
pub(crate) fn shard_router(node: Arc<Node>) -> Router {
    Router::new()
        .route(
            "/shard/sessions/{session}/mutable-recovery",
            get(read).post(complete),
        )
        .layer(axum::extract::DefaultBodyLimit::max(4096))
        .with_state(node)
}
pub(crate) fn gateway_router(gateway: Arc<Gateway>) -> Router {
    Router::new()
        .route(
            "/v1/namespaces/{org}/sessions/{session}/mutable-recovery",
            axum::routing::post(sealed_call),
        )
        .route(
            "/v1/namespaces/{org}/mutable-recovery-capabilities",
            axum::routing::post(sealed_capabilities),
        )
        .layer(axum::extract::DefaultBodyLimit::max(8192))
        .with_state(gateway)
}
fn open_call(
    key: &everruns_contracts::dataplane_seal::Key,
    org: &str,
    session: SessionId,
    sealed: &crate::dp::SealedSecret,
    now_ms: i64,
) -> Result<crate::dp::MutableRecoveryCall, Error> {
    let denied = || {
        (
            StatusCode::UNAUTHORIZED,
            "invalid org/session mutable recovery proof".into(),
        )
    };
    if sealed.secret_id != format!("mutable-recovery/{session}")
        || sealed.revision != 1
        || sealed.data_key_id != "mutable-recovery"
        || sealed.source != crate::dp::SecretSource::Stored
    {
        return Err(denied());
    }
    let bytes =
        everruns_contracts::dataplane_seal::unseal(key, org, sealed).map_err(|_| denied())?;
    if bytes.len() > 4096 {
        return Err(denied());
    }
    let call: crate::dp::MutableRecoveryCall =
        serde_json::from_slice(&bytes).map_err(|_| denied())?;
    if call.expires_unix_ms < now_ms || call.expires_unix_ms > now_ms.saturating_add(30_000) {
        return Err(denied());
    }
    if call
        .step
        .as_ref()
        .is_some_and(|step| step.authority.session != session || step.authority.org != org)
    {
        return Err(denied());
    }
    Ok(call)
}
async fn sealed_capabilities(
    State(gateway): State<Arc<Gateway>>,
    Path(org): Path<String>,
    Json(sealed): Json<crate::dp::SealedSecret>,
) -> Result<Json<crate::dp::LinkCapabilities>, Error> {
    let id = sealed
        .secret_id
        .strip_prefix("mutable-recovery/")
        .ok_or((StatusCode::UNAUTHORIZED, "invalid recovery proof".into()))?;
    let id = crate::gateway::parse(id)?;
    let key = gateway.dp_key().ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "data plane wrapping key is unavailable".into(),
    ))?;
    let call = open_call(&key, &org, id, &sealed, crate::node::now_ms())?;
    if call.step.is_some() {
        return Err((
            StatusCode::UNAUTHORIZED,
            "capability probe cannot mutate a session".into(),
        ));
    }
    Ok(Json(crate::dp::LinkCapabilities::data_plane()))
}
async fn sealed_call(
    State(gateway): State<Arc<Gateway>>,
    Path((org, session)): Path<(String, String)>,
    Json(sealed): Json<crate::dp::SealedSecret>,
) -> Result<Json<MutableAuthority>, Error> {
    let id = crate::gateway::parse(&session)?;
    let key = gateway.dp_key().ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "data plane wrapping key is unavailable".into(),
    ))?;
    let call = open_call(&key, &org, id, &sealed, crate::node::now_ms())?;
    // Authenticate scope before either proof or activation can mutate state.
    let authority = current(&gateway, id, None).await?;
    if authority.org != org {
        return Err((
            StatusCode::NOT_FOUND,
            "session is not in this organization".into(),
        ));
    }
    let body = call.step.map(|step| serde_json::json!(step));
    let answer = match body {
        Some(body) => current(&gateway, id, Some(&body)).await?,
        None => authority,
    };
    if answer.org != org {
        return Err((StatusCode::CONFLICT, "session organization changed".into()));
    }
    Ok(Json(answer))
}
async fn read(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
) -> Result<Json<Lookup<MutableAuthority>>, Error> {
    let id = crate::gateway::parse(&session)?;
    crate::api_files::read_barrier(&node)
        .await
        .map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e.to_string()))?;
    let state = node.shared.state.read();
    if state.active_protocol_version() < 4 {
        return Err((
            StatusCode::CONFLICT,
            "finalize protocol4 before mutable recovery".into(),
        ));
    }
    Ok(Json(match state.sessions.get(&id) {
        Some(s) => Lookup::Here(
            crate::state::mutable_recovery::authority(s, id, state.incarnation)
                .ok_or((StatusCode::CONFLICT, "session has no org".into()))?,
        ),
        None => match state.forwarded.get(&id) {
            Some(left) => Lookup::Moved { shard: left.shard },
            None => Lookup::Missing,
        },
    }))
}
async fn complete(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
    Json(step): Json<MutableRecoveryStep>,
) -> Result<Json<Lookup<MutableAuthority>>, Error> {
    let id: SessionId = crate::gateway::parse(&session)?;
    if id != step.authority.session {
        return Err((StatusCode::BAD_REQUEST, "recovery session mismatch".into()));
    }
    let (response, _) = node
        .propose(Command::CompleteMutableRecovery {
            step,
            now_ms: crate::node::now_ms(),
        })
        .await
        .map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e.to_string()))?;
    match response {
        Response::Ok | Response::Duplicate => read(State(node), Path(session)).await,
        Response::Moved { shard } => Ok(Json(Lookup::Moved { shard })),
        Response::NotFound => Ok(Json(Lookup::Missing)),
        other => Err((
            StatusCode::CONFLICT,
            format!("mutable recovery CAS refused: {other:?}"),
        )),
    }
}
async fn current(
    gateway: &Gateway,
    id: SessionId,
    body: Option<&serde_json::Value>,
) -> Result<MutableAuthority, Error> {
    // Authority never follows a cached placement: an old live copy must not
    // attest after the directory moved or permanently deleted the session.
    let placed = gateway.placement(id).await?.ok_or((
        StatusCode::NOT_FOUND,
        "session has no directory owner".into(),
    ))?;
    let path = format!("/shard/sessions/{id}/mutable-recovery");
    let reply: Lookup<MutableAuthority> = gateway.call(placed.shard, &path, body).await?;
    match reply {
        Lookup::Here(authority) if authority.generation == placed.generation => Ok(authority),
        _ => Err((
            StatusCode::CONFLICT,
            "mutable authority placement changed; retry".into(),
        )),
    }
}
/// An install has no CP mirror database. It still proves current directory
/// ownership and quorum-CAS authorizes its new archive baseline.
pub(crate) async fn install_reconcile(
    State(gateway): State<Arc<Gateway>>,
    Json(expected): Json<MutableAuthority>,
) -> Result<Json<MutableAuthority>, Error> {
    let id = expected.session;
    let current = current(&gateway, id, None).await?;
    if current != expected {
        return Err((StatusCode::CONFLICT, "mutable source changed".into()));
    }
    let request = everruns_contracts::typed_id::EventId::new();
    let proof = serde_json::json!(MutableRecoveryStep {
        authority: current.clone(),
        request,
        activate: false
    });
    let _ = self::current(&gateway, id, Some(&proof)).await?;
    let activate = serde_json::json!(MutableRecoveryStep {
        authority: current,
        request,
        activate: true
    });
    self::current(&gateway, id, Some(&activate)).await.map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::dataplane_seal as seal;
    fn sealed(
        key: &seal::Key,
        org: &str,
        id: SessionId,
        call: crate::dp::MutableRecoveryCall,
    ) -> crate::dp::SealedSecret {
        seal::seal(
            key,
            "mutable-recovery",
            org,
            &format!("mutable-recovery/{id}"),
            1,
            &serde_json::to_vec(&call).unwrap(),
            seal::random_nonce(),
        )
        .unwrap()
    }
    #[test]
    fn callback_proof_is_bound_to_plane_org_session_scope_and_expiry() {
        let key = seal::random_key();
        let other = seal::random_key();
        let id = SessionId::new();
        let call = crate::dp::MutableRecoveryCall {
            expires_unix_ms: 20_000,
            step: None,
        };
        let body = sealed(&key, "org-a", id, call);
        assert!(open_call(&key, "org-a", id, &body, 10_000).is_ok());
        assert!(open_call(&other, "org-a", id, &body, 10_000).is_err());
        assert!(open_call(&key, "org-b", id, &body, 10_000).is_err());
        assert!(open_call(&key, "org-a", SessionId::new(), &body, 10_000).is_err());
        assert!(open_call(&key, "org-a", id, &body, 20_001).is_err());
    }
    #[test]
    fn authenticated_outer_scope_cannot_smuggle_another_orgs_cas() {
        let key = seal::random_key();
        let id = SessionId::new();
        let body = sealed(
            &key,
            "org-a",
            id,
            crate::dp::MutableRecoveryCall {
                expires_unix_ms: 20_000,
                step: Some(MutableRecoveryStep {
                    request: everruns_contracts::typed_id::EventId::new(),
                    activate: false,
                    authority: MutableAuthority {
                        session: id,
                        org: "org-b".into(),
                        incarnation: 1,
                        generation: 1,
                        history_branch: 0,
                        revision: 0,
                        pending: true,
                    },
                }),
            },
        );
        assert!(open_call(&key, "org-a", id, &body, 10_000).is_err());
    }
}
