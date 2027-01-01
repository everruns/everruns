//! Slash commands: what the client is offered, and a prompt read as one.

use agent_client_protocol::v1::schema::Meta;

use super::protocol::{AvailableCommand, AvailableCommandInput, UnstructuredCommandInput};
use crate::CommandArgument;

/// What a command does when the person picks it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CommandKind {
    /// Runs in the application and answers without the model.
    #[default]
    Run,
    /// Goes to the model as a prompt, for example a skill.
    Prompt,
}

/// A slash command offered to the client.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct AcpCommand {
    /// Name without the slash.
    pub name: String,
    /// What it does.
    pub description: String,
    /// Arguments it takes.
    pub arguments: Vec<CommandArgument>,
    /// How it runs.
    pub kind: CommandKind,
    /// The command's `_meta` object.
    pub meta: Option<Meta>,
}

impl AcpCommand {
    /// A command without arguments that runs in the application.
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            arguments: Vec::new(),
            kind: CommandKind::Run,
            meta: None,
        }
    }

    /// The arguments it takes.
    pub fn arguments(mut self, arguments: Vec<CommandArgument>) -> Self {
        self.arguments = arguments;
        self
    }

    /// How it runs.
    pub fn kind(mut self, kind: CommandKind) -> Self {
        self.kind = kind;
        self
    }

    /// The command's `_meta` object.
    pub fn meta(mut self, meta: Option<Meta>) -> Self {
        self.meta = meta;
        self
    }

    fn full_description(&self) -> String {
        if self.arguments.is_empty() {
            return self.description.clone();
        }
        let arguments = self
            .arguments
            .iter()
            .map(|argument| {
                let required = if argument.required {
                    "required"
                } else {
                    "optional"
                };
                format!("{} ({required}): {}", argument.name, argument.description)
            })
            .collect::<Vec<_>>()
            .join("; ");
        format!("{} Arguments: {arguments}", self.description)
    }

    fn input(&self) -> Option<AvailableCommandInput> {
        if self.arguments.is_empty() {
            return None;
        }
        let hint = self
            .arguments
            .iter()
            .map(|argument| format!("<{}>", argument.name))
            .collect::<Vec<_>>()
            .join(" ");
        Some(AvailableCommandInput::Unstructured(
            UnstructuredCommandInput::new(hint),
        ))
    }
}

pub(super) fn available(commands: &[AcpCommand]) -> Vec<AvailableCommand> {
    commands
        .iter()
        .map(|command| {
            AvailableCommand::new(command.name.clone(), command.full_description())
                .input(command.input())
                .meta(command.meta.clone())
        })
        .collect()
}

/// A command the person typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandCall {
    /// Name without the slash.
    pub name: String,
    /// Everything after the name.
    pub arguments: String,
    /// The command as shown in the client.
    pub title: String,
}

impl CommandCall {
    /// Read `/name arguments`.
    pub fn parse(prompt: &str) -> Option<Self> {
        let rest = prompt.trim().strip_prefix('/')?.trim_start();
        let mut parts = rest.splitn(2, char::is_whitespace);
        let name = parts.next()?.trim();
        if name.is_empty() {
            return None;
        }
        let arguments = parts.next().unwrap_or_default().trim();
        Some(Self::with_prefix("/", name, arguments))
    }

    /// A command typed with another prefix, such as `!ls`.
    pub fn with_prefix(prefix: &str, name: &str, arguments: &str) -> Self {
        let title = if arguments.is_empty() {
            format!("{prefix}{name}")
        } else {
            format!("{prefix}{name} {arguments}")
        };
        Self {
            name: name.to_string(),
            arguments: arguments.to_string(),
            title,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_a_slash_name_and_the_rest() {
        let call = CommandCall::parse("  /compact keep the plan\nand the names ").unwrap();
        assert_eq!(call.name, "compact");
        assert_eq!(call.arguments, "keep the plan\nand the names");
        assert_eq!(call.title, "/compact keep the plan\nand the names");
        assert_eq!(CommandCall::parse("/ "), None);
        assert_eq!(CommandCall::parse("read /etc/hosts"), None);
    }

    #[test]
    fn arguments_are_described_and_hinted() {
        let command = AcpCommand::new("model", "Pick a model.").arguments(vec![CommandArgument {
            name: "id".into(),
            description: "Model id".into(),
            required: true,
            suggestions: Vec::new(),
        }]);
        let wire = serde_json::to_value(available(&[command])).unwrap();
        assert_eq!(
            wire[0]["description"],
            "Pick a model. Arguments: id (required): Model id"
        );
        assert_eq!(wire[0]["input"]["hint"], "<id>");
    }
}
