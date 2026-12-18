// MCP endpoint tool registry for Everruns' own MCP server.
//
// Decisions:
// - Emit only standard MCP tool fields.
// - Shape tool discovery/results to the negotiated protocol version:
//   `2025-06-18` gets `title`, `outputSchema`, and structured output support;
//   `2025-03-26` omits those newer fields.
// - Keep execution-only data such as timeout internal to the registry.
// - A read-only personal access token lists and calls only the tools in
//   `READ_ONLY_TOOLS` (knowledge/security/pat-scopes.md, Decision 5). The list
//   is explicit rather than read from `readOnlyHint`, and a test keeps the two
//   equal, so an annotation is never the only control. A tool missing from it,
//   a new one included, is refused to a read token.

use everruns_core::McpToolAnnotations;
use serde::Serialize;
use serde_json::{Value, json};

use super::supports_rich_tool_shape;
use crate::auth::pat_scope::RouteAccess;

/// Tools that change nothing, the only ones a read-only personal access
/// token may list or call. Everything else is `Write`.
pub(super) const READ_ONLY_TOOLS: &[&str] = &[
    "me",
    "list_organizations",
    "session_get_status",
    "discover",
    "query",
    "agent_get_card",
    "everruns_home",
    "session_view",
    "harness_get_card",
    "capability_get_card",
    "knowledge_get_card",
    "session_open",
    "app_read",
    "app_bootstrap",
    // Room tools (`room_tools`). `room_read_unread` is not here: it marks
    // what it returns read.
    "room_list",
    "room_read",
    "room_who_read",
    "room_list_files",
    "room_read_file",
    "room_file_history",
    "room_recall",
    "room_facts",
];

/// Access class of an MCP tool for personal access token scopes.
pub(super) fn tool_access(name: &str) -> RouteAccess {
    if READ_ONLY_TOOLS.contains(&name) {
        RouteAccess::Read
    } else {
        RouteAccess::Write
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpEndpointToolDefinition {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
    #[serde(skip_serializing_if = "Option::is_none", rename = "outputSchema")]
    pub output_schema: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<McpToolAnnotations>,
    /// MCP `Icon[]`; entrypoint tools only (MCP Apps, see `apps`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icons: Option<Value>,
    /// MCP Apps linkage (`_meta.ui`) and host extensions (`_meta["openai/ui"]`).
    #[serde(skip_serializing_if = "Option::is_none", rename = "_meta")]
    pub meta: Option<Value>,
    #[serde(skip_serializing)]
    timeout_ms: u64,
}

impl McpEndpointToolDefinition {
    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }

    pub fn has_output_schema(&self) -> bool {
        self.output_schema.is_some()
    }
}

pub fn tool_definitions(
    protocol_version: &str,
    org_id_description: &str,
) -> Vec<McpEndpointToolDefinition> {
    let mut tools = vec![
        me_tool(protocol_version),
        list_organizations_tool(protocol_version),
        agent_run_tool(protocol_version, org_id_description),
        session_send_message_tool(protocol_version, org_id_description),
        session_get_status_tool(protocol_version, org_id_description),
        discover_tool(protocol_version, org_id_description),
        query_tool(protocol_version, org_id_description),
        execute_tool(protocol_version, org_id_description),
    ];
    tools.extend(super::room_tools::room_tools(
        protocol_version,
        org_id_description,
    ));
    // Entity cards use the rich tool metadata introduced in MCP 2025-06-18 (and carried
    // forward in 2026-07-28). Older clients negotiate the fallback protocol and
    // don't see card tools.
    if supports_rich_tool_shape(protocol_version) {
        tools.push(agent_get_card_tool(protocol_version, org_id_description));
        tools.extend(workspace_tools(protocol_version, org_id_description));
        // MCP Apps views (knowledge/ui/mcp-apps.md). Listed for every
        // rich-shape client: a host without MCP Apps shows the text result,
        // and a 2025-era host declared its capabilities only at `initialize`,
        // which a stateless server never sees again.
        tools.push(home_tool(protocol_version, org_id_description));
        tools.push(session_view_tool(protocol_version, org_id_description));
        tools.push(answer_question_tool(protocol_version, org_id_description));
        tools.push(decide_approval_tool(protocol_version, org_id_description));
    }
    // Credential-collecting tools answer with a URL mode elicitation, which is
    // delivered as an MRTR `input_required` result. MRTR exists only in
    // 2026-07-28, and without it the tool could not do its job without asking
    // the client for the credential itself — exactly what it must never do. So
    // 2025-era clients do not see them at all.
    if supports_url_elicitation(protocol_version) {
        tools.push(session_set_secret_tool(
            protocol_version,
            org_id_description,
        ));
        tools.push(connect_tool(protocol_version, org_id_description));
    }
    tools
}

/// Whether the negotiated protocol can carry a multi-round tool result (MRTR),
/// which is what both elicitation modes ride in. 2026-07-28 only.
pub(super) fn supports_mrtr(protocol_version: &str) -> bool {
    protocol_version == super::MCP_PROTOCOL_VERSION_LATEST
}

/// Whether the negotiated protocol can carry a URL mode elicitation.
pub(super) fn supports_url_elicitation(protocol_version: &str) -> bool {
    supports_mrtr(protocol_version)
}

fn session_set_secret_tool(
    protocol_version: &str,
    org_id_description: &str,
) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        "session_set_secret",
        "Set Session Secret",
        "Store an encrypted secret (API key, token, password) on a session. This tool never \
         accepts the value: pass only the secret's name, and Everruns responds with a URL for \
         the user to open, where a form served by Everruns collects the value directly. The \
         value therefore never passes through this MCP client or the model. Call it again \
         after the user reports finishing to confirm the secret is stored. Pass `url` to make \
         it a bound secret: an API key the agent's shell uses as $NAME in HTTP requests to that \
         URL but can never read; with `scope: agent` it serves every session of the agent.",
        with_organization_id(
            object_schema(
                vec![
                    id_property("session_id", "Session to store the secret on"),
                    (
                        "name",
                        json!({
                            "type": "string",
                            "description": "Secret name, e.g. OPENAI_API_KEY. Names are case-sensitive.",
                            "minLength": 1,
                            "maxLength": 255
                        }),
                    ),
                    (
                        "url",
                        json!({
                            "type": "string",
                            "description": "Bind the secret to this https URL prefix, e.g. https://api.example.com. The value is then write-only and sent only to this URL.",
                            "format": "uri"
                        }),
                    ),
                    (
                        "auth",
                        json!({
                            "type": "string",
                            "enum": ["bearer", "header"],
                            "description": "How a bound value is sent: `Authorization: Bearer <value>` (default) or a custom header."
                        }),
                    ),
                    (
                        "header",
                        json!({
                            "type": "string",
                            "description": "Header name when auth is `header`, e.g. X-Api-Key."
                        }),
                    ),
                    (
                        "scope",
                        json!({
                            "type": "string",
                            "enum": ["session", "agent"],
                            "description": "`session` (default) or `agent`: a bound secret for every session of the session's agent."
                        }),
                    ),
                ],
                vec!["session_id", "name"],
            ),
            org_id_description,
        ),
        Some(json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "name": { "type": "string" },
                "session_id": { "type": "string" },
                "organization_id": { "type": "string" },
                "stored": { "type": "boolean" },
                "message": { "type": "string" }
            },
            "required": ["name", "session_id", "stored"]
        })),
        None,
        15_000,
    )
}

fn connect_tool(protocol_version: &str, org_id_description: &str) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        "connect",
        "Connect a Provider",
        "Authorize Everruns to act on the user's behalf in a third-party provider (the \
         connection an agent needs when a tool reports connection_required). This tool never \
         accepts credentials: Everruns responds with a URL for the user to open, and the \
         authorization happens between the user and the provider. Call it again after the \
         user reports finishing to confirm the connection exists.",
        with_organization_id(
            object_schema(
                vec![(
                    "provider",
                    json!({
                        "type": "string",
                        "description": "Provider to connect, e.g. github. Use discover to see which providers an agent's capabilities require.",
                        "minLength": 1,
                        "maxLength": 255
                    }),
                )],
                vec!["provider"],
            ),
            org_id_description,
        ),
        Some(json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "provider": { "type": "string" },
                "connected": { "type": "boolean" },
                "message": { "type": "string" }
            },
            "required": ["provider", "connected"]
        })),
        None,
        15_000,
    )
}

pub fn tool_definition(
    tool_name: &str,
    protocol_version: &str,
    org_id_description: &str,
) -> Option<McpEndpointToolDefinition> {
    tool_definitions(protocol_version, org_id_description)
        .into_iter()
        .find(|tool| tool.name == tool_name)
}

fn me_tool(protocol_version: &str) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        "me",
        "Current User",
        "Get the current authenticated user's profile and default organization context. MCP calls are stateless; to work in another organization, call list_organizations and pass that org's id as organization_id on each org-scoped tool call.",
        object_schema(vec![], vec![]),
        Some(me_output_schema()),
        Some(read_only_annotations()),
        5_000,
    )
}

fn list_organizations_tool(protocol_version: &str) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        "list_organizations",
        "List Organizations",
        "List all organizations the authenticated user belongs to, with their role in each. MCP has no current-organization switch; use this to find an org id, then pass it as organization_id on each org-scoped tool call. When organization_id is omitted, tools use the default organization from me.",
        object_schema(vec![], vec![]),
        Some(json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "organizations": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "id": { "type": "string" },
                            "name": { "type": "string" },
                            "role": { "type": "string" }
                        },
                        "required": ["id", "name", "role"]
                    }
                },
                "count": { "type": "integer" }
            },
            "required": ["organizations", "count"]
        })),
        Some(read_only_annotations()),
        5_000,
    )
}

fn agent_run_tool(protocol_version: &str, org_id_description: &str) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        "agent_run",
        "Run Agent",
        "Create a new session and send the first message to an agent. Returns the session ID and message ID. Use session_get_status to poll for the agent's response, or connect to the SSE stream at /api/v1/platform/sessions/{session_id}/sse for real-time events. To show the session UI, call session_open with the returned session_id.",
        object_schema(
            vec![
                id_property(
                    "agent_id",
                    "Agent ID (format: agent_{32-hex}). The agent to run.",
                ),
                (
                    "harness",
                    json!({
                        "type": "string",
                        "description": "Optional harness preset (base, conversation, worker or coding). Used when no agent_id is provided.",
                        "enum": ["base", "conversation", "worker", "coding"]
                    }),
                ),
                (
                    "message",
                    json!({
                        "type": "string",
                        "description": "The initial user message to send to the agent.",
                        "minLength": 1
                    }),
                ),
                ("files", super::files::files_schema()),
                (
                    "title",
                    json!({
                        "type": "string",
                        "description": "Optional session title."
                    }),
                ),
                id_property(
                    "model_id",
                    "Optional model override (format: model_{32-hex}).",
                ),
                (
                    "budget_limit",
                    json!({
                        "type": "number",
                        "description": "Optional budget limit. Creates a session budget that stops the agent at this amount."
                    }),
                ),
                (
                    "budget_currency",
                    json!({
                        "type": "string",
                        "description": "Budget currency (default: usd)."
                    }),
                ),
                (
                    "budget_soft_limit",
                    json!({
                        "type": "number",
                        "description": "Optional soft limit. Must be less than or equal to budget_limit."
                    }),
                ),
                (
                    "organization_id",
                    json!({
                        "type": "string",
                        "description": org_id_description,
                        "pattern": "^org_[0-9a-f]{32}$"
                    }),
                ),
            ],
            vec!["message"],
        ),
        Some(json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "session_id": { "type": "string" },
                "organization_id": { "type": "string" },
                "message_id": { "type": "string" },
                "status": { "type": "string" },
                "hint": { "type": "string" },
                "budget_id": { "type": "string" },
                "view_url": { "type": "string" },
                "ui_link": { "type": "string" }
            },
            "required": ["session_id", "message_id", "status", "hint"],
            "additionalProperties": false
        })),
        Some(McpToolAnnotations {
            read_only_hint: Some(false),
            destructive_hint: Some(false),
            idempotent_hint: Some(false),
            open_world_hint: Some(true),
        }),
        15_000,
    )
}

fn session_send_message_tool(
    protocol_version: &str,
    org_id_description: &str,
) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        "session_send_message",
        "Send Session Message",
        "Send a follow-up message to an existing session. The agent will process the message and generate a response. Use session_get_status to poll for completion, or connect to the SSE stream. To show the session UI, call session_open with this session_id.",
        object_schema(
            vec![
                id_property("session_id", "Session ID (format: session_{32-hex})."),
                (
                    "message",
                    json!({
                        "type": "string",
                        "description": "The user message to send.",
                        "minLength": 1
                    }),
                ),
                ("files", super::files::files_schema()),
                (
                    "organization_id",
                    json!({
                        "type": "string",
                        "description": org_id_description,
                        "pattern": "^org_[0-9a-f]{32}$"
                    }),
                ),
            ],
            vec!["session_id", "message"],
        ),
        Some(json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "message_id": { "type": "string" },
                "session_status": { "type": "string" },
                "session_id": { "type": "string" },
                "organization_id": { "type": "string" },
                "hint": { "type": "string" },
                "view_url": { "type": "string" },
                "ui_link": { "type": "string" }
            },
            "required": ["message_id", "session_status", "session_id", "hint"]
        })),
        Some(McpToolAnnotations {
            read_only_hint: Some(false),
            destructive_hint: Some(false),
            idempotent_hint: Some(false),
            open_world_hint: Some(true),
        }),
        15_000,
    )
}

fn session_get_status_tool(
    protocol_version: &str,
    org_id_description: &str,
) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        "session_get_status",
        "Get Session Status",
        "Get the current status of a session and its recent events. Returns the session status (started/active/idle), the latest agent message if available, and recent events. Use this to poll for agent responses after sending a message. When the agent's last turn needed a person, it also returns sign_in_needed (an MCP server or connection to sign in to, with a link to show the person) or secret_needed (call session_set_secret). Call session_open separately when the user needs to inspect or interact with the session UI.",
        object_schema(
            vec![
                id_property("session_id", "Session ID (format: session_{32-hex})."),
                (
                    "since_event_id",
                    json!({
                        "type": "string",
                        "description": "Only return events after this event ID (for incremental polling). Does not filter latest_output."
                    }),
                ),
                (
                    "event_types",
                    json!({
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Filter the event page to specific event types. Does not filter latest_output."
                    }),
                ),
                (
                    "organization_id",
                    json!({
                        "type": "string",
                        "description": org_id_description,
                        "pattern": "^org_[0-9a-f]{32}$"
                    }),
                ),
            ],
            vec!["session_id"],
        ),
        Some(json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "session_id": { "type": "string" },
                "organization_id": { "type": "string" },
                "status": { "type": ["string", "null"] },
                "agent_id": { "type": ["string", "null"] },
                "title": { "type": ["string", "null"] },
                "latest_output": {
                    "type": ["string", "null"],
                    "description": "Latest non-empty visible agent reply in the session, including send_message deliveries, independent of event filters and cursors. Excludes commentary and unsent tool arguments. Remains the previous reply when a turn says nothing; null if no visible text reply exists."
                },
                "last_event_id": { "type": ["string", "null"] },
                "event_count": { "type": "integer" },
                "view_url": { "type": "string" },
                "ui_link": { "type": "string" },
                "events": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "id": { "type": ["string", "null"] },
                            "type": { "type": ["string", "null"] },
                            "ts": { "type": ["string", "null"] }
                        },
                        "required": ["id", "type", "ts"]
                    }
                }
            },
            "required": ["session_id", "status", "agent_id", "title", "latest_output", "last_event_id", "event_count", "events"]
        })),
        Some(read_only_annotations()),
        10_000,
    )
}

fn discover_tool(protocol_version: &str, org_id_description: &str) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        "discover",
        "Discover Operations",
        everruns_capabilities::capabilities::PLATFORM_DISCOVER_DESCRIPTION,
        with_organization_id(
            everruns_capabilities::capabilities::discover_input_schema(),
            org_id_description,
        ),
        Some(discover_output_schema()),
        Some(read_only_annotations()),
        10_000,
    )
}

fn query_tool(protocol_version: &str, org_id_description: &str) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        "query",
        "Query Commands",
        everruns_capabilities::capabilities::PLATFORM_QUERY_DESCRIPTION,
        with_organization_id(
            everruns_capabilities::capabilities::query_input_schema(),
            org_id_description,
        ),
        None,
        Some(read_only_annotations()),
        65_000,
    )
}

fn execute_tool(protocol_version: &str, org_id_description: &str) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        "execute",
        "Execute Commands",
        everruns_capabilities::capabilities::PLATFORM_EXECUTE_DESCRIPTION,
        with_organization_id(
            everruns_capabilities::capabilities::execute_input_schema(),
            org_id_description,
        ),
        None,
        Some(McpToolAnnotations {
            read_only_hint: Some(false),
            destructive_hint: Some(true),
            idempotent_hint: Some(false),
            open_world_hint: Some(true),
        }),
        65_000,
    )
}

fn agent_get_card_tool(
    protocol_version: &str,
    org_id_description: &str,
) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        "agent_get_card",
        "Get Agent Card",
        "Show an agent card with name, status, description, tags, token usage, and session count. Opens an MCP Apps view in supported hosts and returns a short text summary otherwise. Use the agent ID or unique machine name (for example dad-jokes-agent); search agents first if you only know the display name.",
        object_schema(
            vec![
                (
                    "agent_id",
                    json!({
                        "type": "string",
                        "description": "Agent ID (format: agent_{32-hex}) or unique agent name within the organization.",
                        "minLength": 1
                    }),
                ),
                (
                    "organization_id",
                    json!({
                        "type": "string",
                        "description": org_id_description,
                        "pattern": "^org_[0-9a-f]{32}$"
                    }),
                ),
            ],
            vec!["agent_id"],
        ),
        // The view consumes structuredContent; text-only clients get a summary.
        None,
        Some(read_only_annotations()),
        10_000,
    )
}

fn home_tool(protocol_version: &str, org_id_description: &str) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        super::apps::HOME_TOOL,
        "Everruns",
        "Open the Everruns home panel: the user's agents, their recent sessions, and every question or approval waiting on them. Takes no arguments. In hosts that render MCP Apps this is an interactive panel where the user can start an agent, answer a question, or approve a tool call.",
        with_organization_id(object_schema(vec![], vec![]), org_id_description),
        None,
        Some(read_only_annotations()),
        15_000,
    )
}

fn session_view_tool(
    protocol_version: &str,
    org_id_description: &str,
) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        super::apps::SESSION_VIEW_TOOL,
        "Session View",
        "App-only: the state the Everruns session view renders (status, recent messages, and any question or approval waiting on the user). Models should use session_get_status.",
        with_organization_id(
            object_schema(
                vec![id_property(
                    "session_id",
                    "Session ID (format: session_{32-hex}).",
                )],
                vec!["session_id"],
            ),
            org_id_description,
        ),
        None,
        Some(read_only_annotations()),
        10_000,
    )
}

fn answer_question_tool(
    protocol_version: &str,
    org_id_description: &str,
) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        super::apps::ANSWER_TOOL,
        "Answer Agent Question",
        "App-only: answer or decline the ask_user question set a session is waiting on, from the Everruns session view. Answers are checked against what the agent actually asked.",
        with_organization_id(
            object_schema(
                vec![
                    id_property("session_id", "Session ID (format: session_{32-hex})."),
                    (
                        "tool_call_id",
                        json!({ "type": "string", "description": "The ask_user call being answered." }),
                    ),
                    (
                        "status",
                        json!({ "type": "string", "enum": ["answered", "declined"] }),
                    ),
                    (
                        "answers",
                        json!({
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "selected": { "type": "array", "items": { "type": "string" } },
                                    "other_text": { "type": ["string", "null"] }
                                },
                                "required": ["id"],
                                "additionalProperties": false
                            }
                        }),
                    ),
                ],
                vec!["session_id", "status"],
            ),
            org_id_description,
        ),
        None,
        Some(McpToolAnnotations {
            read_only_hint: Some(false),
            destructive_hint: Some(false),
            idempotent_hint: Some(false),
            open_world_hint: Some(false),
        }),
        15_000,
    )
}

fn decide_approval_tool(
    protocol_version: &str,
    org_id_description: &str,
) -> McpEndpointToolDefinition {
    tool(
        protocol_version,
        super::apps::APPROVAL_TOOL,
        "Decide Approval",
        "App-only: approve or decline the action a session paused on with request_approval, from the Everruns session view. `action` must be the action shown to the user; a stale decision is refused.",
        with_organization_id(
            object_schema(
                vec![
                    id_property("session_id", "Session ID (format: session_{32-hex})."),
                    (
                        "decision",
                        json!({ "type": "string", "enum": ["approve", "decline"] }),
                    ),
                    (
                        "action",
                        json!({ "type": "string", "description": "The action text the user saw.", "minLength": 1 }),
                    ),
                ],
                vec!["session_id", "decision", "action"],
            ),
            org_id_description,
        ),
        None,
        Some(McpToolAnnotations {
            read_only_hint: Some(false),
            destructive_hint: Some(false),
            idempotent_hint: Some(false),
            open_world_hint: Some(false),
        }),
        15_000,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn tool(
    protocol_version: &str,
    name: &str,
    title: &str,
    description: &str,
    input_schema: Value,
    output_schema: Option<Value>,
    annotations: Option<McpToolAnnotations>,
    timeout_ms: u64,
) -> McpEndpointToolDefinition {
    let supports_2025_06 = supports_rich_tool_shape(protocol_version);
    McpEndpointToolDefinition {
        name: name.to_string(),
        title: supports_2025_06.then(|| title.to_string()),
        description: description.to_string(),
        input_schema,
        output_schema: supports_2025_06.then_some(output_schema).flatten(),
        annotations,
        icons: supports_2025_06
            .then(|| super::apps::tool_icons(name))
            .flatten(),
        meta: supports_2025_06
            .then(|| super::apps::tool_meta(name))
            .flatten(),
        timeout_ms,
    }
}

fn read_only_annotations() -> McpToolAnnotations {
    McpToolAnnotations {
        read_only_hint: Some(true),
        destructive_hint: Some(false),
        idempotent_hint: Some(true),
        open_world_hint: Some(false),
    }
}

pub(super) fn object_schema(properties: Vec<(&str, Value)>, required: Vec<&str>) -> Value {
    let props = properties
        .into_iter()
        .map(|(name, schema)| (name.to_string(), schema))
        .collect::<serde_json::Map<String, Value>>();
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": props,
        "required": required
    })
}

pub(super) fn with_organization_id(mut schema: Value, description: &str) -> Value {
    schema["properties"]["organization_id"] = json!({
        "type": "string",
        "description": description,
        "pattern": "^org_[0-9a-f]{32}$"
    });
    schema
}

fn id_property<'a>(name: &'a str, description: &str) -> (&'a str, Value) {
    let pattern = match name {
        "agent_id" => "^agent_[0-9a-f]{32}$",
        "harness_id" => "^harness_[0-9a-f]{32}$",
        "model_id" => "^model_[0-9a-f]{32}$",
        "session_id" => "^session_[0-9a-f]{32}$",
        _ => "^[a-z]+_[0-9a-f]{32}$",
    };
    (
        name,
        json!({
            "type": "string",
            "description": description,
            "pattern": pattern
        }),
    )
}

fn me_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "user": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": { "type": "string" },
                    "email": { "type": ["string", "null"] },
                    "name": { "type": ["string", "null"] }
                },
                "required": ["id", "email", "name"]
            },
            "current_organization": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "role": { "type": "string" }
                },
                "required": ["id", "name", "role"]
            },
            "organizations": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "id": { "type": "string" },
                        "name": { "type": "string" },
                        "role": { "type": "string" },
                        "current": { "type": "boolean" }
                    },
                    "required": ["id", "name", "role", "current"]
                }
            }
        },
        "required": ["user", "current_organization", "organizations"]
    })
}

fn discover_output_schema() -> Value {
    let operation_schema = json!({
        "type": "object",
        "additionalProperties": true,
        "properties": {
            "name": { "type": "string" },
            "category": { "type": "string" },
            "description": { "type": "string" },
            "read_only": { "type": "boolean" },
            "positional_arg": { "type": "string" },
            "bash_usage": { "type": "string" },
            "output_fields": {
                "type": "array",
                "items": { "type": "string" }
            },
            "schemas_omitted": { "type": "string" },
            "input_schema": { "type": "object", "additionalProperties": true },
            "output_schema": { "type": "object", "additionalProperties": true },
            "output_shape": {
                "type": "string",
                "enum": crate::domains::common::OUTPUT_SHAPES
            }
        },
        "required": ["name", "category", "description", "read_only", "output_shape"]
    });

    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "count": { "type": "integer" },
            "include_schemas": { "type": "boolean" },
            "result_scope": { "type": "string", "enum": ["operation_catalog"] },
            "operations": {
                "type": "array",
                "items": operation_schema
            },
            "categories": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "category": { "type": "string" },
                        "count": { "type": "integer" },
                        "operations": {
                            "type": "array",
                            "items": operation_schema
                        }
                    },
                    "required": ["category", "count", "operations"]
                }
            },
            "shape_hints": {
                "type": "object",
                "additionalProperties": { "type": "string" }
            },
            "script_guidance": {
                "type": "array",
                "items": { "type": "string" }
            },
            "refine_hint": { "type": "string" },
            "resource_absence_warning": { "type": "string" }
        },
        "required": ["count", "include_schemas", "result_scope", "shape_hints", "script_guidance"]
    })
}

fn workspace_tools(version: &str, org: &str) -> Vec<McpEndpointToolDefinition> {
    let mut tools = Vec::new();
    for (name, title, argument, description) in [
        (
            "harness_get_card",
            "Show Harness",
            "harness",
            "Show a harness preset card (base, conversation, worker or coding) with its capabilities.",
        ),
        (
            "capability_get_card",
            "Show Capability",
            "capability_id",
            "Show a capability card and where it is used.",
        ),
        (
            "knowledge_get_card",
            "Show Knowledge",
            "knowledge_id",
            "Show a knowledge collection card with its sources and indexing status.",
        ),
        (
            "session_open",
            "Open Session",
            "session_id",
            "Render the full Everruns session UI, including Trace, Approvals, Work, Events, Files and Cost. Call agent_run or obtain a session_id first; data tools do not open UI. Use only when the user needs to inspect or interact with a session.",
        ),
    ] {
        tools.push(tool(
            version,
            name,
            title,
            description,
            with_organization_id(
                object_schema(
                    vec![(argument, json!({"type":"string","minLength":1}))],
                    vec![argument],
                ),
                org,
            ),
            None,
            Some(read_only_annotations()),
            30_000,
        ));
    }
    for (name, title, write) in [
        ("app_read", "Workspace Read", false),
        ("app_write", "Workspace Write", true),
        ("app_bootstrap", "Workspace Context", false),
    ] {
        let schema = if name == "app_bootstrap" {
            object_schema(vec![], vec![])
        } else {
            object_schema(
                vec![
                    ("path", json!({"type":"string"})),
                    (
                        "method",
                        json!({"type":"string","enum":["POST","PATCH","PUT","DELETE"]}),
                    ),
                    ("body", json!({})),
                    (
                        "headers",
                        json!({"type":"object","additionalProperties":{"type":"string"}}),
                    ),
                ],
                vec!["path"],
            )
        };
        let mut annotations = read_only_annotations();
        annotations.read_only_hint = Some(!write);
        annotations.destructive_hint = Some(write);
        annotations.idempotent_hint = Some(!write);
        annotations.open_world_hint = Some(write);
        tools.push(tool(
            version,
            name,
            title,
            "App-only: access the shared Everruns workspace under the current MCP identity.",
            with_organization_id(schema, org),
            None,
            Some(annotations),
            30_000,
        ));
    }
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    fn without_organization_id(mut schema: Value) -> Value {
        schema["properties"]
            .as_object_mut()
            .expect("object schema properties")
            .remove("organization_id");
        schema
    }

    #[test]
    fn platform_and_mcp_command_tool_contracts_match() {
        let org_description = "organization";
        let cases = [
            (
                discover_tool("2026-07-28", org_description),
                everruns_capabilities::capabilities::PLATFORM_DISCOVER_DESCRIPTION,
                everruns_capabilities::capabilities::discover_input_schema(),
            ),
            (
                query_tool("2026-07-28", org_description),
                everruns_capabilities::capabilities::PLATFORM_QUERY_DESCRIPTION,
                everruns_capabilities::capabilities::query_input_schema(),
            ),
            (
                execute_tool("2026-07-28", org_description),
                everruns_capabilities::capabilities::PLATFORM_EXECUTE_DESCRIPTION,
                everruns_capabilities::capabilities::execute_input_schema(),
            ),
        ];

        for (mcp, description, platform_schema) in cases {
            assert_eq!(mcp.description, description);
            assert_eq!(without_organization_id(mcp.input_schema), platform_schema);
        }
    }

    // Conversation tool results are link-decorated (`view_url`, `ui_link`)
    // after they are built. Their output schemas forbid unknown fields, so a
    // field the decoration adds and the schema omits makes every strict
    // client reject an otherwise successful call.
    #[test]
    fn conversation_tool_results_match_their_output_schemas() {
        let session = "session_01a127e382e973a38f6bb02d11a94c98";
        let cases = [
            (
                agent_run_tool("2026-07-28", "org"),
                json!({
                    "session_id": session,
                    "message_id": "message_01a127e383ef727d9384ee1a424976d4",
                    "status": "started",
                    "hint": "poll",
                    "budget_id": "bdgt_01a127e383ef727d9384ee1a424976d4"
                }),
            ),
            (
                session_send_message_tool("2026-07-28", "org"),
                json!({
                    "message_id": "message_01a127e383ef727d9384ee1a424976d4",
                    "session_status": "active",
                    "session_id": session,
                    "hint": "poll"
                }),
            ),
            (
                session_get_status_tool("2026-07-28", "org"),
                json!({
                    "session_id": session,
                    "status": "idle",
                    "agent_id": "agent_01a127e366fe73c498cd6b508cb8afd0",
                    "title": null,
                    "latest_output": "done",
                    "last_event_id": "event_01a127e3843e741f9ca122eca91bfb5c",
                    "event_count": 1,
                    "events": [{
                        "id": "event_01a127e3843e741f9ca122eca91bfb5c",
                        "type": "turn.completed",
                        "ts": "2026-10-10T22:16:46Z"
                    }]
                }),
            ),
        ];
        let links = crate::api::common::UrlBuilder::new(
            "https://app.example.com/api",
            "https://app.example.com",
        );
        for (tool, mut result) in cases {
            assert!(links.decorate_value_links(&mut result), "{}", tool.name);
            let schema = tool.output_schema.expect("output schema");
            let validator = jsonschema::validator_for(&schema).unwrap();
            let errors: Vec<_> = validator
                .iter_errors(&result)
                .map(|e| e.to_string())
                .collect();
            assert!(errors.is_empty(), "{}: {errors:?}\n{result:#}", tool.name);
        }
    }

    // The explicit read-only list is the control; the annotation is what a
    // client sees. They must agree on every tool of every protocol version.
    #[test]
    fn read_only_tools_match_their_annotations() {
        for version in super::super::SUPPORTED_PROTOCOL_VERSIONS {
            for tool in tool_definitions(version, "org") {
                let annotated = tool
                    .annotations
                    .as_ref()
                    .is_some_and(|annotations| annotations.read_only_hint == Some(true));
                assert_eq!(
                    tool_access(&tool.name) == RouteAccess::Read,
                    annotated,
                    "{} ({version}): READ_ONLY_TOOLS disagrees with readOnlyHint",
                    tool.name
                );
            }
        }
        let latest = tool_definitions(super::super::MCP_PROTOCOL_VERSION_LATEST, "org");
        for name in READ_ONLY_TOOLS {
            assert!(
                latest.iter().any(|tool| tool.name == *name),
                "READ_ONLY_TOOLS names {name}, which is not a tool"
            );
        }
    }

    #[test]
    fn credential_tools_exist_only_where_elicitation_can_be_delivered() {
        let names = |version: &str| {
            tool_definitions(version, "org")
                .into_iter()
                .map(|tool| tool.name)
                .collect::<Vec<_>>()
        };
        let latest = names("2026-07-28");
        assert!(latest.contains(&"session_set_secret".to_string()));
        assert!(latest.contains(&"connect".to_string()));
        // MRTR — and therefore URL mode elicitation — does not exist before
        // 2026-07-28, so the tools are not offered at all rather than falling
        // back to asking the client for the value.
        for version in ["2025-06-18", "2025-03-26"] {
            let names = names(version);
            assert!(!names.contains(&"session_set_secret".to_string()));
            assert!(!names.contains(&"connect".to_string()));
        }
    }

    #[test]
    fn credential_tools_have_no_parameter_that_could_carry_a_secret() {
        // The whole point of URL mode elicitation: there must be no way for a
        // client (or a model) to pass the value in-band.
        for tool in ["session_set_secret", "connect"] {
            let definition = tool_definition(tool, "2026-07-28", "org").expect("tool present");
            let properties = definition.input_schema["properties"]
                .as_object()
                .expect("object schema");
            for forbidden in [
                "value",
                "secret",
                "token",
                "password",
                "api_key",
                "credential",
            ] {
                assert!(
                    !properties.contains_key(forbidden),
                    "{tool} must not accept '{forbidden}'"
                );
            }
        }
    }
}
