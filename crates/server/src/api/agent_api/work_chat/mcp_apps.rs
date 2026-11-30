//! A consumer widget is an event in the caller's own conversation, never an
//! arbitrary server chosen by the browser. Application binding/audience checks
//! run through the same channel authorizer on every request.
use super::*;
use crate::api::common::ApiPolicyResultExt;
use crate::domains::session_commands::mcp_apps::{
    McpAppResourceReadRequest, McpAppToolCallRequest,
};
use everruns_contracts::runtime::mcp_apps::McpAppCallDetails;
use everruns_core::Caller;

pub(super) fn routes() -> Router<ChannelApiState> {
    ["/v1/channels", "/v1/e"]
        .into_iter()
        .fold(Router::new(), |router, prefix| {
            let base =
                format!("{prefix}/{{channel_id}}/sessions/{{session_id}}/mcp-apps/{{event_id}}");
            router
                .route(&format!("{base}/view"), get(view))
                .route(&format!("{base}/tools-call"), post(call_tool))
                .route(&format!("{base}/resources-read"), post(read_resource))
        })
}

async fn target(
    state: &ChannelApiState,
    path: &(String, String, String),
    headers: &HeaderMap,
) -> ApiResponse<(Caller, SessionId, McpAppCallDetails)> {
    let auth = authorize_by_id(state, &path.0, headers, None).await?;
    config(&auth.channel)?;
    let session = callers_session(state, &auth, &path.1).await?;
    let event_id = path.2.parse::<EventId>().map_err(|_| not_found())?;
    let events = state
        .event_service
        .list_advanced(&crate::storage::ListEventsParams {
            session_id: session.id,
            around_id: Some(event_id),
            window: Some(1),
            ..Default::default()
        })
        .await
        .map_err(internal_error)?;
    let event = events
        .iter()
        .find(|event| event.id == event_id)
        .ok_or_else(not_found)?;
    let event = public_event_json(event).ok_or_else(not_found)?;
    if event["type"] != "tool.completed" {
        return Err(not_found());
    }
    let app: McpAppCallDetails =
        serde_json::from_value(event["data"]["details"]["mcp_app"].clone())
            .map_err(|_| not_found())?;
    if !everruns_contracts::runtime::mcp_apps::is_view_uri(&app.resource_uri) {
        return Err(not_found());
    }
    // THREAT[TM-TENANT-024]: internal authority is used only after live
    // publication, Application binding, end-user and session ownership checks.
    // The MCP resolver still uses this stored session's runtime principal.
    Ok((Caller::internal(auth.context.org_id), session.id, app))
}

async fn view(
    State(state): State<ChannelApiState>,
    Path(path): Path<(String, String, String)>,
    headers: HeaderMap,
) -> ApiResponse<Response> {
    let (caller, session, app) = target(&state, &path, &headers).await?;
    let service = state.command_service.as_ref().ok_or_else(not_found)?;
    if !service
        .mcp_app_views_in_consumer(caller.org_id, &app.server)
        .await
    {
        return Ok(Json(
            json!({"html":"","policy":{},"interactive_views":"off","can_call_tools":false}),
        )
        .into_response());
    }
    let view = service
        .read_mcp_app_view(&caller, session, &app.server, &app.resource_uri)
        .await
        .map_policy_or_internal("read consumer MCP view")
        .map_err(IntoResponse::into_response)?;
    let input = state
        .db
        .mcp_app_tool_input(session, path.2.parse::<EventId>().map_err(|_| not_found())?)
        .await
        .map_err(|error| internal_error(error.into()))?
        .unwrap_or_else(|| json!({}));
    let mut view = serde_json::to_value(view).map_err(|error| internal_error(error.into()))?;
    view["tool_input"] = input;
    Ok(Json(view).into_response())
}

#[derive(Deserialize)]
struct ToolRequest {
    name: String,
    #[serde(default)]
    arguments: Value,
    #[serde(default)]
    confirmed: bool,
}
async fn call_tool(
    State(state): State<ChannelApiState>,
    Path(path): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(request): Json<ToolRequest>,
) -> ApiResponse<Response> {
    let (caller, session, app) = target(&state, &path, &headers).await?;
    let service = state.command_service.as_ref().ok_or_else(not_found)?;
    if !service
        .mcp_app_views_in_consumer(caller.org_id, &app.server)
        .await
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "Interactive views are not enabled for consumer chats",
        ));
    }
    let result = service
        .call_mcp_app_tool(
            &caller,
            session,
            McpAppToolCallRequest {
                server: app.server,
                name: request.name,
                arguments: request.arguments,
                confirmed: request.confirmed,
            },
        )
        .await
        .map_policy_or_internal("relay consumer MCP app action")
        .map_err(IntoResponse::into_response)?;
    Ok(Json(result).into_response())
}
#[derive(Deserialize)]
struct ResourceRequest {
    uri: String,
}
async fn read_resource(
    State(state): State<ChannelApiState>,
    Path(path): Path<(String, String, String)>,
    headers: HeaderMap,
    Json(request): Json<ResourceRequest>,
) -> ApiResponse<Response> {
    let (caller, session, app) = target(&state, &path, &headers).await?;
    let service = state.command_service.as_ref().ok_or_else(not_found)?;
    if !service
        .mcp_app_views_in_consumer(caller.org_id, &app.server)
        .await
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "Interactive views are not enabled for consumer chats",
        ));
    }
    let result = service
        .read_mcp_app_resource(
            &caller,
            session,
            McpAppResourceReadRequest {
                server: app.server,
                uri: request.uri,
            },
        )
        .await
        .map_policy_or_internal("relay consumer MCP app action")
        .map_err(IntoResponse::into_response)?;
    Ok(Json(result).into_response())
}
