//! A publication-scoped MCP App. Every operation goes through the existing
//! consumer routes, including live audience, Application binding and session
//! checks. This endpoint has no management dispatcher or caller/org override.
use super::{applications, channel_api::ChannelApiState};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, State},
    http::{HeaderMap, Method, Request, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use everruns_contracts::error_causes::LogFault as _;
use serde_json::{Value, json};
use tower::ServiceExt;

const VIEW_URI: &str = "ui://everruns/published/v1/app.html";
const MIME: &str = "text/html;profile=mcp-app";
#[derive(Clone)]
pub struct AppState {
    channels: ChannelApiState,
    application: applications::AppState,
    consumer: Option<Router>,
}
impl AppState {
    pub fn new(channels: ChannelApiState, application: applications::AppState) -> Self {
        Self {
            channels,
            application,
            consumer: None,
        }
    }
    /// Use the deployment's configured consumer routes and middleware.
    pub fn with_consumer_router(mut self, router: Router) -> Self {
        self.consumer = Some(router);
        self
    }

    fn issuer(&self) -> String {
        crate::auth::builtin::root_url_from_api_base(&self.application.auth.config.base_url)
    }
}
pub fn routes(state: AppState) -> Router {
    Router::new()
        .route("/mcp/{kind}/{id}", post(rpc).get(challenge))
        .route(
            "/.well-known/oauth-protected-resource/mcp/{kind}/{id}",
            get(metadata),
        )
        .with_state(state)
}
fn resource(state: &AppState, kind: &str, id: &str) -> Result<String, StatusCode> {
    let url = format!("{}/mcp/{kind}/{id}", state.issuer());
    crate::auth::mcp_oauth::resource::publication_path(&url, &state.issuer())
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(url)
}
fn unauthorized(state: &AppState, kind: &str, id: &str) -> Response {
    (StatusCode::UNAUTHORIZED, [("WWW-Authenticate", format!("Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp/{kind}/{id}\"", state.issuer()))]).into_response()
}
async fn challenge(
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match state.consumer(&kind, &id, &headers).await {
        // Streamable HTTP clients may probe GET after authenticating. There
        // is no SSE stream: 405 stops that probe; 401 would restart OAuth.
        Ok(_) => (StatusCode::METHOD_NOT_ALLOWED, [("Allow", "POST")]).into_response(),
        Err(response) => response,
    }
}
async fn metadata(
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, String)>,
) -> Result<Json<Value>, StatusCode> {
    let resource = resource(&state, &kind, &id)?;
    Ok(Json(
        json!({"resource":resource,"authorization_servers":[state.issuer()],"scopes_supported":["mcp"],"bearer_methods_supported":["header"]}),
    ))
}
type Rpc = super::mcp_endpoint::JsonRpcRequest;
struct Consumer {
    token: String,
    root: String,
    application: bool,
}
impl AppState {
    async fn consumer(
        &self,
        kind: &str,
        id: &str,
        headers: &HeaderMap,
    ) -> Result<Consumer, Response> {
        let resource = resource(self, kind, id).map_err(IntoResponse::into_response)?;
        let bearer = super::channel_auth::extract_bearer(headers)
            .ok_or_else(|| unauthorized(self, kind, id))?;
        // THREAT[TM-MCP-006]: exact aud + mcp_access type. Workspace tokens,
        // PATs, session cookies and another publication's token all fail closed.
        let user = self
            .application
            .auth
            .backend
            .validate_mcp_token(bearer, &resource)
            .await
            .map_err(|_| unauthorized(self, kind, id))?;
        let user = self
            .channels
            .db
            .get_user(user.id)
            .await
            .log_fault("get user")
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())?
            .ok_or_else(|| unauthorized(self, kind, id))?;
        let subject = user.external_id.unwrap_or_else(|| user.id.to_string());
        let email = user.email_verified.then_some(user.email);
        let application = kind == "applications";
        let token = if application {
            applications::exchange_identity(
                &self.application,
                id.parse()
                    .map_err(|_| StatusCode::NOT_FOUND.into_response())?,
                super::channel_auth::ChannelAuthPrincipal {
                    provider: "everruns_mcp".into(),
                    issuer: self.issuer(),
                    identity_realm: resource,
                    subject,
                    email,
                },
            )
            .await
        } else {
            super::runtime_auth::exchange_mcp_identity(
                &super::runtime_auth::AppState {
                    db: self.channels.db.clone(),
                    auth: self.application.auth.clone(),
                    encryption: self.channels.encryption.clone(),
                    verifier: self.channels.auth_verifier.clone(),
                },
                id.into(),
                subject,
                email,
                resource,
            )
            .await
        }
        .map_err(IntoResponse::into_response)?
        .0;
        Ok(Consumer {
            token: token["access_token"]
                .as_str()
                .ok_or_else(|| StatusCode::INTERNAL_SERVER_ERROR.into_response())?
                .into(),
            root: if application {
                format!("/v1/applications/{id}")
            } else {
                format!("/v1/channels/{id}")
            },
            application,
        })
    }
    async fn call(
        &self,
        consumer: &Consumer,
        method: Method,
        path: &str,
        body: Value,
    ) -> Result<Value, String> {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {}", consumer.token))
            .header("content-type", "application/json")
            .body(if body.is_null() {
                Body::empty()
            } else {
                Body::from(body.to_string())
            })
            .map_err(|_| "Invalid request")?;
        let response = self
            .consumer
            .as_ref()
            .ok_or("App router unavailable")?
            .clone()
            .oneshot(request)
            .await
            .map_err(|_| "App unavailable")?;
        if !response.status().is_success() {
            return Err(format!(
                "App request failed ({})",
                response.status().as_u16()
            ));
        }
        let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
            .await
            .map_err(|_| "App response too large")?;
        if bytes.is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_slice(&bytes).map_err(|_| "Invalid app response".into())
    }
    async fn chats(&self, c: &Consumer) -> Result<Value, String> {
        if c.application {
            self.call(c, Method::GET, &format!("{}/manifest", c.root), Value::Null)
                .await
        } else {
            self.call(
                c,
                Method::GET,
                &format!("{}/chat/config", c.root),
                Value::Null,
            )
            .await
        }
    }
    async fn chat_root(&self, c: &Consumer, args: &Value) -> Result<String, String> {
        if !c.application {
            return Ok(c.root.clone());
        }
        let manifest = self.chats(c).await?;
        let chats: Vec<&Value> = manifest["resources"]
            .as_array()
            .ok_or("No chats")?
            .iter()
            .filter(|r| r["kind"] == "chat")
            .collect();
        let selected = args["chat"].as_str();
        let chat = if let Some(selected) = selected {
            chats.iter().copied().find(|r| r["slug"] == selected)
        } else if chats.len() == 1 {
            Some(chats[0])
        } else {
            None
        }
        .ok_or("Select a chat from the app manifest")?;
        let id = chat["resource_id"].as_str().ok_or("Chat unavailable")?;
        Ok(format!("/v1/channels/{id}"))
    }
    async fn action(&self, c: &Consumer, action: &str, args: &Value) -> Result<Value, String> {
        if action == "manifest" {
            return self.chats(c).await;
        }
        let root = self.chat_root(c, args).await?;
        let session = || -> Result<String, String> {
            let id = args["session_id"].as_str().ok_or("session_id required")?;
            let parsed = id
                .parse::<everruns_contracts::typed_id::SessionId>()
                .map_err(|_| "Invalid session_id")?;
            Ok(parsed.to_string())
        };
        if action == "questions.answer" {
            let current = self
                .call(
                    c,
                    Method::GET,
                    &format!("{root}/sessions/{}", session()?),
                    Value::Null,
                )
                .await?;
            if current["pending_questions"]
                .as_array()
                .is_some_and(|batches| {
                    batches.iter().any(|batch| {
                        batch["questions"].as_array().is_some_and(|questions| {
                            questions.iter().any(|q| q["kind"] == "secret")
                        })
                    })
                })
            {
                return Err("This external MCP app cannot collect secrets. Stop this conversation and start a private conversation in the published browser app.".into());
            }
        }
        let (method, path, body) = match action {
            "sessions.list" => (Method::GET, format!("{root}/sessions"), Value::Null),
            "sessions.create" => {
                let config = self
                    .call(c, Method::GET, &format!("{root}/chat/config"), Value::Null)
                    .await?;
                let path = if config["interface_mode"] == "single_with_threads" {
                    format!("{root}/chat/main")
                } else {
                    format!("{root}/sessions")
                };
                (Method::POST, path, json!({}))
            }
            "session.get" => (
                Method::GET,
                format!("{root}/sessions/{}", session()?),
                Value::Null,
            ),
            "events.list" => {
                let after = args["after_sequence"]
                    .as_i64()
                    .unwrap_or(0)
                    .clamp(0, i32::MAX as i64);
                (
                    Method::GET,
                    format!(
                        "{root}/sessions/{}/events?after_sequence={after}&limit=100",
                        session()?
                    ),
                    Value::Null,
                )
            }
            "messages.send" => {
                let text = args["message"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.len() <= 32768)
                    .ok_or("A message of at most 32 KB is required")?;
                (
                    Method::POST,
                    format!("{root}/sessions/{}/messages", session()?),
                    json!({"message":{"role":"user","content":[{"type":"text","text":text}]}}),
                )
            }
            "questions.answer" => (
                Method::POST,
                format!("{root}/sessions/{}/question-answers", session()?),
                args["submission"].clone(),
            ),
            "approvals.decide" => (
                Method::POST,
                format!("{root}/sessions/{}/tool-approvals", session()?),
                args["submission"].clone(),
            ),
            "session.cancel" => (
                Method::POST,
                format!("{root}/sessions/{}/cancel", session()?),
                json!({}),
            ),
            "view.get" => (
                Method::GET,
                format!("{root}/chat/view?session={}", session()?),
                Value::Null,
            ),
            _ => return Err("Unknown app action".into()),
        };
        let mut result = self.call(c, method, &path, body).await?;
        if matches!(action, "session.get" | "sessions.create") {
            return Ok(session_view(result));
        }
        if action == "sessions.list"
            && let Some(rows) = result["data"].as_array_mut()
        {
            for row in rows {
                *row = session_view(std::mem::take(row));
            }
        }
        Ok(result)
    }
}
/// The focused app needs conversation state and pending input, never the
/// consumer API's optional work/debug report or provider metadata.
fn session_view(value: Value) -> Value {
    let mut view = serde_json::Map::new();
    for key in [
        "id",
        "title",
        "status",
        "last_turn_status",
        "parent_session_id",
        "pending_questions",
        "pending_approvals",
    ] {
        if let Some(value) = value.get(key) {
            view.insert(key.into(), value.clone());
        }
    }
    Value::Object(view)
}

fn tool(name: &str, description: &str, visible: bool) -> Value {
    let mut tool = json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":{
        "chat":{"type":"string","description":"Chat slug from app manifest"},"session_id":{"type":"string"},"message":{"type":"string"},
        "action":{"type":"string","enum":["manifest","sessions.list","sessions.create","session.get","events.list","messages.send","questions.answer","approvals.decide","session.cancel","view.get"]},
        "after_sequence":{"type":"integer","minimum":0},"submission":{"type":"object"}},"additionalProperties":false},
        "annotations":{"readOnlyHint":name=="app_status","openWorldHint":name!="app_status"}});
    tool["_meta"] = if visible {
        json!({"ui":{"resourceUri":VIEW_URI}})
    } else {
        json!({"ui":{"visibility":["app"]}})
    };
    tool
}
fn result(data: Value, view: bool) -> Value {
    let mut result =
        json!({"content":[{"type":"text","text":data.to_string()}],"structuredContent":data});
    if view {
        result["_meta"] = json!({"ui":{"resourceUri":VIEW_URI}});
    }
    result
}
fn renderer_origin(state: &AppState) -> String {
    url::Url::parse(&state.application.auth.config.frontend_url)
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_default()
}
fn widget(state: &AppState) -> String {
    let config = json!({"url":format!("{}/mcp-app/published-view",state.application.auth.config.frontend_url.trim_end_matches('/')), "origin":renderer_origin(state)});
    include_str!("app.html").replace(
        "__RENDERER_CONFIG__",
        &config.to_string().replace("</", "<\\/"),
    )
}
fn rpc_error(id: Option<Value>, code: i32, message: &str) -> Response {
    Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})).into_response()
}
async fn rpc(
    State(state): State<AppState>,
    Path((kind, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(rpc): Json<Rpc>,
) -> Response {
    let consumer = match state.consumer(&kind, &id, &headers).await {
        Ok(c) => c,
        Err(response) => return response,
    };
    if rpc.jsonrpc != "2.0" {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if rpc.id.is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    if (rpc.method != "initialize"
        && super::mcp_endpoint::protocol_version_from_headers(&headers).is_err())
        || super::mcp_endpoint::validate_routing_headers(&headers, &rpc).is_err()
    {
        return (StatusCode::BAD_REQUEST, Json(json!({"jsonrpc":"2.0","id":rpc.id,"error":{"code":-32600,"message":"Invalid MCP protocol or routing headers"}}))).into_response();
    }
    let capabilities = json!({"tools":{"listChanged":false},"resources":{},"extensions":{"io.modelcontextprotocol/ui":{"mimeTypes":[MIME]}}});
    let info = json!({"name":"Everruns Published App","version":env!("CARGO_PKG_VERSION")});
    let response = match rpc.method.as_str() {
        "initialize" => Ok(
            json!({"protocolVersion":super::mcp_endpoint::negotiate_protocol_version(rpc.params["protocolVersion"].as_str()),"serverInfo":info,"capabilities":capabilities}),
        ),
        "server/discover" => Ok(
            json!({"supportedVersions":super::mcp_endpoint::SUPPORTED_PROTOCOL_VERSIONS,"capabilities":capabilities,"_meta":{"io.modelcontextprotocol/serverInfo":info}}),
        ),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(
            json!({"tools":[tool("app_open","Open this published app and its chat interface. With message, start or continue a conversation.",true),tool("app_status","Read the current conversation in this app.",true),tool("app_action","Interact with the mounted app. Uses only the current user's consumer permissions.",false)]}),
        ),
        "resources/list" => {
            Ok(json!({"resources":[{"uri":VIEW_URI,"name":"Published app","mimeType":MIME}]}))
        }
        "resources/read" if rpc.params["uri"] == VIEW_URI => Ok(
            json!({"contents":[{"uri":VIEW_URI,"mimeType":MIME,"text":widget(&state),"_meta":{"ui":{"csp":{"connectDomains":[],"resourceDomains":[],"frameDomains":[renderer_origin(&state)]},"prefersBorder":true}}}]}),
        ),
        "tools/call" => {
            let args = &rpc.params["arguments"];
            match rpc.params["name"].as_str().unwrap_or("") {
                "app_action" => state
                    .action(&consumer, args["action"].as_str().unwrap_or(""), args)
                    .await
                    .map(|data| result(data, false)),
                "app_open" | "app_status" => {
                    async {
                        let manifest = state.chats(&consumer).await?;
                        let mut args = args.clone();
                        if !args.is_object() {
                            args = json!({});
                        }
                        if rpc.params["name"] == "app_open" && args["message"].is_string() {
                            if !args["session_id"].is_string() {
                                let session =
                                    state.action(&consumer, "sessions.create", &args).await?;
                                args["session_id"] = session["id"].clone();
                            }
                            state.action(&consumer, "messages.send", &args).await?;
                        }
                        let session = if args["session_id"].is_string() {
                            state.action(&consumer, "session.get", &args).await?
                        } else {
                            Value::Null
                        };
                        Ok(result(
                            json!({"manifest":manifest,"chat":args["chat"],"session":session}),
                            true,
                        ))
                    }
                    .await
                }
                _ => return rpc_error(rpc.id, -32602, "Unknown app tool"),
            }
        }
        "resources/read" => return rpc_error(rpc.id, -32602, "Unknown app resource"),
        _ => return rpc_error(rpc.id, -32601, "Method not found"),
    };
    Json(match response {Ok(value)=>json!({"jsonrpc":"2.0","id":rpc.id,"result":value}),Err(error)=>json!({"jsonrpc":"2.0","id":rpc.id,"result":{"content":[{"type":"text","text":error}],"isError":true}})}).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn focused_sessions_exclude_work_reports_and_provider_metadata() {
        let projected = session_view(
            json!({"id":"session_demo","status":"idle","pending_questions":[],"work":{"private":"CANARY"},"metadata":{"provider":"CANARY"}}),
        );
        assert_eq!(
            projected,
            json!({"id":"session_demo","status":"idle","pending_questions":[]})
        );
    }
}
