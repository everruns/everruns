//! Saved scripts in agent packages.
//!
//! Decisions:
//! - A script travels inline in the manifest (`[scripts.<name>]` with a
//!   multi-line `body`), like a trigger's settings, so every transport (text,
//!   folder, ZIP, GitHub source) carries it without a new file layout.
//! - The limits match the platform's saved-script resource, so a package that
//!   validates here also imports.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// At most this many scripts per package.
pub const MAX_SCRIPTS: usize = 32;
const MAX_DESCRIPTION_CHARS: usize = 300;
const MAX_BODY_BYTES: usize = 65_536;

/// A saved shell script the agent runs with `tools scripts <name>`, or a
/// trigger runs instead of asking the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Script {
    /// One-line description, 1 to 300 characters.
    pub description: String,
    /// JSON Schema (`"type": "object"`) of the input the script reads on stdin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub input_schema: Option<Value>,
    /// Shell script source, 1 to 65536 bytes.
    pub body: String,
}

/// Problems with `scripts`, as (path, message).
pub(super) fn problems(scripts: &BTreeMap<String, Script>) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    // THREAT[TM-DOS-001]: imports create a resource for each script.
    if scripts.len() > MAX_SCRIPTS {
        out.push(("scripts".into(), "at most 32 script declarations"));
    }
    for (name, script) in scripts {
        let path = format!("scripts.{name}");
        if !everruns_contracts::runtime::saved_scripts::is_valid_script_name(name) {
            out.push((
                path.clone(),
                "script name must be lowercase letters, digits, _ or -, starting with a letter",
            ));
        }
        let chars = script.description.trim().chars().count();
        if chars == 0 || chars > MAX_DESCRIPTION_CHARS {
            out.push((format!("{path}.description"), "must be 1 to 300 characters"));
        }
        if script.body.trim().is_empty() || script.body.len() > MAX_BODY_BYTES {
            out.push((format!("{path}.body"), "must be 1 to 65536 bytes"));
        }
        if script
            .input_schema
            .as_ref()
            .is_some_and(|schema| schema.get("type").and_then(Value::as_str) != Some("object"))
        {
            out.push((
                format!("{path}.input_schema"),
                "must be an object schema (\"type\": \"object\")",
            ));
        }
    }
    out
}
