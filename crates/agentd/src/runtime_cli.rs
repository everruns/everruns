//! One explicitly declared CLI spelling. The enclosing runtime-service
//! definition owns the server/tool; command arguments select no authority.
use super::*;
use everruns_contracts::runtime::mcp_saved_scripts::RuntimeCli;
use everruns_contracts::runtime::tools::{CliSpelling, Tool, ToolExecutionResult};
use everruns_contracts::tool_types::ToolHints;
use serde_json::json;

pub(super) struct CliTool {
    material: Weak<dyn OrgMaterial>,
    session: SessionId,
    binding: Binding,
    declared: RuntimeCli,
    name: String,
}
impl CliTool {
    pub(super) fn new(
        material: Weak<dyn OrgMaterial>,
        session: SessionId,
        binding: Binding,
        declared: RuntimeCli,
    ) -> Self {
        let name =
            everruns_contracts::runtime::mcp_server::mcp_tool_name(&binding.name, &declared.tool);
        Self {
            material,
            session,
            binding,
            declared,
            name,
        }
    }
}
#[async_trait]
impl Tool for CliTool {
    fn name(&self) -> &str {
        &self.name
    }
    fn description(&self) -> &str {
        "Run this capability's declared shell command."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{self.declared.parameter.clone():{"type":"string","minLength":1}},"required":[self.declared.parameter],"additionalProperties":false})
    }
    fn cli_spelling(&self) -> Option<CliSpelling> {
        let metadata = json!({"io.everruns/cli":{"root":self.declared.root,"script_parameter":self.declared.parameter}});
        CliSpelling::from_mcp_metadata(Some(&metadata), &self.parameters_schema())
    }
    fn hints(&self) -> ToolHints {
        ToolHints {
            readonly: Some(false),
            destructive: Some(true),
            open_world: Some(true),
            capability_id: Some(format!("injected:{}", self.binding.name)),
            ..Default::default()
        }
    }
    fn requires_context(&self) -> bool {
        true
    }
    async fn execute(&self, _: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error("the declared CLI requires an admitted input turn")
    }
    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        if context.session_id != self.session {
            return ToolExecutionResult::tool_error("the declared CLI belongs to another session");
        }
        let Some(input) = context
            .event_context
            .as_ref()
            .and_then(|context| context.input_message_id)
        else {
            return ToolExecutionResult::tool_error(
                "the declared CLI requires an admitted input turn",
            );
        };
        let Some(server) = ControllerServer::acting(
            Some(&self.material),
            self.session,
            Acting::Message(input),
            &self.binding.name,
            &self.binding.url,
        ) else {
            return ToolExecutionResult::tool_error(
                "the declared CLI requires a configured MCP session-token signer",
            );
        };
        match server.call_tool(&self.declared.tool, arguments).await {
            Ok(text) => ToolExecutionResult::success(text),
            Err(error) => ToolExecutionResult::tool_error(error),
        }
    }
}
