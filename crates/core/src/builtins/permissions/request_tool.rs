// `request_permission`: ask before the work instead of in the middle of it.
//
// The gate does the asking. This tool only runs once the permission is there,
// so all it has to say is yes.

use async_trait::async_trait;
use everruns_contracts::permissions::{MAX_REASON_CHARS, REQUEST_PERMISSION_TOOL};
use serde_json::{Value, json};

use crate::builtins::tool_narration::{
    ToolNarrationContext, ToolNarrationPhase, arg_str, labeled_phrase, truncate,
};
use crate::builtins::tool_types::{ToolCall, ToolHints};
use crate::tools::{Tool, ToolExecutionResult};

/// The tool an agent asks for a permission with.
pub struct RequestPermissionTool;

#[async_trait]
impl Tool for RequestPermissionTool {
    fn name(&self) -> &str {
        REQUEST_PERMISSION_TOOL
    }

    fn display_name(&self) -> Option<&str> {
        Some("Ask for permission")
    }

    fn description(&self) -> &str {
        "Ask a person for a permission before you need it, for this chat or longer. They see what \
         it allows and your reason, and answer on a card. Only for permissions your tools need."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "permission": {
                    "type": "string",
                    "description": "Permission (`github.pull_request.merge`) or group (`mcp.manage`)."
                },
                "target": {
                    "type": "string",
                    "description": "What it is for, when the permission has a target, such as `owner/repo`."
                },
                "reason": {
                    "type": "string",
                    "maxLength": MAX_REASON_CHARS,
                    "description": "Why you need it, in one or two plain sentences."
                }
            },
            "required": ["permission", "reason"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        // Asking changes nothing, so no other gate should ask about asking.
        ToolHints::default()
            .with_readonly(true)
            .with_idempotent(true)
    }

    fn narrate(
        &self,
        tool_call: &ToolCall,
        phase: ToolNarrationPhase,
        _locale: Option<&str>,
        _ctx: ToolNarrationContext<'_>,
    ) -> Option<String> {
        let what = arg_str(&tool_call.arguments, &["permission"]).map(|v| truncate(v, 64));
        Some(labeled_phrase(
            "Asking for permission",
            "Got permission",
            "Did not get permission",
            what,
            phase,
        ))
    }

    async fn execute(&self, arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::success(json!({
            "allowed": true,
            "permission": arguments.get("permission"),
            "target": arguments.get("target"),
        }))
    }
}
