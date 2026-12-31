use super::*;

// ============================================================================
// DaytonaGitCloneTool
// ============================================================================

pub struct DaytonaGitCloneTool;

#[async_trait]
impl Tool for DaytonaGitCloneTool {
    fn narrate(
        &self,
        tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_contracts::runtime::tool_narration::ToolNarrationPhase,
        _locale: Option<&str>,
        _ctx: everruns_contracts::runtime::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        // Schema key is `repo_url`; also accept common aliases. Rendered via
        // url_display so any embedded credentials/userinfo are stripped.
        let target = safe_arg_str(
            &tool_call.arguments,
            &["repo_url", "url", "repo", "repository"],
        )
        .map(url_display)
        .filter(|value| !value.is_empty());
        Some(labeled_phrase(
            "Cloning repository",
            "Cloned repository",
            "Failed to clone repository",
            target,
            phase,
        ))
    }

    fn name(&self) -> &str {
        "daytona_git_clone"
    }

    fn description(&self) -> &str {
        "Clone a git repository into a Daytona sandbox. \
         Default clone path: /home/daytona/<owner>/<repo>. \
         Automatically uses the user's connected GitHub credentials if available. \
         For private repos, the user must have connected their GitHub account in Settings > Connections."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "sandbox_id": {
                    "type": "string",
                    "description": "Sandbox ID to clone into"
                },
                "repo_url": {
                    "type": "string",
                    "description": "Repository URL (e.g., 'https://github.com/user/repo' or 'user/repo' shorthand)"
                },
                "branch": {
                    "type": "string",
                    "description": "Branch to clone (optional, defaults to default branch)"
                },
                "path": {
                    "type": "string",
                    "description": "Clone destination path inside sandbox (optional, defaults to /home/daytona/<owner>/<repo>)"
                }
            },
            "required": ["sandbox_id", "repo_url"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_open_world(true)
            .with_requires_secrets(true)
            .with_long_running(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "daytona_git_clone requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let sandbox_id = match required_str(&arguments, "sandbox_id") {
            Ok(s) => s,
            Err(e) => return e,
        };
        let repo_url_raw = match required_str(&arguments, "repo_url") {
            Ok(s) if !s.trim().is_empty() => s,
            Ok(_) => {
                return ToolExecutionResult::tool_error("repo_url must not be empty".to_string());
            }
            Err(e) => return e,
        };
        let branch = arguments
            .get("branch")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        let clone_path = arguments
            .get("path")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());

        let api_key = match get_api_key(context).await {
            Ok(k) => k,
            Err(e) => return e,
        };
        let client =
            super::super::client_test_override::daytona_client_from_context(api_key, context);
        let state = match super::super::state::resolve_sandbox_for_use(context, &client, sandbox_id)
            .await
        {
            Ok(s) => s,
            Err(e) => return e,
        };
        let sandbox_id = state.sandbox_id.as_str();

        // Normalize repo URL: "user/repo" → "https://github.com/user/repo.git"
        let repo_url = normalize_repo_url(repo_url_raw);

        // Build default clone path: <workspace>/owner/repo (preserves user/repo structure)
        let default_path = if let Some(owner_repo) = extract_owner_repo(repo_url_raw) {
            format!("{}/{}", state.workspace_path, owner_repo)
        } else {
            let repo_name = repo_url
                .rsplit('/')
                .next()
                .unwrap_or("repo")
                .trim_end_matches(".git");
            format!("{}/{}", state.workspace_path, repo_name)
        };
        let target_path = clone_path.unwrap_or(&default_path);

        // Resolve GitHub token for authenticated cloning
        let github_token =
            get_github_token(context, extract_owner_repo(repo_url_raw).as_deref()).await;

        // Build the clone URL — embed token only for HTTPS clones whose host
        // is on the operator-configured trusted-host allowlist (defaults to
        // `[github.com]`). Never attach GitHub credentials to arbitrary hosts.
        // See `trusted_github_hosts` for the configuration surface.
        let trusted_hosts = trusted_github_hosts();
        let clone_url = if let Some(ref token) = github_token {
            if let Some(rest) = repo_url.strip_prefix("https://")
                && is_trusted_github_https_host(rest, &trusted_hosts)
            {
                // Inject token into HTTPS GitHub URL: https://oauth2:<token>@<host>/...
                format!("https://oauth2:{token}@{rest}")
            } else {
                repo_url.clone()
            }
        } else {
            repo_url.clone()
        };

        // Build git clone command (shell-escape args to handle special characters)
        let esc_url = shell_escape(&clone_url);
        let esc_path = shell_escape(target_path);
        let mut cmd = format!("git clone --depth 1 {esc_url} {esc_path}");
        if let Some(b) = branch {
            let esc_branch = shell_escape(b);
            cmd = format!("git clone --depth 1 --branch {esc_branch} {esc_url} {esc_path}");
        }

        debug!("Cloning repository via exec: {repo_url} → {target_path}");
        match client.exec(sandbox_id, &cmd, None, None, |_| {}).await {
            Ok(r) if r.exit_code != 0 => {
                let hint = if github_token.is_none()
                    && (r.result.contains("Authentication")
                        || r.result.contains("not found")
                        || r.result.contains("could not read Username")
                        || r.result.contains("403"))
                {
                    "\n\nThis may be a private repository. The user can connect their GitHub account in Settings > Connections to enable authenticated cloning."
                } else {
                    ""
                };
                return ToolExecutionResult::tool_error(format!(
                    "Git clone failed (exit {}): {}{hint}",
                    r.exit_code, r.result
                ));
            }
            Err(e) => {
                return ToolExecutionResult::tool_error(format!("Git clone failed: {e}"));
            }
            Ok(_) => {} // success
        }

        // Get the HEAD commit SHA
        let commit_sha = match client
            .exec(
                sandbox_id,
                &format!(
                    "cd {} && git rev-parse --short HEAD",
                    shell_escape(target_path)
                ),
                None,
                None,
                |_| {},
            )
            .await
        {
            Ok(r) if r.exit_code == 0 => r.result.trim().to_string(),
            _ => "unknown".to_string(),
        };

        if let Err(e) = touch_sandbox_lease(context, &state, None).await {
            return e;
        }

        ToolExecutionResult::success(json!({
            "sandbox_id": sandbox_id,
            "repo_url": repo_url,
            "path": target_path,
            "branch": branch.unwrap_or("default"),
            "commit": commit_sha,
            "authenticated": github_token.is_some()
        }))
    }

    fn requires_context(&self) -> bool {
        true
    }
}

// ============================================================================
// DaytonaGitCredentialsTool
// ============================================================================

pub struct DaytonaGitCredentialsTool;

#[async_trait]
impl Tool for DaytonaGitCredentialsTool {
    fn narrate(
        &self,
        _tool_call: &everruns_contracts::tool_types::ToolCall,
        phase: everruns_contracts::runtime::tool_narration::ToolNarrationPhase,
        _locale: Option<&str>,
        _ctx: everruns_contracts::runtime::tool_narration::ToolNarrationContext<'_>,
    ) -> Option<String> {
        // Never render arguments: this tool handles secret credentials.
        Some(generic_phrase(
            "Configuring git credentials",
            "Configured git credentials",
            "Failed to configure git credentials",
            None,
            phase,
        ))
    }

    fn name(&self) -> &str {
        "daytona_git_credentials"
    }

    fn description(&self) -> &str {
        "Configure git credentials in a Daytona sandbox so that all git operations \
         (push, pull, fetch, rebase, etc.) work transparently via daytona_exec. \
         Uses the user's connected GitHub credentials. Call once after creating a \
         sandbox; call again to refresh if the token expires (~1 hour)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "sandbox_id": {
                    "type": "string",
                    "description": "Sandbox ID to configure git credentials in"
                }
            },
            "required": ["sandbox_id"],
            "additionalProperties": false
        })
    }

    fn hints(&self) -> ToolHints {
        ToolHints::default()
            .with_open_world(true)
            .with_requires_secrets(true)
    }

    async fn execute(&self, _arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::tool_error(
            "daytona_git_credentials requires context. This tool must be executed with session context.",
        )
    }

    async fn execute_with_context(
        &self,
        arguments: Value,
        context: &ToolContext,
    ) -> ToolExecutionResult {
        let sandbox_id = match required_str(&arguments, "sandbox_id") {
            Ok(s) => s,
            Err(e) => return e,
        };

        let api_key = match get_api_key(context).await {
            Ok(k) => k,
            Err(e) => return e,
        };
        let client =
            super::super::client_test_override::daytona_client_from_context(api_key, context);
        let state = match super::super::state::resolve_sandbox_for_use(context, &client, sandbox_id)
            .await
        {
            Ok(s) => s,
            Err(e) => return e,
        };
        let sandbox_id = state.sandbox_id.as_str();

        // Resolve GitHub token (same chain as daytona_git_clone)
        let github_token = match get_github_token(context, None).await {
            Some(token) => token,
            None => {
                return ToolExecutionResult::tool_error(
                    "No GitHub credentials found. The user must connect their GitHub account \
                     in Settings > Connections, or set a GITHUB_TOKEN session secret.",
                );
            }
        };

        // THREAT[TM-DAYTONA-001]: Git token persisted on sandbox disk
        // Mitigation: Written to /tmp (cleared on stop), short-lived (~1h), same trust boundary as exec
        // THREAT[TM-DAYTONA-008]: One credential entry per trusted host so
        // operators running GitHub Enterprise authenticate against their
        // configured server. Hosts come from the same allowlist as
        // `daytona_git_clone` to keep the trust boundary consistent.
        let trusted_hosts = trusted_github_hosts();
        let credentials_content = trusted_hosts
            .iter()
            .map(|host| format!("https://oauth2:{github_token}@{host}\n"))
            .collect::<String>();
        if let Err(e) = client
            .file_upload(
                sandbox_id,
                "/tmp/.git-credentials",
                credentials_content.as_bytes(),
            )
            .await
        {
            return ToolExecutionResult::tool_error(format!(
                "Failed to write credentials file: {e}"
            ));
        }

        // Restrict credential file permissions to owner-only read/write.
        let chmod_cmd = "chmod 600 /tmp/.git-credentials";
        match client.exec(sandbox_id, chmod_cmd, None, None, |_| {}).await {
            Ok(r) if r.exit_code == 0 => {}
            Ok(r) => {
                return ToolExecutionResult::tool_error(format!(
                    "Failed to secure credentials file permissions (exit {}): {}",
                    r.exit_code, r.result
                ));
            }
            Err(e) => {
                return ToolExecutionResult::tool_error(format!(
                    "Failed to secure credentials file permissions: {e}"
                ));
            }
        }

        // Configure git to use the credential store
        let config_cmd =
            "git config --global credential.helper 'store --file=/tmp/.git-credentials'";
        match client
            .exec(sandbox_id, config_cmd, None, None, |_| {})
            .await
        {
            Ok(r) if r.exit_code == 0 => {}
            Ok(r) => {
                return ToolExecutionResult::tool_error(format!(
                    "Failed to configure git credential helper (exit {}): {}",
                    r.exit_code, r.result
                ));
            }
            Err(e) => {
                return ToolExecutionResult::tool_error(format!(
                    "Failed to configure git credential helper: {e}"
                ));
            }
        }

        debug!("Configured git credentials in sandbox {sandbox_id}");
        if let Err(e) = touch_sandbox_lease(context, &state, None).await {
            return e;
        }

        ToolExecutionResult::success(json!({
            "sandbox_id": sandbox_id,
            "authenticated": true,
            "provider": "github",
            "hint": "Git credentials configured. All git operations (push, pull, fetch, etc.) via daytona_exec will now authenticate automatically. Token expires in ~1 hour; call this tool again to refresh."
        }))
    }

    fn requires_context(&self) -> bool {
        true
    }
}

// ============================================================================
// Git Clone Helpers
// ============================================================================

/// Escape a string for safe use inside POSIX single quotes.
/// Replaces `'` with `'\''` (end quote, escaped quote, start quote).
pub(super) fn shell_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Normalize repository URL: "user/repo" → "https://github.com/user/repo.git"
pub(super) fn normalize_repo_url(url: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("git@") {
        url.to_string()
    } else if url.contains('/') && !url.contains(' ') {
        // Looks like "user/repo" shorthand
        format!("https://github.com/{url}.git")
    } else {
        url.to_string()
    }
}

/// Returns true when an HTTPS clone URL suffix's host matches a trusted host.
///
/// Expects the string after stripping `https://`, e.g.:
/// - `github.com/owner/repo.git`
/// - `github.com:443/owner/repo.git`
///
/// Matching is case-insensitive, exact (no suffix/wildcard). The optional
/// `:port` is stripped before comparison. `trusted_hosts` is the operator's
/// configured allowlist (see `trusted_github_hosts`).
pub(super) fn is_trusted_github_https_host(
    https_url_without_scheme: &str,
    trusted_hosts: &[String],
) -> bool {
    let host = https_url_without_scheme
        .split('/')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default();
    if host.is_empty() {
        return false;
    }
    trusted_hosts
        .iter()
        .any(|trusted| trusted.eq_ignore_ascii_case(host))
}

/// Resolve the operator-configured trusted-host allowlist for GitHub
/// clone-auth injection. Defaults to `["github.com"]` so public SaaS behavior
/// is unchanged. Operators running GitHub Enterprise extend the list via
/// `EVERRUNS_DAYTONA_GITHUB_TRUSTED_HOSTS` (comma-separated). The default is
/// always included so a misconfigured env var cannot silently disable
/// public-GitHub auth.
fn trusted_github_hosts() -> Vec<String> {
    parse_trusted_github_hosts(std::env::var("EVERRUNS_DAYTONA_GITHUB_TRUSTED_HOSTS").ok())
}

/// Pure-function parser for the trusted-host env var. Always seeds with
/// `github.com`, then appends every well-formed extra entry. Malformed
/// entries (containing `/`, `@`, whitespace, or `..`) are dropped with a
/// warning. Duplicates of `github.com` are skipped.
pub(super) fn parse_trusted_github_hosts(raw: Option<String>) -> Vec<String> {
    let mut hosts = vec!["github.com".to_string()];
    let Some(raw) = raw else { return hosts };
    for entry in raw.split(',') {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Reject malformed entries: must be a bare host (no scheme, no path,
        // no `@`/userinfo, no `..`). Defense against operator misconfig
        // injecting a path-traversal host or credential into the env var.
        if trimmed.contains('/')
            || trimmed.contains('@')
            || trimmed.chars().any(char::is_whitespace)
            || trimmed.contains("..")
        {
            // Do NOT log the raw value: a misconfigured env entry could carry
            // a credential (e.g. `https://oauth2:<token>@host/...`) that we
            // must not write to logs. Surface only the rejection reason and
            // the byte length so operators can locate the problem entry.
            warn!(
                "Ignoring malformed entry in EVERRUNS_DAYTONA_GITHUB_TRUSTED_HOSTS \
                 (entry must be a bare hostname; contains one of `/`, `@`, whitespace, or `..`). \
                 Length: {} bytes",
                trimmed.len()
            );
            continue;
        }
        // Strip optional `:port` for normalization; the matcher already
        // tolerates ports but storing without them keeps the list tidy.
        // Use ASCII-only lowercasing — hostnames are ASCII, and this stays
        // consistent with `eq_ignore_ascii_case` used in matching.
        let normalized = trimmed
            .split(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if normalized.is_empty() || normalized == "github.com" {
            continue;
        }
        hosts.push(normalized);
    }
    hosts
}

/// Extract "owner/repo" from a git URL. Returns `Some("owner/repo")` for:
/// - `"owner/repo"` shorthand
/// - `"https://github.com/owner/repo"` or `"https://github.com/owner/repo.git"`
/// - `"git@github.com:owner/repo.git"`
///
/// Returns `None` if the URL doesn't match any recognized pattern.
pub(super) fn extract_owner_repo(url: &str) -> Option<String> {
    // Shorthand: "owner/repo" (no protocol, no spaces, exactly one slash)
    if !url.contains("://") && !url.starts_with("git@") && url.contains('/') && !url.contains(' ') {
        let trimmed = url.trim_end_matches(".git");
        let parts: Vec<&str> = trimmed.splitn(3, '/').collect();
        if parts.len() == 2
            && is_valid_owner_repo_segment(parts[0])
            && is_valid_owner_repo_segment(parts[1])
        {
            return Some(trimmed.to_string());
        }
    }

    // HTTPS: "https://github.com/owner/repo" or "https://github.com/owner/repo.git"
    if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    {
        // Skip the host (e.g. "github.com/owner/repo.git" → "owner/repo.git")
        if let Some(path) = rest.split_once('/').map(|(_, p)| p) {
            let path = path.trim_end_matches(".git").trim_end_matches('/');
            let parts: Vec<&str> = path.splitn(3, '/').collect();
            if parts.len() == 2
                && is_valid_owner_repo_segment(parts[0])
                && is_valid_owner_repo_segment(parts[1])
            {
                return Some(path.to_string());
            }
        }
    }

    // SSH: "git@github.com:owner/repo.git"
    if let Some(rest) = url.strip_prefix("git@")
        && let Some(path) = rest.split_once(':').map(|(_, p)| p)
    {
        let path = path.trim_end_matches(".git").trim_end_matches('/');
        let parts: Vec<&str> = path.splitn(3, '/').collect();
        if parts.len() == 2
            && is_valid_owner_repo_segment(parts[0])
            && is_valid_owner_repo_segment(parts[1])
        {
            return Some(path.to_string());
        }
    }

    None
}

fn is_valid_owner_repo_segment(segment: &str) -> bool {
    !segment.is_empty() && segment != "." && segment != ".."
}
