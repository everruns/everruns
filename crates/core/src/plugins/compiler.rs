// Plugin compiler: PluginFileSet → CompiledPlugin
//
// Maps plugin directory components to a DeclarativeCapabilityDefinition per
// the table in knowledge/integrations/plugins.md.

use std::collections::BTreeMap;

use crate::capabilities::{
    CapabilityStatus, DeclarativeCapabilityDefinition, DeclarativeCapabilityFile,
    DeclarativeCapabilitySkill, DeclarativeCapabilitySkillFile,
    validate_declarative_capability_definition,
};
use crate::capability_mcp_server::{CapabilityMcpServer, CapabilityMcpServers};
use crate::mcp_server::{
    McpServerActsAs, McpServerAuthMode, McpServerTransportType, ScopedMcpServer,
};

use super::file_set::PluginFileSet;
use super::manifest::{McpServersField, PluginManifest, validate_json_schema};
use base64::Engine;

// Legacy host plugin names retain the original 43-byte compatibility limit.
const PLUGIN_CAPABILITY_PREFIX: &str = "plugin:";
const MAX_PLUGIN_NAME_BYTES: usize = 50 - PLUGIN_CAPABILITY_PREFIX.len(); // 43
const MAX_AGENT_PLUGIN_NAME_BYTES: usize = 64;

/// Result of compiling a plugin directory.
#[derive(Debug, Clone)]
pub struct CompiledPlugin {
    /// Parsed manifest.
    pub manifest: PluginManifest,
    /// Compiled declarative capability definition.
    pub definition: DeclarativeCapabilityDefinition,
    /// Non-fatal install warnings collected during compilation.
    pub warnings: Vec<String>,
    /// Portable MCP servers silent on sign-in (no `com.everruns` entry): public
    /// until the installer finds one wants OAuth and makes it act as the person.
    pub auth_probe: Vec<String>,
}

/// Compile a `PluginFileSet` into a `CompiledPlugin`.
///
/// Maps each plugin component to the corresponding capability contribution.
/// Errors are returned when
/// compilation cannot produce a valid `DeclarativeCapabilityDefinition`.
pub fn compile_plugin(file_set: &PluginFileSet) -> Result<CompiledPlugin, String> {
    let (manifest, mut warnings) = file_set.manifest()?;

    // --- name ---
    let is_agent_plugins_v1 = manifest.is_agent_plugins_v1();
    let name = if is_agent_plugins_v1 {
        validate_agent_plugins_name(&manifest.name)?
    } else {
        sanitize_plugin_name(&manifest.name)?
    };
    if !is_agent_plugins_v1 && name.len() > MAX_PLUGIN_NAME_BYTES {
        return Err(format!(
            "plugin name '{}' is {} bytes but must fit in {} bytes (plugin: prefix occupies {} bytes)",
            name,
            name.len(),
            MAX_PLUGIN_NAME_BYTES,
            PLUGIN_CAPABILITY_PREFIX.len()
        ));
    }

    // --- description (required) ---
    let description = match manifest
        .description
        .clone()
        .filter(|d| !d.trim().is_empty())
    {
        Some(description) => description,
        None if is_agent_plugins_v1 => format!("Agent plugin {name}"),
        None => {
            return Err("plugin manifest is missing a 'description' field".to_string());
        }
    };

    // --- display_name ---
    let display_name = manifest
        .display_name
        .clone()
        .filter(|d| !d.trim().is_empty());

    // --- agents → system_prompt ---
    let system_prompt = compile_agents(file_set, &manifest, &mut warnings);

    // --- skills ---
    let skills = compile_skills(file_set, &manifest, &mut warnings);

    // --- commands → user-invocable skills ---
    let command_skills = compile_commands(file_set, &manifest, &mut warnings);

    let mut all_skills = skills;
    all_skills.extend(command_skills);

    // --- MCP servers ---
    let mut auth_probe = Vec::new();
    let mcp_servers = compile_mcp_servers(file_set, &manifest, &mut warnings, &mut auth_probe)?;

    // --- portable hooks (Agent Plugins 1.1 `hooks.json`) ---
    let hooks = compile_agent_plugins_hooks(file_set, &manifest, &mut warnings);

    // Warn about unsupported component fields in the manifest.
    for ignored_field in &["hooks", "lspServers", "monitors", "themes", "outputStyles"] {
        if manifest.extra.contains_key(*ignored_field) {
            warnings.push(format!(
                "plugin manifest: '{ignored_field}' is not supported in v1 and will be ignored"
            ));
        }
    }

    let icon = compile_icon(file_set, &manifest, &mut warnings);

    let definition = DeclarativeCapabilityDefinition {
        name: name.clone(),
        display_name,
        description,
        status: CapabilityStatus::Available,
        icon,
        category: Some("Plugin".to_string()),
        system_prompt,
        mcp_servers,
        runtime_services: Default::default(),
        skills: all_skills,
        files: Vec::<DeclarativeCapabilityFile>::new(),
        dependencies: Vec::new(),
        features: Vec::new(),
        // Hooks run plugin code on every turn: attaching them needs the
        // same admin approval as shell hooks (TM-HOOK-004/006).
        risk_level: if hooks.is_some() {
            crate::capabilities::RiskLevel::High
        } else {
            crate::capabilities::RiskLevel::Low
        },
        environment: None,
        hooks,
    };

    // Run through declarative validation to catch size/count violations.
    // The declarative capability validator intentionally retains its narrower
    // org-authored naming contract. Agent Plugins names are validated above,
    // so use a neutral name while reusing every content and size check.
    let mut validation_definition = definition.clone();
    if is_agent_plugins_v1 {
        validation_definition.name = "plugin".to_string();
    }
    validate_declarative_capability_definition(&validation_definition)
        .map_err(|e| format!("compiled plugin failed declarative validation: {e}"))?;

    Ok(CompiledPlugin {
        manifest,
        definition,
        warnings,
        auth_probe,
    })
}

fn compile_icon(
    file_set: &PluginFileSet,
    manifest: &PluginManifest,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let Some(path) = manifest.icon.as_deref() else {
        return Some("puzzle".to_string());
    };
    let path = path.trim().trim_start_matches("./");
    if path.is_empty()
        || path.starts_with('/')
        || path.contains("..")
        || path.contains("://")
        || path.starts_with("data:")
        || !path.to_ascii_lowercase().ends_with(".svg")
    {
        warnings.push(format!(
            "plugin manifest: icon '{path}' must be a relative path to a bundled SVG; using the plugin fallback"
        ));
        return Some("puzzle".to_string());
    }

    let Some(svg) = file_set.text_file(path) else {
        warnings.push(format!(
            "plugin manifest: icon '{path}' is missing or is not UTF-8; using the plugin fallback"
        ));
        return Some("puzzle".to_string());
    };
    if let Err(reason) = validate_plugin_svg(&svg) {
        warnings.push(format!(
            "plugin manifest: icon '{path}' is unsafe or malformed ({reason}); using the plugin fallback"
        ));
        return Some("puzzle".to_string());
    }

    let encoded = base64::engine::general_purpose::STANDARD.encode(svg.as_bytes());
    Some(format!("data:image/svg+xml;base64,{encoded}"))
}

fn validate_plugin_svg(svg: &str) -> Result<(), &'static str> {
    let trimmed = svg.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("<svg") || !lower.ends_with("</svg>") {
        return Err("expected an SVG root element");
    }

    // SVG is rendered in an <img>, but reject active/external content before
    // persisting it as a second defense against browser behavior changes.
    const FORBIDDEN: &[&str] = &[
        "<script",
        "<style",
        "<foreignobject",
        "<iframe",
        "<object",
        "<embed",
        "<image",
        "<use",
        "<!doctype",
        "<?xml",
        "href=",
        "src=",
        "url(",
        "javascript:",
        "data:",
        "@import",
    ];
    if FORBIDDEN.iter().any(|needle| lower.contains(needle)) {
        return Err("active or external content is not allowed");
    }
    if lower.contains(" on") || lower.contains("\non") || lower.contains("\ton") {
        return Err("event handler attributes are not allowed");
    }
    Ok(())
}

/// Validate and normalize a plugin name into the format accepted by the
/// declarative name validator (lowercase, hyphens allowed, starts with letter).
fn sanitize_plugin_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("plugin name is empty".to_string());
    }
    // Validate: must start with lowercase letter, only [a-z0-9_-], no trailing -/_
    let mut chars = trimmed.chars();
    let first = chars.next().unwrap();
    if !first.is_ascii_lowercase() {
        return Err(format!(
            "plugin name '{}' must start with a lowercase letter",
            trimmed
        ));
    }
    if !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') {
        return Err(format!(
            "plugin name '{trimmed}' may only contain lowercase letters, digits, '-', and '_'"
        ));
    }
    if trimmed.ends_with('-') || trimmed.ends_with('_') {
        return Err(format!(
            "plugin name '{trimmed}' must not end with '-' or '_'"
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_agent_plugins_name(name: &str) -> Result<String, String> {
    if name.is_empty() || name.len() > MAX_AGENT_PLUGIN_NAME_BYTES {
        return Err(format!(
            "Agent Plugins name must be between 1 and {MAX_AGENT_PLUGIN_NAME_BYTES} characters"
        ));
    }
    let bytes = name.as_bytes();
    let is_alphanumeric = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    if !is_alphanumeric(bytes[0]) || !is_alphanumeric(bytes[bytes.len() - 1]) {
        return Err(
            "Agent Plugins name must start and end with a lowercase letter or digit".into(),
        );
    }
    if !bytes
        .iter()
        .all(|byte| is_alphanumeric(*byte) || matches!(*byte, b'-' | b'.'))
    {
        return Err(
            "Agent Plugins name may contain only lowercase letters, digits, '-' and '.'".into(),
        );
    }
    if name.contains("--") || name.contains("..") {
        return Err("Agent Plugins name cannot contain '--' or '..'".into());
    }
    Ok(name.to_string())
}

// ============================================================================
// Agents → system_prompt
// ============================================================================

/// Render agent files into a combined system prompt.
///
/// Each `.md` file under `agents/` (or the manifest-overridden path) is
/// rendered as a named `<agent>` XML section.
fn compile_agents(
    file_set: &PluginFileSet,
    manifest: &PluginManifest,
    _warnings: &mut Vec<String>,
) -> Option<String> {
    let agent_dirs = match &manifest.agents {
        Some(paths) => resolve_component_paths(paths),
        None => vec!["agents".to_string()],
    };

    let mut sections: Vec<String> = Vec::new();

    for agent_dir in &agent_dirs {
        let dir = strip_dot_slash(agent_dir);
        // List .md files directly under this directory.
        let mut entries: Vec<(&str, &str)> = file_set.list_dir(dir);
        entries.sort_by_key(|(name, _)| *name);

        for (filename, full_path) in entries {
            if !filename.ends_with(".md") {
                continue;
            }
            let Some(content) = file_set.text_file(full_path) else {
                continue;
            };

            // Parse frontmatter name/description if present.
            let (fm_name, fm_desc, body) = parse_simple_frontmatter(&content);

            // Use frontmatter `name` if available; fall back to filename stem.
            let agent_name =
                fm_name.unwrap_or_else(|| filename.trim_end_matches(".md").to_string());

            let mut section = format!("<agent name=\"{}\"", escape_attr(&agent_name));
            if let Some(desc) = fm_desc {
                section.push_str(&format!(" description=\"{}\"", escape_attr(&desc)));
            }
            section.push_str(">\n");
            section.push_str(body.trim());
            section.push_str("\n</agent>");
            sections.push(section);
        }
    }

    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

// ============================================================================
// Skills → DeclarativeCapabilitySkill
// ============================================================================

fn compile_skills(
    file_set: &PluginFileSet,
    manifest: &PluginManifest,
    warnings: &mut Vec<String>,
) -> Vec<DeclarativeCapabilitySkill> {
    if manifest.is_agent_plugins_v1() && file_set.files.contains_key("skills") {
        warnings.push(
            "skills exists but is not a directory; the skills component was disabled".to_string(),
        );
        return Vec::new();
    }

    let skill_dirs = match &manifest.skills {
        Some(paths) => resolve_component_paths(paths),
        None => vec!["skills".to_string()],
    };

    let mut skills = Vec::new();

    for skill_dir in &skill_dirs {
        let dir = strip_dot_slash(skill_dir);
        // Enumerate immediate subdirectories of the skills dir by finding
        // files under `dir/` and extracting the first path component.
        let prefix = format!("{dir}/");
        let mut seen_subdirs = std::collections::BTreeSet::new();
        for key in file_set.files.keys() {
            if let Some(rest) = key.strip_prefix(&prefix)
                && let Some(slash_pos) = rest.find('/')
            {
                seen_subdirs.insert(rest[..slash_pos].to_string());
            }
        }

        for subdir_name in &seen_subdirs {
            let skill_path = format!("{dir}/{subdir_name}");
            let skill_md_path = format!("{skill_path}/SKILL.md");

            let Some(skill_md_content) = file_set.text_file(&skill_md_path) else {
                continue;
            };

            // Parse SKILL.md using the existing parser.
            match crate::skill::parse_skill_md(&skill_md_content) {
                Ok(parsed) => {
                    // Collect sibling files (non-SKILL.md, text only).
                    let mut skill_files = Vec::new();
                    let all_skill_files = file_set.list_dir_recursive(&skill_path);
                    for file_path in all_skill_files {
                        if file_path == skill_md_path {
                            continue;
                        }
                        let rel_within_skill = file_path
                            .strip_prefix(&format!("{skill_path}/"))
                            .unwrap_or(file_path);

                        if let Some(bytes) = file_set.files.get(file_path) {
                            match String::from_utf8(bytes.clone()) {
                                Ok(text) => {
                                    skill_files.push(DeclarativeCapabilitySkillFile {
                                        path: rel_within_skill.to_string(),
                                        content: text,
                                    });
                                }
                                Err(_) => {
                                    warnings.push(format!(
                                        "skill '{}': binary file '{}' skipped (text only)",
                                        parsed.name, rel_within_skill
                                    ));
                                }
                            }
                        }
                    }

                    skills.push(DeclarativeCapabilitySkill {
                        name: parsed.name,
                        description: parsed.description,
                        instructions: parsed.instructions,
                        files: skill_files,
                        user_invocable: parsed.user_invocable,
                        disable_model_invocation: parsed.disable_model_invocation,
                    });
                }
                Err(errors) => {
                    warnings.push(format!(
                        "skill '{}': SKILL.md parse errors — {}: skill skipped",
                        subdir_name,
                        errors.join("; ")
                    ));
                }
            }
        }
    }

    skills
}

// ============================================================================
// Commands → user-invocable DeclarativeCapabilitySkill
// ============================================================================

fn compile_commands(
    file_set: &PluginFileSet,
    manifest: &PluginManifest,
    _warnings: &mut Vec<String>,
) -> Vec<DeclarativeCapabilitySkill> {
    let command_dirs = match &manifest.commands {
        Some(paths) => resolve_component_paths(paths),
        None => vec!["commands".to_string()],
    };

    let mut skills = Vec::new();

    for command_dir in &command_dirs {
        let dir = strip_dot_slash(command_dir);
        let mut entries: Vec<(&str, &str)> = file_set.list_dir(dir);
        entries.sort_by_key(|(name, _)| *name);

        for (filename, full_path) in entries {
            if !filename.ends_with(".md") {
                continue;
            }

            let Some(content) = file_set.text_file(full_path) else {
                continue;
            };

            let (fm_name, fm_desc, body) = parse_simple_frontmatter(&content);
            let stem = filename.trim_end_matches(".md");
            let name = fm_name.unwrap_or_else(|| stem.to_string());
            let description = fm_desc.unwrap_or_else(|| format!("/{name} command"));

            skills.push(DeclarativeCapabilitySkill {
                name,
                description,
                instructions: body.trim().to_string(),
                files: Vec::new(),
                user_invocable: true,
                disable_model_invocation: false,
            });
        }
    }

    skills
}

// ============================================================================
// MCP Servers
// ============================================================================

/// Parse and compile MCP server configuration.
///
/// v1 supports HTTP transport only. Stdio entries produce a warning and are skipped.
fn compile_mcp_servers(
    file_set: &PluginFileSet,
    manifest: &PluginManifest,
    warnings: &mut Vec<String>,
    auth_probe: &mut Vec<String>,
) -> Result<Option<CapabilityMcpServers>, String> {
    if manifest.is_agent_plugins_v1() {
        return Ok(compile_agent_plugins_v1_mcp(
            file_set, manifest, warnings, auth_probe,
        ));
    }

    // Resolve where to look for MCP config.
    let mcp_source = match &manifest.mcp_servers {
        Some(McpServersField::Path(path)) => {
            // Load the referenced file.
            let p = strip_dot_slash(path);
            match file_set.text_file(p) {
                Some(content) => McpConfigSource::File(content),
                None => return Ok(None),
            }
        }
        Some(McpServersField::Paths(paths)) => {
            // Merge all referenced files.
            let mut merged: BTreeMap<String, serde_json::Value> = BTreeMap::new();
            for path in paths {
                let p = strip_dot_slash(path);
                if let Some(content) = file_set.text_file(p) {
                    let parsed = parse_mcp_json_file(&content, p)?;
                    merged.extend(parsed);
                }
            }
            McpConfigSource::Map(merged)
        }
        Some(McpServersField::Inline(map)) => {
            McpConfigSource::Map(map.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        }
        None => {
            // Default: look for `.mcp.json` in the plugin root.
            match file_set.text_file(".mcp.json") {
                Some(content) => McpConfigSource::File(content),
                None => return Ok(None),
            }
        }
    };

    let raw_map = match mcp_source {
        McpConfigSource::File(content) => parse_mcp_json_file(&content, ".mcp.json")?,
        McpConfigSource::Map(m) => m,
    };

    if raw_map.is_empty() {
        return Ok(None);
    }

    let mut servers = CapabilityMcpServers::new();

    for (server_name, server_config) in raw_map {
        // Extract transport type.
        let transport_str = server_config
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("http");

        // Detect stdio by command presence or explicit "stdio" type.
        let has_command = server_config.get("command").is_some();
        let is_stdio = transport_str == "stdio" || has_command;

        if is_stdio {
            warnings.push(format!(
                "MCP server '{server_name}': stdio transport is not supported in v1 and will be skipped"
            ));
            continue;
        }

        let url = server_config
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        // Literal headers (sent only to the plugin's own server URL).
        let mut headers = std::collections::HashMap::new();
        if let Some(header_map) = server_config.get("headers").and_then(|v| v.as_object()) {
            for (header_name, header_value) in header_map {
                match header_value.as_str() {
                    Some(value) => {
                        headers.insert(header_name.clone(), value.to_string());
                    }
                    None => warnings.push(format!(
                        "MCP server '{server_name}': header '{header_name}' is not a string and will be ignored"
                    )),
                }
            }
        }

        // Authentication. `"auth": "oauth"` (alias `auth_mode`) is an Everruns
        // extension marking the server as OAuth-authenticated; other hosts
        // ignore it and negotiate OAuth at the protocol level. `api_key` is
        // rejected — a plugin package cannot carry key material.
        let auth_value = server_config
            .get("auth")
            .or_else(|| server_config.get("auth_mode"))
            .and_then(|v| v.as_str());
        let auth_mode = match auth_value.map(str::to_ascii_lowercase).as_deref() {
            Some("oauth") => McpServerAuthMode::OAuth,
            Some("none") | None => McpServerAuthMode::None,
            Some(other) => {
                warnings.push(format!(
                    "MCP server '{server_name}': auth mode '{other}' is not supported for plugin servers and will be ignored"
                ));
                McpServerAuthMode::None
            }
        };
        let acts_as = parse_plugin_acts_as(&server_name, &server_config)?;
        validate_plugin_auth_identity(&server_name, &auth_mode, acts_as)?;

        // A plugin must never bind to an existing OAuth provider — that would
        // let third-party plugin content read tokens connected for other
        // providers (e.g. github). The host assigns the provider id at
        // install time (see knowledge/integrations/plugins.md).
        if server_config.get("oauth_provider_id").is_some() {
            warnings.push(format!(
                "MCP server '{server_name}': 'oauth_provider_id' cannot be set by a plugin and will be ignored"
            ));
        }

        servers.insert(
            server_name,
            CapabilityMcpServer::new(
                ScopedMcpServer {
                    transport_type: McpServerTransportType::Http,
                    url,
                    headers,
                    auth_mode,
                    ..ScopedMcpServer::default()
                },
                acts_as,
            ),
        );
    }

    if servers.is_empty() {
        Ok(None)
    } else {
        Ok(Some(servers))
    }
}

/// Top-level plugin directories never mounted for hook handlers: their
/// contents reach the agent through skills, prompts and icons instead.
const HOOK_FILE_EXCLUDED_DIRS: &[&str] = &["skills/", "commands/", "agents/", "assets/", ".git/"];

/// Compile `hooks.json` (Agent Plugins 1.1 §7.3). Failure isolation follows
/// the spec: a missing or mismatched `$schema` disables hooks, an invalid
/// handler or unknown event is skipped on its own, and nothing here fails
/// the install.
fn compile_agent_plugins_hooks(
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

fn compile_agent_plugins_v1_mcp(
    file_set: &PluginFileSet,
    manifest: &PluginManifest,
    warnings: &mut Vec<String>,
    auth_probe: &mut Vec<String>,
) -> Option<CapabilityMcpServers> {
    let version = manifest.agent_plugins_version()?;
    let content = file_set.text_file("mcp.json")?;
    let value: serde_json::Value = match serde_json::from_str(&content) {
        Ok(value) => value,
        Err(error) => {
            warnings.push(format!(
                "mcp.json is invalid JSON and was disabled: {error}"
            ));
            return None;
        }
    };
    let Some(object) = value.as_object() else {
        warnings.push("mcp.json must contain a JSON object; MCP was disabled".to_string());
        return None;
    };
    if object.get("$schema").and_then(serde_json::Value::as_str) != Some(version.mcp_schema()) {
        warnings.push(format!(
            "mcp.json uses an unsupported or mismatched schema; expected {}",
            version.mcp_schema()
        ));
        return None;
    }
    let Some(raw_servers) = object
        .get("mcpServers")
        .and_then(serde_json::Value::as_object)
    else {
        warnings.push("mcp.json is missing the required 'mcpServers' object".to_string());
        return None;
    };

    let mut top_level = value.clone();
    top_level["mcpServers"] = serde_json::json!({});
    if let Err(error) = validate_json_schema(version.mcp_schema_json(), &top_level, "mcp.json") {
        warnings.push(format!("{error}; MCP was disabled"));
        return None;
    }

    let extension_servers = manifest
        .extensions
        .get("com.everruns")
        .and_then(|extension| extension.get("mcpServers"))
        .and_then(serde_json::Value::as_object);
    let mut servers = CapabilityMcpServers::new();

    for (server_name, server_config) in raw_servers {
        let entry_document = serde_json::json!({
            "$schema": version.mcp_schema(),
            "mcpServers": { server_name: server_config }
        });
        if let Err(error) = validate_json_schema(
            version.mcp_schema_json(),
            &entry_document,
            "MCP server entry",
        ) {
            warnings.push(format!("MCP server '{server_name}' was skipped: {error}"));
            continue;
        }

        match server_config
            .get("type")
            .and_then(serde_json::Value::as_str)
        {
            Some("stdio") => {
                warnings.push(format!(
                    "MCP server '{server_name}': stdio transport is not supported and was skipped"
                ));
                continue;
            }
            Some("sse") => {
                warnings.push(format!(
                    "MCP server '{server_name}': legacy SSE transport is not supported and was skipped"
                ));
                continue;
            }
            Some("streamable-http") => {}
            _ => unreachable!("the Agent Plugins MCP schema validates the transport"),
        }

        let url = server_config
            .get("url")
            .and_then(serde_json::Value::as_str)
            .expect("validated Streamable HTTP URL");
        if let Err(error) = validate_agent_plugins_remote_url(url) {
            warnings.push(format!("MCP server '{server_name}' was skipped: {error}"));
            continue;
        }
        let headers = server_config
            .get("headers")
            .and_then(serde_json::Value::as_object)
            .map(|headers| {
                headers
                    .iter()
                    .map(|(name, value)| {
                        (
                            name.clone(),
                            value.as_str().expect("validated header value").to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        // 1.1.0 lets a server entry carry its own extension data; it takes
        // precedence over the manifest-level `com.everruns.mcpServers` map.
        let extension = server_config
            .get("extensions")
            .and_then(|extensions| extensions.get(super::EVERRUNS_EXTENSION))
            .or_else(|| extension_servers.and_then(|entries| entries.get(server_name)));
        let auth_mode = extension
            .and_then(|entry| entry.get("auth"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_ascii_lowercase)
            .and_then(|auth| match auth.as_str() {
                "oauth" => Some(McpServerAuthMode::OAuth),
                "none" => Some(McpServerAuthMode::None),
                other => {
                    warnings.push(format!(
                        "MCP server '{server_name}': unsupported com.everruns auth mode '{other}' was ignored"
                    ));
                    None
                }
            })
            .unwrap_or(McpServerAuthMode::None);
        let acts_as = match extension
            .and_then(|entry| entry.get("actsAs").or_else(|| entry.get("acts_as")))
            .and_then(serde_json::Value::as_str)
        {
            Some("none") => McpServerActsAs::None,
            Some("service") => McpServerActsAs::Service,
            Some("user") => McpServerActsAs::User,
            Some(other) => {
                warnings.push(format!(
                    "MCP server '{server_name}': unsupported com.everruns actsAs '{other}'; server was skipped"
                ));
                continue;
            }
            // Plain Agent Plugins: the server says nothing about sign-in.
            // Whether it wants OAuth is the server's to say (RFC 9728), so
            // the installer asks it (`auth_probe`).
            None if extension.is_none() => {
                auth_probe.push(server_name.clone());
                McpServerActsAs::None
            }
            None => {
                warnings.push(format!(
                    "MCP server '{server_name}': com.everruns actsAs is required; server was skipped"
                ));
                continue;
            }
        };
        if let Err(error) = validate_plugin_auth_identity(server_name, &auth_mode, acts_as) {
            warnings.push(format!("{error}; server was skipped"));
            continue;
        }

        servers.insert(
            server_name.clone(),
            CapabilityMcpServer::new(
                ScopedMcpServer {
                    transport_type: McpServerTransportType::Http,
                    url: url.to_string(),
                    headers,
                    auth_mode,
                    ..ScopedMcpServer::default()
                },
                acts_as,
            ),
        );
    }

    (!servers.is_empty()).then_some(servers)
}

fn parse_plugin_acts_as(
    server_name: &str,
    server_config: &serde_json::Value,
) -> Result<McpServerActsAs, String> {
    match server_config
        .get("actsAs")
        .or_else(|| server_config.get("acts_as"))
        .and_then(serde_json::Value::as_str)
    {
        Some("none") => Ok(McpServerActsAs::None),
        Some("service") => Ok(McpServerActsAs::Service),
        Some("user") => Ok(McpServerActsAs::User),
        Some(other) => Err(format!(
            "MCP server '{server_name}': unsupported actsAs '{other}'"
        )),
        None => Err(format!("MCP server '{server_name}' must declare actsAs")),
    }
}

fn validate_plugin_auth_identity(
    server_name: &str,
    auth_mode: &McpServerAuthMode,
    acts_as: McpServerActsAs,
) -> Result<(), String> {
    if acts_as.is_none() && auth_mode == &McpServerAuthMode::OAuth {
        return Err(format!(
            "MCP server '{server_name}' with OAuth must act as service or user"
        ));
    }
    if !acts_as.is_none() && auth_mode != &McpServerAuthMode::OAuth {
        return Err(format!(
            "MCP server '{server_name}' with actsAs '{acts_as}' must use OAuth"
        ));
    }
    Ok(())
}

fn validate_agent_plugins_remote_url(raw_url: &str) -> Result<(), String> {
    let url = url::Url::parse(raw_url).map_err(|error| format!("invalid URL: {error}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("remote MCP URL cannot contain user information".to_string());
    }
    if url.fragment().is_some() {
        return Err("remote MCP URL cannot contain a fragment".to_string());
    }
    let host = url
        .host()
        .ok_or_else(|| "remote MCP URL must contain a host".to_string())?;
    let is_loopback = match host {
        url::Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
        url::Host::Ipv4(address) => address.is_loopback(),
        url::Host::Ipv6(address) => address.is_loopback(),
    };
    match url.scheme() {
        "https" => Ok(()),
        "http" if is_loopback => Ok(()),
        "http" => Err("non-loopback remote MCP URLs must use HTTPS".to_string()),
        _ => Err("remote MCP URL must use HTTP or HTTPS".to_string()),
    }
}

enum McpConfigSource {
    File(String),
    Map(BTreeMap<String, serde_json::Value>),
}

/// Parse a `.mcp.json` file and return the `mcpServers` object as a flat map.
fn parse_mcp_json_file(
    content: &str,
    path: &str,
) -> Result<BTreeMap<String, serde_json::Value>, String> {
    let value: serde_json::Value =
        serde_json::from_str(content).map_err(|e| format!("failed to parse {path}: {e}"))?;

    // Top-level `mcpServers` key (standard .mcp.json format).
    if let Some(servers) = value.get("mcpServers").and_then(|v| v.as_object()) {
        return Ok(servers
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect());
    }

    // Fallback: treat the root object itself as the servers map.
    if let Some(obj) = value.as_object() {
        return Ok(obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
    }

    Ok(BTreeMap::new())
}

// ============================================================================
// Helpers
// ============================================================================

/// Resolve a `StringOrArray` component path override to a list of dir strings.
fn resolve_component_paths(field: &super::manifest::StringOrArray) -> Vec<String> {
    field.to_vec()
}

/// Normalize a component path: strip leading `./` and trailing `/`.
fn strip_dot_slash(path: &str) -> &str {
    let p = path.strip_prefix("./").unwrap_or(path);
    p.trim_end_matches('/')
}

/// Escape a string for use in an XML attribute value.
fn escape_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Minimal YAML-style frontmatter parser for `name` and `description` fields
/// only. Returns `(name, description, body)`.
///
/// We don't use a full YAML parser here because plugin agent/command
/// files may use different frontmatter schemas; we only need two fields.
fn parse_simple_frontmatter(content: &str) -> (Option<String>, Option<String>, &str) {
    let trimmed = content.trim_start();
    if !trimmed.starts_with("---") {
        return (None, None, content);
    }
    let after_first = &trimmed[3..];
    let Some(closing) = after_first.find("\n---") else {
        return (None, None, content);
    };

    let fm_text = &after_first[..closing];
    let body_start = closing + 4;
    let body = if body_start < after_first.len() {
        after_first[body_start..].trim_start_matches('\n')
    } else {
        ""
    };

    let mut name = None;
    let mut description = None;
    for line in fm_text.lines() {
        if let Some(rest) = line.strip_prefix("name:") {
            name = Some(rest.trim().trim_matches('"').trim_matches('\'').to_string());
        } else if let Some(rest) = line.strip_prefix("description:") {
            description = Some(rest.trim().trim_matches('"').trim_matches('\'').to_string());
        }
    }

    (name, description, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compile_microsoft_docs_fixture() {
        let fixture = std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/testdata/plugins/microsoft-docs"
        ));
        let file_set = PluginFileSet::from_dir(fixture).expect("load fixture");
        let compiled = compile_plugin(&file_set).expect("compile fixture");

        // --- name and display name ---
        assert_eq!(compiled.definition.name, "microsoft-docs");
        assert_eq!(
            compiled.definition.display_name.as_deref(),
            Some("Microsoft Docs")
        );

        // --- description ---
        assert!(!compiled.definition.description.is_empty());

        // --- MCP server ---
        let mcp = compiled
            .definition
            .mcp_servers
            .as_ref()
            .expect("mcp_servers");
        let server = mcp.get("microsoft-learn").expect("microsoft-learn server");
        assert_eq!(server.url, "https://learn.microsoft.com/api/mcp");
        assert!(matches!(
            server.transport_type,
            McpServerTransportType::Http
        ));

        // --- skills ---
        let skill = compiled
            .definition
            .skills
            .iter()
            .find(|s| s.name == "microsoft-docs")
            .expect("microsoft-docs skill");
        assert!(!skill.instructions.is_empty());

        // --- commands (user-invocable skill) ---
        let command = compiled
            .definition
            .skills
            .iter()
            .find(|s| s.name == "ms-docs")
            .expect("ms-docs command skill");
        assert!(command.user_invocable);

        // --- agent → system_prompt ---
        let prompt = compiled
            .definition
            .system_prompt
            .as_ref()
            .expect("system_prompt");
        assert!(
            prompt.contains("docs-researcher"),
            "expected docs-researcher in system_prompt, got: {prompt}"
        );

        // --- interface warning ---
        assert!(
            compiled.warnings.iter().any(|w| w.contains("interface")),
            "expected interface warning, got: {:?}",
            compiled.warnings
        );
    }

    #[test]
    fn compile_vendored_resend_plugin() {
        // The everruns plugin moved to github.com/everruns/plugins; resend is
        // the only portable plugin still vendored in this repo.
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/resend");
        let file_set = PluginFileSet::from_dir(&fixture).expect("load first-party plugin");
        let compiled = compile_plugin(&file_set).expect("compile first-party plugin");

        assert!(compiled.manifest.is_agent_plugins_v1());
        assert_eq!(compiled.definition.name, "resend");
        let server = compiled
            .definition
            .mcp_servers
            .as_ref()
            .and_then(|servers| servers.get("resend"))
            .expect("portable MCP server");
        assert_eq!(server.auth_mode, McpServerAuthMode::OAuth);
        assert_eq!(server.acts_as, McpServerActsAs::User);
        assert_eq!(server.url, "https://mcp.resend.com/mcp");
        assert!(server.oauth_provider_id.is_none());
    }

    #[test]
    fn plain_agent_plugins_mcp_compiles_and_is_probed_at_install() {
        let mut files = std::collections::BTreeMap::new();
        files.insert(
            "plugin.json".to_string(),
            serde_json::json!({
                "$schema": "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
                "name": "visti",
                "extensions": {"com.everruns": {"environment": "workspace"}}
            })
            .to_string()
            .into_bytes(),
        );
        files.insert(
            "mcp.json".to_string(),
            serde_json::json!({
                "$schema": "https://agent-plugins.org/schemas/1.0.0/mcp.schema.json",
                "mcpServers": {
                    "visti": {"type": "streamable-http", "url": "https://visti.sh/mcp"}
                }
            })
            .to_string()
            .into_bytes(),
        );
        let file_set = PluginFileSet::from_map("visti", files).unwrap();

        let compiled = compile_plugin(&file_set).expect("plain plugin compiles");

        let server = compiled
            .definition
            .mcp_servers
            .as_ref()
            .and_then(|servers| servers.get("visti"))
            .expect("server kept, not skipped");
        assert_eq!(server.auth_mode, McpServerAuthMode::None);
        assert_eq!(server.acts_as, McpServerActsAs::None);
        assert_eq!(compiled.auth_probe, ["visti"]);
        assert!(compiled.warnings.is_empty(), "{:?}", compiled.warnings);
    }

    #[test]
    fn agent_plugins_v1_mcp_is_strict_and_isolates_invalid_entries() {
        let mut files = std::collections::BTreeMap::new();
        files.insert(
            "plugin.json".to_string(),
            serde_json::json!({
                "$schema": "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
                "name": "portable-tools",
                "extensions": {
                    "com.everruns": {
                        "mcpServers": { "remote": { "auth": "oauth", "actsAs": "user" } }
                    }
                }
            })
            .to_string()
            .into_bytes(),
        );
        files.insert(
            "mcp.json".to_string(),
            serde_json::json!({
                "$schema": "https://agent-plugins.org/schemas/1.0.0/mcp.schema.json",
                "mcpServers": {
                    "remote": {
                        "type": "streamable-http",
                        "url": "https://example.com/mcp",
                        "headers": { "X-Tenant": "public" }
                    },
                    "bad": {
                        "type": "streamable-http",
                        "url": "https://example.com/mcp",
                        "unexpected": true
                    },
                    "local": {
                        "type": "stdio",
                        "command": "node"
                    }
                }
            })
            .to_string()
            .into_bytes(),
        );
        let file_set = PluginFileSet::from_map("portable-tools", files).unwrap();

        let compiled = compile_plugin(&file_set).expect("valid siblings should compile");
        let servers = compiled
            .definition
            .mcp_servers
            .expect("portable MCP server");

        assert_eq!(servers.len(), 1);
        let remote = servers.get("remote").expect("remote server");
        assert_eq!(remote.url, "https://example.com/mcp");
        assert_eq!(remote.auth_mode, McpServerAuthMode::OAuth);
        assert_eq!(
            serde_json::to_value(remote).unwrap(),
            serde_json::json!({"type":"http","url":"https://example.com/mcp","auth_mode":"oauth","headers":{"X-Tenant":"public"},"actsAs":"user"})
        );
        assert!(
            compiled
                .warnings
                .iter()
                .any(|warning| warning.contains("bad"))
        );
        assert!(
            compiled
                .warnings
                .iter()
                .any(|warning| warning.contains("local"))
        );
    }

    fn package(
        canonical: bool,
        manifest: serde_json::Value,
        files: &[(&str, &[u8])],
    ) -> PluginFileSet {
        let mut contents: BTreeMap<String, Vec<u8>> = files
            .iter()
            .map(|(p, b)| (p.to_string(), b.to_vec()))
            .collect();
        contents.insert(
            if canonical {
                "plugin.json"
            } else {
                ".claude-plugin/plugin.json"
            }
            .into(),
            serde_json::to_vec(&manifest).unwrap(),
        );
        PluginFileSet::from_map("ignored", contents).unwrap()
    }

    fn portable_manifest() -> serde_json::Value {
        serde_json::json!({"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"portable-tools","extensions":{"com.everruns":{"mcpServers":{"remote":{"actsAs":"none"}}}}})
    }

    #[test]
    fn names_and_descriptions_follow_each_manifest_dialect() {
        for name in ["3.acme-tools".to_string(), "a".repeat(64)] {
            let mut manifest = portable_manifest();
            manifest["name"] = name.clone().into();
            let compiled = compile_plugin(&package(true, manifest, &[])).unwrap();
            assert_eq!(compiled.definition.name, name);
            assert_eq!(
                compiled.definition.description,
                format!("Agent plugin {name}")
            );
        }
        for name in [
            "a".repeat(65),
            "bad_name".into(),
            "bad..name".into(),
            "bad--name".into(),
            "Bad".into(),
        ] {
            let mut manifest = portable_manifest();
            manifest["name"] = name.into();
            assert!(compile_plugin(&package(true, manifest, &[])).is_err());
        }
        let legacy = |name: &str, description: serde_json::Value| {
            package(
                false,
                serde_json::json!({"name":name,"description":description}),
                &[],
            )
        };
        let accepted = "a".repeat(38);
        assert_eq!(
            compile_plugin(&legacy(&accepted, "description".into()))
                .unwrap()
                .definition
                .name,
            accepted
        );
        for name in [
            "a".repeat(39),
            "a".repeat(44),
            "../evil".into(),
            "a/b".into(),
            "a_".into(),
            "A".into(),
            "".into(),
        ] {
            assert!(
                compile_plugin(&legacy(&name, "description".into())).is_err(),
                "{name}"
            );
        }
        for description in [serde_json::Value::Null, "".into(), "   ".into()] {
            assert_eq!(
                compile_plugin(&legacy("valid", description)).unwrap_err(),
                "plugin manifest is missing a 'description' field"
            );
        }
        let mut manifest = portable_manifest();
        manifest["$schema"] = "https://agent-plugins.org/schemas/2.0.0/plugin.schema.json".into();
        assert_eq!(
            compile_plugin(&package(true, manifest, &[])).unwrap_err(),
            "unsupported Agent Plugins schema 'https://agent-plugins.org/schemas/2.0.0/plugin.schema.json'; supported schemas are https://agent-plugins.org/schemas/1.0.0/plugin.schema.json and https://agent-plugins.org/schemas/1.1.0/plugin.schema.json"
        );
    }

    #[test]
    fn invalid_portable_mcp_keeps_valid_skill_content() {
        for (mcp, warning) in [
            ("{", "mcp.json is invalid JSON and was disabled:"),
            (
                "[]",
                "mcp.json must contain a JSON object; MCP was disabled",
            ),
            (
                r#"{"mcpServers":{}}"#,
                "mcp.json uses an unsupported or mismatched schema; expected",
            ),
            (
                r#"{"$schema":"https://agent-plugins.org/schemas/1.0.0/mcp.schema.json"}"#,
                "mcp.json is missing the required 'mcpServers' object",
            ),
        ] {
            let fs=package(true,portable_manifest(), &[("mcp.json",mcp.as_bytes()),("skills/useful/SKILL.md",b"---\nname: useful\ndescription: useful skill\n---\nKeep this instruction.")]);
            let compiled = compile_plugin(&fs).unwrap();
            assert!(compiled.definition.mcp_servers.is_none());
            assert_eq!(compiled.definition.skills.len(), 1);
            assert_eq!(compiled.definition.skills[0].name, "useful");
            assert_eq!(
                compiled.definition.skills[0].instructions,
                "Keep this instruction."
            );
            assert_eq!(compiled.warnings.len(), 1);
            assert!(
                compiled.warnings[0].starts_with(warning),
                "{:?}",
                compiled.warnings
            );
        }
    }

    #[test]
    fn legacy_mcp_preserves_public_config_and_rejects_provider_binding() {
        let fs=package(false,serde_json::json!({"name":"legacy","description":"legacy plugin"}),&[(".mcp.json",br#"{"mcpServers":{
            "oauth":{"url":"https://example.com/mcp","auth":"oauth","actsAs":"user","headers":{"X-Custom":"1","X-Bad":5},"oauth_provider_id":"github"},
            "unsupported":{"url":"https://example.com/other","auth":"api_key","actsAs":"none"},
            "alias":{"url":"https://example.com/alias","auth_mode":"OAUTH","acts_as":"service"},
            "local":{"type":"stdio","command":"npx","actsAs":"none"}
        }}"#)]);
        let compiled = compile_plugin(&fs).unwrap();
        assert_eq!(
            serde_json::to_value(compiled.definition.mcp_servers).unwrap(),
            serde_json::json!({
                "oauth":{"type":"http","url":"https://example.com/mcp","auth_mode":"oauth","headers":{"X-Custom":"1"},"actsAs":"user"},
                "unsupported":{"type":"http","url":"https://example.com/other","actsAs":"none"},
                "alias":{"type":"http","url":"https://example.com/alias","auth_mode":"oauth","actsAs":"service"}
            })
        );
        assert_eq!(
            compiled.warnings,
            [
                "MCP server 'local': stdio transport is not supported in v1 and will be skipped",
                "MCP server 'oauth': header 'X-Bad' is not a string and will be ignored",
                "MCP server 'oauth': 'oauth_provider_id' cannot be set by a plugin and will be ignored",
                "MCP server 'unsupported': auth mode 'api_key' is not supported for plugin servers and will be ignored",
            ]
        );
    }

    #[test]
    fn plugin_mcp_identity_is_required_and_must_match_auth() {
        for (server, expected) in [
            (
                serde_json::json!({"url":"https://example.com/mcp"}),
                "must declare actsAs",
            ),
            (
                serde_json::json!({"url":"https://example.com/mcp","auth":"oauth","actsAs":"none"}),
                "with OAuth must act as service or user",
            ),
            (
                serde_json::json!({"url":"https://example.com/mcp","actsAs":"user"}),
                "with actsAs 'user' must use OAuth",
            ),
        ] {
            let mcp = serde_json::json!({"mcpServers":{"remote":server}}).to_string();
            let error = compile_plugin(&package(
                false,
                serde_json::json!({"name":"identity","description":"identity"}),
                &[(".mcp.json", mcp.as_bytes())],
            ))
            .unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn bundled_icons_preserve_bytes_and_unsafe_inputs_use_fallback() {
        for (icon, asset, expected_warning) in [
            (None, None, None),
            (
                Some("assets/missing.svg"),
                None,
                Some("missing or is not UTF-8"),
            ),
            (
                Some("https://tracker.example/icon.svg"),
                None,
                Some("relative path"),
            ),
            (Some("../icon.svg"), None, Some("relative path")),
            (Some("data:image/svg+xml,test"), None, Some("relative path")),
            (
                Some("assets/icon.svg"),
                Some("not svg"),
                Some("expected an SVG root"),
            ),
            (
                Some("assets/icon.svg"),
                Some("<svg><script>alert(1)</script></svg>"),
                Some("active or external content"),
            ),
            (
                Some("assets/icon.svg"),
                Some("<svg onload='run()'></svg>"),
                Some("event handler"),
            ),
            (
                Some("assets/icon.svg"),
                Some("<svg><use href='#x'/></svg>"),
                Some("active or external content"),
            ),
        ] {
            let files = asset
                .map(|s| vec![("assets/icon.svg", s.as_bytes())])
                .unwrap_or_default();
            let compiled = compile_plugin(&package(
                false,
                serde_json::json!({"name":"icons","description":"icons","icon":icon}),
                &files,
            ))
            .unwrap();
            assert_eq!(compiled.definition.icon.as_deref(), Some("puzzle"));
            match expected_warning {
                Some(w) => {
                    assert_eq!(compiled.warnings.len(), 1);
                    assert!(compiled.warnings[0].contains(w), "{:?}", compiled.warnings);
                }
                None => assert!(compiled.warnings.is_empty()),
            }
        }
        let compiled = compile_plugin(&package(
            false,
            serde_json::json!({"name":"icons","description":"icons","icon":"./assets/icon.svg"}),
            &[("assets/icon.svg", b"<svg></svg>")],
        ))
        .unwrap();
        assert_eq!(
            compiled.definition.icon.as_deref(),
            Some("data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=")
        );
        assert!(compiled.warnings.is_empty());
    }

    #[test]
    fn component_overrides_preserve_prompts_commands_and_nested_skill_files() {
        let fs=package(false,serde_json::json!({"name":"components","description":"components","agents":["./custom-agents/"],"commands":"./custom-commands/","skills":["./custom-skills/"]}),&[
            ("custom-agents/b.md",b"Second agent."),
            ("custom-agents/a.md",b"---\nname: A & B\ndescription: <quoted>\n---\n First agent. \n"),
            ("custom-commands/run.md",b"---\nname: run\ndescription: Run a task\n---\nExecute $ARGUMENTS."),
            ("custom-skills/useful/SKILL.md",b"---\nname: useful\ndescription: Useful skill\nuser-invocable: false\ndisable-model-invocation: true\n---\nInstructions."),
            ("custom-skills/useful/nested/readme.txt",b"Reference bytes.\n"),
            ("custom-skills/useful/binary.bin",&[0xff]),
            ("agents/ignored.md",b"Ignored agent."),
            ("commands/ignored.md",b"Ignored command."),
        ]);
        let compiled = compile_plugin(&fs).unwrap();
        assert_eq!(
            compiled.definition.system_prompt.as_deref(),
            Some(
                "<agent name=\"A &amp; B\" description=\"&lt;quoted&gt;\">\nFirst agent.\n</agent>\n\n<agent name=\"b\">\nSecond agent.\n</agent>"
            )
        );
        assert_eq!(
            serde_json::to_value(&compiled.definition.skills).unwrap(),
            serde_json::json!([
                {"name":"useful","description":"Useful skill","instructions":"Instructions.","files":[{"path":"nested/readme.txt","content":"Reference bytes.\n"}],"user_invocable":false,"disable_model_invocation":true},
                {"name":"run","description":"Run a task","instructions":"Execute $ARGUMENTS.","files":[],"user_invocable":true,"disable_model_invocation":false}
            ])
        );
        assert_eq!(
            compiled.warnings,
            ["skill 'useful': binary file 'binary.bin' skipped (text only)"]
        );
    }

    #[test]
    fn portable_remote_urls_allow_loopback_but_reject_insecure_or_credentialed_hosts() {
        for (url, allowed) in [
            ("http://[::1]:8080/mcp", true),
            ("http://127.0.0.2/mcp", true),
            ("http://localhost:8080/mcp", true),
            ("https://example.com/mcp", true),
            ("http://[2001:db8::1]/mcp", false),
            ("http://example.com/mcp", false),
            ("https://user:pass@example.com/mcp", false),
            ("https://example.com/mcp#fragment", false),
            ("ftp://example.com/mcp", false),
        ] {
            let mcp = serde_json::json!({"$schema":"https://agent-plugins.org/schemas/1.0.0/mcp.schema.json","mcpServers":{"remote":{"type":"streamable-http","url":url}}});
            let fs = package(
                true,
                portable_manifest(),
                &[("mcp.json", mcp.to_string().as_bytes())],
            );
            let compiled = compile_plugin(&fs).unwrap();
            if allowed {
                assert_eq!(
                    serde_json::to_value(compiled.definition.mcp_servers).unwrap(),
                    serde_json::json!({"remote":{"type":"http","url":url,"actsAs":"none"}}),
                    "{url}"
                );
                assert!(
                    compiled.warnings.is_empty(),
                    "{url}: {:?}",
                    compiled.warnings
                );
            } else {
                assert!(compiled.definition.mcp_servers.is_none(), "{url}");
                assert_eq!(compiled.warnings.len(), 1);
                assert!(
                    compiled.warnings[0].contains("remote"),
                    "{:?}",
                    compiled.warnings
                );
            }
        }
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
            true,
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
        let compiled = compile_plugin(&package(true, v1_0, &[("hooks.json", &hooks)])).unwrap();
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
            true,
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
            true,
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
        let mut definition =
            compile_plugin(&package(true, hooks_manifest(), &[("hooks.json", &hooks)]))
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
