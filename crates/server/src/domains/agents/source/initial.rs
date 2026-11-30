//! First two-way sync into a location that holds no package yet: a folder that does
//! not exist on the branch, or an empty repository.
//!
//! Decision: this is the same Sync with GitHub, only the first direction is Everruns
//! to GitHub. It never merges into existing files: a location that already holds
//! anything goes through the normal preview and apply. Writes use non-forced ref
//! updates, so a concurrent push wins and nothing on the branch is replaced. If
//! binding fails after the commit lands, the package stays in GitHub and the next
//! preview finds it there.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::BTreeMap;

/// Where a source location starts: an existing package, or nothing yet.
pub(super) enum Start {
    Package(Box<github::Snapshot>),
    /// No package yet. `parent` is the branch head and its tree; None for an
    /// empty repository.
    Fresh {
        parent: Option<(String, String)>,
    },
}
impl Start {
    /// The commit a preview reports and connect must match; empty for an empty repository.
    pub(super) fn commit(&self) -> &str {
        match self {
            Self::Package(snapshot) => &snapshot.commit,
            Self::Fresh {
                parent: Some((head, _)),
            } => head,
            Self::Fresh { parent: None } => "",
        }
    }
}

pub(super) async fn locate(
    ctx: &Ctx,
    location: &SourceLocation,
    token: &str,
) -> Result<Start, CommandError> {
    let repo = &location.repository;
    if github::branches(ctx, repo, token).await?.is_empty() {
        let info = github::metadata(ctx, repo, token).await?;
        let default_branch = info["default_branch"].as_str().unwrap_or_default();
        // The first commit of an empty repository lands on its default branch.
        if location.branch != default_branch {
            return Err(CommandError::bad_request(format!(
                "This repository is empty. Sync with its default branch, {default_branch}"
            )));
        }
        return Ok(Start::Fresh { parent: None });
    }
    let (head, tree) = github::root(ctx, location, token).await?;
    if github::path_free(ctx, repo, tree.clone(), &location.path, token).await? {
        return Ok(Start::Fresh {
            parent: Some((head, tree)),
        });
    }
    Ok(Start::Package(Box::new(
        github::snapshot(ctx, location, token).await?,
    )))
}

/// Write the Agent's current package to a location `locate` found fresh.
pub(super) async fn write(
    ctx: &Ctx,
    location: &SourceLocation,
    local: &AgentPackage,
    parent: Option<(String, String)>,
    token: &str,
) -> Result<(), CommandError> {
    let repo = &location.repository;
    let entries = local.folder_entries().map_err(packages::package_error)?;
    let full = |rel: &str| full_path(&location.path, rel);
    if entries
        .keys()
        .any(|p| full(p).starts_with(".github/workflows/"))
    {
        return Err(CommandError::bad_request(
            "Source sync cannot modify GitHub workflows",
        ));
    }
    let message = "Sync Agent source from Everruns";
    let (parent, base_tree) = match parent {
        Some(parent) => parent,
        None => {
            // Git object writes fail in a repository without commits. The
            // contents API makes the first commit on the default branch.
            let manifest = entries.get("agent.toml").ok_or_else(|| {
                CommandError::internal(anyhow::anyhow!("package export has no manifest"))
            })?;
            let first = send(
                ctx,
                repo,
                reqwest::Method::PUT,
                &format!("contents/{}", encode_path(&full("agent.toml"))),
                json!({"message":message,"content":STANDARD.encode(manifest)}),
                token,
            )
            .await?;
            let commit = github::sha(&first["commit"])?;
            if entries.len() == 1 {
                return Ok(());
            }
            let record = github::read(ctx, repo, &format!("git/commits/{commit}"), token).await?;
            let tree = github::sha(&record["tree"])?;
            (commit, tree)
        }
    };
    commit(ctx, location, &entries, message, &parent, &base_tree, token).await
}

/// One commit adding every package file below `base_tree`, then a non-forced ref update.
async fn commit(
    ctx: &Ctx,
    location: &SourceLocation,
    entries: &BTreeMap<String, Vec<u8>>,
    message: &str,
    parent: &str,
    base_tree: &str,
    token: &str,
) -> Result<(), CommandError> {
    let repo = &location.repository;
    let mut tree = Vec::with_capacity(entries.len());
    for (path, bytes) in entries {
        let blob = send(
            ctx,
            repo,
            reqwest::Method::POST,
            "git/blobs",
            json!({"encoding":"base64","content":STANDARD.encode(bytes)}),
            token,
        )
        .await?;
        tree.push(
            json!({"path":full_path(&location.path, path),"mode":"100644","type":"blob","sha":github::sha(&blob)?}),
        );
    }
    let tree = send(
        ctx,
        repo,
        reqwest::Method::POST,
        "git/trees",
        json!({"base_tree":base_tree,"tree":tree}),
        token,
    )
    .await?;
    let commit = send(
        ctx,
        repo,
        reqwest::Method::POST,
        "git/commits",
        json!({"message":message,"tree":github::sha(&tree)?,"parents":[parent]}),
        token,
    )
    .await?;
    // THREAT[TM-GHAPP-015]: never force. A push that raced the first sync wins.
    send(
        ctx,
        repo,
        reqwest::Method::PATCH,
        &format!("git/refs/heads/{}", github::segment(&location.branch)),
        json!({"sha":github::sha(&commit)?,"force":false}),
        token,
    )
    .await?;
    Ok(())
}

async fn send(
    ctx: &Ctx,
    repo: &str,
    method: reqwest::Method,
    suffix: &str,
    body: Value,
    token: &str,
) -> Result<Value, CommandError> {
    ctx.github_apps
        .api
        .write_source_json(method, &format!("/repos/{repo}/{suffix}"), token, &body)
        .await
        .map_err(|_| {
            CommandError::bad_request(
                "GitHub rejected the first sync. Check Contents write permission and branch protection, then retry",
            )
        })
}

fn full_path(root: &str, rel: &str) -> String {
    if root.is_empty() {
        rel.to_string()
    } else {
        format!("{root}/{rel}")
    }
}

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(github::segment)
        .collect::<Vec<_>>()
        .join("/")
}
