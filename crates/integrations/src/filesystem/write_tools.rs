use super::*;

// ============================================================================
// WriteFileTool
// ============================================================================

/// Tool to write/create a file
pub struct WriteFileTool;

#[async_trait]
impl Tool for WriteFileTool {
    fn narrate(
        &self,
        tool_call: &self::tool_types::ToolCall,
        phase: self::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: self::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(self::tool_narration::narrate_write_file(
            &tool_call.arguments,
            phase,
            locale,
        ))
    }

    fn name(&self) -> &str {
        "write_file"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Write File")
    }

    fn description(&self) -> &str {
        "Create a file in the session workspace, or replace one you have read. Parent directories are created automatically. Replacing a file that has content requires expected_hash, the content_hash from your last read_file or write_file of it; use edit_file for a partial change. This is NOT for writing files in cloud sandboxes — use sandbox-specific write tools (e.g. daytona_write_file) instead."
    }

    fn parameters_schema(&self) -> Value {
        write_file_parameters_schema(&FilePathPresentation::vfs())
    }

    fn hints(&self) -> ToolHints {
        // Serialized against other workspace writes and bash; the structured hot path stays direct.
        ToolHints::default()
            .with_stays_direct(true)
            .with_idempotent(true)
            .with_concurrency_class("session_workspace")
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "write_file requires context. This tool must be executed with session context.",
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

        let content = match arguments.get("content").and_then(|v| v.as_str()) {
            Some(c) => c,
            None => return ToolExecutionResult::tool_error("Missing required parameter: content"),
        };

        let encoding = arguments
            .get("encoding")
            .and_then(|v| v.as_str())
            .unwrap_or("text");
        let expected_hash = arguments.get("expected_hash").and_then(|v| v.as_str());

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

        let existing = match file_store
            .read_file(context.session_id, &normalized_path)
            .await
        {
            Ok(existing) => existing,
            Err(e) => return write_failure_result(e),
        };
        let replaced = match check_replacement(
            existing.as_ref(),
            content,
            encoding,
            expected_hash,
            &display_path,
        ) {
            Ok(replaced) => replaced,
            Err(refusal) => return refusal,
        };

        let written = match replaced {
            // Compare-and-set against the content just checked, so a write
            // that lands in between is not lost.
            Some(current) => {
                match file_store
                    .write_file_if_content_matches(
                        context.session_id,
                        &normalized_path,
                        current.content.as_deref().unwrap_or_default(),
                        &current.encoding,
                        content,
                        encoding,
                    )
                    .await
                {
                    Ok(Some(file)) => Ok(file),
                    Ok(None) => {
                        return ToolExecutionResult::tool_error(format!(
                            "File '{display_path}' changed while it was being replaced. Nothing was written. Read it again and retry with the new content_hash as expected_hash."
                        ));
                    }
                    Err(e) => Err(e),
                }
            }
            None => {
                file_store
                    .write_file(context.session_id, &normalized_path, content, encoding)
                    .await
            }
        };

        match written {
            Ok(file) => {
                let content_hash = match session_file_content_hash(&file) {
                    Ok(hash) => hash,
                    Err(e) => return ToolExecutionResult::internal_error(e),
                };
                ToolExecutionResult::success(json!({
                    "path": display_path,
                    "size_bytes": file.size_bytes,
                    "created": existing.is_none(),
                    "content_hash": content_hash
                }))
            }
            Err(e) => write_failure_result(e),
        }
    }

    fn requires_context(&self) -> bool {
        true
    }

    fn required_context_services(&self) -> &'static [ToolContextService] {
        &[ToolContextService::SessionFileSystem]
    }
}

/// Decide whether `write_file` may put `content` at a path holding `existing`.
///
/// Decision: a full write replaces everything, so losing content the agent
/// never saw is the default outcome of a wrong guess about a path. Replacing a
/// file with content therefore takes the hash `edit_file` already uses, which
/// proves the agent saw it and that nobody changed it since. New files, empty
/// files and a repeat of the same write (a retried call) need no hash.
///
/// `Ok(Some(file))` is a checked replacement to commit with compare-and-set;
/// `Ok(None)` is a plain write, where the store itself refuses directories and
/// read-only files.
fn check_replacement<'a>(
    existing: Option<&'a SessionFile>,
    content: &str,
    encoding: &str,
    expected_hash: Option<&str>,
    display_path: &str,
) -> std::result::Result<Option<&'a SessionFile>, ToolExecutionResult> {
    let Some(current) = existing else {
        return match expected_hash {
            Some(_) => Err(ToolExecutionResult::tool_error(format!(
                "File '{display_path}' no longer exists. Nothing was written. Omit expected_hash to create it."
            ))),
            None => Ok(None),
        };
    };
    if current.is_directory || current.is_readonly {
        return Ok(None);
    }
    let current_hash =
        session_file_content_hash(current).map_err(ToolExecutionResult::internal_error)?;
    // Content that does not decode is the store's to refuse, not a match.
    let same_content = file_content_hash(content, encoding).is_ok_and(|hash| hash == current_hash);
    if same_content {
        return Ok(None);
    }
    match expected_hash {
        Some(hash) if hash == current_hash => Ok(Some(current)),
        Some(hash) => Err(ToolExecutionResult::tool_error(format!(
            "File '{display_path}' changed since you last read it (expected {hash}, found {current_hash}). Nothing was written. Read it again before replacing it."
        ))),
        None if current.content.as_deref().unwrap_or_default().is_empty() => Ok(Some(current)),
        None => Err(ToolExecutionResult::tool_error(format!(
            "File '{display_path}' already exists ({} bytes). Nothing was written. To replace it, pass expected_hash with the content_hash from read_file or your last write_file; use edit_file for a partial change, or another path to keep both.",
            current.size_bytes
        ))),
    }
}

/// Map a write/edit failure to a tool error (agent-correctable) or an internal
/// error. Read-only targets and directory-vs-file mismatches are the agent's to
/// fix; everything else is internal. EVE-645: routed through the typed
/// [`classify_fs_error`] seam instead of inline `msg.contains(...)`.
fn write_failure_result<E>(e: E) -> ToolExecutionResult
where
    E: std::error::Error + Send + Sync + 'static,
{
    match classify_fs_error(&e) {
        FileSystemErrorClass::ReadOnly | FileSystemErrorClass::IsADirectory => {
            ToolExecutionResult::tool_error(e.to_string())
        }
        _ => ToolExecutionResult::internal_error(e),
    }
}

// ============================================================================
// EditFileTool
// ============================================================================

/// Tool to apply exact text replacements to an existing text file
pub struct EditFileTool;

#[async_trait]
impl Tool for EditFileTool {
    fn narrate(
        &self,
        tool_call: &self::tool_types::ToolCall,
        phase: self::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: self::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(self::tool_narration::narrate_edit_file(
            &tool_call.arguments,
            phase,
            locale,
        ))
    }

    fn name(&self) -> &str {
        "edit_file"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Edit File")
    }

    fn description(&self) -> &str {
        "Apply one or more exact text replacements to an existing text file. Requires the current content hash from read_file or write_file. Provide every replacement as an entry in edits[] (use a single-element array for one replacement)."
    }

    fn parameters_schema(&self) -> Value {
        edit_file_parameters_schema(&FilePathPresentation::vfs())
    }

    fn hints(&self) -> ToolHints {
        // Serialized against other workspace writes and bash; the structured hot path stays direct.
        ToolHints::default()
            .with_stays_direct(true)
            .with_concurrency_class("session_workspace")
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "edit_file requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let path = match arguments.get("path").and_then(|v| v.as_str()) {
            Some(path) => path,
            None => return ToolExecutionResult::tool_error("Missing required parameter: path"),
        };
        let expected_hash = match arguments.get("expected_hash").and_then(|v| v.as_str()) {
            Some(hash) => hash,
            None => {
                return ToolExecutionResult::tool_error(
                    "Missing required parameter: expected_hash",
                );
            }
        };
        let edits = match parse_text_edits(&arguments) {
            Ok(edits) => edits,
            Err(error) => return ToolExecutionResult::tool_error(error),
        };

        let file_store = match &context.file_store {
            Some(store) => store,
            None => {
                return ToolExecutionResult::tool_error(
                    "File system not available in this context",
                );
            }
        };

        // The store (MountFs in production) is the sole resolver: hand it the
        // raw path and it routes `/workspace`, the root mount, and relatives.
        let normalized_path = path.to_string();
        let display_path = fs_input_display_path(file_store.as_ref(), &normalized_path);

        let existing = match file_store
            .read_file(context.session_id, &normalized_path)
            .await
        {
            Ok(Some(file)) => file,
            Ok(None) => {
                return ToolExecutionResult::tool_error(format!(
                    "File not found: {}",
                    display_path
                ));
            }
            Err(e) => return ToolExecutionResult::internal_error(e),
        };

        if existing.is_directory {
            return ToolExecutionResult::tool_error(format!(
                "Path '{}' is a directory, not a file. Use list_directory instead.",
                display_path
            ));
        }

        if existing.encoding != "text" {
            return ToolExecutionResult::tool_error(format!(
                "File '{}' is not a text file. edit_file only supports text files; use write_file for binary/base64 content.",
                display_path
            ));
        }

        let current_hash = match session_file_content_hash(&existing) {
            Ok(hash) => hash,
            Err(e) => return ToolExecutionResult::internal_error(e),
        };
        let rebased = expected_hash != current_hash;

        let current_content = existing.content.unwrap_or_default();
        // Plan every exact, unique hunk against one current snapshot, then commit the whole result
        // with compare-and-swap. This safely rebases across an unrelated stale change while
        // missing, ambiguous, overlapping, or racing hunks leave the file untouched. Fuzzy
        // matching was rejected because it can silently select the wrong occurrence; the returned
        // content hash invalidates caller-side workspace and validation caches after success.
        let (updated_content, applied_edits) = match apply_text_edits(&current_content, &edits) {
            Ok(result) => result,
            Err(error) if rebased => {
                return ToolExecutionResult::tool_error(format!(
                    "File '{}' changed since the last read (expected {}, found {}) and the edits conflict with its current content: {}",
                    display_path, expected_hash, current_hash, error
                ));
            }
            Err(error) => return ToolExecutionResult::tool_error(error),
        };

        let first_changed_line = first_changed_line(&current_content, &updated_content);
        let (diff, diff_truncated) = truncate_diff(render_unified_diff(
            &display_path,
            &current_content,
            &updated_content,
        ));

        match file_store
            .write_file_if_content_matches(
                context.session_id,
                &normalized_path,
                &current_content,
                "text",
                &updated_content,
                "text",
            )
            .await
        {
            Ok(updated_file) => {
                let Some(updated_file) = updated_file else {
                    let latest = match file_store
                        .read_file(context.session_id, &normalized_path)
                        .await
                    {
                        Ok(file) => file,
                        Err(e) => return ToolExecutionResult::internal_error(e),
                    };

                    return match latest {
                        Some(file) if file.is_directory => {
                            ToolExecutionResult::tool_error(format!(
                                "Path '{}' is a directory, not a file. Use list_directory instead.",
                                display_path
                            ))
                        }
                        Some(file) if file.is_readonly => ToolExecutionResult::tool_error(format!(
                            "Cannot modify readonly file: {}",
                            display_path
                        )),
                        Some(file) if file.encoding != "text" => {
                            ToolExecutionResult::tool_error(format!(
                                "File '{}' is not a text file. edit_file only supports text files; use write_file for binary/base64 content.",
                                display_path
                            ))
                        }
                        Some(file) => {
                            let latest_hash = match session_file_content_hash(&file) {
                                Ok(hash) => hash,
                                Err(e) => return ToolExecutionResult::internal_error(e),
                            };
                            ToolExecutionResult::tool_error(format!(
                                "File '{}' changed since the last read. Expected {}, found {}. Read the file again before editing.",
                                display_path, expected_hash, latest_hash
                            ))
                        }
                        None => ToolExecutionResult::tool_error(format!(
                            "File not found: {}",
                            display_path
                        )),
                    };
                };

                let new_hash = match session_file_content_hash(&updated_file) {
                    Ok(hash) => hash,
                    Err(e) => return ToolExecutionResult::internal_error(e),
                };
                ToolExecutionResult::success(json!({
                    "path": display_path,
                    "size_bytes": updated_file.size_bytes,
                    "content_hash": new_hash,
                    "previous_content_hash": current_hash,
                    "applied_edits": applied_edits,
                    "rebased": rebased,
                    "first_changed_line": first_changed_line,
                    "diff": diff,
                    "diff_truncated": diff_truncated
                }))
            }
            Err(e) => write_failure_result(e),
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
// DeleteFileTool
// ============================================================================

/// Tool to delete a file or directory
pub struct DeleteFileTool;

#[async_trait]
impl Tool for DeleteFileTool {
    fn narrate(
        &self,
        tool_call: &self::tool_types::ToolCall,
        phase: self::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: self::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(self::tool_narration::narrate_delete_file(
            &tool_call.arguments,
            phase,
            locale,
        ))
    }

    fn name(&self) -> &str {
        "delete_file"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Delete File")
    }

    fn description(&self) -> &str {
        "Delete a file or directory. Use recursive=true to delete non-empty directories."
    }

    fn parameters_schema(&self) -> Value {
        delete_file_parameters_schema(&FilePathPresentation::vfs())
    }

    fn hints(&self) -> ToolHints {
        // Mutates the shared session workspace: serialize against other
        // workspace writes (and bash) within a batch to avoid races.
        ToolHints::default()
            .with_destructive(true)
            .with_idempotent(true)
            .with_concurrency_class("session_workspace")
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "delete_file requires context. This tool must be executed with session context.",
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

        let recursive = arguments
            .get("recursive")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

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
            .delete_file(context.session_id, &normalized_path, recursive)
            .await
        {
            Ok(deleted) => {
                if deleted {
                    ToolExecutionResult::success(json!({
                        "path": display_path,
                        "deleted": true
                    }))
                } else {
                    ToolExecutionResult::tool_error(format!("File not found: {}", display_path))
                }
            }
            Err(e) => match classify_fs_error(&e) {
                // A non-empty directory deleted without `recursive` is the agent's to fix;
                // everything else is internal. EVE-645: typed seam. (The legacy `recursive`
                // substring maps to NotEmpty so a "without recursive flag" / "recursive delete
                // failed" message keeps surfacing as a tool error.)
                FileSystemErrorClass::NotEmpty => ToolExecutionResult::tool_error(e.to_string()),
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
