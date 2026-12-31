#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! Session-scoped filesystem capability for Everruns agents.
//!
//! This crate adapts Everruns' neutral filesystem and tool contracts into the
//! `session_file_system` capability. Its read, write, edit, list, grep, delete,
//! and stat tools operate only through the filesystem supplied by the host.
//!
//! It is part of the [Everruns](https://everruns.com) ecosystem and is the
//! default offline integration selected by the `everruns` Framework facade.
//!
//! # Example
//!
//! ```
//! use everruns_contracts::runtime::Capability;
//! use everruns_integrations::filesystem::FileSystemCapability;
//!
//! assert_eq!(FileSystemCapability.id(), "session_file_system");
//! ```

mod edit_diagnostics;
mod inline_media;
mod stable_tools;

use stable_tools::{GlobTool, GrepTool, glob_parameters_schema, grep_parameters_schema};
#[cfg(test)]
use stable_tools::{filesystem_tool_schemas_with_presentation, schema_contains_workspace};

use self::error::{FileSystemErrorClass, classify_fs_error};
use self::inline_media::inline_media_type;
use self::session_file::SessionFile;
use self::tool_output_sanitizer::build_binary_read_file_result;
use self::tool_types::{ToolDefinition, ToolHints};
use self::tools::{Tool, ToolExecutionResult};
use self::truncation_info::{TruncationInfo, TruncationReason};
use async_trait::async_trait;
#[cfg(test)]
use everruns_contracts::error::AgentLoopError;
use everruns_contracts::runtime::capabilities::{
    Capability, CapabilityLocalization, CapabilityStatus, SystemPromptContext, ToolDefinitionHook,
};
use everruns_contracts::runtime::session_files::SessionFileSystem;
use everruns_contracts::runtime::tool_context::{ToolContext, ToolContextService};
use everruns_contracts::runtime::*;
#[cfg(test)]
use everruns_contracts::typed_id;
use everruns_contracts::{ToolResultImage, error, tool_types};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use similar::TextDiff;
use std::result::Result;
use std::sync::Arc;

/// Workspace prefix used in file paths
const WORKSPACE_PREFIX: &str = "/workspace";
// Owned by contracts so collection can hand these names to a managed sandbox.
use everruns_contracts::runtime::capabilities::SESSION_FILE_TOOL_NAMES as SESSION_FILE_SYSTEM_TOOL_NAMES;
const MAX_EDIT_DIFF_CHARS: usize = 16_000;
const LIST_DIRECTORY_DEFAULT_LIMIT: usize = 200;
const LIST_DIRECTORY_MAX_LIMIT: usize = 1_000;
const GREP_FILES_DEFAULT_LIMIT: usize = 200;
const GREP_FILES_MAX_LIMIT: usize = 1_000;
use self::tool_output_sanitizer::{
    READ_FILE_BATCH_MAX_OUTPUT_BYTES, READ_FILE_BATCH_MAX_PATH_BYTES, READ_FILE_BATCH_MAX_PATHS,
};

fn escape_xml_text(content: &str) -> String {
    content
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Model-visible path identity derived from the active primary `SessionFileSystem`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FilePathPresentation {
    root: String,
}

impl FilePathPresentation {
    fn vfs() -> Self {
        Self {
            root: WORKSPACE_PREFIX.to_string(),
        }
    }

    fn from_context(ctx: &SystemPromptContext) -> Self {
        Self::from_file_store(
            ctx.file_store
                .as_ref()
                .map(|store| store.as_ref() as &dyn SessionFileSystem),
        )
    }

    fn from_file_store(store: Option<&dyn SessionFileSystem>) -> Self {
        let root = store
            .map(SessionFileSystem::display_root)
            .unwrap_or_else(|| WORKSPACE_PREFIX.to_string());
        Self { root }
    }

    fn uses_vfs_namespace(&self) -> bool {
        self.root == WORKSPACE_PREFIX
    }

    fn root_guidance(&self) -> String {
        if self.uses_vfs_namespace() {
            format!(
                "Workspace root: `{WORKSPACE_PREFIX}`. Mounts like `/memory/user` stay absolute. "
            )
        } else {
            let escaped_root = escape_xml_text(&self.root);
            format!(
                "Workspace root: `{escaped_root}`. Paths may be relative to this root or absolute under it. "
            )
        }
    }

    fn system_prompt_preview(&self) -> String {
        self.root_guidance().trim_end().to_owned()
    }

    fn path_param_description(&self, example: &str) -> String {
        if self.uses_vfs_namespace() {
            format!(
                "Workspace-relative path (e.g., '{example}'). A leading '/' or '{WORKSPACE_PREFIX}/' prefix is also accepted."
            )
        } else {
            format!(
                "Path relative to `{}` (e.g., '{example}') or an absolute path under `{}`.",
                self.root, self.root
            )
        }
    }

    fn generic_path_param_description(&self) -> String {
        if self.uses_vfs_namespace() {
            "Path to the file or directory. A leading '/' or '/workspace/' prefix is also accepted."
                .to_string()
        } else {
            format!(
                "Path relative to `{}` or an absolute path under `{}`.",
                self.root, self.root
            )
        }
    }

    fn list_directory_path_description(&self) -> String {
        if self.uses_vfs_namespace() {
            format!(
                "Workspace-relative directory path to list (e.g., 'src'). Defaults to the workspace root; a leading '/' or '{WORKSPACE_PREFIX}/' prefix is also accepted."
            )
        } else {
            format!(
                "Directory path relative to `{}` (e.g., 'src'). Defaults to `{}` when omitted.",
                self.root, self.root
            )
        }
    }

    fn parameters_schema_for_tool(&self, tool_name: &str) -> Option<Value> {
        match tool_name {
            "read_file" => Some(read_file_parameters_schema(self)),
            "read_many_files" => Some(read_many_files_parameters_schema(self)),
            "write_file" => Some(write_file_parameters_schema(self)),
            "edit_file" => Some(edit_file_parameters_schema(self)),
            "glob" => Some(glob_parameters_schema(self)),
            "grep" => Some(grep_parameters_schema(self)),
            "list_directory" => Some(list_directory_parameters_schema(self)),
            "grep_files" => Some(grep_files_parameters_schema()),
            "delete_file" => Some(delete_file_parameters_schema(self)),
            "stat_file" => Some(stat_file_parameters_schema(self)),
            _ => None,
        }
    }
}

struct FilePathPresentationHook {
    presentation: FilePathPresentation,
}

impl ToolDefinitionHook for FilePathPresentationHook {
    fn transform(&self, tools: Vec<ToolDefinition>) -> Vec<ToolDefinition> {
        tools
            .into_iter()
            .map(|tool| {
                if !SESSION_FILE_SYSTEM_TOOL_NAMES.contains(&tool.name()) {
                    return tool;
                }
                let Some(schema) = self.presentation.parameters_schema_for_tool(tool.name()) else {
                    return tool;
                };
                match tool {
                    ToolDefinition::Builtin(mut builtin) => {
                        builtin.parameters = schema.clone();
                        if let Some(full) = builtin.full_parameters.as_mut() {
                            *full = schema;
                        }
                        ToolDefinition::Builtin(builtin)
                    }
                    ToolDefinition::ClientSide(mut client) => {
                        client.parameters = schema.clone();
                        if let Some(full) = client.full_parameters.as_mut() {
                            *full = schema;
                        }
                        ToolDefinition::ClientSide(client)
                    }
                }
            })
            .collect()
    }
}

fn read_file_parameters_schema(presentation: &FilePathPresentation) -> Value {
    let path_description = presentation.path_param_description("docs/readme.txt");
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": path_description
            },
            "offset": {
                "type": "integer",
                "description": "Starting line number (0-indexed). Default: 0",
                "default": 0,
                "minimum": 0
            },
            "limit": {
                "type": "integer",
                "description": "Max lines to return. Default varies by file type: 2000 (source/text), 500 (logs, tail-biased), 100 (CSV/TSV with header). Explicit value always wins.",
                "default": 2000,
                "minimum": 1
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })
}

fn read_many_files_parameters_schema(presentation: &FilePathPresentation) -> Value {
    let path_description = presentation.path_param_description("docs/readme.txt");
    json!({
        "type": "object",
        "properties": {
            "paths": {
                "type": "array",
                "description": "Ordered paths for 2-10 independent files known before this call. Results use the same order. Never include a path discovered from another file in this batch.",
                "items": {
                    "type": "string",
                    "description": path_description,
                    "maxLength": READ_FILE_BATCH_MAX_PATH_BYTES
                },
                "minItems": 2,
                "maxItems": READ_FILE_BATCH_MAX_PATHS
            },
            "offset": {
                "type": "integer",
                "description": "Starting line number applied to every file (0-indexed). Default: 0",
                "default": 0,
                "minimum": 0
            },
            "limit": {
                "type": "integer",
                "description": "Max lines per file. Default varies by file type: 2000 (source/text), 500 (logs, tail-biased), 100 (CSV/TSV with header). Explicit value always wins.",
                "default": 2000,
                "minimum": 1
            }
        },
        "required": ["paths"],
        "additionalProperties": false
    })
}

fn write_file_parameters_schema(presentation: &FilePathPresentation) -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": presentation.path_param_description("docs/notes.txt")
            },
            "content": {
                "type": "string",
                "description": "Content to write to the file"
            },
            "encoding": {
                "type": "string",
                "enum": ["text", "base64"],
                "default": "text",
                "description": "Content encoding: 'text' for plain text, 'base64' for binary data"
            },
            "expected_hash": {
                "type": "string",
                "description": "Required to replace a file that already has content: its current content hash from read_file or write_file (format: 'sha256:...'). Omit it for a new file."
            }
        },
        "required": ["path", "content"],
        "additionalProperties": false
    })
}

fn edit_file_parameters_schema(presentation: &FilePathPresentation) -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": presentation.path_param_description("src/main.rs")
            },
            "expected_hash": {
                "type": "string",
                "description": "Current content hash from read_file or write_file (format: 'sha256:...')"
            },
            "edits": {
                "type": "array",
                "description": "One or more replacements to apply, each matched against the original file content. Use a single-element array for one replacement.",
                "items": {
                    "type": "object",
                    "properties": {
                        "old_text": {
                            "type": "string",
                            "description": "Exact text to replace"
                        },
                        "new_text": {
                            "type": "string",
                            "description": "Replacement text"
                        }
                    },
                    "required": ["old_text", "new_text"],
                    "additionalProperties": false
                },
                "minItems": 1
            }
        },
        "required": ["path", "expected_hash", "edits"],
        "additionalProperties": false
    })
}

fn list_directory_parameters_schema(presentation: &FilePathPresentation) -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "default": presentation.root,
                "description": presentation.list_directory_path_description()
            },
            "offset": {
                "type": "integer",
                "description": "Starting item offset for large directories. Default: 0",
                "default": 0,
                "minimum": 0
            },
            "limit": {
                "type": "integer",
                "description": "Max directory entries to return. Default: 200, maximum: 1000",
                "default": LIST_DIRECTORY_DEFAULT_LIMIT,
                "minimum": 1,
                "maximum": LIST_DIRECTORY_MAX_LIMIT
            }
        },
        "additionalProperties": false
    })
}

fn grep_files_parameters_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "pattern": {
                "type": "string",
                "description": "Regex pattern to search for"
            },
            "path_pattern": {
                "type": "string",
                "description": "Optional glob filtering canonical paths (e.g., '*.txt', 'docs/*', 'src/**/*.rs'). Basename-only globs match at any depth; non-glob values use legacy substring matching"
            },
            "before_context": {
                "type": "integer",
                "description": "Number of lines before each match. Default: 0, maximum: 20. Overlapping ranges are merged",
                "default": 0,
                "minimum": 0,
                "maximum": self::GREP_MAX_CONTEXT_LINES
            },
            "after_context": {
                "type": "integer",
                "description": "Number of lines after each match. Default: 0, maximum: 20. Overlapping ranges are merged",
                "default": 0,
                "minimum": 0,
                "maximum": self::GREP_MAX_CONTEXT_LINES
            },
            "offset": {
                "type": "integer",
                "description": "Starting match offset. Default: 0",
                "default": 0,
                "minimum": 0
            },
            "limit": {
                "type": "integer",
                "description": "Max matches to return. Default: 200, maximum: 1000",
                "default": GREP_FILES_DEFAULT_LIMIT,
                "minimum": 1,
                "maximum": GREP_FILES_MAX_LIMIT
            }
        },
        "required": ["pattern"],
        "additionalProperties": false
    })
}

fn delete_file_parameters_schema(presentation: &FilePathPresentation) -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": presentation.generic_path_param_description()
            },
            "recursive": {
                "type": "boolean",
                "default": false,
                "description": "If true, delete directories and all contents recursively"
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })
}

fn stat_file_parameters_schema(presentation: &FilePathPresentation) -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": presentation.generic_path_param_description()
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })
}

// ============================================================================
// Content-type detection (EVE-249)
// ============================================================================

/// Content type categories for read_file default behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContentType {
    /// Source code, markdown, config — standard 2000-line default
    Text,
    /// Log files — tail-biased (last 500 lines)
    Log,
    /// CSV/TSV data — 100-line default with header prepend
    Csv,
    /// Known binary formats — metadata only (no inline content)
    Binary,
    /// Minified files — first 500 chars only
    Minified,
}

/// Read mode for content-type-aware defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadMode {
    /// Read from the beginning (standard)
    FromOffset,
    /// Read from the end (tail-biased for logs)
    FromEnd,
    /// Return metadata only, no content
    MetadataOnly,
}

/// Detect content type from file extension.
fn content_type_from_extension(path: &str) -> ContentType {
    let lower = path.to_lowercase();

    // Check minified first (.min.js, .min.css) before generic .js/.css
    if lower.ends_with(".min.js") || lower.ends_with(".min.css") {
        return ContentType::Minified;
    }

    // Log files
    if lower.ends_with(".log") || lower.ends_with(".out") {
        return ContentType::Log;
    }

    // CSV/TSV data files
    if lower.ends_with(".csv") || lower.ends_with(".tsv") {
        return ContentType::Csv;
    }

    // Binary formats (images and PDFs handled separately via inline_media_type)
    const BINARY_EXTENSIONS: &[&str] = &[
        ".wasm", ".zip", ".tar", ".gz", ".bz2", ".xz", ".zst", ".7z", ".rar", ".exe", ".dll",
        ".so", ".dylib", ".bin", ".dat", ".o", ".a", ".pyc", ".class", ".woff", ".woff2", ".ttf",
        ".otf", ".eot", ".ico", ".bmp", ".tiff", ".tif", ".psd", ".mp3", ".mp4", ".avi", ".mov",
        ".flv", ".wmv", ".pdf",
    ];
    if BINARY_EXTENSIONS.iter().any(|ext| lower.ends_with(ext)) {
        return ContentType::Binary;
    }

    ContentType::Text
}

/// Resolve effective limit and read mode based on content type.
/// Returns (limit, read_mode). Explicit user values always win.
fn effective_read_defaults(
    path: &str,
    explicit_offset: bool,
    explicit_limit: bool,
) -> (usize, ReadMode) {
    if explicit_limit && explicit_offset {
        // User provided both — don't override anything
        return (0, ReadMode::FromOffset); // limit is already set by caller
    }
    match content_type_from_extension(path) {
        ContentType::Log if !explicit_offset => (500, ReadMode::FromEnd),
        ContentType::Log => (500, ReadMode::FromOffset),
        ContentType::Csv => (100, ReadMode::FromOffset),
        ContentType::Binary => (0, ReadMode::MetadataOnly),
        ContentType::Minified => (20, ReadMode::FromOffset), // ~20 lines, capped by byte limit
        ContentType::Text => (
            self::tool_output_sanitizer::READ_FILE_DEFAULT_LIMIT,
            ReadMode::FromOffset,
        ),
    }
}

fn fs_display_path(file_store: &dyn SessionFileSystem, path: &str) -> String {
    file_store.display_path(path)
}

fn fs_input_display_path(file_store: &dyn SessionFileSystem, path: &str) -> String {
    if file_store.is_mount_resolver() {
        file_store.resolve_path(path)
    } else {
        file_store.display_path(&file_store.resolve_path(path))
    }
}

fn file_content_hash(content: &str, encoding: &str) -> self::error::Result<String> {
    let bytes = SessionFile::decode_content(content, encoding)
        .map_err(|error| anyhow::anyhow!("failed to decode file content for hashing: {error}"))?;
    Ok(format!("sha256:{}", hex::encode(Sha256::digest(bytes))))
}

fn session_file_content_hash(file: &SessionFile) -> self::error::Result<String> {
    file_content_hash(file.content.as_deref().unwrap_or_default(), &file.encoding)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineEnding {
    Lf,
    Cr,
    Crlf,
}

fn strip_utf8_bom(content: &str) -> (bool, &str) {
    if let Some(stripped) = content.strip_prefix('\u{feff}') {
        (true, stripped)
    } else {
        (false, content)
    }
}

fn detect_line_ending(content: &str) -> LineEnding {
    if content.contains("\r\n") {
        LineEnding::Crlf
    } else if content.contains('\r') {
        LineEnding::Cr
    } else {
        LineEnding::Lf
    }
}

fn align_to_file_line_endings(content: &str, line_ending: LineEnding) -> String {
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    match line_ending {
        LineEnding::Lf => normalized,
        LineEnding::Cr => normalized.replace('\n', "\r"),
        LineEnding::Crlf => normalized.replace('\n', "\r\n"),
    }
}

fn normalize_line_endings(content: &str) -> String {
    content.replace("\r\n", "\n").replace('\r', "\n")
}

fn truncate_snippet(content: &str, max_chars: usize) -> String {
    let clean = content.replace('\n', "\\n").replace('\r', "\\r");
    if clean.chars().count() <= max_chars {
        clean
    } else {
        let truncated: String = clean.chars().take(max_chars).collect();
        format!("{truncated}...")
    }
}

fn first_changed_line(before: &str, after: &str) -> Option<usize> {
    if before == after {
        return None;
    }

    let before = normalize_line_endings(before);
    let after = normalize_line_endings(after);
    let before_lines: Vec<&str> = before.split('\n').collect();
    let after_lines: Vec<&str> = after.split('\n').collect();

    for index in 0..before_lines.len().max(after_lines.len()) {
        if before_lines.get(index) != after_lines.get(index) {
            return Some(index + 1);
        }
    }

    Some(1)
}

fn render_unified_diff(path: &str, before: &str, after: &str) -> String {
    TextDiff::from_lines(
        normalize_line_endings(before).as_str(),
        normalize_line_endings(after).as_str(),
    )
    .unified_diff()
    .context_radius(2)
    .header(&format!("{path} (before)"), &format!("{path} (after)"))
    .to_string()
}

fn truncate_diff(diff: String) -> (String, bool) {
    if diff.chars().count() <= MAX_EDIT_DIFF_CHARS {
        return (diff, false);
    }

    let truncated: String = diff.chars().take(MAX_EDIT_DIFF_CHARS).collect();
    (
        format!("{truncated}\n... diff truncated after {MAX_EDIT_DIFF_CHARS} characters ..."),
        true,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TextEdit {
    old_text: String,
    new_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PlannedEdit {
    start: usize,
    end: usize,
    replacement: String,
}

/// Coerce a legacy top-level `old_text`/`new_text` pair into a single edit.
///
/// The advertised `edit_file` schema is `edits[]`-only (EVE-620), but stored
/// calls and stubborn structured-tool-call models may still emit the scalar
/// fields. Rather than rejecting (the EVE-616 corrective error is now a last
/// resort), we fold them into `edits[]` — the same `prepareArguments` approach
/// pi uses. Empty-string placeholders (which some models emit alongside a real
/// `edits[]`) are treated as absent, not as an error.
fn coerce_top_level_edit(arguments: &Value) -> std::result::Result<Option<TextEdit>, String> {
    let old_text_arg = arguments.get("old_text");
    let new_text_arg = arguments.get("new_text");
    if old_text_arg.is_none() && new_text_arg.is_none() {
        return Ok(None);
    }

    let old_text = old_text_arg
        .and_then(Value::as_str)
        .ok_or_else(|| "Legacy top-level old_text must be a string".to_string())?;
    let new_text = new_text_arg
        .and_then(Value::as_str)
        .ok_or_else(|| "Legacy top-level new_text must be a string".to_string())?;

    // Empty legacy placeholders carry no replacement target.
    if old_text.is_empty() {
        if !new_text.is_empty() {
            return Err("Legacy top-level old_text cannot be empty".to_string());
        }
        return Ok(None);
    }

    Ok(Some(TextEdit {
        old_text: old_text.to_string(),
        new_text: new_text.to_string(),
    }))
}

fn parse_text_edits(arguments: &Value) -> std::result::Result<Vec<TextEdit>, String> {
    let mut edits: Vec<TextEdit> = Vec::new();

    // Backward-compat: fold a legacy top-level old_text/new_text pair into
    // edits[] instead of rejecting (EVE-620).
    if let Some(top_level) = coerce_top_level_edit(arguments)? {
        edits.push(top_level);
    }

    if let Some(array) = arguments.get("edits").and_then(Value::as_array) {
        for (index, edit) in array.iter().enumerate() {
            let old_text = edit
                .get("old_text")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("Edit {} is missing old_text", index + 1))?;
            let new_text = edit
                .get("new_text")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("Edit {} is missing new_text", index + 1))?;
            if old_text.is_empty() {
                return Err(format!("Edit {} has an empty old_text", index + 1));
            }
            let edit = TextEdit {
                old_text: old_text.to_string(),
                new_text: new_text.to_string(),
            };
            // Dedup the coerced top-level edit when a model duplicates it into
            // edits[] (the gpt-5.5 mixed-mode pattern): two identical edits would
            // otherwise match the same span and trip the overlap check.
            if !edits.contains(&edit) {
                edits.push(edit);
            }
        }
    }

    if edits.is_empty() {
        return Err(
            "edit_file requires a non-empty edits[] array; each entry needs old_text and new_text"
                .to_string(),
        );
    }

    Ok(edits)
}

fn plan_text_edits(
    content: &str,
    edits: &[TextEdit],
) -> std::result::Result<Vec<PlannedEdit>, String> {
    let (_, body) = strip_utf8_bom(content);
    let line_ending = detect_line_ending(body);
    let mut planned = Vec::with_capacity(edits.len());

    for (index, edit) in edits.iter().enumerate() {
        let old_text = align_to_file_line_endings(
            edit.old_text
                .strip_prefix('\u{feff}')
                .unwrap_or(&edit.old_text),
            line_ending,
        );
        let new_text = align_to_file_line_endings(
            edit.new_text
                .strip_prefix('\u{feff}')
                .unwrap_or(&edit.new_text),
            line_ending,
        );

        let mut matches = body.match_indices(&old_text);
        let Some((start, _)) = matches.next() else {
            return Err(edit_diagnostics::missing_match(
                body,
                &old_text,
                &new_text,
                line_ending,
                index + 1,
            ));
        };
        if matches.next().is_some() {
            return Err(format!(
                "old_text is ambiguous and matched multiple locations: '{}'",
                truncate_snippet(&old_text, 80)
            ));
        }

        planned.push(PlannedEdit {
            start,
            end: start + old_text.len(),
            replacement: new_text,
        });
    }

    planned.sort_by_key(|edit| edit.start);
    for pair in planned.windows(2) {
        if pair[1].start < pair[0].end {
            return Err("Edits overlap in the target file".to_string());
        }
    }

    Ok(planned)
}

fn apply_text_edits(
    content: &str,
    edits: &[TextEdit],
) -> std::result::Result<(String, usize), String> {
    let (had_bom, body) = strip_utf8_bom(content);
    let planned = plan_text_edits(content, edits)?;

    let mut edited = String::with_capacity(content.len());
    let mut cursor = 0;
    for edit in &planned {
        edited.push_str(&body[cursor..edit.start]);
        edited.push_str(&edit.replacement);
        cursor = edit.end;
    }
    edited.push_str(&body[cursor..]);

    if had_bom {
        edited.insert(0, '\u{feff}');
    }

    Ok((edited, planned.len()))
}

pub const SESSION_FILE_SYSTEM_CAPABILITY_ID: &str = "session_file_system";

/// Activate the session filesystem with its default configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileSystem;

impl everruns_contracts::IntoCapability for FileSystem {
    fn into_capability(self) -> everruns_contracts::CapabilitySpec {
        everruns_contracts::CapabilityRef::new(SESSION_FILE_SYSTEM_CAPABILITY_ID).into()
    }
}

/// Session File System capability - provides file operations for session storage
pub struct FileSystemCapability;

#[async_trait]
impl Capability for FileSystemCapability {
    fn id(&self) -> &str {
        SESSION_FILE_SYSTEM_CAPABILITY_ID
    }

    fn name(&self) -> &str {
        "File System"
    }

    fn description(&self) -> &str {
        r#"Tools to access and manipulate files in the session workspace - read, write, list, grep, and more.

> [!NOTE]
> Each session has its own isolated workspace. Files persist for the session duration.

> [!TIP]
> Use `list_directory` to explore the workspace structure before reading or writing files."#
    }

    fn localizations(&self) -> Vec<CapabilityLocalization> {
        vec![CapabilityLocalization::text(
            "uk",
            "Файлова система",
            r#"Інструменти для доступу до файлів у робочому просторі сесії та роботи з ними — читання, запис, перегляд, пошук grep тощо.

> [!NOTE]
> Кожна сесія має власний ізольований робочий простір. Файли зберігаються протягом усієї сесії.

> [!TIP]
> Використовуйте `list_directory`, щоб дослідити структуру робочого простору перед читанням або записом файлів."#,
        )]
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn icon(&self) -> Option<&str> {
        Some("hard-drive")
    }

    fn category(&self) -> Option<&str> {
        Some("File Operations")
    }

    async fn system_prompt_contribution(
        &self,
        ctx: &SystemPromptContext,
        _config: &serde_json::Value,
    ) -> Option<String> {
        use self::tool_output_sanitizer::READ_ECONOMY_HINT;
        let presentation = FilePathPresentation::from_context(ctx);
        Some(format!(
            "<capability id=\"{}\">\n{}Writes create directories. Read before claims; never speculate about unopened code. Batch known independent paths with `read_many_files`; read discovered paths later.{}\n</capability>",
            self.id(),
            presentation.root_guidance(),
            READ_ECONOMY_HINT
        ))
    }

    fn system_prompt_preview(&self) -> Option<String> {
        Some(FilePathPresentation::vfs().system_prompt_preview())
    }

    fn tool_definition_hooks(
        &self,
        ctx: &SystemPromptContext,
        _config: &serde_json::Value,
    ) -> Vec<Arc<dyn ToolDefinitionHook>> {
        vec![Arc::new(FilePathPresentationHook {
            presentation: FilePathPresentation::from_context(ctx),
        })]
    }

    fn tools(&self) -> Vec<Box<dyn Tool>> {
        vec![
            Box::new(ReadFileTool),
            Box::new(ReadManyFilesTool),
            Box::new(WriteFileTool),
            Box::new(EditFileTool),
            Box::new(GlobTool),
            Box::new(GrepTool),
            Box::new(ListDirectoryTool),
            Box::new(GrepFilesTool),
            Box::new(DeleteFileTool),
            Box::new(StatFileTool),
        ]
    }

    fn features(&self) -> Vec<&'static str> {
        vec!["file_system"]
    }
}

mod browse_tools;
mod read_tools;
mod write_tools;

pub use browse_tools::{GrepFilesTool, ListDirectoryTool, StatFileTool};
pub use read_tools::{ReadFileTool, ReadManyFilesTool};
pub use write_tools::{DeleteFileTool, EditFileTool, WriteFileTool};

#[cfg(test)]
mod tests;
