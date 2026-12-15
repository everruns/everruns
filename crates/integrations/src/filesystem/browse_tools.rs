use super::*;

// ============================================================================
// ListDirectoryTool
// ============================================================================

/// Tool to list directory contents
pub struct ListDirectoryTool;

#[async_trait]
impl Tool for ListDirectoryTool {
    fn narrate(
        &self,
        tool_call: &self::tool_types::ToolCall,
        phase: self::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        ctx: self::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(self::tool_narration::narrate_list_directory(
            &tool_call.arguments,
            phase,
            locale,
            ctx,
        ))
    }

    fn name(&self) -> &str {
        "list_directory"
    }

    fn display_name(&self) -> Option<&str> {
        Some("List Directory")
    }

    fn description(&self) -> &str {
        "List files and directories at a given path. Returns file metadata including size and type."
    }

    fn parameters_schema(&self) -> Value {
        list_directory_parameters_schema(&FilePathPresentation::vfs())
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_readonly(true)
            .with_idempotent(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "list_directory requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let offset = arguments
            .get("offset")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let limit = match arguments.get("limit").and_then(|v| v.as_u64()) {
            Some(0) => return ToolExecutionResult::tool_error("limit must be greater than 0"),
            Some(value) => (value as usize).min(LIST_DIRECTORY_MAX_LIMIT),
            None => LIST_DIRECTORY_DEFAULT_LIMIT,
        };

        let file_store = match &context.file_store {
            Some(store) => store,
            None => {
                return ToolExecutionResult::tool_error(
                    "File system not available in this context",
                );
            }
        };

        let path = arguments
            .get("path")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| "/".to_string());

        // Normalize path to strip /workspace prefix for storage
        // The store (MountFs in production) is the sole resolver: hand it the
        // raw path and it routes `/workspace`, the root mount, and relatives.
        let normalized_path = path.to_string();
        let display_path = fs_input_display_path(file_store.as_ref(), &normalized_path);

        match file_store
            .list_directory(context.session_id, &normalized_path)
            .await
        {
            Ok(files) => {
                let total_count = files.len();
                let entries: Vec<Value> = files
                    .iter()
                    .skip(offset)
                    .take(limit)
                    .map(|f| {
                        json!({
                            "name": f.name,
                            "path": fs_display_path(file_store.as_ref(), &f.path),
                            "is_directory": f.is_directory,
                            "size_bytes": f.size_bytes,
                            "is_readonly": f.is_readonly
                        })
                    })
                    .collect();

                let mut result = json!({
                    "path": display_path,
                    "entries": entries,
                    "count": entries.len(),
                    "total_count": total_count,
                    "offset": offset,
                    "limit": limit
                });
                // Only used for the truncation report; a serialization failure here
                // should not take down the call.
                let bytes_returned = serde_json::to_string(&entries).map_or(0, |json| json.len());
                let next_offset = offset.saturating_add(entries.len());
                let truncation = if next_offset < total_count {
                    TruncationInfo::with_resume(
                        bytes_returned,
                        None,
                        next_offset as u64,
                        format!(
                            "call list_directory with offset={} to resume from item {}",
                            next_offset,
                            next_offset + 1
                        ),
                        TruncationReason::ItemCap,
                    )
                } else {
                    TruncationInfo::not_truncated(bytes_returned)
                };
                truncation.attach(&mut result);
                ToolExecutionResult::success(result)
            }
            Err(e) => match classify_fs_error(&e) {
                // A missing or non-directory listing target is the agent's to
                // fix; everything else is internal. EVE-645: typed seam.
                FileSystemErrorClass::NotFound | FileSystemErrorClass::NotADirectory => {
                    ToolExecutionResult::tool_error(e.to_string())
                }
                _ => ToolExecutionResult::internal_error(e),
            },
        }
    }

    fn requires_context(&self) -> bool {
        true
    }

    fn required_context_services(&self) -> &'static [ToolContextService] {
        &[ToolContextService::SessionFileSystem]
    }
}

// ============================================================================
// GrepFilesTool
// ============================================================================

/// Tool to search files by pattern
pub struct GrepFilesTool;

#[async_trait]
impl Tool for GrepFilesTool {
    fn narrate(
        &self,
        tool_call: &self::tool_types::ToolCall,
        phase: self::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        ctx: self::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        let narration = self::tool_narration::narrate_grep_files;
        Some(narration(&tool_call.arguments, phase, locale, ctx))
    }

    fn name(&self) -> &str {
        "grep_files"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Grep Files")
    }

    fn description(&self) -> &str {
        "Search file contents using a Rust regex. Optionally returns bounded before/after context as merged blocks with numbered lines and explicit match markers. Offset and limit paginate matches, not context lines; output is capped at 64 KiB with resume metadata."
    }

    fn parameters_schema(&self) -> Value {
        grep_files_parameters_schema()
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_readonly(true)
            .with_idempotent(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "grep_files requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let pattern = match arguments.get("pattern").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolExecutionResult::tool_error("Missing required parameter: pattern"),
        };

        let path_pattern = arguments.get("path_pattern").and_then(|v| v.as_str());
        let parse_context = |name: &str| -> Result<usize, String> {
            let Some(value) = arguments.get(name) else {
                return Ok(0);
            };
            let Some(value) = value.as_i64() else {
                return Err(format!("{name} must be a non-negative integer"));
            };
            if value < 0 {
                return Err(format!("{name} must be a non-negative integer"));
            }
            let value = value as usize;
            if value > GREP_MAX_CONTEXT_LINES {
                return Err(format!("{name} must not exceed {}", GREP_MAX_CONTEXT_LINES));
            }
            Ok(value)
        };
        let before_context = match parse_context("before_context") {
            Ok(value) => value,
            Err(error) => return ToolExecutionResult::tool_error(error),
        };
        let after_context = match parse_context("after_context") {
            Ok(value) => value,
            Err(error) => return ToolExecutionResult::tool_error(error),
        };
        let offset = arguments
            .get("offset")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let limit = match arguments.get("limit").and_then(|v| v.as_u64()) {
            Some(0) => return ToolExecutionResult::tool_error("limit must be greater than 0"),
            Some(value) => (value as usize).min(GREP_FILES_MAX_LIMIT),
            None => GREP_FILES_DEFAULT_LIMIT,
        };

        let file_store = match &context.file_store {
            Some(store) => store,
            None => {
                return ToolExecutionResult::tool_error(
                    "File system not available in this context",
                );
            }
        };

        match file_store
            .grep_files_with_options(
                context.session_id,
                pattern,
                &self::GrepOptions {
                    path_pattern: path_pattern.map(ToString::to_string),
                    before_context,
                    after_context,
                    offset,
                    limit,
                    max_bytes: self::GREP_MAX_RETURN_BYTES,
                },
            )
            .await
        {
            Ok(search) => {
                let results: Vec<Value> = search
                    .matches
                    .iter()
                    .map(|m| {
                        json!({
                            "path": fs_display_path(file_store.as_ref(), &m.path),
                            "line_number": m.line_number,
                            "line": m.line
                        })
                    })
                    .collect();
                let blocks: Vec<Value> = search
                    .blocks
                    .iter()
                    .map(|block| {
                        json!({
                            "path": fs_display_path(file_store.as_ref(), &block.path),
                            "start_line": block.start_line,
                            "end_line": block.end_line,
                            "match_line_numbers": block.match_line_numbers,
                            "lines": block.lines
                        })
                    })
                    .collect();

                let mut result = json!({
                    "pattern": pattern,
                    "match_count": search.returned_matches,
                    "total_matches": search.total_matches,
                    "offset": offset,
                    "limit": limit
                });
                if before_context == 0 && after_context == 0 {
                    result["matches"] = Value::Array(results);
                } else {
                    result["blocks"] = Value::Array(blocks);
                }
                let truncation = if let Some(next_offset) = search.next_offset {
                    TruncationInfo::with_resume(
                        search.bytes_returned,
                        Some(search.bytes_total),
                        next_offset as u64,
                        format!(
                            "call grep_files with offset={} to resume from match {}",
                            next_offset,
                            next_offset + 1
                        ),
                        if search.byte_truncated {
                            TruncationReason::SizeCap
                        } else {
                            TruncationReason::LineCap
                        },
                    )
                } else if search.byte_truncated {
                    TruncationInfo::without_resume(
                        search.bytes_returned,
                        Some(search.bytes_total),
                        TruncationReason::SizeCap,
                    )
                } else {
                    TruncationInfo::not_truncated(search.bytes_returned)
                };
                truncation.attach(&mut result);
                ToolExecutionResult::success(result)
            }
            Err(error::AgentLoopError::Refused(message)) => {
                ToolExecutionResult::tool_error(message)
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("regex") || msg.contains("pattern") {
                    ToolExecutionResult::tool_error(format!("Invalid regex pattern: {}", msg))
                } else {
                    ToolExecutionResult::internal_error(e)
                }
            }
        }
    }

    fn requires_context(&self) -> bool {
        true
    }

    fn required_context_services(&self) -> &'static [ToolContextService] {
        &[ToolContextService::SessionFileSystem]
    }
}

// ============================================================================
// StatFileTool
// ============================================================================

/// Tool to get file metadata
pub struct StatFileTool;

#[async_trait]
impl Tool for StatFileTool {
    fn narrate(
        &self,
        tool_call: &self::tool_types::ToolCall,
        phase: self::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: self::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(self::tool_narration::narrate_stat_file(
            &tool_call.arguments,
            phase,
            locale,
        ))
    }

    fn name(&self) -> &str {
        "stat_file"
    }

    fn display_name(&self) -> Option<&str> {
        Some("File Info")
    }

    fn description(&self) -> &str {
        "Get metadata about a file or directory (exists, size, type, dates)."
    }

    fn parameters_schema(&self) -> Value {
        stat_file_parameters_schema(&FilePathPresentation::vfs())
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_readonly(true)
            .with_idempotent(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "stat_file requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let path = match arguments.get("path").and_then(|v| v.as_str()) {
            Some(p) => p,
            None => return ToolExecutionResult::tool_error("Missing required parameter: path"),
        };

        let file_store = match &context.file_store {
            Some(store) => store,
            None => {
                return ToolExecutionResult::tool_error(
                    "File system not available in this context",
                );
            }
        };

        // Normalize path to strip /workspace prefix for storage
        // The store (MountFs in production) is the sole resolver: hand it the
        // raw path and it routes `/workspace`, the root mount, and relatives.
        let normalized_path = path.to_string();
        let display_path = fs_input_display_path(file_store.as_ref(), &normalized_path);

        match file_store
            .stat_file(context.session_id, &normalized_path)
            .await
        {
            Ok(Some(stat)) => ToolExecutionResult::success(json!({
                "path": fs_display_path(file_store.as_ref(), &stat.path),
                "name": stat.name,
                "exists": true,
                "is_directory": stat.is_directory,
                "is_readonly": stat.is_readonly,
                "size_bytes": stat.size_bytes,
                "created_at": stat.created_at.to_rfc3339(),
                "updated_at": stat.updated_at.to_rfc3339()
            })),
            Ok(None) => ToolExecutionResult::success(json!({
                "path": display_path,
                "exists": false
            })),
            Err(e) => ToolExecutionResult::internal_error(e),
        }
    }

    fn requires_context(&self) -> bool {
        true
    }

    fn required_context_services(&self) -> &'static [ToolContextService] {
        &[ToolContextService::SessionFileSystem]
    }
}
