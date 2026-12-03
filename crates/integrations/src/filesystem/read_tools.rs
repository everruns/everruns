use super::*;

// ============================================================================
// ReadFileTool
// ============================================================================

/// Tool to read file content
pub struct ReadFileTool;

#[async_trait]
impl Tool for ReadFileTool {
    fn narrate(
        &self,
        tool_call: &self::tool_types::ToolCall,
        phase: self::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: self::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(self::tool_narration::narrate_read_file(
            &tool_call.arguments,
            phase,
            locale,
        ))
    }

    fn name(&self) -> &str {
        "read_file"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Read File")
    }

    fn description(&self) -> &str {
        "Read a file from the session workspace. Returns text content directly. For image files (PNG, JPEG, GIF, WebP), the image is returned as a native image so you can see it visually. This is NOT for reading files in cloud sandboxes — use the sandbox-specific read tool instead."
    }

    fn parameters_schema(&self) -> Value {
        read_file_parameters_schema(&FilePathPresentation::vfs())
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_stays_direct(true)
            .with_readonly(true)
            .with_idempotent(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "read_file requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        use self::tool_output_sanitizer::{
            READ_FILE_DEFAULT_LIMIT, apply_read_file_hard_cap, format_lines,
        };

        let path = match arguments.get("path").and_then(Value::as_str) {
            Some(path) => path,
            None => return ToolExecutionResult::tool_error("Missing required parameter: path"),
        };

        let explicit_offset = arguments.get("offset").and_then(|v| v.as_u64()).is_some();
        let explicit_limit = arguments.get("limit").and_then(|v| v.as_u64()).is_some();

        let mut offset = arguments
            .get("offset")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let mut limit = arguments
            .get("limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(READ_FILE_DEFAULT_LIMIT as u64) as usize;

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
            .read_file(context.session_id, &normalized_path)
            .await
        {
            Ok(Some(file)) => {
                let resolved_path = file.path.as_str();
                let display_path = fs_display_path(file_store.as_ref(), resolved_path);

                if file.is_directory {
                    return ToolExecutionResult::tool_error(format!(
                        "Path '{}' is a directory, not a file. Use list_directory instead.",
                        display_path
                    ));
                }

                // Return supported images and PDFs as native content. Detect the format from
                // bytes rather than the path so extensionless and mislabeled files work safely.
                if file.encoding == "base64"
                    && let Some(ref content) = file.content
                    && let Some(media_type) = inline_media_type(content)
                {
                    let content_hash = match file_content_hash(content, &file.encoding) {
                        Ok(hash) => hash,
                        Err(e) => return ToolExecutionResult::internal_error(e),
                    };
                    return ToolExecutionResult::success_with_images(
                        json!({
                            "path": display_path,
                            "media_type": media_type,
                            "size_bytes": file.size_bytes,
                            "content_hash": content_hash
                        }),
                        vec![ToolResultImage {
                            base64: content.clone(),
                            media_type: media_type.to_string(),
                        }],
                    );
                }

                let content_hash = match session_file_content_hash(&file) {
                    Ok(hash) => hash,
                    Err(e) => return ToolExecutionResult::internal_error(e),
                };

                // Non-image binary files: return metadata only. Base64 payloads
                // are token-expensive and usually not useful to the model.
                if file.encoding == "base64" {
                    let mut result = build_binary_read_file_result(
                        &display_path,
                        file.size_bytes as usize,
                        "base64",
                    );
                    result["content_hash"] = json!(content_hash);
                    return ToolExecutionResult::success(result);
                }

                let raw_content = file.content.as_deref().unwrap_or("");

                // Apply content-type-aware defaults (EVE-249)
                let (ct_limit, read_mode) =
                    effective_read_defaults(resolved_path, explicit_offset, explicit_limit);
                let content_type = content_type_from_extension(resolved_path);

                // Metadata-only for known binary extensions
                if read_mode == ReadMode::MetadataOnly {
                    let mut result = build_binary_read_file_result(
                        &display_path,
                        file.size_bytes as usize,
                        "binary",
                    );
                    result["content_hash"] = json!(content_hash);
                    return ToolExecutionResult::success(result);
                }

                // Apply content-type defaults when user didn't specify
                if !explicit_limit {
                    limit = ct_limit;
                }

                // Tail-biased reading for log files
                if read_mode == ReadMode::FromEnd && !explicit_offset {
                    let total = raw_content.lines().count();
                    offset = total.saturating_sub(limit);
                }

                let (formatted, total_lines, truncated) = format_lines(raw_content, offset, limit);

                // CSV: prepend header row when reading from an offset past line 0
                let formatted = if content_type == ContentType::Csv && offset > 0 {
                    if let Some(header) = raw_content.lines().next() {
                        format!("1|{header}\n{formatted}")
                    } else {
                        formatted
                    }
                } else {
                    formatted
                };

                let shown_count = total_lines.saturating_sub(offset).min(limit);
                let (start_line, end_line) = if shown_count == 0 {
                    (0, 0)
                } else {
                    (offset + 1, offset + shown_count)
                };

                // Generate structural outline for unread portions (EVE-248)
                let mut formatted = if truncated && start_line > 0 {
                    let outline_items = self::outline::generate_outline(raw_content, resolved_path);
                    if let Some(outline_text) = self::outline::format_outline(
                        &outline_items,
                        start_line,
                        end_line,
                        total_lines,
                    ) {
                        format!("{formatted}{outline_text}")
                    } else {
                        formatted
                    }
                } else {
                    formatted
                };
                // Reapply hard cap after any post-format decorations (e.g. outlines).
                let hard_capped = apply_read_file_hard_cap(&mut formatted);
                let truncated = truncated || hard_capped;

                let mut result = json!({
                    "path": display_path,
                    "content": formatted,
                    "total_lines": total_lines,
                    "lines_shown": {
                        "start": start_line,
                        "end": end_line
                    },
                    "truncated": truncated,
                    "size_bytes": file.size_bytes,
                    "content_hash": content_hash
                });

                // Add content_type and read_mode metadata (EVE-249)
                if content_type != ContentType::Text {
                    let ct_label = match content_type {
                        ContentType::Log => "log",
                        ContentType::Csv => "csv",
                        ContentType::Minified => "minified",
                        _ => "text",
                    };
                    if let Some(obj) = result.as_object_mut() {
                        obj.insert("content_type".to_string(), json!(ct_label));
                        if read_mode == ReadMode::FromEnd {
                            obj.insert("read_mode".to_string(), json!("tail"));
                        }
                    }
                }

                // Unified reading-tool truncation envelope (EVE-339).
                //
                // Distinguishing which cap fired:
                // - When `end_line < total_lines` the line window was clipped
                //   by `limit`, so this is a line cap and line-based resume is
                //   safe.
                // - When `truncated == true` but `end_line == total_lines` the
                //   line window covered every line and the cut must have come
                //   from the byte cap inside `format_lines`. Byte truncation
                //   can cut mid-line, so `next_offset = end_line` is not a
                //   reliable resume point — emit `without_resume` and let the
                //   caller narrow `limit` or shift `offset`.
                let truncation = if truncated {
                    if end_line < total_lines {
                        TruncationInfo::with_resume(
                            formatted.len(),
                            Some(file.size_bytes as usize),
                            end_line as u64,
                            format!(
                                "call read_file with offset={} to resume from line {}",
                                end_line,
                                end_line + 1,
                            ),
                            TruncationReason::LineCap,
                        )
                    } else {
                        TruncationInfo::without_resume(
                            formatted.len(),
                            Some(file.size_bytes as usize),
                            TruncationReason::SizeCap,
                        )
                    }
                } else {
                    TruncationInfo::not_truncated(formatted.len())
                };
                truncation.attach(&mut result);

                ToolExecutionResult::success(result)
            }
            Ok(None) => {
                ToolExecutionResult::tool_error(format!("File not found: {}", display_path))
            }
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

// ============================================================================
// ReadManyFilesTool
// ============================================================================

/// Tool to read a bounded, ordered set of independent files.
pub struct ReadManyFilesTool;

#[async_trait]
impl Tool for ReadManyFilesTool {
    fn narrate(
        &self,
        _tool_call: &self::tool_types::ToolCall,
        phase: self::tool_narration::ToolNarrationPhase,
        locale: Option<&str>,
        _ctx: self::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(self::tool_narration::narrate_read_many_files(phase, locale))
    }

    fn name(&self) -> &str {
        "read_many_files"
    }

    fn display_name(&self) -> Option<&str> {
        Some("Read Many Files")
    }

    fn description(&self) -> &str {
        "Read 2-10 independent files from the session workspace in one ordered call. Batch only paths known before the call. If one file reveals another path, read that path in a later call. Text results retain per-file success or error details. Image entries return metadata and must be read individually with read_file to view. This is NOT for reading files in cloud sandboxes; use the sandbox-specific read tool instead."
    }

    fn parameters_schema(&self) -> Value {
        read_many_files_parameters_schema(&FilePathPresentation::vfs())
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_readonly(true)
            .with_idempotent(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "read_many_files requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let Some(paths) = arguments.get("paths").and_then(Value::as_array) else {
            return ToolExecutionResult::tool_error("Missing required parameter: paths");
        };
        if !(2..=READ_FILE_BATCH_MAX_PATHS).contains(&paths.len()) {
            return ToolExecutionResult::tool_error(format!(
                "Parameter `paths` must contain between 2 and {READ_FILE_BATCH_MAX_PATHS} paths"
            ));
        }

        let mut parsed_paths = Vec::with_capacity(paths.len());
        for (index, path) in paths.iter().enumerate() {
            let Some(path) = path.as_str() else {
                return ToolExecutionResult::tool_error(format!(
                    "Parameter `paths[{index}]` must be a string"
                ));
            };
            if path.is_empty() || path.len() > READ_FILE_BATCH_MAX_PATH_BYTES {
                return ToolExecutionResult::tool_error(format!(
                    "Parameter `paths[{index}]` must contain between 1 and {READ_FILE_BATCH_MAX_PATH_BYTES} bytes"
                ));
            }
            parsed_paths.push(path.to_string());
        }

        self.execute_batch_with_context(arguments, &parsed_paths, context)
            .await
    }

    fn requires_context(&self) -> bool {
        true
    }

    fn required_context_services(&self) -> &'static [ToolContextService] {
        &[ToolContextService::SessionFileSystem]
    }
}

impl ReadManyFilesTool {
    async fn execute_batch_with_context(
        &self,
        arguments: Value,
        paths: &[String],
        context: &ToolContext,
    ) -> ToolExecutionResult {
        // Hoisted out of the loop: the caller validated `arguments` as an object,
        // but that invariant is not local to this function, so check it once here
        // rather than panicking on it once per path.
        let Some(base_arguments) = arguments.as_object() else {
            return ToolExecutionResult::tool_error("Parameter `arguments` must be an object");
        };

        let mut results = Vec::with_capacity(paths.len());
        let mut output_limit_reached = false;

        for (index, path) in paths.iter().enumerate() {
            if output_limit_reached {
                results.push(batch_output_limit_error(index, false));
                continue;
            }

            let mut object = base_arguments.clone();
            object.remove("paths");
            object.insert("path".to_string(), json!(path));
            let single_arguments = Value::Object(object);

            let item = match ReadFileTool
                .execute_with_context(single_arguments, context)
                .await
            {
                ToolExecutionResult::Success(value) => value,
                ToolExecutionResult::SuccessWithImages {
                    mut result,
                    images: _,
                } => {
                    if let Some(object) = result.as_object_mut() {
                        object.insert("image_omitted".to_string(), json!(true));
                        object.insert(
                            "hint".to_string(),
                            json!("Read this file individually with `read_file` to view it"),
                        );
                    }
                    result
                }
                ToolExecutionResult::ToolError(error) => json!({
                    "path": batch_input_display_path(context, path),
                    "error": error
                }),
                // Internal errors, connection prompts and policy outcomes end the batch.
                stop => return stop,
            };

            let mut candidate = results.clone();
            candidate.push(item.clone());
            candidate.extend(
                ((index + 1)..paths.len())
                    .map(|remaining_index| batch_output_limit_error(remaining_index, false)),
            );
            let envelope = json!({
                "results": candidate,
                "count": paths.len()
            });
            if serde_json::to_vec(&envelope)
                .is_ok_and(|bytes| bytes.len() <= READ_FILE_BATCH_MAX_OUTPUT_BYTES)
            {
                results.push(item);
            } else {
                output_limit_reached = true;
                results.push(batch_output_limit_error(index, true));
            }
        }

        ToolExecutionResult::success(json!({
            "results": results,
            "count": paths.len()
        }))
    }
}

fn batch_output_limit_error(index: usize, attempted: bool) -> Value {
    let error = if attempted {
        "Not returned because the batch output limit was reached; read this file individually"
    } else {
        "Not read because the batch output limit was reached; read this file individually"
    };
    json!({ "index": index, "error": error })
}

fn batch_input_display_path(context: &ToolContext, path: &str) -> String {
    context
        .file_store
        .as_ref()
        .map(|store| fs_input_display_path(store.as_ref(), path))
        .unwrap_or_else(|| path.to_string())
}
