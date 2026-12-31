//! `repositories` without a sandbox: the same tools over the session's files,
//! where the Bashkit shell and the file tools work on them.
//!
//! Decisions:
//! - Reading, searching and editing code needs no machine, only a build or a
//!   test run does. So a repository is copied into the session's files the way
//!   a pull request is (`checkout_files`), and changes go back as one commit
//!   made through GitHub's API. There is no `.git` and no history here.
//! - The token stays in this process, so a person's own sign-in works, which a
//!   sandbox is never handed. THREAT[TM-GITHUB-009] still holds for the rest:
//!   the config decides what is writable, only the work branch is written, and
//!   it is never forced.
//! - A file missing here is not a deletion. The copy leaves out binaries and
//!   large files, so the agent names what it deleted.
//! - Workflow files cannot be changed. A person's sign-in may be allowed to,
//!   and a pushed workflow runs with the repository's secrets before anyone
//!   reviews it.
//! - What was copied from where is kept in the session's storage, not in the
//!   files, where the agent would edit it along with the code.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use everruns_contracts::runtime::session_file::FileInfo;
use everruns_contracts::runtime::session_files::SessionFileSystem;
use everruns_contracts::runtime::session_services::SessionStorageStore;
use everruns_contracts::runtime::tool_context::ToolContext;
use everruns_contracts::runtime::tools::ToolExecutionResult;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

use super::checkout_files::{self, Copy};
use super::client::{GitHubClient, TreeEntry};
use super::pull_requests::github_token;
use super::repositories::{
    MAX_INSTRUCTIONS_BYTES, RepositoriesConfig, RepositoryAccess, directory_names,
};
use super::tools::{is_valid_owner_repo, required_str};

const ROOT: &str = "/workspace";
const MAX_COMMIT_FILES: usize = 300;
const MAX_COMMIT_BYTES: usize = 8 * 1024 * 1024;
const MAX_MESSAGE_CHARS: usize = 4_000;
/// Changed paths named in a result.
const LISTED: usize = 50;
const WORKFLOWS: &str = ".github/workflows/";

fn error(message: impl Into<String>) -> ToolExecutionResult {
    ToolExecutionResult::tool_error(message)
}

/// One copied repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Copied {
    repo: String,
    directory: String,
    base: String,
    /// The commit the files came from, or the last one pushed from them.
    head: String,
    /// Whether the work branch exists on GitHub.
    pushed: bool,
    /// The newest file when it was copied, by the store's own clock: only
    /// later ones can differ without differing in size.
    as_of: Option<DateTime<Utc>>,
}

fn key(repo: &str) -> String {
    format!("repositories/{}", repo.to_ascii_lowercase())
}

#[derive(Debug, Default)]
struct Changes {
    /// Added or edited, with the mode to keep.
    edited: Vec<(String, &'static str)>,
    newest: Option<DateTime<Utc>>,
}

/// The repository tools of one session that has files but no sandbox.
pub(super) struct Files<'a> {
    config: &'a RepositoriesConfig,
    context: &'a ToolContext,
    store: Arc<dyn SessionFileSystem>,
    storage: Arc<dyn SessionStorageStore>,
    api_base: &'a str,
}

/// Git's id of a file's content.
fn blob_id(content: &[u8]) -> String {
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", content.len()));
    hash.update(content);
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

impl<'a> Files<'a> {
    /// `None` when the session has a sandbox, whose checkouts are real ones,
    /// or no files.
    pub(super) fn of(
        config: &'a RepositoriesConfig,
        context: &'a ToolContext,
        api_base: &'a str,
    ) -> Option<Self> {
        use everruns_contracts::runtime::sandbox_workspace::SandboxWorkspaceExt;
        if context.extension::<SandboxWorkspaceExt>().is_some() {
            return None;
        }
        let store = context.file_store.clone()?;
        let storage = context.storage_store.clone()?;
        Some(Self {
            config,
            context,
            store,
            storage,
            api_base,
        })
    }

    async fn client(&self, repo: &str, level: &str) -> Result<GitHubClient, ToolExecutionResult> {
        let token = github_token(
            self.context,
            self.config.acts_as,
            repo,
            &[("contents", level)],
        )
        .await?;
        Ok(GitHubClient::with_base_url(
            token,
            self.api_base.to_string(),
        ))
    }

    async fn load(&self, repo: &str) -> Result<Option<Copied>, ToolExecutionResult> {
        let saved = self
            .storage
            .get_value(self.context.session_id, &key(repo))
            .await
            .map_err(|e| ToolExecutionResult::internal_error_msg(e.to_string()))?;
        Ok(saved.and_then(|saved| serde_json::from_str(&saved).ok()))
    }

    async fn save(&self, copied: &Copied) -> Result<(), ToolExecutionResult> {
        let value = serde_json::to_string(copied)
            .map_err(|e| ToolExecutionResult::internal_error_msg(e.to_string()))?;
        self.storage
            .set_value(self.context.session_id, &key(&copied.repo), &value)
            .await
            .map_err(|e| ToolExecutionResult::internal_error_msg(e.to_string()))
    }

    async fn all(&self) -> Result<Vec<Copied>, ToolExecutionResult> {
        let keys = self
            .storage
            .list_keys(self.context.session_id)
            .await
            .map_err(|e| ToolExecutionResult::internal_error_msg(e.to_string()))?;
        let mut all = Vec::new();
        for entry in keys {
            if let Some(repo) = entry.key.strip_prefix("repositories/")
                && let Some(copied) = self.load(repo).await?
            {
                all.push(copied);
            }
        }
        Ok(all)
    }

    fn path(copied: &Copied) -> String {
        format!("{ROOT}/{}", copied.directory)
    }

    /// Every file under a copy, by its path in the repository.
    async fn listing(&self, root: &str) -> Result<Vec<(String, FileInfo)>, ToolExecutionResult> {
        crate::session_tree::files_below(self.store.as_ref(), self.context.session_id, root)
            .await
            .map_err(|e| error(format!("Could not list {root}: {e}")))
    }

    /// The bytes of a file here.
    async fn read(&self, path: &str) -> Result<Vec<u8>, ToolExecutionResult> {
        use base64::Engine;
        let file = self
            .store
            .read_file(self.context.session_id, path)
            .await
            .map_err(|e| error(format!("Could not read {path}: {e}")))?
            .ok_or_else(|| error(format!("{path} is gone")))?;
        let content = file.content.unwrap_or_default();
        if file.encoding == "base64" {
            return base64::engine::general_purpose::STANDARD
                .decode(content)
                .map_err(|e| error(format!("Could not read {path}: {e}")));
        }
        Ok(content.into_bytes())
    }

    async fn changes(
        &self,
        copied: &Copied,
        tree: &BTreeMap<String, TreeEntry>,
    ) -> Result<Changes, ToolExecutionResult> {
        let root = Self::path(copied);
        let mut changes = Changes::default();
        for (path, file) in self.listing(&root).await? {
            changes.newest = changes.newest.max(Some(file.updated_at));
            let Some(known) = tree.get(&path) else {
                changes.edited.push((path, "100644"));
                continue;
            };
            let same_size = known.size == Some(file.size_bytes.max(0) as u64);
            if same_size && copied.as_of.is_some_and(|as_of| file.updated_at <= as_of) {
                continue;
            }
            if blob_id(&self.read(&format!("{root}/{path}")).await?) != known.sha {
                let mode = if known.mode == "100755" {
                    "100755"
                } else {
                    "100644"
                };
                changes.edited.push((path, mode));
            }
        }
        changes.edited.sort();
        Ok(changes)
    }

    async fn tree(
        client: &GitHubClient,
        copied: &Copied,
    ) -> Result<BTreeMap<String, TreeEntry>, ToolExecutionResult> {
        client
            .files_at(&copied.repo, &copied.head)
            .await
            .map_err(|e| error(format!("Could not read {}: {e}", copied.repo)))
    }

    /// Copy `repo` as it is at `branch`, replacing what was there.
    async fn copy(
        &self,
        repo: &str,
        base: &str,
        branch: &str,
        client: &GitHubClient,
    ) -> Result<Value, ToolExecutionResult> {
        let head = client
            .branch_head(repo, branch)
            .await
            .map_err(|e| error(format!("Could not find `{branch}` in {repo}: {e}")))?;
        let (name, other) = directory_names(repo);
        let taken = self
            .all()
            .await?
            .into_iter()
            .any(|copied| copied.directory == name && !copied.repo.eq_ignore_ascii_case(repo));
        let mut copied = Copied {
            repo: repo.to_string(),
            directory: if taken { other } else { name },
            base: base.to_string(),
            head,
            pushed: base != branch,
            as_of: None,
        };
        let root = Self::path(&copied);
        let report = checkout_files::copy_commit(
            client,
            &self.store,
            self.context,
            Copy {
                repo,
                sha: &copied.head,
                path: &root,
                paths: &[],
                max_file_bytes: checkout_files::DEFAULT_MAX_FILE_BYTES,
            },
        )
        .await?;
        let files = self.listing(&root).await?;
        copied.as_of = files.iter().map(|(_, file)| file.updated_at).max();
        self.save(&copied).await?;
        let mut result = self.json(&copied, &Changes::default());
        result["files_written"] = json!(report.files);
        result["skipped"] = report.skipped();
        result["truncated"] = json!(report.truncated);
        if files.iter().any(|(path, _)| path == "AGENTS.md")
            && let Ok(text) = self.read(&format!("{root}/AGENTS.md")).await
        {
            let text = String::from_utf8_lossy(&text);
            let short: String = text.chars().take(MAX_INSTRUCTIONS_BYTES / 4).collect();
            let cut = short.len() < text.len();
            result["agents_md"] = json!(if cut {
                format!("{short}\n[cut: read the file for the rest]")
            } else {
                short
            });
        }
        Ok(result)
    }

    async fn first_copy(
        &self,
        repo: &str,
        git_ref: Option<&str>,
    ) -> Result<Value, ToolExecutionResult> {
        let client = self.client(repo, "read").await?;
        let base = match git_ref {
            Some(git_ref) => git_ref.to_string(),
            None => client
                .repository(repo)
                .await
                .map_err(|e| error(format!("Could not open {repo}: {e}")))?
                .default_branch
                .ok_or_else(|| error(format!("{repo} has no default branch")))?,
        };
        self.copy(repo, &base, &base, &client).await
    }

    fn json(&self, copied: &Copied, changes: &Changes) -> Value {
        let access = self.config.access(&copied.repo);
        let names: Vec<&str> = changes
            .edited
            .iter()
            .take(LISTED)
            .map(|(path, _)| path.as_str())
            .collect();
        json!({
            "mode": "files",
            "repo": copied.repo,
            "path": Self::path(copied),
            "access": access.map(RepositoryAccess::as_str).unwrap_or("none"),
            "base_branch": copied.base,
            "work_branch_pushed": copied.pushed,
            "head_sha": copied.head,
            "changed_files": changes.edited.len(),
            "changed": names,
        })
    }

    pub(super) async fn status(&self) -> Result<Value, ToolExecutionResult> {
        let mut repositories = Vec::new();
        let mut failed = Vec::new();
        let present = self.all().await?;
        for copied in &present {
            // Access may have been taken away since it was copied.
            if self.config.access(&copied.repo).is_none() {
                continue;
            }
            let client = self.client(&copied.repo, "read").await?;
            match Self::tree(&client, copied).await {
                Ok(tree) => {
                    let changes = self.changes(copied, &tree).await?;
                    repositories.push(self.json(copied, &changes));
                }
                Err(ToolExecutionResult::ToolError(e)) => {
                    failed.push(json!({ "repo": copied.repo, "error": e }));
                }
                Err(other) => return Err(other),
            }
        }
        // Copying takes a while and a conversation may need none of them.
        let waiting: Vec<Value> = self
            .config
            .repositories
            .iter()
            .filter(|entry| {
                !present
                    .iter()
                    .any(|copied| copied.repo.eq_ignore_ascii_case(&entry.repo))
            })
            .map(|entry| json!({ "repo": entry.repo, "access": entry.access.as_str() }))
            .collect();
        let mut result = json!({
            "work_branch": self.config.work_branch(self.context.session_id),
            "repositories": repositories,
            "not_copied_yet": waiting,
            "hint": "repo_sync copies a repository here. These are plain files, without git history. Read and edit them with the \
                     shell and the file tools. repo_push commits what you changed to the work \
                     branch. Nothing here can build or run the code.",
        });
        if !failed.is_empty() {
            result["failed"] = json!(failed);
        }
        Ok(result)
    }

    pub(super) async fn add(
        &self,
        repo: &str,
        git_ref: Option<&str>,
    ) -> Result<Value, ToolExecutionResult> {
        if let Some(copied) = self.load(repo).await? {
            let client = self.client(repo, "read").await?;
            let changes = self
                .changes(&copied, &Self::tree(&client, &copied).await?)
                .await?;
            let mut result = self.json(&copied, &changes);
            result["already_present"] = json!(true);
            return Ok(result);
        }
        self.first_copy(repo, git_ref).await
    }

    async fn copied(&self, repo: &str) -> Result<Copied, ToolExecutionResult> {
        self.load(repo).await?.ok_or_else(|| {
            error(format!(
                "{repo} is not here yet. Copy it with repo_sync first."
            ))
        })
    }

    /// Copy a repository here the first time, and bring in what is new on
    /// GitHub after that. There is no merge here, so it only replaces a copy
    /// nobody changed.
    pub(super) async fn sync(
        &self,
        repo: &str,
        git_ref: Option<&str>,
    ) -> Result<Value, ToolExecutionResult> {
        let Some(copied) = self.load(repo).await? else {
            let entry = self.config.entry(repo);
            let git_ref = git_ref.or(entry.and_then(|entry| entry.git_ref.as_deref()));
            return self.first_copy(repo, git_ref).await;
        };
        let client = self.client(repo, "read").await?;
        let changes = self
            .changes(&copied, &Self::tree(&client, &copied).await?)
            .await?;
        if !changes.edited.is_empty() {
            return Err(error(format!(
                "{repo} has {} changed files here, and files cannot be merged without a \
                 sandbox. Push them first, or restore them.",
                changes.edited.len()
            )));
        }
        let work_branch = self.config.work_branch(self.context.session_id);
        match git_ref {
            Some(git_ref) if git_ref != work_branch => {
                if copied.pushed {
                    return Err(error(format!(
                        "{repo} is on the work branch `{work_branch}` now. Another branch would \
                         lose that."
                    )));
                }
                self.copy(repo, git_ref, git_ref, &client).await
            }
            _ if copied.pushed => self.copy(repo, &copied.base, &work_branch, &client).await,
            _ => self.copy(repo, &copied.base, &copied.base, &client).await,
        }
    }

    /// One commit with what changed here, on the work branch.
    pub(super) async fn push(&self, arguments: &Value) -> Result<Value, ToolExecutionResult> {
        let repo = required_str(arguments, "repo")?;
        if !is_valid_owner_repo(repo) {
            return Err(error("repo must be in owner/repo format"));
        }
        if self.config.access(repo) != Some(RepositoryAccess::Write) {
            return Err(error(format!(
                "{repo} is read-only in this session, so nothing can be pushed to it."
            )));
        }
        let message = arguments
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|message| !message.is_empty())
            .ok_or_else(|| error("`message` is required: the commit message for these files"))?;
        if message.chars().count() > MAX_MESSAGE_CHARS {
            return Err(error(format!(
                "`message` is longer than {MAX_MESSAGE_CHARS} characters"
            )));
        }
        let mut copied = self.copied(repo).await?;
        let work_branch = self.config.work_branch(self.context.session_id);
        if copied.base == work_branch {
            return Err(error("The work branch is also the base branch"));
        }
        let client = self.client(repo, "write").await?;
        let tree = Self::tree(&client, &copied).await?;
        let changes = self.changes(&copied, &tree).await?;
        let deleted = deleted(arguments, &tree, &changes)?;
        let count = changes.edited.len() + deleted.len();
        if count == 0 {
            return Err(error(format!("Nothing changed in {repo}.")));
        }
        if count > MAX_COMMIT_FILES {
            return Err(error(format!(
                "{count} files changed. One push takes up to {MAX_COMMIT_FILES}."
            )));
        }
        if let Some(path) = changes
            .edited
            .iter()
            .map(|(path, _)| path)
            .chain(&deleted)
            .find(|path| path.to_ascii_lowercase().starts_with(WORKFLOWS))
        {
            return Err(error(format!(
                "`{path}` is a workflow, which runs with the repository's secrets as soon as it \
                 is pushed. Restore it here and ask the person to make that change."
            )));
        }
        let root = Self::path(&copied);
        let mut total = 0;
        let mut entries = Vec::new();
        for (path, mode) in &changes.edited {
            let content = self.read(&format!("{root}/{path}")).await?;
            total += content.len();
            if total > MAX_COMMIT_BYTES {
                return Err(error(format!(
                    "The changed files are larger than {} MiB together.",
                    MAX_COMMIT_BYTES / (1024 * 1024)
                )));
            }
            let mut entry = json!({ "path": path, "mode": mode, "type": "blob" });
            match String::from_utf8(content) {
                Ok(text) => entry["content"] = json!(text),
                Err(binary) => {
                    let sha = client
                        .create_blob(repo, binary.as_bytes())
                        .await
                        .map_err(|e| error(format!("Could not push `{path}`: {e}")))?;
                    entry["sha"] = json!(sha);
                }
            }
            entries.push(entry);
        }
        for path in &deleted {
            let mode = tree.get(path).map_or("100644", |entry| &entry.mode);
            entries.push(json!({ "path": path, "mode": mode, "type": "blob", "sha": null }));
        }
        let failed = |e: String| {
            error(format!(
                "Could not push to {repo}: {e}. The GitHub sign-in may lack write access to it."
            ))
        };
        let commit = client
            .commit_files(
                repo,
                &copied.head,
                entries,
                message,
                &self.config.commit_name,
                &self.config.commit_email,
            )
            .await
            .map_err(failed)?;
        let moved = if copied.pushed {
            client.fast_forward(repo, &work_branch, &commit).await
        } else {
            client.create_branch(repo, &work_branch, &commit).await
        };
        moved.map_err(|e| {
            error(format!(
                "GitHub did not move `{work_branch}`: {e}. Someone may have pushed to it. \
                 Nothing was overwritten and the files here are as you left them."
            ))
        })?;
        copied.head = commit;
        copied.pushed = true;
        copied.as_of = changes.newest;
        self.save(&copied).await?;
        Ok(json!({
            "mode": "files",
            "repo": repo,
            "branch": work_branch,
            "base_branch": copied.base,
            "head_sha": copied.head,
            "files_pushed": changes.edited.len(),
            "files_deleted": deleted.len(),
            "compare_url": format!(
                "https://github.com/{repo}/compare/{}...{work_branch}",
                copied.base
            ),
            "hint": "Pushed. Open a pull request from this branch into the base branch when the \
                     change is ready.",
        }))
    }
}

/// The files the agent says it deleted: in the repository, and not here.
fn deleted(
    arguments: &Value,
    tree: &BTreeMap<String, TreeEntry>,
    changes: &Changes,
) -> Result<Vec<String>, ToolExecutionResult> {
    let Some(value) = arguments.get("deleted").filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let paths: Vec<String> = serde_json::from_value(value.clone())
        .map_err(|_| error("`deleted` must be a list of paths in the repository"))?;
    for path in &paths {
        if !tree.contains_key(path) {
            return Err(error(format!("`{path}` is not in the repository")));
        }
        if changes.edited.iter().any(|(edited, _)| edited == path) {
            return Err(error(format!("`{path}` is still here, edited")));
        }
    }
    Ok(paths)
}

#[cfg(test)]
#[path = "repository_files_tests.rs"]
mod tests;
