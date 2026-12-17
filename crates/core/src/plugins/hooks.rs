// Agent Plugins 1.1 `hooks.json` compilation into the plugin's declarative
// definition (`PluginHooks`). Handlers run through the portable hook executor;
// see knowledge/runtime-resources/user-hooks.md.

use super::file_set::PluginFileSet;
use super::manifest::{PluginManifest, validate_json_schema};

/// Top-level plugin directories never mounted for hook handlers: their
/// contents reach the agent through skills, prompts and icons instead.
const HOOK_FILE_EXCLUDED_DIRS: &[&str] = &["skills/", "commands/", "agents/", "assets/", ".git/"];

/// Compile `hooks.json` (Agent Plugins 1.1 §7.3). Failure isolation follows
/// the spec: a missing or mismatched `$schema` disables hooks, an invalid
/// handler or unknown event is skipped on its own, and nothing here fails
/// the install.
pub(super) fn compile_agent_plugins_hooks(
    file_set: &PluginFileSet,
    manifest: &PluginManifest,
    warnings: &mut Vec<String>,
) -> Option<crate::capabilities::PluginHooks> {
    use crate::user_hook_types::{
        HookEvent, MAX_PORTABLE_HOOK_FILE_BYTES, MAX_PORTABLE_HOOK_FILES, PortableHookFile,
        is_portable_command_token,
    };

    if !file_set.files.contains_key("hooks.json") {
        return None;
    }
    let version = manifest.agent_plugins_version()?;
    let Some((hooks_schema, hooks_schema_json)) = version.hooks_schema() else {
        warnings.push(format!(
            "hooks.json is not part of Agent Plugins {}; hooks were ignored",
            version.label()
        ));
        return None;
    };
    let Some(content) = file_set.text_file("hooks.json") else {
        warnings.push("hooks.json is not UTF-8 text; hooks were disabled".to_string());
        return None;
    };
    let value: serde_json::Value = match serde_json::from_str(&content) {
        Ok(value) => value,
        Err(error) => {
            warnings.push(format!(
                "hooks.json is invalid JSON and was disabled: {error}"
            ));
            return None;
        }
    };
    if value.get("$schema").and_then(serde_json::Value::as_str) != Some(hooks_schema) {
        warnings.push(format!(
            "hooks.json uses an unsupported or mismatched schema; expected {hooks_schema}"
        ));
        return None;
    }
    let Some(events) = value.get("hooks").and_then(serde_json::Value::as_object) else {
        warnings.push("hooks.json is missing the required 'hooks' object".to_string());
        return None;
    };

    let mut handlers = Vec::new();
    for (event_name, entries) in events {
        let event = match event_name.as_str() {
            "SessionStart" => HookEvent::SessionStart,
            "UserPromptSubmit" => HookEvent::UserPromptSubmit,
            "PreToolUse" => HookEvent::PreToolUse,
            "PostToolUse" => HookEvent::PostToolUse,
            "Stop" => HookEvent::Stop,
            other => {
                warnings.push(format!("hooks.json: unknown event '{other}' was skipped"));
                continue;
            }
        };
        let Some(entries) = entries.as_array() else {
            warnings.push(format!(
                "hooks.json: '{event_name}' must be an array; skipped"
            ));
            continue;
        };
        for (index, entry) in entries.iter().enumerate() {
            let document = serde_json::json!({
                "$schema": hooks_schema,
                "hooks": { event_name: [entry] },
            });
            if let Err(error) = validate_json_schema(hooks_schema_json, &document, "hooks.json") {
                warnings.push(format!(
                    "hooks.json: {event_name}[{index}] was skipped: {error}"
                ));
                continue;
            }
            let command = entry["command"].as_str().unwrap_or_default().to_string();
            if !is_portable_command_token(&command) {
                warnings.push(format!(
                    "hooks.json: {event_name}[{index}] was skipped: command '{command}' must be one executable name or a ./ path inside the plugin"
                ));
                continue;
            }
            if let Some(path) = command.strip_prefix("./")
                && file_set.text_file(path).is_none()
            {
                warnings.push(format!(
                    "hooks.json: {event_name}[{index}] was skipped: '{command}' is not a text file in the plugin"
                ));
                continue;
            }
            let args = entry
                .get("args")
                .and_then(serde_json::Value::as_array)
                .map(|args| {
                    args.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            handlers.push(crate::capabilities::PluginHookHandler {
                event,
                command,
                args,
            });
        }
    }
    if handlers.is_empty() {
        warnings.push("hooks.json declares no usable handlers".to_string());
        return None;
    }
    if handlers.len() > crate::capabilities::MAX_PLUGIN_HOOK_HANDLERS {
        warnings.push(format!(
            "hooks.json declares more than {} handlers; hooks were disabled",
            crate::capabilities::MAX_PLUGIN_HOOK_HANDLERS
        ));
        return None;
    }

    // Handlers run with the plugin's text files at PLUGIN_ROOT.
    let mut files = Vec::new();
    let mut bytes = 0usize;
    for (path, raw) in &file_set.files {
        if HOOK_FILE_EXCLUDED_DIRS
            .iter()
            .any(|dir| path.starts_with(dir))
        {
            continue;
        }
        let Ok(content) = std::str::from_utf8(raw) else {
            continue;
        };
        bytes += content.len();
        files.push(PortableHookFile {
            path: path.clone(),
            content: content.to_string(),
        });
    }
    if files.len() > MAX_PORTABLE_HOOK_FILES || bytes > MAX_PORTABLE_HOOK_FILE_BYTES {
        warnings.push(format!(
            "hook handlers need at most {MAX_PORTABLE_HOOK_FILES} files and {} KiB of plugin text outside skills/, commands/, agents/ and assets/; hooks were disabled",
            MAX_PORTABLE_HOOK_FILE_BYTES / 1024
        ));
        return None;
    }

    Some(crate::capabilities::PluginHooks { handlers, files })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::capabilities::validate_declarative_capability_definition;
    use crate::plugins::{PluginFileSet, compile_plugin};

    fn package(manifest: serde_json::Value, files: &[(&str, &[u8])]) -> PluginFileSet {
        let mut contents: BTreeMap<String, Vec<u8>> = files
            .iter()
            .map(|(p, b)| (p.to_string(), b.to_vec()))
            .collect();
        contents.insert("plugin.json".into(), serde_json::to_vec(&manifest).unwrap());
        PluginFileSet::from_map("ignored", contents).unwrap()
    }

    fn hooks_manifest() -> serde_json::Value {
        serde_json::json!({
            "$schema": "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json",
            "name": "guard",
            "displayName": "Guard",
            "privacyPolicyUrl": "https://example.com/privacy",
        })
    }

    fn hooks_json(hooks: serde_json::Value) -> Vec<u8> {
        serde_json::json!({
            "$schema": "https://agent-plugins.org/schemas/1.1.0/hooks.schema.json",
            "hooks": hooks,
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn portable_hooks_compile_with_files_and_high_risk() {
        let hooks = hooks_json(serde_json::json!({
            "PreToolUse": [
                {"command": "./bin/guard.sh", "args": ["${PLUGIN_ROOT}/rules.txt"], "extensions": {"com.example": {"x": 1}}},
                {"command": "./missing.sh"},
                {"command": "bad/../path"},
                {"command": "node", "unknown": true}
            ],
            "Stop": [{"command": "python3", "args": ["check.py"]}]
        }));
        let compiled = compile_plugin(&package(
            hooks_manifest(),
            &[
                ("hooks.json", &hooks),
                ("bin/guard.sh", b"#!/bin/bash\n"),
                ("rules.txt", b"rm -rf\n"),
                ("check.py", b"print()\n"),
                (
                    "skills/a/SKILL.md",
                    b"---\nname: a\ndescription: A skill\n---\nBody\n",
                ),
                ("assets/logo.png", &[0x89, 0x50, 0x4e, 0x47, 0xff]),
            ],
        ))
        .unwrap();
        let definition = &compiled.definition;
        assert_eq!(definition.display_name.as_deref(), Some("Guard"));
        assert_eq!(definition.risk_level, crate::capabilities::RiskLevel::High);
        let hooks = definition.hooks.as_ref().expect("hooks compiled");
        let commands: Vec<(&str, &str)> = hooks
            .handlers
            .iter()
            .map(|h| (h.event.as_str(), h.command.as_str()))
            .collect();
        assert_eq!(
            commands,
            vec![("pre_tool_use", "./bin/guard.sh"), ("stop", "python3")]
        );
        assert_eq!(
            hooks.handlers[0].args,
            vec!["${PLUGIN_ROOT}/rules.txt".to_string()]
        );
        let paths: Vec<&str> = hooks.files.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"bin/guard.sh") && paths.contains(&"rules.txt"));
        assert!(
            !paths
                .iter()
                .any(|p| p.starts_with("skills/") || p.starts_with("assets/"))
        );
        assert_eq!(
            compiled
                .warnings
                .iter()
                .filter(|w| w.contains("was skipped"))
                .count(),
            3,
            "{:?}",
            compiled.warnings
        );
        let specs = definition.user_hook_specs("plugin:plg_1");
        assert_eq!(specs.len(), 2);
        assert!(specs.iter().all(|spec| spec.validate().is_ok()));
    }

    #[test]
    fn hooks_need_a_matching_1_1_schema() {
        // 1.0.0 has no hooks: the file is ignored with a warning.
        let mut v1_0 = hooks_manifest();
        v1_0["$schema"] = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json".into();
        v1_0.as_object_mut().unwrap().remove("displayName");
        v1_0.as_object_mut().unwrap().remove("privacyPolicyUrl");
        let hooks = hooks_json(serde_json::json!({"Stop": [{"command": "true"}]}));
        let compiled = compile_plugin(&package(v1_0, &[("hooks.json", &hooks)])).unwrap();
        assert!(compiled.definition.hooks.is_none());
        assert_eq!(
            compiled.definition.risk_level,
            crate::capabilities::RiskLevel::Low
        );

        // A mismatched `$schema` disables hooks, never the plugin.
        let wrong = serde_json::json!({
            "$schema": "https://agent-plugins.org/schemas/1.0.0/hooks.schema.json",
            "hooks": {"Stop": [{"command": "true"}]}
        })
        .to_string();
        let compiled = compile_plugin(&package(
            hooks_manifest(),
            &[("hooks.json", wrong.as_bytes())],
        ))
        .unwrap();
        assert!(compiled.definition.hooks.is_none());
        assert!(
            compiled
                .warnings
                .iter()
                .any(|w| w.contains("mismatched schema"))
        );

        // Unknown events are skipped; the rest still compile.
        let hooks = hooks_json(serde_json::json!({
            "Notification": [{"command": "true"}],
            "SessionStart": [{"command": "cat", "args": ["${PLUGIN_ROOT}/ctx.json"]}]
        }));
        let compiled = compile_plugin(&package(
            hooks_manifest(),
            &[("hooks.json", &hooks), ("ctx.json", b"{}")],
        ))
        .unwrap();
        assert_eq!(compiled.definition.hooks.unwrap().handlers.len(), 1);
        assert!(
            compiled
                .warnings
                .iter()
                .any(|w| w.contains("unknown event 'Notification'"))
        );
    }

    #[test]
    fn hook_definitions_must_be_high_risk() {
        let hooks = hooks_json(serde_json::json!({"Stop": [{"command": "true"}]}));
        let mut definition = compile_plugin(&package(hooks_manifest(), &[("hooks.json", &hooks)]))
            .unwrap()
            .definition;
        definition.name = "plugin".into();
        assert!(validate_declarative_capability_definition(&definition).is_ok());
        definition.risk_level = crate::capabilities::RiskLevel::Low;
        assert!(
            validate_declarative_capability_definition(&definition)
                .unwrap_err()
                .contains("risk_level high")
        );
    }
}
