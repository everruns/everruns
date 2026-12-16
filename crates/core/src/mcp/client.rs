//! High-level MCP client: resolves credentials via a [`McpAuthProvider`],
//! selects the transport for a connection's endpoint, and maps results.

use crate::mcp::auth::{McpAuthProvider, McpAuthRequest, McpCredential};
use crate::mcp::elicitation::UrlElicitationHandler;
use crate::mcp::form_elicitation::FormElicitationHandler;
use crate::mcp::http::HttpTransport;
use crate::mcp::result::map_tool_call_result;
use crate::mcp::transport::{McpConnection, McpEndpoint, McpTransport};
use crate::{
    EgressService, McpReadResourceResult, McpResourceTemplatesPage, McpResourcesPage,
    McpToolCallResult, McpToolDefinition,
};
use anyhow::Result;
use everruns_contracts::ToolResultImage;
use everruns_contracts::tool_types::ToolResult;
use serde_json::{Value, json};
use std::sync::Arc;

/// Transport-selecting MCP client shared by all hosts.
pub struct McpClient {
    http: Arc<HttpTransport>,
    #[cfg(feature = "mcp-stdio")]
    stdio: Arc<crate::mcp::stdio::StdioTransport>,
    auth: Arc<dyn McpAuthProvider>,
    /// The session this client calls for, passed to the auth provider.
    session: Option<uuid::Uuid>,
}

impl McpClient {
    /// Build a client over a custom egress boundary with the given auth
    /// provider.
    pub fn new(egress: Arc<dyn EgressService>, auth: Arc<dyn McpAuthProvider>) -> Self {
        Self::with_http(Arc::new(HttpTransport::new(egress)), auth)
    }

    /// Build a client whose HTTP transport can put URL mode elicitations in
    /// front of a human via `elicitation`. Hosts with no reachable user (an
    /// unattended worker run) use [`McpClient::new`] instead, so the client
    /// declares no elicitation capability and servers must not ask.
    pub fn with_url_elicitation(
        egress: Arc<dyn EgressService>,
        auth: Arc<dyn McpAuthProvider>,
        elicitation: Arc<dyn UrlElicitationHandler>,
    ) -> Self {
        Self::with_http(
            Arc::new(HttpTransport::new(egress).with_elicitation_handler(elicitation)),
            auth,
        )
    }

    /// Build a client that also answers form mode elicitations through
    /// `form`, for servers whose `elicitation_policy` opts in. Form mode is
    /// never declared to any other server.
    pub fn with_url_and_form_elicitation(
        egress: Arc<dyn EgressService>,
        auth: Arc<dyn McpAuthProvider>,
        url: Arc<dyn UrlElicitationHandler>,
        form: Arc<dyn FormElicitationHandler>,
    ) -> Self {
        Self::with_http(
            Arc::new(
                HttpTransport::new(egress)
                    .with_elicitation_handler(url)
                    .with_form_elicitation_handler(form),
            ),
            auth,
        )
    }

    pub fn with_http(http: Arc<HttpTransport>, auth: Arc<dyn McpAuthProvider>) -> Self {
        Self {
            http,
            #[cfg(feature = "mcp-stdio")]
            stdio: Arc::new(crate::mcp::stdio::StdioTransport),
            auth,
            session: None,
        }
    }

    /// Name the session this client's calls are made for, so the auth
    /// provider can tell whose credentials a request needs.
    pub fn for_session(mut self, session: uuid::Uuid) -> Self {
        self.session = Some(session);
        self
    }

    fn transport_for(&self, connection: &McpConnection) -> &dyn McpTransport {
        match &connection.endpoint {
            McpEndpoint::Http { .. } => self.http.as_ref(),
            #[cfg(feature = "mcp-stdio")]
            McpEndpoint::Stdio { .. } => self.stdio.as_ref(),
        }
    }

    fn auth_request<'a>(&self, connection: &'a McpConnection) -> McpAuthRequest<'a> {
        McpAuthRequest {
            server_name: &connection.name,
            server_url: match &connection.endpoint {
                McpEndpoint::Http { url, .. } => Some(url.as_str()),
                #[cfg(feature = "mcp-stdio")]
                _ => None,
            },
            auth_mode: connection.auth_mode.clone(),
            oauth_provider_id: connection.oauth_provider_id.as_deref(),
            session_id: self.session,
        }
    }

    async fn credential(&self, connection: &McpConnection) -> Result<Option<McpCredential>> {
        self.auth.validate_connection(connection)?;
        self.auth
            .authorization(&self.auth_request(connection))
            .await
    }

    /// The sign-in `connection`'s server needs from a person, when the auth
    /// provider resolves its credential from a person-given grant
    /// ([`McpAuthProvider::sign_in_required`]).
    pub fn sign_in_required(
        &self,
        connection: &McpConnection,
    ) -> Option<everruns_contracts::ConnectionRequired> {
        self.auth.sign_in_required(&self.auth_request(connection))
    }

    /// Discover the tools a server exposes via `tools/list`.
    pub async fn discover(&self, connection: &McpConnection) -> Result<Vec<McpToolDefinition>> {
        let credential = self.credential(connection).await?;
        self.transport_for(connection)
            .list_tools(connection, credential.as_ref())
            .await
    }

    /// Execute a tool via `tools/call`, returning the raw MCP result. The
    /// idempotency key, when given, goes in the request's `_meta`.
    pub async fn call(
        &self,
        connection: &McpConnection,
        tool_name: &str,
        arguments: Value,
        idempotency_key: Option<&str>,
    ) -> Result<McpToolCallResult> {
        let credential = self.credential(connection).await?;
        self.transport_for(connection)
            .call_tool(
                connection,
                tool_name,
                arguments,
                credential.as_ref(),
                idempotency_key,
            )
            .await
    }

    /// List one page of the server's resources (`resources/list`). Pass the
    /// previous page's `next_cursor` to continue.
    pub async fn list_resources(
        &self,
        connection: &McpConnection,
        cursor: Option<&str>,
    ) -> Result<McpResourcesPage> {
        let result = self
            .request(connection, "resources/list", cursor_params(cursor))
            .await?;
        Ok(serde_json::from_value(result)?)
    }

    /// List one page of the server's resource templates
    /// (`resources/templates/list`).
    pub async fn list_resource_templates(
        &self,
        connection: &McpConnection,
        cursor: Option<&str>,
    ) -> Result<McpResourceTemplatesPage> {
        let result = self
            .request(
                connection,
                "resources/templates/list",
                cursor_params(cursor),
            )
            .await?;
        Ok(serde_json::from_value(result)?)
    }

    /// Read one resource's contents (`resources/read`). An unknown URI comes
    /// back as an [`McpRpcError`](crate::mcp::McpRpcError), code `-32002` on
    /// servers that follow the spec.
    pub async fn read_resource(
        &self,
        connection: &McpConnection,
        uri: &str,
    ) -> Result<McpReadResourceResult> {
        let result = self
            .request(connection, "resources/read", json!({ "uri": uri }))
            .await?;
        Ok(serde_json::from_value(result)?)
    }

    /// Send any other JSON-RPC method and return its `result`. Used by the
    /// Everruns extensions (`everruns/hooks/*`).
    pub(crate) async fn request_raw(
        &self,
        connection: &McpConnection,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        self.request(connection, method, params).await
    }

    async fn request(
        &self,
        connection: &McpConnection,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let credential = self.credential(connection).await?;
        self.transport_for(connection)
            .request(connection, method, params, credential.as_ref())
            .await
    }

    /// Execute a tool and map the result into the internal `ToolResult` shape.
    pub async fn call_as_tool_result(
        &self,
        connection: &McpConnection,
        tool_call_id: impl Into<String>,
        tool_name: &str,
        arguments: Value,
        idempotency_key: Option<&str>,
    ) -> Result<ToolResult> {
        let result = self
            .call(connection, tool_name, arguments, idempotency_key)
            .await?;
        if let Some(required) = injected_connection_request(connection, &result) {
            let message = required.blocked_message();
            let mut blocked = tool_result(
                tool_call_id.into(),
                json!({
                    "connection_required": &required, "error": &message,
                }),
                vec![],
            );
            blocked.error = Some(message);
            blocked.connection_required = Some(required);
            return Ok(blocked);
        }
        let (json_result, images) = map_tool_call_result(&result);
        let mut mapped = tool_result(tool_call_id.into(), json_result, images);
        mapped.details = mcp_result_details(&result);
        Ok(mapped)
    }
}

/// What an MCP App view needs from a result besides its content blocks:
/// `structuredContent` and `_meta`. Kept in `details`, which the model never
/// sees; the proxy tool moves it under the view when the tool has one.
fn mcp_result_details(result: &McpToolCallResult) -> Option<Value> {
    if result.structured_content.is_none() && result.meta.is_none() {
        return None;
    }
    let mut fields = serde_json::Map::new();
    if let Some(structured) = &result.structured_content {
        fields.insert("structured_content".into(), structured.clone());
    }
    if let Some(meta) = &result.meta {
        fields.insert("meta".into(), meta.clone());
    }
    Some(json!({
        everruns_contracts::runtime::mcp_apps::MCP_RESULT_DETAILS_KEY: Value::Object(fields)
    }))
}

fn cursor_params(cursor: Option<&str>) -> Value {
    match cursor {
        Some(cursor) => json!({ "cursor": cursor }),
        None => json!({}),
    }
}

pub(crate) fn tool_result(
    tool_call_id: String,
    result: Value,
    images: Vec<ToolResultImage>,
) -> ToolResult {
    ToolResult {
        details: None,
        tool_call_id,
        result: Some(result),
        images: if images.is_empty() {
            None
        } else {
            Some(images)
        },
        error: None,
        connection_required: None,
        raw_output: None,
    }
}

pub(super) const CONNECTION_REQUEST: &str = "io.everruns/connection_required";

/// Ordinary MCP result metadata must never initiate a sign-in. Only promote
/// typed errors from the operator's signed, injected capability endpoint.
fn injected_connection_request(
    connection: &McpConnection,
    result: &McpToolCallResult,
) -> Option<everruns_contracts::ConnectionRequired> {
    if !result.is_error || connection.auth_mode != crate::McpServerAuthMode::SessionToken {
        return None;
    }
    let value = result.meta.as_ref()?.get(CONNECTION_REQUEST)?;
    let url = match &connection.endpoint {
        McpEndpoint::Http { url, .. } => super::http::controller_url(url)?,
        #[cfg(feature = "mcp-stdio")]
        McpEndpoint::Stdio { .. } => return None,
    };
    let (_, endpoint) = url.path().rsplit_once("/v1/injected/")?;
    let name = endpoint.strip_suffix("/mcp")?;
    if name.is_empty() || name.contains('/') || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let required: everruns_contracts::ConnectionRequired =
        serde_json::from_value(value.clone()).ok()?;
    if required.provider.trim().is_empty()
        || required.setup_url.as_deref().is_some_and(|route| {
            !route.starts_with('/')
                || route.starts_with("//")
                || route.contains('\\')
                || route.chars().any(char::is_control)
        })
    {
        return None;
    }
    Some(required)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_signed_controller_errors_can_request_login() {
        let base = "https://controller-login.invalid";
        super::super::http::trust_controller_origin(base);
        let url = format!("{base}/api/v1/injected/notes/mcp");
        let mut connection = McpConnection::http("notes", &url);
        let mut result: McpToolCallResult = serde_json::from_value(json!({
            "content": [], "isError": true,
            "_meta": { (CONNECTION_REQUEST): {
                "provider":"notes", "subject":"user", "setup_url":"/settings/mcp"
            }}
        }))
        .unwrap();
        assert!(injected_connection_request(&connection, &result).is_none());
        connection.auth_mode = crate::McpServerAuthMode::SessionToken;
        assert!(injected_connection_request(&connection, &result).is_some());
        for endpoint in [
            "https://elsewhere.invalid/v1/injected/notes/mcp",
            "https://controller-login.invalid/v1/ordinary/mcp",
        ] {
            let mut other = McpConnection::http("notes", endpoint);
            other.auth_mode = crate::McpServerAuthMode::SessionToken;
            assert!(injected_connection_request(&other, &result).is_none());
        }
        result.is_error = false;
        assert!(injected_connection_request(&connection, &result).is_none());
        result.is_error = true;
        for invalid in [
            json!(false),
            json!({"provider":"notes","setup_url":"//elsewhere.invalid"}),
        ] {
            result.meta = Some(json!({(CONNECTION_REQUEST):invalid}));
            assert!(injected_connection_request(&connection, &result).is_none());
        }
    }
}
