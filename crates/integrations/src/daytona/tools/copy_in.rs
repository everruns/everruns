//! `sandbox_copy_in`: a folder of the session's files, in a sandbox.
//!
//! Decision: this is how code gets into a sandbox an agent starts for one job.
//! The repository was copied into the session's files with a token the sandbox
//! never sees, the edits stay there, and only the build or the test run happens
//! in the sandbox. Nothing in it is needed afterwards, so it can be deleted.

use super::super::client_test_override::daytona_client_from_context;
use super::git::shell_escape;
use super::*;

const MAX_FILES: usize = 20_000;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const TIMEOUT_MS: u64 = 120_000;

pub struct DaytonaCopyInTool;

fn error(message: impl Into<String>) -> ToolExecutionResult {
    ToolExecutionResult::tool_error(message)
}

/// The files under `from`, packed, and how many there are.
async fn pack(context: &ToolContext, from: &str) -> Result<(Vec<u8>, usize), ToolExecutionResult> {
    let store = context
        .file_store
        .as_ref()
        .ok_or_else(|| error("This session has no files to copy"))?;
    let session = context.session_id;
    let files = crate::session_tree::files_below(store.as_ref(), session, from)
        .await
        .map_err(|e| error(format!("Could not list {from}: {e}")))?;
    let bytes: i64 = files.iter().map(|(_, file)| file.size_bytes).sum();
    if files.is_empty() {
        return Err(error(format!("There are no files under {from}")));
    }
    if files.len() > MAX_FILES || bytes > MAX_BYTES as i64 {
        return Err(error(format!(
            "{from} is too large to copy: {} files, {} MiB. Copy a smaller folder.",
            files.len(),
            bytes / (1024 * 1024)
        )));
    }
    let failed = |e: std::io::Error| error(format!("Could not pack {from}: {e}"));
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut archive = tar::Builder::new(gzip);
    for (path, _) in &files {
        let full = format!("{from}/{path}");
        let content = store
            .read_file(session, &full)
            .await
            .map_err(|e| error(format!("Could not read {full}: {e}")))?
            .and_then(|file| {
                SessionFile::decode_content(&file.content.unwrap_or_default(), &file.encoding).ok()
            })
            .ok_or_else(|| error(format!("Could not read {full}")))?;
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        // Session files carry no mode. A script is one that names its shell.
        header.set_mode(if content.starts_with(b"#!") {
            0o755
        } else {
            0o644
        });
        archive
            .append_data(&mut header, path, content.as_slice())
            .map_err(failed)?;
    }
    let packed = archive.into_inner().map_err(failed)?;
    Ok((packed.finish().map_err(failed)?, files.len()))
}

async fn copy_in(arguments: &Value, context: &ToolContext) -> Result<Value, ToolExecutionResult> {
    let sandbox_id = required_str(arguments, "sandbox_id")?;
    let from = required_str(arguments, "path")?.trim_end_matches('/');
    let to = match arguments.get("to").and_then(Value::as_str) {
        Some(to) if to.starts_with('/') && !to.trim_end_matches('/').is_empty() => to.to_string(),
        Some(_) => return Err(error("`to` must be an absolute folder in the sandbox")),
        None => {
            let name = from.rsplit('/').next().unwrap_or_default();
            format!("{}/{name}", super::super::DAYTONA_WORKSPACE_PATH)
        }
    };
    let state = get_sandbox_state(context, sandbox_id).await?;
    let (packed, files) = pack(context, from).await?;
    let client = daytona_client_from_context(get_api_key(context).await?, context);
    let archive = format!(
        "/tmp/copy-in-{}.tar.gz",
        chrono::Utc::now().timestamp_micros()
    );
    client
        .file_upload(sandbox_id, &archive, &packed)
        .await
        .map_err(error)?;
    // Not `status`: the sandbox's shell may be zsh, where that is read-only.
    let command = format!(
        "mkdir -p -- {to} && tar -xzf {archive} -C {to}; unpacked=$?; rm -f -- {archive}; (exit $unpacked)",
        to = shell_escape(&to),
    );
    let done = client
        .exec(sandbox_id, &command, None, Some(TIMEOUT_MS), |_| {})
        .await
        .map_err(error)?;
    if done.exit_code != 0 {
        return Err(error(format!(
            "Could not unpack into {to}: {}{}",
            done.stdout.trim(),
            done.stderr.trim()
        )));
    }
    touch_sandbox_lease(context, &state, None).await?;
    Ok(json!({ "sandbox_id": sandbox_id, "path": to, "files_copied": files }))
}

#[async_trait]
impl Tool for DaytonaCopyInTool {
    fn narrate(
        &self,
        _tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_contracts::runtime::tool_narration::ToolNarrationPhase,
        _locale: Option<&str>,
        _ctx: everruns_contracts::runtime::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        Some(generic_phrase(
            "Copying files into the sandbox",
            "Copied files into the sandbox",
            "Failed to copy files into the sandbox",
            None,
            phase,
        ))
    }

    fn name(&self) -> &str {
        "sandbox_copy_in"
    }

    fn description(&self) -> &str {
        "Copy a folder of this session's files into a sandbox, to build or test it there."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "sandbox_id": { "type": "string", "description": "Sandbox ID" },
                "path": { "type": "string", "description": "Folder in the session's files, such as /workspace/app." },
                "to": { "type": "string", "description": "Folder in the sandbox. Default: the folder's name under /home/daytona." }
            },
            "required": ["sandbox_id", "path"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_open_world(true)
            .with_requires_secrets(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        error("sandbox_copy_in must be executed with session context.")
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        match copy_in(&arguments, context).await {
            Ok(value) => ToolExecutionResult::success(value),
            Err(refused) => refused,
        }
    }

    fn requires_context(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::sync::Arc;

    use everruns_contracts::runtime::session_files::SessionFileSystem;
    use everruns_contracts::typed_id::SessionId;
    use everruns_core::host::InMemorySessionFileStore;

    use super::*;

    #[tokio::test]
    async fn a_folder_is_packed_with_its_scripts_runnable() {
        let session = SessionId::new();
        let store = Arc::new(InMemorySessionFileStore::default());
        for (path, content) in [
            ("/workspace/app/src/lib.rs", "pub fn x() {}\n"),
            ("/workspace/app/run.sh", "#!/bin/sh\necho hi\n"),
            ("/workspace/other/secret", "not this"),
        ] {
            store
                .write_file(session, path, content, "text")
                .await
                .unwrap();
        }
        let context = ToolContext::with_file_store(session, store);
        let (packed, count) = pack(&context, "/workspace/app").await.unwrap();
        assert_eq!(count, 2);
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(packed.as_slice()));
        let mut files = Vec::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let mut content = String::new();
            entry.read_to_string(&mut content).unwrap();
            let path = entry.path().unwrap().display().to_string();
            files.push((path, entry.header().mode().unwrap(), content));
        }
        files.sort();
        assert_eq!(files[0].0, "run.sh");
        assert_eq!(files[0].1, 0o755);
        assert_eq!(
            files[1],
            ("src/lib.rs".into(), 0o644, "pub fn x() {}\n".into())
        );
        assert!(pack(&context, "/workspace/none").await.is_err());
    }
}
