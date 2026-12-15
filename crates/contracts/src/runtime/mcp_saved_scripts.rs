//! A controller-declared saved-script runtime service over MCP.
//!
//! Requests never name an agent, organization, actor or input. The verified
//! session token supplies all authority. This is a host service, not a model
//! tool: no-model trigger turns use it too.

use super::saved_scripts::SavedScript;
use serde::{Deserialize, Serialize};

pub const SAVED_SCRIPTS_EXTENSION: &str = "io.everruns/savedScripts";
pub const SAVED_SCRIPTS_METHOD: &str = "everruns/savedScripts";
/// A service can return all 100 scripts (64 KiB each) without truncation.
pub const MAX_SAVED_SCRIPTS_REPLY_BYTES: usize = 16 * 1024 * 1024;

fn is_false(value: &bool) -> bool {
    !*value
}

/// The runtime services supplied by this definition's own injected server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeServices {
    #[serde(default, skip_serializing_if = "is_false")]
    pub conversation_sender: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub saved_scripts: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub knowledge: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub session_spend: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_only_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cli: Vec<RuntimeCli>,
}

impl RuntimeServices {
    pub fn is_empty(&self) -> bool {
        !self.conversation_sender
            && !self.saved_scripts
            && !self.knowledge
            && !self.session_spend
            && self.read_only_files.is_empty()
            && self.cli.is_empty()
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.read_only_files.len() > 16 || self.cli.len() > 16 {
            return Err("too many declared runtime services".into());
        }
        let mut mounts = std::collections::BTreeSet::new();
        for path in &self.read_only_files {
            if path.len() > 256
                || path == "/"
                || (path == "/workspace" || path.starts_with("/workspace/"))
                || crate::runtime::mcp_extensions::checked_file_path(path).is_err()
                || !mounts.insert(path)
            {
                return Err("readonly runtime mounts require distinct normalized absolute roots outside /workspace".into());
            }
        }
        let mut roots = std::collections::BTreeSet::new();
        for cli in &self.cli {
            if !token(&cli.root)
                || !token(&cli.parameter)
                || cli.tool.is_empty()
                || cli.tool.len() > 128
                || !cli
                    .tool
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                || !roots.insert(&cli.root)
            {
                return Err("invalid or duplicate runtime CLI declaration".into());
            }
        }
        Ok(())
    }
}
fn token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeCli {
    pub root: String,
    pub tool: String,
    pub parameter: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum SavedScriptsRequest {
    // An empty struct variant makes deny_unknown_fields apply to this body too.
    List {},
    Save { script: SavedScript },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SavedScriptsResponse {
    Listed { scripts: Vec<SavedScript> },
    Saved { script: SavedScript },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn runtime_mount_and_cli_declarations_are_bounded_and_unambiguous() {
        for path in [
            "/",
            "/workspace",
            "/workspace/private",
            "relative",
            "/docs/../secrets",
        ] {
            let declared = RuntimeServices {
                read_only_files: vec![path.into()],
                ..Default::default()
            };
            assert!(declared.validate().is_err(), "{path}");
        }
        let declared = RuntimeServices {
            read_only_files: vec!["/docs".into()],
            cli: vec![RuntimeCli {
                root: "custom-cli".into(),
                tool: "execute".into(),
                parameter: "commands".into(),
            }],
            ..Default::default()
        };
        declared.validate().unwrap();
        let mut invalid = declared.clone();
        invalid.cli[0].root = "everruns;sh".into();
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn a_script_request_cannot_supply_authority_or_another_operation() {
        let list = SavedScriptsRequest::List {};
        let save = SavedScriptsRequest::Save {
            script: SavedScript {
                name: "hello".into(),
                description: "Print hello".into(),
                input_schema: None,
                body: "echo hello".into(),
            },
        };
        for (request, wire) in [
            (list, json!({"operation":"list"})),
            (
                save,
                json!({"operation":"save","script":{
                    "name":"hello","description":"Print hello","body":"echo hello"
                }}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&request).unwrap(), wire);
            assert_eq!(
                serde_json::from_value::<SavedScriptsRequest>(wire.clone()).unwrap(),
                request
            );
            for field in [
                "agent_id",
                "organization_id",
                "actor",
                "acting_user",
                "session_id",
                "input_message_id",
                "unexpected",
            ] {
                let mut forged = wire.clone();
                forged[field] = json!("other");
                assert!(
                    serde_json::from_value::<SavedScriptsRequest>(forged).is_err(),
                    "{field} must be rejected for {}",
                    wire["operation"]
                );
            }
        }
        assert!(
            serde_json::from_value::<SavedScriptsRequest>(
                json!({"operation":"execute","arguments":{}})
            )
            .is_err()
        );
    }
}
