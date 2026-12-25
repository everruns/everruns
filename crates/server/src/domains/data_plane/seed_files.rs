//! Files written into a session on its shard in bounded `seed` calls,
//! shared by fork and attachment staging (and by v1 moves, removed
//! 2026-12-25).

use everruns_contracts::runtime::session_file::InitialFile;
use everruns_contracts::session_commands;
use everruns_contracts::typed_id::SessionId;
use serde_json::{Value, json};

use super::DataPlane;
use super::session_plane::SessionPlane;

/// Files sent in one call, base64 encoded, before a call is sent.
const FILES_BATCH_BYTES: usize = 1 << 20;
/// Empty files and long paths must not accumulate without a count bound.
const FILES_BATCH_COUNT: usize = 128;

/// Files written into a session on its shard, in `seed` calls of about a
/// megabyte each (a larger file goes alone), at most 128 files per call.
pub(crate) struct FileSeeder<'a> {
    plane: &'a dyn DataPlane,
    org: &'a str,
    session: SessionId,
    batch: Vec<InitialFile>,
    bytes: usize,
}

impl<'a> FileSeeder<'a> {
    pub(crate) fn new(plane: &'a SessionPlane) -> Self {
        Self::for_session(plane.plane.as_ref(), &plane.org, plane.session)
    }

    pub(crate) fn for_session(plane: &'a dyn DataPlane, org: &'a str, session: SessionId) -> Self {
        Self {
            plane,
            org,
            session,
            batch: Vec::new(),
            bytes: 0,
        }
    }

    pub(crate) async fn push(&mut self, file: InitialFile) -> anyhow::Result<()> {
        if !self.batch.is_empty()
            && (self.bytes + file.content.len() > FILES_BATCH_BYTES
                || self.batch.len() >= FILES_BATCH_COUNT)
        {
            self.send().await?;
        }
        self.bytes += file.content.len();
        self.batch.push(file);
        Ok(())
    }

    pub(crate) async fn finish(mut self) -> anyhow::Result<()> {
        if !self.batch.is_empty() {
            self.send().await?;
        }
        Ok(())
    }

    async fn send(&mut self) -> anyhow::Result<()> {
        let files = std::mem::take(&mut self.batch);
        self.bytes = 0;
        let reply: Value = self
            .plane
            .session_command(
                self.org,
                self.session,
                &session_commands::FS,
                &json!({ "op": "seed", "files": files }),
            )
            .await?;
        if reply["result"] == "failed" {
            anyhow::bail!(
                "the files were not copied: {}",
                reply["message"].as_str().unwrap_or("unknown reason")
            );
        }
        Ok(())
    }
}

/// Copy every file of `parent` into `child` (a fork's files); how many.
/// One `snapshot` of the parent's files, or file by file when the
/// workspace is larger than a snapshot carries.
pub(crate) async fn copy_files(
    parent: &SessionPlane,
    child: &SessionPlane,
) -> anyhow::Result<usize> {
    let mut seeder = FileSeeder::new(child);
    let mut copied = 0;
    let snapshot = fs(parent, json!({ "op": "snapshot" })).await?;
    match snapshot {
        Ok(value) => {
            for file in value["files"].as_array().into_iter().flatten() {
                seeder.push(initial(file, file["path"].as_str())?).await?;
                copied += 1;
            }
        }
        // Larger than one snapshot carries: file by file.
        Err(413) => {
            let listed = fs(
                parent,
                json!({ "op": "get", "path": "/", "recursive": true }),
            )
            .await?
            .map_err(|status| anyhow::anyhow!("the parent's files were not listed: {status}"))?;
            for info in listed["data"].as_array().into_iter().flatten() {
                if info["is_directory"] == true {
                    continue;
                }
                let path = info["path"].as_str().unwrap_or_default();
                let Ok(mut file) = fs(parent, json!({ "op": "raw", "path": path })).await? else {
                    continue;
                };
                file["readonly"] = info["is_readonly"].clone();
                seeder.push(initial(&file, Some(path))?).await?;
                copied += 1;
            }
        }
        Err(status) => anyhow::bail!("the parent's files were not read: {status}"),
    }
    seeder.finish().await?;
    Ok(copied)
}

/// A workspace call on `plane`: its value, or the status it failed with.
async fn fs(
    plane: &SessionPlane,
    op: serde_json::Value,
) -> anyhow::Result<Result<serde_json::Value, u64>> {
    let reply = plane.command(&session_commands::FS, &op).await?;
    Ok(match reply["result"].as_str() {
        Some("done") => Ok(reply["value"].clone()),
        _ => Err(reply["status"].as_u64().unwrap_or(500)),
    })
}

fn initial(file: &serde_json::Value, path: Option<&str>) -> anyhow::Result<InitialFile> {
    Ok(InitialFile {
        path: path
            .ok_or_else(|| anyhow::anyhow!("a file without a path"))?
            .to_owned(),
        content: file["content"].as_str().unwrap_or_default().to_owned(),
        encoding: file["encoding"].as_str().unwrap_or("text").to_owned(),
        is_readonly: file["readonly"].as_bool().unwrap_or(false),
    })
}
