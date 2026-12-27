//! HTTP routes for the gateway; the gateway core owns topology and shard calls.

use super::*;

pub fn router(gateway: Arc<Gateway>) -> Router {
    router_with_install(gateway, true)
}

/// Internal node listeners share a gateway with standalone serve but must
/// not expose the install push API on the fleet-token listener.
pub(crate) fn router_without_install(gateway: Arc<Gateway>) -> Router {
    let internal = gateway.clone();
    router_with_install(gateway, false).layer(axum::middleware::from_fn(
        move |request: axum::extract::Request, next: axum::middleware::Next| {
            let gateway = internal.clone();
            async move {
                // Standalone serve shares this Gateway with its loopback node
                // listener. The public install auth layer is only on the
                // public listener, so its node-side gateway routes require
                // the private fleet token even after install is set later.
                // A namespace token (`install_auth.rs`) is the exception: on a
                // session route it is what a controller hands an edge, so the
                // edge reaches the session API as any client does, scoped to
                // the token's namespace by `check_org_token`.
                let mut request = request;
                if gateway.install().is_some()
                    && let Some(claims) = namespace_claims(
                        &gateway,
                        request.uri().path().to_owned(),
                        request.headers().clone(),
                    )
                    .await
                {
                    request.extensions_mut().insert(claims);
                    return next.run(request).await;
                }
                if gateway.install().is_some() {
                    crate::node_control::require_link_token(
                        State(gateway.link_token()),
                        request,
                        next,
                    )
                    .await
                } else {
                    next.run(request).await
                }
            }
        },
    ))
}

/// The claims of a verified namespace token (`sessions:write`, never
/// `admin`: a controller uses the fleet token) on a session or workspace
/// route; None for anything else.
// THREAT[TM-TENANT]: an admin JWT or a non-session route still needs the
// fleet token, so a namespace token reaches only its namespace's sessions.
async fn namespace_claims(
    gateway: &Gateway,
    path: String,
    headers: axum::http::HeaderMap,
) -> Option<crate::org_token::OrgTokenClaims> {
    use crate::org_token::{ADMIN, OrgTokenClaimsExt, SESSIONS, bearer};
    let session_route = matches!(
        path.trim_matches('/')
            .split('/')
            .collect::<Vec<_>>()
            .as_slice(),
        ["v1", "sessions", _, ..] | ["v1", "workspaces", _, "fs", ..]
    );
    if !session_route {
        return None;
    }
    let tokens = gateway.org_tokens.get()?;
    let token = bearer(&headers)?.to_owned();
    let claims = tokens.verify(&token).await.ok()?;
    (claims.has(SESSIONS) && !claims.has(ADMIN)).then_some(claims)
}

fn router_with_install(gateway: Arc<Gateway>, include_install: bool) -> Router {
    // Decision: the push API and the cross-shard session list exist only
    // where an install runs; the hosted edge lists sessions on the control
    // plane, per org.
    let installed = include_install.then(|| gateway.install()).flatten();
    let sessions = match installed.as_ref() {
        Some(_) => post(create).get(crate::install::list_sessions),
        None => post(create),
    };
    let session_route = if installed.is_some() {
        get(session)
            .delete(crate::session_lifecycle::delete)
            .patch(crate::session_record::patch)
    } else {
        get(session)
    };
    let install = match installed {
        Some(install) => match install.store.clone() {
            Some(store) => crate::install::routes().merge(crate::install_stream::routes(store)),
            None => crate::install::routes(),
        },
        None => Router::new(),
    };
    Router::new()
        .route("/v1/sessions", sessions)
        .merge(install)
        .route("/v1/sessions/{session}", session_route)
        .route("/v1/sessions/{session}/agent", get(agent))
        .route("/v1/sessions/{session}/move", post(move_session))
        .route("/v1/sessions/{session}/wait", get(wait))
        .route(
            "/v1/sessions/{session}/messages/{message}/cancel",
            post(cancel),
        )
        .route("/v1/shards", get(shards))
        .route("/v1/tools", get(tools))
        .route("/v1/metrics/targets", get(targets))
        .route("/v1/shards/{shard}", axum::routing::delete(retire_shard))
        .route(
            "/v1/shards/{shard}/drain",
            post(drain_shard).delete(undrain_shard),
        )
        .route("/v1/shards/{shard}/nodes", post(add_node))
        .route(
            "/v1/shards/{shard}/protocol/finalize",
            post(finalize_protocol),
        )
        .route(
            "/v1/shards/{shard}/nodes/{node}",
            axum::routing::delete(remove_node),
        )
        .merge(crate::gateway_v1::routes())
        .merge(crate::gateway_fs::routes())
        .layer(axum::extract::DefaultBodyLimit::max(max_request_bytes()))
        .layer(axum::middleware::from_fn_with_state(
            gateway.clone(),
            check_org_token,
        ))
        .layer(axum::middleware::from_fn(retry_after))
        .with_state(gateway.clone())
        .merge(crate::mutable_recovery_api::gateway_router(gateway))
}

/// With org tokens required: a session call needs a token that may drive
/// the session's tenant, and every other `/v1` call needs `admin`. A
/// session of another org answers as a missing one.
async fn check_org_token(
    State(gateway): State<Arc<Gateway>>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use crate::org_token::{ADMIN, OrgTokenClaimsExt, SESSIONS, bearer};
    use axum::response::IntoResponse;
    // A standalone install's outer auth layer has already admitted this
    // caller (API key, mTLS client certificate, or its own JWT). Requiring
    // a second org JWT would reject otherwise valid install credentials.
    if request
        .extensions()
        .get::<crate::install::Caller>()
        .is_some()
    {
        return next.run(request).await;
    }
    // A namespace token the install's auth layer already verified.
    let admitted = request
        .extensions()
        .get::<crate::org_token::OrgTokenClaims>()
        .cloned();
    let claims = match admitted {
        Some(claims) => claims,
        None => {
            let Some(tokens) = gateway.org_tokens.get().cloned() else {
                return next.run(request).await;
            };
            let Some(token) = bearer(request.headers()).map(str::to_owned) else {
                return (StatusCode::UNAUTHORIZED, "org token: none sent").into_response();
            };
            match tokens.verify(&token).await {
                Ok(claims) => claims,
                Err(error) => return error.into_response(),
            }
        }
    };
    let path: Vec<String> = request
        .uri()
        .path()
        .trim_matches('/')
        .split('/')
        .map(str::to_owned)
        .collect();
    let refused = match path
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        // A namespace token drives its own namespace's sessions; the rest
        // of a namespace (agents, secrets, settings) is the controller's.
        ["v1", "namespaces", namespace, "sessions", ..] => (!claims.may_drive(Some(namespace)))
            .then(|| (StatusCode::NOT_FOUND, format!("no namespace {namespace}"))),
        ["v1", "sessions"] => (!claims.has(SESSIONS) && !claims.has(ADMIN)).then(|| {
            (
                StatusCode::FORBIDDEN,
                "org token: no sessions:write scope".to_owned(),
            )
        }),
        ["v1", "sessions", session, ..] => match parse(session) {
            Err(error) => Some(error),
            Ok(id) => match gateway.session_tenant(id).await {
                Err(error) => Some(error),
                Ok(tenant) => (!claims.may_drive(tenant.as_deref()))
                    .then(|| (StatusCode::NOT_FOUND, format!("no session {id}"))),
            },
        },
        ["v1", "workspaces", workspace, ..] => match crate::gateway_fs::session_of(workspace) {
            Err(error) => Some(error),
            Ok(id) => match gateway.session_tenant(id).await {
                Err(error) => Some(error),
                Ok(tenant) => (!claims.may_drive(tenant.as_deref()))
                    .then(|| (StatusCode::NOT_FOUND, format!("no session {id}"))),
            },
        },
        _ => (!claims.has(ADMIN))
            .then(|| (StatusCode::FORBIDDEN, "org token: needs admin".to_owned())),
    };
    if let Some(error) = refused {
        return error.into_response();
    }
    request.extensions_mut().insert(claims);
    next.run(request).await
}

/// The largest request body the gateway takes (`AGENTD_MAX_REQUEST_MB`,
/// default 2 MB).
#[derive(Deserialize, Default)]
struct CancelBody {
    /// The cancel command's id, for retrying it safely.
    #[serde(default)]
    id: Option<uuid::Uuid>,
}

/// `POST /v1/sessions/{id}/messages/{message}/cancel`: cancel the turn of
/// an admitted message.
async fn cancel(
    State(gateway): State<Arc<Gateway>>,
    Path((session, message)): Path<(String, String)>,
    body: Option<Json<CancelBody>>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let session = parse(&session)?;
    let message =
        MessageId::parse(&message).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let id = body.and_then(|Json(b)| b.id);
    Ok((
        StatusCode::ACCEPTED,
        Json(gateway.cancel(session, message, id).await?),
    ))
}

#[derive(Deserialize)]
struct CreateBody {
    /// The agent's definition: an Everruns agent package manifest.
    #[serde(default)]
    agent: Option<Value>,
    /// Instead of `agent`: an agent of `org` by id, at its current
    /// revision from the control plane's config (see `gateway_dp`). The
    /// session is billed to the org.
    #[serde(default)]
    org: Option<String>,
    #[serde(default)]
    agent_ref: Option<String>,
    #[serde(default)]
    shard: Option<ShardId>,
    #[serde(default)]
    id: Option<SessionId>,
    /// The tenant the session's spend is billed to (see `allowance`).
    #[serde(default)]
    tenant: Option<String>,
}

async fn create(
    State(gateway): State<Arc<Gateway>>,
    claims: Option<axum::Extension<crate::org_token::OrgTokenClaims>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    use crate::org_token::{ADMIN, OrgTokenClaimsExt};
    if let Some(install) = gateway.install() {
        let mut body: crate::install::CreateBody =
            serde_json::from_value(body).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        // A namespace token creates in its own namespace only.
        if let Some(axum::Extension(claims)) = &claims
            && !claims.has(ADMIN)
        {
            if body.namespace.as_ref().is_some_and(|ns| *ns != claims.org) {
                return Err((
                    StatusCode::FORBIDDEN,
                    "namespace token: a session of another namespace".into(),
                ));
            }
            body.namespace = Some(claims.org.clone());
        }
        return Ok((
            StatusCode::CREATED,
            Json(install.create(&gateway, body).await?),
        ));
    }
    let mut body: CreateBody =
        serde_json::from_value(body).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    // A token's org is the session's tenant, unless the caller is admin.
    if let Some(axum::Extension(claims)) = &claims
        && !claims.has(ADMIN)
    {
        let mine = |named: &Option<String>| named.as_ref().is_none_or(|o| *o == claims.org);
        if !mine(&body.org) || !mine(&body.tenant) {
            return Err((
                StatusCode::FORBIDDEN,
                "org token: a session of another org".into(),
            ));
        }
        body.tenant = Some(claims.org.clone());
        if body.agent_ref.is_some() {
            body.org = Some(claims.org.clone());
        }
    }
    let (definition, tenant) = match (body.agent, body.org, body.agent_ref) {
        (Some(agent), _, None) => {
            // THREAT[TM-TENANT]: an org's credentials are filled per call
            // for whatever its sessions' definitions name (`mcp.rs`), so a
            // definition that names them comes from the control plane only
            // (by reference, or its own admin calls). A member writing their
            // own could point another agent's credential at their server.
            if let Some(axum::Extension(claims)) = &claims
                && !claims.has(ADMIN)
                && crate::mcp::names_org_credentials(&agent)
            {
                return Err((
                    StatusCode::FORBIDDEN,
                    "org token: a definition naming the org's credentials comes from the control plane"
                        .into(),
                ));
            }
            (agent, body.tenant)
        }
        (None, Some(org), Some(agent)) => {
            let revision = gateway.agent_revision(&org, &agent).await?;
            (revision.package, Some(body.tenant.unwrap_or(org)))
        }
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                "give `agent`, or `org` and `agent_ref`".into(),
            ));
        }
    };
    Ok((
        StatusCode::CREATED,
        Json(
            gateway
                .create(definition, body.shard, body.id, tenant)
                .await?,
        ),
    ))
}

async fn session(
    State(gateway): State<Arc<Gateway>>,
    Path(session): Path<String>,
) -> Result<Json<crate::session_dto::SessionResponse>, ApiError> {
    let id = parse(&session)?;
    let gw = gateway.clone();
    let view = gateway
        .with_shard(id, |shard| {
            let gw = gw.clone();
            async move {
                gw.call::<Lookup<SessionView>>(shard, &format!("/shard/sessions/{id}"), None)
                    .await
            }
        })
        .await?;
    Ok(Json(crate::session_dto::SessionResponse::from(view)))
}

/// `GET /v1/tools`: the tools nodes offer, ready to copy into an agent
/// definition's `tools`. Every node of a fleet runs the same build.
async fn tools(State(gateway): State<Arc<Gateway>>) -> Result<Json<Value>, ApiError> {
    let directory = gateway.directory_shard()?;
    Ok(Json(gateway.call(directory, "/shard/tools", None).await?))
}

/// `GET /v1/sessions/{id}/agent`: the agent definition the session runs.
async fn agent(
    State(gateway): State<Arc<Gateway>>,
    Path(session): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let id = parse(&session)?;
    let gw = gateway.clone();
    let definition = gateway
        .with_shard(id, |shard| {
            let gw = gw.clone();
            async move {
                gw.call(shard, &format!("/shard/sessions/{id}/agent"), None)
                    .await
            }
        })
        .await?;
    Ok(Json(definition))
}

async fn move_session(
    State(gateway): State<Arc<Gateway>>,
    Path(session): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let session = parse(&session)?;
    let to = body["shard"]
        .as_u64()
        .ok_or((StatusCode::BAD_REQUEST, "shard required".to_string()))? as ShardId;
    Ok(Json(gateway.move_session(session, to).await?))
}

/// `POST /v1/shards/{shard}/nodes {"node": 4, "addr": "host:port"}`: add a
/// started node (run with `--join`) to a running shard.
async fn add_node(
    State(gateway): State<Arc<Gateway>>,
    Path(shard): Path<ShardId>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        gateway.call(shard, "/shard/members", Some(&body)).await?,
    ))
}

/// Activate a new shard format only after every member advertises support.
async fn finalize_protocol(
    State(gateway): State<Arc<Gateway>>,
    Path(shard): Path<ShardId>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    // The generic gateway call retries every non-2xx response for 45s. A
    // leader's refusal (an old member cannot decode the target version) is
    // final and should reach the operator immediately. During a mixed roll,
    // an old member has no finalize route, so try the other members.
    let mut last = "no upgraded shard leader answered".to_string();
    for addr in gateway.nodes(shard)? {
        let response = gateway
            .http
            .post(format!("http://{addr}/shard/protocol/finalize"))
            .json(&body)
            .timeout(Duration::from_secs(3))
            .send()
            .await;
        match response {
            Ok(response) if response.status().is_success() => {
                return response.json().await.map(Json).map_err(unavailable);
            }
            Ok(response)
                if response.status() == StatusCode::MISDIRECTED_REQUEST
                    || response.status() == StatusCode::NOT_FOUND =>
            {
                last = format!("{addr}: {}", response.status());
            }
            Ok(response) if response.status().is_client_error() => {
                let status = response.status();
                return Err((status, response.text().await.unwrap_or_default()));
            }
            Ok(response) => last = format!("{addr}: {}", response.status()),
            Err(error) => last = format!("{addr}: {error}"),
        }
    }
    Err(unavailable(last))
}

/// `POST /v1/shards/{shard}/drain`: stop placing new sessions in `shard` and
/// let the rebalancer move its sessions, running turns included, to the
/// other shards. Returns the shard's load; drained when `sessions` is 0.
async fn drain_shard(
    State(gateway): State<Arc<Gateway>>,
    Path(shard): Path<ShardId>,
) -> Result<Json<Value>, ApiError> {
    gateway.set_draining(shard, true).await
}

/// `DELETE /v1/shards/{shard}/drain`: take the shard back into placement.
async fn undrain_shard(
    State(gateway): State<Arc<Gateway>>,
    Path(shard): Path<ShardId>,
) -> Result<Json<Value>, ApiError> {
    gateway.set_draining(shard, false).await
}

/// `DELETE /v1/shards/{shard}`: retire a drained shard. Refused (409) while
/// it still holds sessions. Afterwards gateways stop routing to it, the
/// scraper stops scraping it, and its nodes can be shut down.
async fn retire_shard(
    State(gateway): State<Arc<Gateway>>,
    Path(shard): Path<ShardId>,
) -> Result<Json<Value>, ApiError> {
    let directory = gateway.directory_shard()?;
    let load: crate::api::ShardLoad = gateway.call(shard, "/shard/load", None).await?;
    let slots = gateway
        .registry
        .lock()
        .slots
        .values()
        .filter(|c| **c == shard)
        .count();
    if slots > 0 {
        return Err((
            StatusCode::CONFLICT,
            format!("shard {shard} still holds {slots} directory slots; drain it first"),
        ));
    }
    if load.sessions > 0 {
        return Err((
            StatusCode::CONFLICT,
            format!(
                "shard {shard} still holds {} sessions; drain it first",
                load.sessions
            ),
        ));
    }
    match gateway
        .propose(directory, &Command::RetireShard { shard })
        .await?
    {
        Response::Ok | Response::Duplicate => {
            gateway.refresh_registry().await;
            Ok(Json(json!({ "shard": shard, "retired": true })))
        }
        other => Err((StatusCode::CONFLICT, format!("{other:?}"))),
    }
}

/// `DELETE /v1/shards/{shard}/nodes/{node}`: take a node out of a shard.
async fn remove_node(
    State(gateway): State<Arc<Gateway>>,
    Path((shard, node)): Path<(ShardId, crate::types::NodeId)>,
) -> Result<Json<Value>, ApiError> {
    let nodes = gateway.nodes(shard)?;
    let mut last = String::new();
    for _ in 0..50 {
        for addr in &nodes {
            match gateway
                .http
                .delete(format!("http://{addr}/shard/members/{node}"))
                .timeout(Duration::from_secs(30))
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => {
                    return Ok(Json(r.json().await.map_err(unavailable)?));
                }
                Ok(r) => last = format!("{addr}: {}", r.status()),
                Err(e) => last = format!("{addr}: {e}"),
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Err(unavailable(last))
}

/// Prometheus HTTP service discovery (`http_sd_configs`): every node of
/// every shard, labelled, so a scraper follows the fleet as nodes and shards
/// come and go.
async fn targets(State(gateway): State<Arc<Gateway>>) -> Result<Json<Value>, ApiError> {
    // No target labels: every series already carries `shard` (and per-node
    // ones `node`), and a `node` label on a shard's leader-only series would
    // split it at every leader change.
    let groups: Vec<Value> = gateway
        .topology()?
        .shards
        .values()
        .flat_map(|nodes| nodes.values())
        .map(|addr| json!({ "targets": [addr], "labels": {} }))
        .collect();
    Ok(Json(json!(groups)))
}

async fn shards(State(gateway): State<Arc<Gateway>>) -> Result<Json<Value>, ApiError> {
    let topology = gateway.topology()?;
    let mut out = BTreeMap::new();
    for (shard, nodes) in &topology.shards {
        let mut stats = Vec::new();
        for addr in nodes.values() {
            let url = format!("http://{addr}/shard/stats");
            let value: Option<Stats> = match gateway
                .http
                .get(url)
                .timeout(Duration::from_secs(2))
                .send()
                .await
            {
                Ok(r) => r.json().await.ok(),
                Err(_) => None,
            };
            stats.push(json!({ "addr": addr, "stats": value }));
        }
        out.insert(shard.to_string(), stats);
    }
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
struct WaitQuery {
    turns: u64,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

/// How long past its `timeout_ms` a wait may take to answer.
const WAIT_MARGIN: Duration = Duration::from_secs(5);

/// The answer to a wait that ran out of time: the turn may still be running.
pub(crate) const WAIT_NOT_YET: StatusCode = StatusCode::GATEWAY_TIMEOUT;

/// Long-poll until the session completed `turns` turns. Not part of the
/// Everruns API; the load driver uses it instead of polling.
///
/// Decision (G1 on the Mac mini, 2026-11-29): the whole wait has one
/// deadline, `timeout_ms` plus [`WAIT_MARGIN`]. `with_shard` follows moves
/// and missing sessions, each pass with a fresh shard call and its own
/// budget, so on a busy fleet one wait ran past a minute and its caller gave
/// up on a turn that was still running. Past the deadline the answer is
/// [`WAIT_NOT_YET`]: not done yet, ask again.
async fn wait(
    State(gateway): State<Arc<Gateway>>,
    Path(session): Path<String>,
    Query(query): Query<WaitQuery>,
) -> Result<Json<crate::session_dto::SessionResponse>, ApiError> {
    let id = parse(&session)?;
    let timeout = query.timeout_ms.unwrap_or(30_000);
    let turns = query.turns;
    let gw = gateway.clone();
    let deadline = Duration::from_millis(timeout) + WAIT_MARGIN;
    let waited = tokio::time::timeout(
        deadline,
        gateway.with_shard(id, |shard| {
            let gw = gw.clone();
            async move {
                gw.call_within::<Lookup<SessionView>>(
                    shard,
                    &format!("/shard/sessions/{id}/wait?turns={turns}&timeout_ms={timeout}"),
                    None,
                    Duration::from_millis(timeout) + WAIT_MARGIN,
                )
                .await
            }
        }),
    )
    .await;
    match waited {
        Ok(view) => Ok(Json(crate::session_dto::SessionResponse::from(view?))),
        Err(_) => Err((
            WAIT_NOT_YET,
            format!("turn {turns} of {id} not done within {timeout} ms; wait again"),
        )),
    }
}

#[cfg(test)]
#[path = "gateway_tests.rs"]
mod tests;
