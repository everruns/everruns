// The self-setup tools: arguments, permissions and narration. The host does
// the work (`SelfSetupHost`).
//
// Every permission acts as the person: only they can answer it, and what they
// allow counts for them alone.

use super::{SelfSetupExt, SelfSetupLimits};
use async_trait::async_trait;
use everruns_contracts::permissions::{
    PermissionAccount, PermissionGroup, PermissionMode, PermissionScope, ToolPermission,
};
use everruns_contracts::tool_types::ToolHints;
use everruns_core::tool_context::ToolContext;
use everruns_core::tool_narration::{ToolNarrationContext, ToolNarrationPhase};
use everruns_core::tools::{Tool, ToolExecutionResult};
use serde_json::{Value, json};

const NO_HOST: &str = "Setting yourself up for this person is not available here.";

/// One thing the agent can do to its setup for the person it talks to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    View,
    SaveSchedule,
    DeleteSchedule,
    SetCapability,
    EditInstructions,
}

impl Operation {
    pub const ALL: [Operation; 5] = [
        Self::View,
        Self::SaveSchedule,
        Self::DeleteSchedule,
        Self::SetCapability,
        Self::EditInstructions,
    ];

    /// The tool's name, which is also the operation's name to a host.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::View => "get_my_setup",
            Self::SaveSchedule => "save_my_schedule",
            Self::DeleteSchedule => "delete_my_schedule",
            Self::SetCapability => "set_my_capability",
            Self::EditInstructions => "edit_my_instructions",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.as_str() == name)
    }

    /// Whether it changes something, which only a turn the person started may do.
    pub fn changes(self) -> bool {
        self != Self::View
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::View => "Get My Setup",
            Self::SaveSchedule => "Save My Schedule",
            Self::DeleteSchedule => "Delete My Schedule",
            Self::SetCapability => "Turn My Capability On or Off",
            Self::EditInstructions => "Edit My Instructions",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::View => {
                "Read how you are set up for the person you are talking to: your capabilities, the instructions and capabilities they added, their schedules, and `capabilities_you_can_change`. Their MCP servers have tools of their own."
            }
            Self::SaveSchedule => {
                "Create or change a schedule of this person's. When it fires you get `message` as a new turn that runs as them, in your direct messages with them when they are in Slack. The same `name` replaces the schedule they already have. It keeps running until someone deletes it."
            }
            Self::DeleteSchedule => "Delete one of this person's schedules by name.",
            Self::SetCapability => {
                "Turn one of the capabilities in `capabilities_you_can_change` on or off in your conversations with this person."
            }
            Self::EditInstructions => {
                "Change the instructions this person added for you, for a lasting rule about how you work with them. With `replace`, that exact text is swapped for `text`; without it, `text` is added at the end. The instructions your owner wrote stay as they are. Facts about the person belong in memory, not here."
            }
        }
    }

    fn parameters(self, limits: &SelfSetupLimits) -> Value {
        let (properties, required) = match self {
            Self::View => (json!({}), json!([])),
            Self::DeleteSchedule => (
                json!({ "name": { "type": "string", "description": "Its name in get_my_setup." } }),
                json!(["name"]),
            ),
            Self::SaveSchedule => (
                json!({
                    "name": {
                        "type": "string",
                        "description": "Short name: lowercase letters, digits, hyphens.",
                    },
                    "cron": {
                        "type": "string",
                        "description": "Five-field cron expression: minute hour day month weekday, such as `0 8 * * 1-5`."
                    },
                    "timezone": {
                        "type": "string",
                        "description": "The person's IANA time zone, such as America/Chicago. Ask if you do not know it."
                    },
                    "message": {
                        "type": "string",
                        "description": "What to do on each run, written so it makes sense with no other context."
                    },
                    "enabled": {
                        "type": "boolean",
                        "description": "false pauses the schedule and keeps it. Default true."
                    }
                }),
                json!(["name", "cron", "timezone", "message"]),
            ),
            Self::SetCapability => (
                json!({
                    "capability": { "type": "string", "enum": limits.capabilities },
                    "enabled": { "type": "boolean" }
                }),
                json!(["capability", "enabled"]),
            ),
            Self::EditInstructions => (
                json!({
                    "text": { "type": "string", "description": "The new text. Empty with `replace` removes that text." },
                    "replace": { "type": "string", "description": "Exact text in the person's added instructions to swap out. It must occur once." }
                }),
                json!(["text"]),
            ),
        };
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        })
    }

    fn permission(self) -> Option<ToolPermission> {
        let on = |name: &str, title: &str, kind: &str, argument: &str| {
            ToolPermission::new(name)
                .title(title)
                .target(kind, argument)
                .acts_as(PermissionAccount::Person)
        };
        Some(match self {
            Self::View => return None,
            Self::SaveSchedule => on(
                "personal.schedule.save",
                "Run on a schedule for you",
                "schedule",
                "{name}",
            )
            .field("When", "cron")
            .field("Time zone", "timezone")
            .field("Task", "message")
            .group(group()),
            Self::DeleteSchedule => on(
                "personal.schedule.delete",
                "Delete your schedules",
                "schedule",
                "{name}",
            )
            .default_mode(PermissionMode::Allow)
            .group(group()),
            Self::SetCapability => on(
                "personal.capability.turn_on",
                "Turn on capabilities for you",
                "capability",
                "{capability}",
            )
            .group(group())
            .when_equals(
                "enabled",
                json!(false),
                on(
                    "personal.capability.turn_off",
                    "Turn off capabilities for you",
                    "capability",
                    "{capability}",
                )
                .default_mode(PermissionMode::Allow)
                .group(group()),
            ),
            // THREAT[TM-AGENT-017]: a line in the instructions outlives the
            // chat and steers every later one, so each edit is shown.
            Self::EditInstructions => ToolPermission::new("personal.instructions.edit")
                .title("Edit your instructions for it")
                .acts_as(PermissionAccount::Person)
                .longest(PermissionScope::Once)
                .field("Take out", "replace")
                .field("Put in", "text"),
        })
    }

    fn narrated(self, arguments: &Value) -> (String, String) {
        let named = |key: &str| {
            arguments
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| format!(" {value}"))
                .unwrap_or_default()
        };
        let pair = |doing: &str, done: &str, what: String| {
            (format!("{doing}{what}"), format!("{done}{what}"))
        };
        match self {
            Self::View => pair("Reading", "Read", " its setup for you".into()),
            Self::SaveSchedule => pair("Saving", "Saved", format!(" schedule{}", named("name"))),
            Self::DeleteSchedule => {
                pair("Deleting", "Deleted", format!(" schedule{}", named("name")))
            }
            Self::SetCapability => {
                let what = format!(" capability{}", named("capability"));
                if arguments.get("enabled").and_then(Value::as_bool) == Some(false) {
                    pair("Turning off", "Turned off", what)
                } else {
                    pair("Turning on", "Turned on", what)
                }
            }
            Self::EditInstructions => pair("Editing", "Edited", " your instructions".into()),
        }
    }
}

/// Everything here except editing instructions.
fn group() -> PermissionGroup {
    PermissionGroup::new("personal.setup")
        .title("Manage your schedules and capabilities")
        .includes([
            "personal.schedule.save",
            "personal.schedule.delete",
            "personal.capability.turn_on",
            "personal.capability.turn_off",
        ])
}

/// The tools an agent with these limits gets.
pub(super) fn tools(limits: &SelfSetupLimits) -> Vec<Box<dyn Tool>> {
    Operation::ALL
        .into_iter()
        .filter(|operation| match operation {
            Operation::SetCapability => !limits.capabilities.is_empty(),
            Operation::EditInstructions => limits.instructions,
            _ => true,
        })
        .map(|operation| -> Box<dyn Tool> {
            Box::new(SelfSetupTool {
                operation,
                limits: limits.clone(),
            })
        })
        .collect()
}

pub struct SelfSetupTool {
    pub operation: Operation,
    pub limits: SelfSetupLimits,
}

impl SelfSetupTool {
    /// What the owner's limits refuse, whatever the model sends.
    fn refused(&self, arguments: &Value) -> Option<String> {
        match self.operation {
            Operation::SetCapability => {
                let id = arguments
                    .get("capability")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                (!self.limits.capabilities.iter().any(|allowed| allowed == id)).then(|| {
                    format!(
                        "You cannot change `{id}` yourself. You can change: {}.",
                        self.limits.capabilities.join(", ")
                    )
                })
            }
            _ => None,
        }
    }
}

#[async_trait]
impl Tool for SelfSetupTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: ToolNarrationPhase,
        _locale: Option<&str>,
        _ctx: ToolNarrationContext<'_>,
    ) -> Option<String> {
        let (doing, done) = self.operation.narrated(&tool_call.arguments);
        Some(match phase {
            ToolNarrationPhase::Started => doing,
            ToolNarrationPhase::Waiting => format!("{doing} (waiting for approval)"),
            ToolNarrationPhase::Completed => done,
            ToolNarrationPhase::Failed => format!("{doing} failed"),
        })
    }

    fn name(&self) -> &str {
        self.operation.as_str()
    }

    fn display_name(&self) -> Option<&str> {
        Some(self.operation.display_name())
    }

    fn description(&self) -> &str {
        self.operation.description()
    }

    fn parameters_schema(&self) -> Value {
        self.operation.parameters(&self.limits)
    }

    fn requires_context(&self) -> bool {
        true
    }

    fn hints(&self) -> ToolHints {
        let hints = ToolHints {
            readonly: Some(!self.operation.changes()),
            ..Default::default()
        };
        match self.operation.permission() {
            Some(permission) => hints.with_permission(permission),
            None => hints,
        }
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(NO_HOST)
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        if let Some(refusal) = self.refused(&arguments) {
            return ToolExecutionResult::tool_error(refusal);
        }
        let Some(host) = context.extension::<SelfSetupExt>() else {
            return ToolExecutionResult::tool_error(NO_HOST);
        };
        match host.0.call(self.operation, arguments).await {
            Ok(mut answer) => {
                if self.operation == Operation::View && answer.is_object() {
                    answer["capabilities_you_can_change"] = json!(self.limits.capabilities);
                }
                ToolExecutionResult::success(answer)
            }
            Err(refusal) => ToolExecutionResult::tool_error(refusal),
        }
    }
}
