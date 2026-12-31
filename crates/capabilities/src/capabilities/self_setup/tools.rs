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
    ReadSkill,
    SaveSkill,
    DeleteSkill,
    FindPlugins,
    SetPlugin,
    ReadScript,
    SaveScript,
    DeleteScript,
    SetRepository,
}

impl Operation {
    pub const ALL: [Operation; 14] = [
        Self::View,
        Self::SaveSchedule,
        Self::DeleteSchedule,
        Self::SetCapability,
        Self::EditInstructions,
        Self::ReadSkill,
        Self::SaveSkill,
        Self::DeleteSkill,
        Self::FindPlugins,
        Self::SetPlugin,
        Self::ReadScript,
        Self::SaveScript,
        Self::DeleteScript,
        Self::SetRepository,
    ];

    /// The tool's name, which is also the operation's name to a host.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::View => "get_my_setup",
            Self::SaveSchedule => "save_my_schedule",
            Self::DeleteSchedule => "delete_my_schedule",
            Self::SetCapability => "set_my_capability",
            Self::EditInstructions => "edit_my_instructions",
            Self::ReadSkill => "read_my_skill",
            Self::SaveSkill => "save_my_skill",
            Self::DeleteSkill => "delete_my_skill",
            Self::FindPlugins => "find_my_plugins",
            Self::SetPlugin => "set_my_plugin",
            Self::ReadScript => "read_my_script",
            Self::SaveScript => "save_my_script",
            Self::DeleteScript => "delete_my_script",
            Self::SetRepository => "set_my_repository",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.as_str() == name)
    }

    /// Whether it changes something, which only a turn the person started may do.
    pub fn changes(self) -> bool {
        !matches!(
            self,
            Self::View | Self::ReadSkill | Self::FindPlugins | Self::ReadScript
        )
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::View => "Get My Setup",
            Self::SaveSchedule => "Save My Schedule",
            Self::DeleteSchedule => "Delete My Schedule",
            Self::SetCapability => "Turn My Capability On or Off",
            Self::EditInstructions => "Edit My Instructions",
            Self::ReadSkill => "Read My Skill",
            Self::SaveSkill => "Save My Skill",
            Self::DeleteSkill => "Delete My Skill",
            Self::FindPlugins => "Find Plugins for Me",
            Self::SetPlugin => "Add or Remove My Plugin",
            Self::ReadScript => "Read My Script",
            Self::SaveScript => "Save My Script",
            Self::DeleteScript => "Delete My Script",
            Self::SetRepository => "Add or Remove My Repository",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::View => {
                "Read how you are set up for the person you are talking to: your capabilities, the instructions, skills, plugins, repositories and capabilities they added, their schedules, and `capabilities_you_can_change`. Their MCP servers have tools of their own."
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
            Self::ReadSkill => {
                "Read one of this person's skills in full. Do it before you start a job the skill covers. A skill from a plugin may have more files: read one with `file`."
            }
            Self::SaveSkill => {
                "Save how to do a job as a skill of this person's, for every later conversation with them. Write it so it works with no other context. The same `name` replaces the skill they already have."
            }
            Self::DeleteSkill => "Delete one of the skills this person saved, by name.",
            Self::FindPlugins => {
                "Find plugins this person can add: bundles of skills, MCP servers and tools. `approved` ones can be added with set_my_plugin; the ones under `needs_approval` need an organization admin first."
            }
            Self::SetPlugin => {
                "Add an approved plugin to your conversations with this person, or remove it. It stays until they remove it."
            }
            Self::ReadScript => {
                "Read the shell script behind one of this person's saved scripts, to check or change it. Running one does not need this."
            }
            Self::SaveScript => {
                "Save a shell script this person can run by name in every later conversation with you and in their schedules: `tools scripts <name> '{...}'` in the shell. Try it in the shell first. Its input arrives on stdin as JSON and what it prints is the result; inside it, `tools` calls other tools. The same `name` replaces the script they already have. For a job that needs judgment, save a skill instead."
            }
            Self::DeleteScript => "Delete one of the scripts this person saved, by name.",
            Self::SetRepository => {
                "Add a GitHub repository to your conversations with this person, change what you may do in it, or remove it. You reach it with their own GitHub sign-in. `read` lets you read the code; `write` also lets you push a work branch, never the branch it starts from. Ask for `write` only when they want changes."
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
            Self::ReadSkill => (
                json!({
                    "name": { "type": "string", "description": "Its name in your list of this person's skills." },
                    "file": { "type": "string", "description": "One of the skill's `files`, instead of the skill itself." }
                }),
                json!(["name"]),
            ),
            Self::SaveSkill => (
                json!({
                    "name": { "type": "string", "description": "Short name: lowercase letters, digits, hyphens." },
                    "description": { "type": "string", "maxLength": 500, "description": "What it does and when to use it, in a sentence or two. You choose skills by this." },
                    "instructions": { "type": "string", "maxLength": 16000, "description": "The whole skill in Markdown: the steps, what the result looks like, and what to avoid." }
                }),
                json!(["name", "description", "instructions"]),
            ),
            Self::ReadScript | Self::DeleteScript => (
                json!({ "name": { "type": "string", "description": "Its name in get_my_setup." } }),
                json!(["name"]),
            ),
            Self::SaveScript => (
                json!({
                    "name": { "type": "string", "pattern": "^[a-z][a-z0-9_-]{0,63}$", "description": "Short name: lowercase letters, digits, hyphens." },
                    "description": { "type": "string", "maxLength": 300, "description": "What it does and what input it takes, in one line." },
                    "body": { "type": "string", "maxLength": 16000, "description": "The whole shell script." },
                    "input_schema": { "type": "object", "description": "JSON Schema of the input object, with `\"type\": \"object\"`. Leave it out when the script takes no input." }
                }),
                json!(["name", "description", "body"]),
            ),
            Self::SetRepository => (
                json!({
                    "repo": { "type": "string", "description": "In owner/repo format." },
                    "access": { "type": "string", "enum": ["read", "write", "none"], "description": "`none` removes it." },
                    "ref": { "type": "string", "description": "Branch to start from. Its default branch when left out." }
                }),
                json!(["repo", "access"]),
            ),
            Self::DeleteSkill => (
                json!({ "name": { "type": "string", "description": "Its name in get_my_setup." } }),
                json!(["name"]),
            ),
            Self::FindPlugins => (
                json!({ "query": { "type": "string", "description": "Words to look for. Empty lists them all." } }),
                json!([]),
            ),
            Self::SetPlugin => (
                json!({
                    "plugin": { "type": "string", "description": "Its name in find_my_plugins or get_my_setup." },
                    "enabled": { "type": "boolean", "description": "true adds it, false removes it." }
                }),
                json!(["plugin", "enabled"]),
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
            Self::View | Self::ReadSkill | Self::FindPlugins | Self::ReadScript => return None,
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
            // THREAT[TM-AGENT-017]: the same for a skill.
            Self::SaveSkill => on(
                "personal.skill.save",
                "Save a skill for you",
                "skill",
                "{name}",
            )
            .longest(PermissionScope::Once)
            .field("Use it for", "description")
            .field("What it says", "instructions"),
            // The same for a script, which also runs without the model reading it.
            Self::SaveScript => on(
                "personal.script.save",
                "Save a script for you",
                "script",
                "{name}",
            )
            .longest(PermissionScope::Once)
            .field("What it does", "description")
            .field("Script", "body"),
            Self::DeleteScript => on(
                "personal.script.delete",
                "Delete your scripts",
                "script",
                "{name}",
            )
            .default_mode(PermissionMode::Allow)
            .group(group()),
            Self::DeleteSkill => on(
                "personal.skill.delete",
                "Delete your skills",
                "skill",
                "{name}",
            )
            .default_mode(PermissionMode::Allow)
            .group(group()),
            // Pushing is the stricter of the two, so it is what an unclear call asks for.
            Self::SetRepository => on(
                "personal.repository.write",
                "Change code in repositories for you",
                "repository",
                "{repo}",
            )
            .field("What it may do", "access")
            .field("Starts from", "ref")
            .group(group())
            .when_equals(
                "access",
                json!("read"),
                on(
                    "personal.repository.read",
                    "Read repositories for you",
                    "repository",
                    "{repo}",
                )
                .field("Starts from", "ref")
                .group(group()),
            )
            .when_equals(
                "access",
                json!("none"),
                on(
                    "personal.repository.remove",
                    "Remove your repositories",
                    "repository",
                    "{repo}",
                )
                .default_mode(PermissionMode::Allow)
                .group(group()),
            ),
            Self::SetPlugin => on(
                "personal.plugin.add",
                "Add plugins for you",
                "plugin",
                "{plugin}",
            )
            .group(group())
            .when_equals(
                "enabled",
                json!(false),
                on(
                    "personal.plugin.remove",
                    "Remove your plugins",
                    "plugin",
                    "{plugin}",
                )
                .default_mode(PermissionMode::Allow)
                .group(group()),
            ),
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
            Self::ReadSkill => pair("Reading", "Read", format!(" your skill{}", named("name"))),
            Self::SaveSkill => pair("Saving", "Saved", format!(" skill{}", named("name"))),
            Self::DeleteSkill => pair("Deleting", "Deleted", format!(" skill{}", named("name"))),
            Self::ReadScript => pair("Reading", "Read", format!(" your script{}", named("name"))),
            Self::SaveScript => pair("Saving", "Saved", format!(" script{}", named("name"))),
            Self::DeleteScript => pair("Deleting", "Deleted", format!(" script{}", named("name"))),
            Self::SetRepository => {
                let what = format!(" repository{}", named("repo"));
                if arguments.get("access").and_then(Value::as_str) == Some("none") {
                    pair("Removing", "Removed", what)
                } else {
                    pair("Adding", "Added", what)
                }
            }
            Self::FindPlugins => pair("Looking for", "Looked for", " plugins".into()),
            Self::SetPlugin => {
                let what = format!(" plugin{}", named("plugin"));
                if arguments.get("enabled").and_then(Value::as_bool) == Some(false) {
                    pair("Removing", "Removed", what)
                } else {
                    pair("Adding", "Added", what)
                }
            }
        }
    }
}

/// Everything here except editing instructions and saving skills or scripts.
fn group() -> PermissionGroup {
    PermissionGroup::new("personal.setup")
        .title("Manage your schedules, plugins, repositories and capabilities")
        .includes([
            "personal.schedule.save",
            "personal.schedule.delete",
            "personal.capability.turn_on",
            "personal.capability.turn_off",
            "personal.plugin.add",
            "personal.plugin.remove",
            "personal.skill.delete",
            "personal.script.delete",
            "personal.repository.read",
            "personal.repository.write",
            "personal.repository.remove",
        ])
}

/// The tools an agent with these limits gets.
pub(super) fn tools(limits: &SelfSetupLimits) -> Vec<Box<dyn Tool>> {
    Operation::ALL
        .into_iter()
        .filter(|operation| match operation {
            Operation::SetCapability => !limits.capabilities.is_empty(),
            Operation::EditInstructions => limits.instructions,
            Operation::SaveSkill | Operation::DeleteSkill => limits.skills,
            // Plugins bring skills too.
            Operation::ReadSkill => limits.skills || limits.plugins,
            Operation::FindPlugins | Operation::SetPlugin => limits.plugins,
            Operation::ReadScript | Operation::SaveScript | Operation::DeleteScript => {
                limits.scripts
            }
            Operation::SetRepository => limits.repositories,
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
