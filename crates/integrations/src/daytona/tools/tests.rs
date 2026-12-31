use super::exec::ScopedSandboxPath;
use super::git::{
    extract_owner_repo, is_trusted_github_https_host, normalize_repo_url,
    parse_trusted_github_hosts, shell_escape,
};
use super::*;
use serde_json::json;

// ========================================================================
// Mock SessionStorageStore for integration tests
// ========================================================================

use everruns_contracts::error::Result;
use everruns_contracts::runtime::mcp_server::McpServerActsAs;
use everruns_contracts::runtime::{GitHubAccess, McpResolvedCredential};
use everruns_contracts::runtime::{
    connection_services::UserConnectionResolver, session_services::KeyInfo,
    session_services::SecretInfo, session_services::SessionStorageStore,
};
use everruns_contracts::typed_id::SessionId;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;

/// In-memory mock of SessionStorageStore for testing.
struct MockStorageStore {
    secrets: Mutex<HashMap<String, String>>,
}

impl MockStorageStore {
    fn new() -> Self {
        Self {
            secrets: Mutex::new(HashMap::new()),
        }
    }

    /// Pre-seed a secret for a given session.
    async fn seed_secret(&self, session_id: SessionId, name: &str, value: &str) {
        let key = format!("{}:{}", session_id, name);
        self.secrets.lock().await.insert(key, value.to_string());
    }
}

#[async_trait]
impl SessionStorageStore for MockStorageStore {
    async fn set_value(&self, _session_id: SessionId, _key: &str, _value: &str) -> Result<()> {
        Ok(())
    }
    async fn get_value(&self, _session_id: SessionId, _key: &str) -> Result<Option<String>> {
        Ok(None)
    }
    async fn delete_value(&self, _session_id: SessionId, _key: &str) -> Result<bool> {
        Ok(false)
    }
    async fn list_keys(&self, _session_id: SessionId) -> Result<Vec<KeyInfo>> {
        Ok(vec![])
    }
    async fn set_secret(&self, session_id: SessionId, name: &str, value: &str) -> Result<()> {
        let key = format!("{session_id}:{name}");
        self.secrets.lock().await.insert(key, value.to_string());
        Ok(())
    }
    async fn get_secret(&self, session_id: SessionId, name: &str) -> Result<Option<String>> {
        let key = format!("{session_id}:{name}");
        Ok(self.secrets.lock().await.get(&key).cloned())
    }
    async fn delete_secret(&self, session_id: SessionId, name: &str) -> Result<bool> {
        let key = format!("{session_id}:{name}");
        Ok(self.secrets.lock().await.remove(&key).is_some())
    }
    async fn list_secrets(&self, session_id: SessionId) -> Result<Vec<SecretInfo>> {
        let prefix = format!("{session_id}:");
        let secrets = self.secrets.lock().await;
        Ok(secrets
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .map(|k| SecretInfo {
                name: k.strip_prefix(&prefix).unwrap_or(k).to_string(),
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            })
            .collect())
    }
}

/// Mock connection resolver that returns a fixed token for all providers.
struct MockConnectionResolver {
    token: Option<String>,
}

#[async_trait]
impl UserConnectionResolver for MockConnectionResolver {
    async fn get_connection_token(
        &self,
        _session_id: SessionId,
        _provider: &str,
    ) -> Result<Option<String>> {
        Ok(self.token.clone())
    }

    async fn get_github_token(
        &self,
        _session_id: SessionId,
        _access: &GitHubAccess,
    ) -> Result<Option<McpResolvedCredential>> {
        Ok(self
            .token
            .clone()
            .map(|token| McpResolvedCredential::unscoped(token, McpServerActsAs::Service)))
    }
}

/// Mock connection resolver that returns tokens only for specific providers.
struct ProviderAwareResolver {
    tokens: std::collections::HashMap<String, String>,
}

impl ProviderAwareResolver {
    fn daytona_only(api_key: &str) -> Self {
        let mut tokens = std::collections::HashMap::new();
        tokens.insert("daytona".to_string(), api_key.to_string());
        Self { tokens }
    }
}

#[async_trait]
impl UserConnectionResolver for ProviderAwareResolver {
    async fn get_connection_token(
        &self,
        _session_id: SessionId,
        provider: &str,
    ) -> Result<Option<String>> {
        Ok(self.tokens.get(provider).cloned())
    }
}

#[tokio::test]
async fn test_create_sandbox_without_context() {
    let tool = DaytonaCreateSandboxTool;
    let result = tool.execute(json!({})).await;
    assert!(
        matches!(result, ToolExecutionResult::ToolError(msg) if msg.contains("requires context"))
    );
}

// --- Git credentials tool tests ---

// --- Git clone tool tests ---

// --- Session path normalization tests ---

#[test]
fn test_normalize_session_path_workspace() {
    assert_eq!(normalize_session_path("/workspace"), "/");
}

#[test]
fn test_normalize_session_path_workspace_subpath() {
    assert_eq!(
        normalize_session_path("/workspace/reports/chat"),
        "/reports/chat"
    );
}

#[test]
fn test_normalize_session_path_no_prefix() {
    assert_eq!(normalize_session_path("/reports/chat"), "/reports/chat");
}

#[test]
fn test_normalize_session_path_root() {
    assert_eq!(normalize_session_path("/"), "/");
}

// --- Git URL normalization tests ---

#[test]
fn test_normalize_repo_url_shorthand() {
    assert_eq!(
        normalize_repo_url("user/repo"),
        "https://github.com/user/repo.git"
    );
}

#[test]
fn test_normalize_repo_url_https() {
    let url = "https://github.com/user/repo.git";
    assert_eq!(normalize_repo_url(url), url);
}

#[test]
fn test_normalize_repo_url_ssh() {
    let url = "git@github.com:user/repo.git";
    assert_eq!(normalize_repo_url(url), url);
}

#[test]
fn test_shell_escape_with_single_quote() {
    assert_eq!(shell_escape("it's"), "'it'\\''s'");
}

#[test]
fn test_normalize_repo_url_bare_word() {
    // Single word without slash — returned as-is
    assert_eq!(normalize_repo_url("something"), "something");
}

#[test]
fn test_is_trusted_github_https_host_accepts_github_com_by_default() {
    let hosts = vec!["github.com".to_string()];
    assert!(is_trusted_github_https_host(
        "github.com/user/repo.git",
        &hosts
    ));
    assert!(is_trusted_github_https_host(
        "github.com:443/user/repo.git",
        &hosts
    ));
    assert!(is_trusted_github_https_host(
        "GITHUB.COM/user/repo.git",
        &hosts
    ));
}

#[test]
fn test_is_trusted_github_https_host_rejects_non_github_hosts() {
    let hosts = vec!["github.com".to_string()];
    assert!(!is_trusted_github_https_host(
        "evil.example.com/user/repo.git",
        &hosts
    ));
    assert!(!is_trusted_github_https_host(
        "github.com.evil.example/user/repo.git",
        &hosts
    ));
    // Lookalike that prior implementation would reject — verify this
    // remains rejected when only `github.com` is trusted.
    assert!(!is_trusted_github_https_host(
        "github.example.com/user/repo.git",
        &hosts
    ));
}

#[test]
fn test_is_trusted_github_https_host_accepts_enterprise_hosts() {
    // Operator-configured allowlist with public + enterprise hosts.
    let hosts = vec![
        "github.com".to_string(),
        "github.acme.com".to_string(),
        "git.internal.corp".to_string(),
    ];
    assert!(is_trusted_github_https_host(
        "github.com/owner/repo.git",
        &hosts
    ));
    assert!(is_trusted_github_https_host(
        "github.acme.com/owner/repo.git",
        &hosts
    ));
    assert!(is_trusted_github_https_host(
        "git.internal.corp/owner/repo.git",
        &hosts
    ));
    // Case-insensitive match.
    assert!(is_trusted_github_https_host(
        "GITHUB.ACME.COM/owner/repo.git",
        &hosts
    ));
}

#[test]
fn test_is_trusted_github_https_host_rejects_lookalikes_with_enterprise_allowlist() {
    // Even with multiple trusted hosts configured, lookalikes are rejected.
    let hosts = vec!["github.com".to_string(), "github.acme.com".to_string()];
    // Subdomain prefix attack — `evil-github.acme.com` is not exactly
    // `github.acme.com`.
    assert!(!is_trusted_github_https_host(
        "evil-github.acme.com/owner/repo.git",
        &hosts
    ));
    // Suffix-confusion attack — `github.acme.com.evil.example` is rejected.
    assert!(!is_trusted_github_https_host(
        "github.acme.com.evil.example/owner/repo.git",
        &hosts
    ));
    // Empty allowlist rejects everything.
    assert!(!is_trusted_github_https_host(
        "github.com/owner/repo.git",
        &[]
    ));
}

#[test]
fn test_is_trusted_github_https_host_rejects_empty_url() {
    let hosts = vec!["github.com".to_string()];
    assert!(!is_trusted_github_https_host("", &hosts));
    assert!(!is_trusted_github_https_host("/", &hosts));
}

#[test]
fn test_parse_trusted_github_hosts_default() {
    // No env var: only github.com.
    assert_eq!(parse_trusted_github_hosts(None), vec!["github.com"]);
    assert_eq!(
        parse_trusted_github_hosts(Some(String::new())),
        vec!["github.com"]
    );
    assert_eq!(
        parse_trusted_github_hosts(Some(",,".to_string())),
        vec!["github.com"]
    );
}

#[test]
fn test_parse_trusted_github_hosts_appends_enterprise_hosts() {
    let hosts = parse_trusted_github_hosts(Some("github.acme.com, git.internal.corp ".to_string()));
    assert_eq!(
        hosts,
        vec![
            "github.com".to_string(),
            "github.acme.com".to_string(),
            "git.internal.corp".to_string(),
        ]
    );
}

#[test]
fn test_parse_trusted_github_hosts_normalizes_case_and_port() {
    let hosts =
        parse_trusted_github_hosts(Some("GITHUB.ACME.COM:8443, Git.Internal.Corp".to_string()));
    assert_eq!(
        hosts,
        vec![
            "github.com".to_string(),
            "github.acme.com".to_string(),
            "git.internal.corp".to_string(),
        ]
    );
}

#[test]
fn test_parse_trusted_github_hosts_rejects_malformed_entries() {
    // Path, scheme, userinfo, traversal, whitespace are all dropped; the
    // default `github.com` floor remains. Operator misconfig cannot
    // silently inject a credential or a redirect target.
    let hosts = parse_trusted_github_hosts(Some(
        "https://evil.example, user@github.com, ../traversal, host with space, github.acme.com"
            .to_string(),
    ));
    assert_eq!(
        hosts,
        vec!["github.com".to_string(), "github.acme.com".to_string(),]
    );
}

#[test]
fn test_parse_trusted_github_hosts_dedupes_default() {
    // Operator listing github.com explicitly should not double-add it.
    let hosts =
        parse_trusted_github_hosts(Some("github.com, GitHub.com, github.acme.com".to_string()));
    assert_eq!(
        hosts,
        vec!["github.com".to_string(), "github.acme.com".to_string(),]
    );
}

// --- extract_owner_repo tests ---

#[test]
fn test_extract_owner_repo_shorthand() {
    assert_eq!(
        extract_owner_repo("user/repo"),
        Some("user/repo".to_string())
    );
}

#[test]
fn test_extract_owner_repo_https() {
    assert_eq!(
        extract_owner_repo("https://github.com/user/repo"),
        Some("user/repo".to_string())
    );
}

#[test]
fn test_extract_owner_repo_https_git_suffix() {
    assert_eq!(
        extract_owner_repo("https://github.com/user/repo.git"),
        Some("user/repo".to_string())
    );
}

#[test]
fn test_extract_owner_repo_ssh() {
    assert_eq!(
        extract_owner_repo("git@github.com:user/repo.git"),
        Some("user/repo".to_string())
    );
}

#[test]
fn test_daytona_api_call_scoped_sandbox_path_collection() {
    assert_eq!(
        DaytonaApiCallTool::scoped_sandbox_path("/sandbox"),
        Some(ScopedSandboxPath::SandboxCollection)
    );
}

#[test]
fn test_daytona_api_call_normalizes_paths_for_scope() {
    assert_eq!(
        DaytonaApiCallTool::normalize_api_path("//sandbox//sb_test//files/?raw=1"),
        "/sandbox/sb_test/files"
    );
}

#[test]
fn test_daytona_api_call_scoped_sandbox_path_management() {
    assert_eq!(
        DaytonaApiCallTool::scoped_sandbox_path("/sandbox/sb_test/files"),
        Some(ScopedSandboxPath::Sandbox("sb_test"))
    );
}

#[test]
fn test_daytona_api_call_scoped_sandbox_path_toolbox() {
    assert_eq!(
        DaytonaApiCallTool::scoped_sandbox_path("/toolbox/sb_test/process/execute"),
        Some(ScopedSandboxPath::Toolbox("sb_test"))
    );
}

#[test]
fn test_daytona_api_call_filters_sandbox_list() {
    let filtered = DaytonaApiCallTool::filter_owned_sandboxes(
        json!([
            {"id": "sb_owned", "state": "started"},
            {"id": "sb_other", "state": "started"}
        ]),
        &HashSet::from(["sb_owned".to_string()]),
    );
    assert_eq!(
        filtered,
        json!([
            {"id": "sb_owned", "state": "started"}
        ])
    );
}

#[test]
fn test_v2_api_call_scope_filters_new_collection_shape() {
    for path in ["/sandboxes", "/sandboxes/search"] {
        assert_eq!(
            DaytonaApiCallTool::scoped_sandbox_path(path),
            Some(ScopedSandboxPath::SandboxCollection)
        );
    }
    assert_eq!(
        DaytonaApiCallTool::scoped_sandbox_path("/sandboxes/sbx_owned/network-policy"),
        Some(ScopedSandboxPath::Sandbox("sbx_owned"))
    );
    let filtered = DaytonaApiCallTool::filter_owned_sandboxes(
        json!({"sandboxes":[{"id":"sbx_owned"},{"id":"sbx_other"}],"total":2,"total_relation":"eq","next_cursor":null}),
        &HashSet::from(["sbx_owned".to_string()]),
    );
    assert_eq!(
        filtered,
        json!({"sandboxes":[{"id":"sbx_owned"}],"next_cursor":null})
    );
}

#[test]
fn test_extract_owner_repo_bare_word() {
    assert_eq!(extract_owner_repo("something"), None);
}

#[test]
fn test_extract_owner_repo_with_spaces() {
    assert_eq!(extract_owner_repo("user /repo"), None);
}

#[test]
fn test_extract_owner_repo_rejects_traversal_segments() {
    assert_eq!(extract_owner_repo("../repo"), None);
    assert_eq!(extract_owner_repo("user/.."), None);
    assert_eq!(extract_owner_repo("https://github.com/../repo"), None);
    assert_eq!(extract_owner_repo("git@github.com:user/../.git"), None);
}

// ========================================================================
// Git credentials tool - context-aware integration tests
// ========================================================================

#[tokio::test]
async fn test_git_credentials_missing_sandbox_id() {
    let tool = DaytonaGitCredentialsTool;
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    let context = ToolContext::with_storage_store(session_id, store);
    let result = tool.execute_with_context(json!({}), &context).await;
    match result {
        ToolExecutionResult::ToolError(msg) => {
            assert!(
                msg.contains("Missing required parameter"),
                "Expected missing param error, got: {msg}"
            );
        }
        _ => panic!("Expected ToolError for missing sandbox_id"),
    }
}

#[tokio::test]
async fn test_git_credentials_no_api_key() {
    let tool = DaytonaGitCredentialsTool;
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    // No connection resolver — API key cannot be resolved
    let context = ToolContext::with_storage_store(session_id, store);
    let result = tool
        .execute_with_context(json!({"sandbox_id": "sb_test"}), &context)
        .await;
    match result {
        ToolExecutionResult::ConnectionRequired { provider, .. } => {
            assert_eq!(provider, "daytona");
        }
        _ => panic!("Expected ConnectionRequired for missing API key, got: {result:?}"),
    }
}

#[tokio::test]
async fn test_git_credentials_no_sandbox_state() {
    let tool = DaytonaGitCredentialsTool;
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    // Connection resolver provides Daytona API key but no sandbox state
    let resolver = Arc::new(ProviderAwareResolver::daytona_only("test_key"));
    let context =
        ToolContext::with_storage_store(session_id, store).with_connection_resolver(resolver);
    let result = tool
        .execute_with_context(json!({"sandbox_id": "sb_test"}), &context)
        .await;
    match result {
        ToolExecutionResult::ToolError(msg) => {
            assert!(
                msg.contains("not found"),
                "Expected sandbox not found error, got: {msg}"
            );
        }
        _ => panic!("Expected ToolError for missing sandbox state"),
    }
}

#[tokio::test]
async fn test_git_credentials_no_github_token() {
    let tool = DaytonaGitCredentialsTool;
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    // Seed sandbox state
    let state = SandboxState {
        sandbox_id: "sb_test".to_string(),
        workspace_path: "/home/daytona".to_string(),
        started_at: "2026-01-01T00:00:00Z".to_string(),
    };
    store
        .seed_secret(
            session_id,
            "daytona_sandbox:sb_test",
            &serde_json::to_string(&state).unwrap(),
        )
        .await;
    // Daytona API key via connection resolver, but no GitHub token
    let resolver = Arc::new(ProviderAwareResolver::daytona_only("test_key"));
    let context =
        ToolContext::with_storage_store(session_id, store).with_connection_resolver(resolver);
    let result = tool
        .execute_with_context(json!({"sandbox_id": "sb_test"}), &context)
        .await;
    match result {
        ToolExecutionResult::ToolError(msg) => {
            assert!(
                msg.contains("No GitHub credentials"),
                "Expected no credentials error, got: {msg}"
            );
            // Should suggest Settings > Connections
            assert!(
                msg.contains("Settings > Connections"),
                "Expected connection hint, got: {msg}"
            );
        }
        _ => panic!("Expected ToolError for missing GitHub token"),
    }
}

#[tokio::test]
async fn test_git_credentials_with_github_token_secret() {
    // When GITHUB_TOKEN session secret is set, the tool should attempt to
    // upload credentials. It will fail because the Daytona API is not
    // reachable, but the token resolution should succeed.
    let tool = DaytonaGitCredentialsTool;
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    let state = SandboxState {
        sandbox_id: "sb_test".to_string(),
        workspace_path: "/home/daytona".to_string(),
        started_at: "2026-01-01T00:00:00Z".to_string(),
    };
    store
        .seed_secret(
            session_id,
            "daytona_sandbox:sb_test",
            &serde_json::to_string(&state).unwrap(),
        )
        .await;
    store
        .seed_secret(session_id, "GITHUB_TOKEN", "ghp_test_token_123")
        .await;
    // Daytona API key via connection resolver (but not GitHub — that comes from secret)
    let resolver = Arc::new(ProviderAwareResolver::daytona_only("test_key"));
    let context =
        ToolContext::with_storage_store(session_id, store).with_connection_resolver(resolver);
    let result = tool
        .execute_with_context(json!({"sandbox_id": "sb_test"}), &context)
        .await;
    // Should fail at HTTP call (no real Daytona API), not at token resolution
    if let ToolExecutionResult::ToolError(msg) = result {
        assert!(
            !msg.contains("No GitHub credentials"),
            "Token should have been resolved from GITHUB_TOKEN secret, got: {msg}"
        );
        // Should fail with connection/upload error (not auth error)
        assert!(
            msg.contains("Failed to write credentials file"),
            "Expected HTTP failure, got: {msg}"
        );
    }
}

#[tokio::test]
async fn test_git_credentials_no_storage_store() {
    let tool = DaytonaGitCredentialsTool;
    let session_id = SessionId::new();
    // No storage store at all — get_api_key() returns ConnectionRequired
    let context = ToolContext::new(session_id);
    let result = tool
        .execute_with_context(json!({"sandbox_id": "sb_test"}), &context)
        .await;
    match result {
        ToolExecutionResult::ConnectionRequired { provider, .. } => {
            assert_eq!(provider, "daytona");
        }
        _ => panic!("Expected ConnectionRequired for missing API key, got: {result:?}"),
    }
}

// ========================================================================
// Git clone tool - context-aware integration tests
// ========================================================================

#[tokio::test]
async fn test_git_clone_missing_repo_url() {
    let tool = DaytonaGitCloneTool;
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    let context = ToolContext::with_storage_store(session_id, store);
    let result = tool
        .execute_with_context(json!({"sandbox_id": "sb_test"}), &context)
        .await;
    match result {
        ToolExecutionResult::ToolError(msg) => {
            assert!(
                msg.contains("Missing required parameter"),
                "Expected missing param error, got: {msg}"
            );
        }
        _ => panic!("Expected ToolError for missing repo_url"),
    }
}

// ========================================================================
// get_github_token helper tests
// ========================================================================

#[tokio::test]
async fn test_get_github_token_prefers_connection_resolver() {
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    store
        .seed_secret(session_id, "GITHUB_TOKEN", "fallback_token")
        .await;
    let resolver = Arc::new(MockConnectionResolver {
        token: Some("preferred_token".to_string()),
    });
    let context =
        ToolContext::with_storage_store(session_id, store).with_connection_resolver(resolver);
    let token = get_github_token(&context, None).await;
    assert_eq!(token, Some("preferred_token".to_string()));
}

#[tokio::test]
async fn test_get_github_token_falls_back_to_secret() {
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    store
        .seed_secret(session_id, "GITHUB_TOKEN", "secret_token")
        .await;
    // No connection resolver
    let context = ToolContext::with_storage_store(session_id, store);
    let token = get_github_token(&context, None).await;
    assert_eq!(token, Some("secret_token".to_string()));
}

#[tokio::test]
async fn test_get_github_token_returns_none_when_empty() {
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    let resolver = Arc::new(MockConnectionResolver { token: None });
    let context =
        ToolContext::with_storage_store(session_id, store).with_connection_resolver(resolver);
    let token = get_github_token(&context, None).await;
    assert_eq!(token, None);
}

#[tokio::test]
async fn test_get_github_token_skips_empty_connection_token() {
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    store
        .seed_secret(session_id, "GITHUB_TOKEN", "fallback")
        .await;
    // Resolver returns empty string — should fall through
    let resolver = Arc::new(MockConnectionResolver {
        token: Some("".to_string()),
    });
    let context =
        ToolContext::with_storage_store(session_id, store).with_connection_resolver(resolver);
    let token = get_github_token(&context, None).await;
    assert_eq!(token, Some("fallback".to_string()));
}

#[test]
fn test_exit_code_hint_signals() {
    assert!(exit_code_hint(0).is_none());
    assert!(exit_code_hint(1).is_none());
    assert!(exit_code_hint(137).unwrap().contains("SIGKILL"));
    assert!(exit_code_hint(139).unwrap().contains("SIGSEGV"));
    assert!(exit_code_hint(141).unwrap().contains("SIGPIPE"));
    assert!(exit_code_hint(143).unwrap().contains("SIGTERM"));
    assert!(exit_code_hint(126).unwrap().contains("not executable"));
    assert!(exit_code_hint(127).unwrap().contains("not found"));
    // Generic signal range
    assert!(exit_code_hint(130).unwrap().contains("signal"));
    // Outside signal range
    assert!(exit_code_hint(200).is_none());
}

#[test]
fn test_build_exec_tool_result_omits_unknown_cwd_and_uses_total_lines() {
    let result = super::super::state::ExecResult {
        stdout: "line one\nline two\n".to_string(),
        stderr: "warning\n".to_string(),
        result: "line one\nline two\nwarning\n".to_string(),
        exit_code: 0,
    };

    let output = build_exec_tool_result("sb_test", None, &result, "normal");
    match output {
        ToolExecutionResult::Success(value) => {
            assert_eq!(value["sandbox_id"], "sb_test");
            assert_eq!(value["stdout"], "line one\nline two\n");
            assert_eq!(value["stderr"], "warning\n");
            assert_eq!(value["total_lines"], 2);
            assert!(value.get("cwd").is_none(), "cwd should be omitted");
            assert!(value.get("stdout_lines").is_none());
            assert!(value.get("stderr_lines").is_none());
        }
        other => panic!("Expected Success, got {other:?}"),
    }
}

// ========================================================================
// DaytonaApiCallTool tests
// ========================================================================

#[tokio::test]
async fn test_api_call_missing_method() {
    let tool = DaytonaApiCallTool;
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    let resolver = Arc::new(ProviderAwareResolver::daytona_only("test_key"));
    let context =
        ToolContext::with_storage_store(session_id, store).with_connection_resolver(resolver);
    let result = tool
        .execute_with_context(json!({"path": "/sandbox"}), &context)
        .await;
    assert!(
        matches!(result, ToolExecutionResult::ToolError(msg) if msg.contains("Missing required parameter"))
    );
}

#[tokio::test]
async fn test_api_call_missing_path() {
    let tool = DaytonaApiCallTool;
    let session_id = SessionId::new();
    let store = Arc::new(MockStorageStore::new());
    let resolver = Arc::new(ProviderAwareResolver::daytona_only("test_key"));
    let context =
        ToolContext::with_storage_store(session_id, store).with_connection_resolver(resolver);
    let result = tool
        .execute_with_context(json!({"method": "GET"}), &context)
        .await;
    assert!(
        matches!(result, ToolExecutionResult::ToolError(msg) if msg.contains("Missing required parameter"))
    );
}

// ========================================================================
// Tool narration
// ========================================================================

use everruns_contracts::runtime::tool_narration::{ToolNarrationContext, ToolNarrationPhase};
use everruns_contracts::tool_types::ToolCall;

fn narrate(tool: &dyn Tool, arguments: Value, phase: ToolNarrationPhase) -> Option<String> {
    let call = ToolCall {
        id: "call-1".to_string(),
        name: tool.name().to_string(),
        arguments,
    };
    tool.narrate(&call, phase, None, ToolNarrationContext::default())
}

#[test]
fn test_narrate_read_file_uses_basename() {
    let tool = DaytonaReadFileTool;
    assert_eq!(
        narrate(
            &tool,
            json!({"sandbox_id": "s", "path": "/home/daytona/main.py"}),
            ToolNarrationPhase::Completed
        )
        .as_deref(),
        Some("Read main.py")
    );
}

#[test]
fn test_narrate_manage_sandbox_labels_action() {
    let tool = DaytonaManageSandboxTool;
    assert_eq!(
        narrate(
            &tool,
            json!({"sandbox_id": "s", "action": "stop"}),
            ToolNarrationPhase::Started
        )
        .as_deref(),
        Some("Managing sandbox: stop")
    );
    // No action arg -> bare verb fallback.
    assert_eq!(
        narrate(&tool, json!({}), ToolNarrationPhase::Failed).as_deref(),
        Some("Failed to manage sandbox")
    );
}

#[test]
fn test_narrate_git_clone_strips_credentials() {
    let tool = DaytonaGitCloneTool;
    // url_display strips scheme + userinfo, keeping host/path.
    assert_eq!(
        narrate(
            &tool,
            json!({"sandbox_id": "s", "repo_url": "https://oauth2:secret@github.com/owner/repo.git"}),
            ToolNarrationPhase::Started
        )
        .as_deref(),
        Some("Cloning repository: github.com/owner/repo.git")
    );
    // No url arg -> bare verb fallback.
    assert_eq!(
        narrate(&tool, json!({}), ToolNarrationPhase::Completed).as_deref(),
        Some("Cloned repository")
    );
}

#[test]
fn test_narrate_git_credentials_never_renders_args() {
    let tool = DaytonaGitCredentialsTool;
    assert_eq!(
        narrate(
            &tool,
            json!({"sandbox_id": "super-secret"}),
            ToolNarrationPhase::Started
        )
        .as_deref(),
        Some("Configuring git credentials")
    );
}

#[test]
fn test_narrate_api_call_truncates_path() {
    let tool = DaytonaApiCallTool;
    let long_path = format!("/toolbox/{}/files", "x".repeat(80));
    let narration = narrate(
        &tool,
        json!({"method": "GET", "path": long_path}),
        ToolNarrationPhase::Started,
    )
    .unwrap();
    assert!(narration.starts_with("Calling Daytona API: /toolbox/"));
    assert!(narration.ends_with("..."));
}
