//! Per-agent GitHub Apps: manifest creation, installation, and token minting.
//!
//! Design decisions:
//! - **One GitHub credential per agent.** "Connect GitHub" on an agent
//!   identity creates a GitHub App for that agent and installs it on the repos
//!   the user picks. The identity's `github` connection is then the only GitHub
//!   credential its sessions use: native GitHub tools, git, MCP servers bound
//!   to the connection, and GitHub-driven triggers all resolve through it.
//! - **Clicks, not copied secrets.** GitHub's App manifest flow returns the
//!   App's id, private key, client secret and webhook secret to our callback,
//!   so no one pastes a credential. Mirrors the Slack one-click install
//!   decision: one App per
//!   agent keeps a distinct bot identity (`<agent>[bot]`) and needs no operator
//!   setup on self-hosted deployments.
//! - **The App row id is in every GitHub-facing URL** (webhook, setup), so
//!   GitHub callbacks resolve their App without a lookup by untrusted input,
//!   and a setup callback can only ever bind installations of that one App
//!   (verified with the App's own JWT).
//! - Browser round trips carry an encrypted, expiring [`SetupState`] bound to
//!   the user who started the flow, instead of server-side pending rows.

use anyhow::{Context, Result, bail};
use base64::Engine;
use chrono::Utc;
use everruns_contracts::error_causes::WithCauses as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::github_installation_token::InstallationToken;
use crate::storage::EncryptionService;

/// Connection provider an agent App's installation is stored under.
pub const GITHUB_PROVIDER: &str = "github";
/// Connection type of an agent App's installation.
pub const GITHUB_APP_CONNECTION_TYPE: &str = "github_app";
/// Connection type of a shared Everruns App installation an org admin linked,
/// on the org's link row and on every agent row that chose it (D3).
pub const EVERRUNS_APP_CONNECTION_TYPE: &str = "everruns_app";

/// How long a started connect flow stays valid.
const SETUP_STATE_TTL_SECONDS: i64 = 60 * 60;

/// Permissions every agent App requests. Contents and metadata are read-only;
/// pull requests and issues are writable so the agent can comment. Actions and
/// checks are read-only so CI results can trigger the agent
/// (knowledge/runtime-resources/proactive-agents.md, D1).
pub fn default_permissions() -> Value {
    json!({
        "actions": "read",
        "checks": "read",
        "contents": "read",
        "metadata": "read",
        "pull_requests": "write",
        "issues": "write",
    })
}

/// What an agent does on GitHub beyond reading and commenting, which decides
/// the write permissions its App asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppNeeds {
    /// Its `repositories` capability lets it push: a writable repository, or
    /// leave to add one.
    pub pushes_code: bool,
    /// Its `github` capability lets it merge pull requests. GitHub's merge
    /// endpoint needs Contents write, so a merging agent asks for it even when
    /// it never pushes. An agent trusted to merge green work may also re-run
    /// that work's failed CI jobs, so its App asks for Actions write instead
    /// of read. Merging a pull request that edits `.github/workflows/` also
    /// needs Workflows write: without it GitHub refuses the merge with a 403,
    /// so a merging agent asks for it too.
    pub reruns_ci: bool,
    /// A GitHub MCP server acting as the agent exposes Dependabot alert tools.
    pub reads_dependabot_alerts: bool,
    /// A GitHub MCP server acting as the agent exposes code scanning tools.
    pub reads_code_scanning_alerts: bool,
    /// A GitHub MCP server acting as the agent exposes secret scanning tools.
    pub reads_secret_scanning_alerts: bool,
}

impl AppNeeds {
    /// Fold in the tools of a GitHub MCP server that acts as the agent, so the
    /// App asks for the read permissions those tools call with. Tool names are
    /// the official GitHub MCP server's (`list_dependabot_alerts`, ...).
    pub fn add_mcp_tools<'a>(&mut self, tools: impl IntoIterator<Item = &'a str>) {
        for tool in tools {
            let tool = tool.to_ascii_lowercase();
            self.reads_dependabot_alerts |= tool.contains("dependabot");
            self.reads_code_scanning_alerts |= tool.contains("code_scanning");
            self.reads_secret_scanning_alerts |= tool.contains("secret_scanning");
        }
    }

    /// Merge another agent's needs (agents sharing one identity share an App).
    pub fn merge(&mut self, other: AppNeeds) {
        self.pushes_code |= other.pushes_code;
        self.reruns_ci |= other.reruns_ci;
        self.reads_dependabot_alerts |= other.reads_dependabot_alerts;
        self.reads_code_scanning_alerts |= other.reads_code_scanning_alerts;
        self.reads_secret_scanning_alerts |= other.reads_secret_scanning_alerts;
    }
}

/// Permissions an agent's App requests. Contents becomes writable only for an
/// agent that pushes code or merges, and Actions only for one that merges: every other
/// agent keeps a read-only App, so a reviewer bot never gains push or CI
/// rights it does not use.
pub fn agent_permissions(needs: AppNeeds) -> Value {
    let mut permissions = default_permissions();
    if needs.pushes_code {
        permissions["contents"] = json!("write");
    }
    if needs.reruns_ci {
        // PUT /pulls/{n}/merge is refused with 403 without Contents write.
        permissions["contents"] = json!("write");
        permissions["actions"] = json!("write");
        permissions["workflows"] = json!("write");
    }
    if needs.reads_dependabot_alerts {
        permissions["vulnerability_alerts"] = json!("read");
    }
    if needs.reads_code_scanning_alerts {
        permissions["security_events"] = json!("read");
    }
    if needs.reads_secret_scanning_alerts {
        permissions["secret_scanning_alerts"] = json!("read");
    }
    permissions
}

/// Webhook events every agent App subscribes to.
pub const DEFAULT_EVENTS: &[&str] = &[
    "push",
    "pull_request",
    "issue_comment",
    "issues",
    "workflow_run",
    "check_suite",
];

/// `name:level` pairs, sorted and comma-joined, as stored in a GitHub App
/// connection's `scopes`. `None` when the installation grants nothing.
pub fn scopes_from_permissions(permissions: &Value) -> Option<String> {
    permissions
        .as_object()
        .map(|permissions| {
            let mut scopes: Vec<String> = permissions
                .iter()
                .map(|(name, level)| format!("{name}:{}", level.as_str().unwrap_or("?")))
                .collect();
            scopes.sort();
            scopes.join(",")
        })
        .filter(|scopes| !scopes.is_empty())
}

/// Permissions an installation lacks compared with what new Apps request, as
/// `name:level`. An App created before a permission was added keeps its old
/// set until its owner updates it on GitHub and the installation accepts.
pub fn missing_permissions(scopes: Option<&str>, needs: AppNeeds) -> Vec<String> {
    let granted: std::collections::HashMap<&str, &str> = scopes
        .unwrap_or_default()
        .split(',')
        .filter_map(|scope| scope.trim().split_once(':'))
        .collect();
    let rank = |level: &str| match level {
        "write" | "admin" => 2,
        "read" => 1,
        _ => 0,
    };
    let mut missing: Vec<String> = agent_permissions(needs)
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, level)| {
            let wanted = level.as_str().unwrap_or("read");
            let have = granted.get(name.as_str()).copied().unwrap_or("");
            (rank(have) < rank(wanted)).then(|| format!("{name}:{wanted}"))
        })
        .collect();
    missing.sort();
    missing
}

/// The permissions a session's token is minted with: what the installation
/// grants (`installation_scopes`, as stored), cut down to what the session's
/// agent needs (`ceiling`, from [`agent_permissions`]) and, when the use asked
/// for specific permissions, to those.
///
/// Decision (hostile-input protection part 3, 2026-12-08): agents that share
/// an identity share its App, so before this every session got the union of
/// all those agents' rights; a review-only coordinator held its developer's
/// push and workflow rights. The ceiling never asks for more than the
/// installation grants, because GitHub refuses to mint a token that does.
/// `None` when the installation's grants are unknown: the caller keeps the
/// requested scope rather than guess.
pub fn session_token_permissions(
    installation_scopes: Option<&str>,
    ceiling: &Value,
    requested: &std::collections::BTreeMap<String, String>,
) -> Option<std::collections::BTreeMap<String, String>> {
    let rank = |level: &str| match level {
        "write" | "admin" => 2,
        "read" => 1,
        _ => 0,
    };
    let level_of = |rank: u8| if rank >= 2 { "write" } else { "read" };
    let granted: Vec<(&str, &str)> = installation_scopes?
        .split(',')
        .filter_map(|scope| scope.trim().split_once(':'))
        .collect();
    if granted.is_empty() {
        return None;
    }
    let mut permissions = std::collections::BTreeMap::new();
    for (name, have) in granted {
        let Some(allowed) = ceiling.get(name).and_then(Value::as_str) else {
            continue;
        };
        let mut level = rank(have).min(rank(allowed));
        if !requested.is_empty() {
            let Some(asked) = requested.get(name) else {
                continue;
            };
            level = level.min(rank(asked));
        }
        if level > 0 {
            permissions.insert(name.to_string(), level_of(level).to_string());
        }
    }
    // An empty permission map mints everything the installation holds.
    if permissions.is_empty() {
        permissions.insert("metadata".to_string(), "read".to_string());
    }
    Some(permissions)
}

/// GitHub endpoints. Overridable for GitHub Enterprise and for tests.
#[derive(Clone, Debug)]
pub struct GitHubEndpoints {
    /// REST API base, e.g. `https://api.github.com`.
    pub api_url: String,
    /// Web base, e.g. `https://github.com`.
    pub web_url: String,
}

impl Default for GitHubEndpoints {
    fn default() -> Self {
        Self {
            api_url: "https://api.github.com".to_string(),
            web_url: "https://github.com".to_string(),
        }
    }
}

impl GitHubEndpoints {
    /// Read `GITHUB_API_URL` / `GITHUB_WEB_URL`, defaulting to github.com.
    pub fn from_env() -> Self {
        let default = Self::default();
        let read = |name: &str, fallback: String| {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().trim_end_matches('/').to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or(fallback)
        };
        Self {
            api_url: read("GITHUB_API_URL", default.api_url),
            web_url: read("GITHUB_WEB_URL", default.web_url),
        }
    }
}

/// Inputs to an App manifest.
pub struct ManifestInput<'a> {
    /// Display name GitHub shows for the App (and its bot).
    pub name: &'a str,
    /// Public base URL of this API, including any `/api` prefix.
    pub api_base_url: &'a str,
    /// Public UI origin; the App's homepage.
    pub frontend_url: &'a str,
    /// Row id the App will be stored under.
    pub app_row_id: Uuid,
    /// What the agent does on GitHub, see [`agent_permissions`].
    pub needs: AppNeeds,
}

/// Build the manifest GitHub uses to create the App.
///
/// GitHub refuses webhook URLs it cannot reach from the internet, so on a
/// local base URL the manifest omits the webhook; the App still works for
/// tools, and events need a public URL.
pub fn build_manifest(input: &ManifestInput<'_>) -> Value {
    let api = input.api_base_url.trim_end_matches('/');
    let mut manifest = json!({
        "name": input.name,
        "url": input.frontend_url,
        "redirect_url": format!("{api}/v1/github/app-manifest/callback"),
        "setup_url": format!("{api}/v1/github/apps/{}/setup", input.app_row_id),
        "setup_on_update": true,
        "public": false,
        "default_permissions": agent_permissions(input.needs),
        "default_events": DEFAULT_EVENTS,
    });
    if is_publicly_reachable(api) {
        manifest["hook_attributes"] = json!({
            "url": format!("{api}/v1/github/apps/{}/webhook", input.app_row_id),
            "active": true,
        });
    } else {
        manifest["default_events"] = json!([]);
    }
    manifest
}

/// Whether GitHub could deliver webhooks to this base URL.
pub fn is_publicly_reachable(base_url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(base_url) else {
        return false;
    };
    if url.scheme() != "https" {
        return false;
    }
    match url.host() {
        Some(url::Host::Domain(host)) => {
            let host = host.to_ascii_lowercase();
            host != "localhost" && !host.ends_with(".localhost") && !host.ends_with(".local")
        }
        Some(url::Host::Ipv4(ip)) => {
            !(ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified())
        }
        Some(url::Host::Ipv6(ip)) => !(ip.is_loopback() || ip.is_unspecified()),
        None => false,
    }
}

/// GitHub's limit on App names.
const MAX_APP_NAME_LEN: usize = 34;
/// Room the random suffix takes: a dash and six characters.
const APP_NAME_SUFFIX_LEN: usize = 7;

/// The agent name as a GitHub App name: ASCII letters, digits and single
/// dashes, at most 34 characters. `agent` when nothing usable is left.
pub fn app_name_base(agent_name: &str) -> String {
    let base = agent_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .chars()
        .take(MAX_APP_NAME_LEN)
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    if base.is_empty() {
        "agent".to_string()
    } else {
        base
    }
}

/// `base` shortened to leave room for a random 6-character suffix, which
/// makes it unique.
pub fn suffixed_app_name(base: &str) -> String {
    let stem = base
        .chars()
        .take(MAX_APP_NAME_LEN - APP_NAME_SUFFIX_LEN)
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    let suffix = &Uuid::new_v4().simple().to_string()[..6];
    format!("{stem}-{suffix}")
}

/// The name a new agent App is created with (D2 in
/// knowledge/integrations/github-model.md): the agent name, shortened to
/// GitHub's 34 characters, with a random suffix only when the plain slug is
/// taken. The user can still rename it on GitHub's confirmation page.
///
/// Decision: GitHub has no "is this name free" API, so the probe is the public
/// `GET /apps/{slug}`. A private App answers 404 to everyone but its owner, so
/// a clash with one goes unseen here; GitHub's confirmation page reports it.
/// A failed probe takes the suffix rather than sending a name that may clash.
pub async fn default_app_name(api: &GitHubAppApi, agent_name: &str) -> String {
    let base = app_name_base(agent_name);
    // A sanitised name's slug is the name lowercased.
    match api.app_slug_taken(&base.to_ascii_lowercase()).await {
        Ok(false) => base,
        Ok(true) => suffixed_app_name(&base),
        Err(err) => {
            tracing::debug!(error = %err.with_causes(), "GitHub App name probe failed; adding a suffix");
            suffixed_app_name(&base)
        }
    }
}

/// The App's settings page on GitHub, where its logo is uploaded. User-owned
/// and organization-owned Apps live under different paths.
pub fn app_settings_url(web_url: &str, slug: &str, owner_org: Option<&str>) -> String {
    let web = web_url.trim_end_matches('/');
    let slug = urlencoding::encode(slug);
    match owner_org {
        Some(org) => format!(
            "{web}/organizations/{}/settings/apps/{slug}",
            urlencoding::encode(org)
        ),
        None => format!("{web}/settings/apps/{slug}"),
    }
}

/// Where the browser posts the manifest: a personal account or an org.
pub fn manifest_form_action(web_url: &str, owner_org: Option<&str>, state: &str) -> String {
    let web = web_url.trim_end_matches('/');
    let path = match owner_org.filter(|org| !org.is_empty()) {
        Some(org) => format!(
            "{web}/organizations/{}/settings/apps/new",
            urlencoding::encode(org)
        ),
        None => format!("{web}/settings/apps/new"),
    };
    format!("{path}?state={}", urlencoding::encode(state))
}

/// Installation page for an App.
pub fn install_url(web_url: &str, slug: &str, state: &str) -> String {
    format!(
        "{}/apps/{}/installations/new?state={}",
        web_url.trim_end_matches('/'),
        urlencoding::encode(slug),
        urlencoding::encode(state)
    )
}

/// State carried through GitHub's redirects. Encrypted, so it cannot be forged
/// or altered, and bound to the user who started the flow.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SetupState {
    pub org_id: i64,
    pub actor_id: Uuid,
    pub user_id: Uuid,
    /// Row id the created App is stored under.
    pub app_row_id: Uuid,
    /// UI path to return to when done.
    pub return_to: Option<String>,
    /// Unix seconds after which the state is refused.
    pub expires_at: i64,
}

impl SetupState {
    pub fn new(
        org_id: i64,
        actor_id: Uuid,
        user_id: Uuid,
        app_row_id: Uuid,
        return_to: Option<String>,
    ) -> Self {
        Self {
            org_id,
            actor_id,
            user_id,
            app_row_id,
            return_to: return_to.filter(|path| is_safe_return_path(path)),
            expires_at: Utc::now().timestamp() + SETUP_STATE_TTL_SECONDS,
        }
    }

    pub fn seal(&self, encryption: &EncryptionService) -> Result<String> {
        let bytes = encryption.encrypt(&serde_json::to_vec(self)?)?;
        Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
    }

    pub fn open(sealed: &str, encryption: &EncryptionService) -> Result<Self> {
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(sealed.trim())
            .context("state is not valid base64")?;
        let state: Self = serde_json::from_slice(&encryption.decrypt(&bytes)?)?;
        if state.expires_at < Utc::now().timestamp() {
            bail!("state expired");
        }
        Ok(state)
    }
}

/// Only same-origin UI paths are accepted as return targets.
pub fn is_safe_return_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
}

/// What GitHub returns when a manifest code is converted into an App.
#[derive(Debug, Clone, Deserialize)]
pub struct ManifestConversion {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub html_url: String,
    pub owner: Option<GitHubAccount>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub webhook_secret: Option<String>,
    pub pem: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GitHubAccount {
    pub id: i64,
    pub login: String,
    /// `User` or `Organization`. Recorded on connections so the agent page
    /// can tell organizations apart when suggesting where an App lives.
    #[serde(default, rename = "type")]
    pub account_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Installation {
    pub id: i64,
    pub app_id: i64,
    pub account: GitHubAccount,
    #[serde(default)]
    pub permissions: Value,
    #[serde(default)]
    pub repository_selection: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[cfg_attr(test, derive(Default))]
pub struct Repository {
    pub full_name: String,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub html_url: String,
}

/// Credentials of one App, decrypted for a single operation.
pub struct AppCredentials {
    pub app_id: i64,
    pub private_key_pem: String,
}

/// What an installation token is limited to. Empty fields leave that side
/// unlimited (everything the installation holds).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenScope {
    /// Repository names (without the owner) under the installation's account.
    pub repositories: Vec<String>,
    /// Permission name to level.
    pub permissions: std::collections::BTreeMap<String, String>,
}

impl TokenScope {
    fn body(&self) -> Value {
        let mut body = json!({});
        if !self.repositories.is_empty() {
            body["repositories"] = json!(self.repositories);
        }
        if !self.permissions.is_empty() {
            body["permissions"] = json!(self.permissions);
        }
        body
    }
}

/// Thin GitHub REST client for App operations.
#[derive(Clone)]
pub struct GitHubAppApi {
    endpoints: GitHubEndpoints,
    http: reqwest::Client,
}

impl GitHubAppApi {
    pub fn new(endpoints: GitHubEndpoints) -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent("Everruns")
            .build()
            .unwrap_or_default();
        Self { endpoints, http }
    }

    pub fn endpoints(&self) -> &GitHubEndpoints {
        &self.endpoints
    }

    fn api(&self, path: &str) -> String {
        format!("{}{path}", self.endpoints.api_url)
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, self.api(path))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
    }

    /// Bounded, credential-safe reads for Agent source discovery and materialization.
    /// Callers construct paths from validated repository coordinates and encoded segments.
    pub(crate) async fn read_source_json(&self, path: &str, token: &str) -> Result<Value> {
        // GitHub wraps blobs in base64 JSON. Keep enough bounded transport
        // space for a package-limit-sized manifest before enforcing decoded limits.
        const MAX_RESPONSE_BYTES: usize = everruns_core::agent_package::MAX_PACKAGE_BYTES * 3 / 2;
        let mut response = self
            .request(reqwest::Method::GET, path)
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("Could not reach GitHub. Retry the sync"))?;
        if !response.status().is_success() {
            anyhow::bail!(match response.status().as_u16() {
                401 | 403 =>
                    "GitHub access failed or was rate limited. Check the connection and retry",
                404 => "Repository, branch or source path was not found, or access was denied",
                // GitHub answers Git reads in a repository without commits with 409.
                409 =>
                    "The GitHub repository is empty. Choose two-way sync to write the Agent there first",
                _ => "GitHub could not serve the source. Retry the sync",
            });
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow::anyhow!("Could not read the GitHub source"))?
        {
            if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                anyhow::bail!("GitHub source response exceeds 15 MiB");
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("GitHub returned an invalid source response"))
    }

    /// Source writes never surface upstream response bodies or authorization headers.
    pub(crate) async fn write_source_json(
        &self,
        method: reqwest::Method,
        path: &str,
        token: &str,
        body: &Value,
    ) -> Result<Value> {
        let mut response = self
            .request(method, path)
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("Could not reach GitHub. The queued write will retry"))?;
        if !response.status().is_success() {
            anyhow::bail!(match response.status().as_u16() {
                401 | 403 =>
                    "GitHub rejected the write. Check Contents write permission and branch protection, then retry",
                404 => "Source repository or branch is unavailable. Check the GitHub connection",
                409 | 422 =>
                    "GitHub rejected the update. The branch may have changed or require pull requests. No branch was forced",
                _ => "GitHub could not complete the write. The queued write will retry",
            });
        }
        // Creating a tree can return the repository's complete root listing,
        // even when only one small package folder changed. Match source reads'
        // bound for that response; blob and commit acknowledgments stay small.
        let max_response_bytes = if path.ends_with("/git/trees") {
            everruns_core::agent_package::MAX_PACKAGE_BYTES * 3 / 2
        } else {
            64 * 1024
        };
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| {
            anyhow::anyhow!("GitHub write response was interrupted. The queued write will recover")
        })? {
            if bytes.len() + chunk.len() > max_response_bytes {
                anyhow::bail!("GitHub returned an oversized write response");
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| {
            anyhow::anyhow!(
                "GitHub returned an invalid write response. The queued write will recover"
            )
        })
    }

    /// Whether a public App already uses `slug`. Unauthenticated: 200 is
    /// taken, 404 is free (or a private App's), anything else is an error.
    pub async fn app_slug_taken(&self, slug: &str) -> Result<bool> {
        let response = self
            .request(
                reqwest::Method::GET,
                &format!("/apps/{}", urlencoding::encode(slug)),
            )
            .send()
            .await
            .context("GitHub App lookup request failed")?;
        match response.status() {
            status if status.is_success() => Ok(true),
            reqwest::StatusCode::NOT_FOUND => Ok(false),
            status => bail!("GitHub returned {status} looking up an App"),
        }
    }

    /// Exchange the one-time manifest code for the new App's credentials.
    pub async fn convert_manifest(&self, code: &str) -> Result<ManifestConversion> {
        if code.is_empty() || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
            bail!("invalid manifest code");
        }
        let response = self
            .request(
                reqwest::Method::POST,
                &format!("/app-manifests/{code}/conversions"),
            )
            .send()
            .await
            .context("GitHub manifest conversion request failed")?;
        read_json(response, "converting App manifest").await
    }

    /// Short-lived JWT that authenticates as the App itself.
    pub fn app_jwt(credentials: &AppCredentials) -> Result<String> {
        use jsonwebtoken::{Algorithm, EncodingKey, Header};
        let now = Utc::now().timestamp();
        let claims = json!({
            "iat": now - 60,
            "exp": now + 9 * 60,
            "iss": credentials.app_id.to_string(),
        });
        let key = EncodingKey::from_rsa_pem(credentials.private_key_pem.as_bytes())
            .context("GitHub App private key is not a PEM RSA key")?;
        jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &key)
            .context("failed to sign GitHub App JWT")
    }

    /// Fetch an installation of this App. Fails when the installation belongs
    /// to another App, which is what makes a setup callback safe to trust.
    pub async fn get_installation(
        &self,
        credentials: &AppCredentials,
        installation_id: i64,
    ) -> Result<Installation> {
        let jwt = Self::app_jwt(credentials)?;
        let response = self
            .request(
                reqwest::Method::GET,
                &format!("/app/installations/{installation_id}"),
            )
            .bearer_auth(jwt)
            .send()
            .await
            .context("GitHub installation request failed")?;
        read_json(response, "reading installation").await
    }

    /// Mint a one-hour installation access token with everything the
    /// installation was granted.
    pub async fn mint_installation_token(
        &self,
        credentials: &AppCredentials,
        installation_id: i64,
    ) -> Result<String> {
        self.mint_scoped_installation_token(credentials, installation_id, &TokenScope::default())
            .await
    }

    /// Mint a one-hour installation access token limited to `scope`. GitHub
    /// refuses (422) a scope that asks for more than the installation holds.
    pub async fn mint_scoped_installation_token(
        &self,
        credentials: &AppCredentials,
        installation_id: i64,
        scope: &TokenScope,
    ) -> Result<String> {
        Ok(self
            .mint_scoped_installation_credential(credentials, installation_id, scope)
            .await?
            .token)
    }

    pub(crate) async fn mint_scoped_installation_credential(
        &self,
        credentials: &AppCredentials,
        installation_id: i64,
        scope: &TokenScope,
    ) -> Result<InstallationToken> {
        let jwt = Self::app_jwt(credentials)?;
        let response = self
            .request(
                reqwest::Method::POST,
                &format!("/app/installations/{installation_id}/access_tokens"),
            )
            .bearer_auth(jwt)
            .json(&scope.body())
            .send()
            .await
            .context("GitHub installation token request failed")?;
        read_json(response, "minting installation token").await
    }

    /// Repositories an installation can access (up to 300).
    pub async fn list_installation_repositories(
        &self,
        installation_token: &str,
    ) -> Result<Vec<Repository>> {
        #[derive(Deserialize)]
        struct Page {
            repositories: Vec<Repository>,
        }
        let mut repositories = Vec::new();
        for page in 1..=3 {
            let response = self
                .request(
                    reqwest::Method::GET,
                    &format!("/installation/repositories?per_page=100&page={page}"),
                )
                .bearer_auth(installation_token)
                .send()
                .await
                .context("GitHub repositories request failed")?;
            let batch: Page = read_json(response, "listing repositories").await?;
            let done = batch.repositories.len() < 100;
            repositories.extend(batch.repositories);
            if done {
                break;
            }
        }
        repositories.sort_by(|a, b| a.full_name.cmp(&b.full_name));
        Ok(repositories)
    }

    /// Uninstall the App from the account. Best effort on disconnect.
    pub async fn delete_installation(
        &self,
        credentials: &AppCredentials,
        installation_id: i64,
    ) -> Result<()> {
        let jwt = Self::app_jwt(credentials)?;
        let response = self
            .request(
                reqwest::Method::DELETE,
                &format!("/app/installations/{installation_id}"),
            )
            .bearer_auth(jwt)
            .send()
            .await
            .context("GitHub uninstall request failed")?;
        if response.status().is_success() || response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(());
        }
        bail!("GitHub returned {} uninstalling the App", response.status())
    }
}

/// What connecting and disconnecting an agent App needs: the GitHub client and
/// the public URLs GitHub sends the App's hooks and the browser to.
///
/// Every command context carries one. The defaults come from the environment;
/// the REST and MCP states replace the URLs with their auth config's, so a
/// manifest names the same URLs whichever surface built it.
#[derive(Clone)]
pub struct GitHubAppContext {
    pub api: GitHubAppApi,
    /// Public base URL of this API, as GitHub must call it.
    pub api_base_url: String,
    /// Public UI origin; where the browser returns when a flow ends.
    pub frontend_url: String,
    /// Slug of the deployment's shared Everruns App (`GITHUB_APP_SLUG`), when
    /// one is configured. An agent acting as it shows up as `<slug>[bot]`.
    pub shared_app_slug: Option<String>,
}

impl GitHubAppContext {
    /// The process-wide default, so contexts share one HTTP client.
    pub fn from_env() -> Self {
        static DEFAULT: std::sync::LazyLock<GitHubAppContext> =
            std::sync::LazyLock::new(|| GitHubAppContext {
                api: GitHubAppApi::new(GitHubEndpoints::from_env()),
                api_base_url: crate::auth::AuthConfig::api_base_url_from_env(),
                frontend_url: crate::auth::AuthConfig::frontend_url_from_env(),
                shared_app_slug: None,
            });
        DEFAULT.clone()
    }

    /// The same client with the public URLs and shared App of one auth config.
    pub fn with_auth_config(mut self, config: &crate::auth::AuthConfig) -> Self {
        self.api_base_url = config.base_url.clone();
        self.frontend_url = config.frontend_url.clone();
        self.shared_app_slug = config
            .github_connection
            .as_ref()
            .map(|shared| shared.app_slug.clone())
            .filter(|slug| !slug.is_empty());
        self
    }
}

/// Decrypt an App's private key for one GitHub call.
pub fn app_credentials(
    encryption: Option<&EncryptionService>,
    app: &crate::storage::GitHubAppRow,
) -> Result<AppCredentials> {
    let encryption = encryption.context("encryption not configured")?;
    Ok(AppCredentials {
        app_id: app.app_id,
        private_key_pem: encryption.decrypt_to_string(&app.private_key_encrypted)?,
    })
}

async fn read_json<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
    action: &str,
) -> Result<T> {
    let status = response.status();
    if !status.is_success() {
        // The body can echo request details; keep it out of errors that may
        // reach a user and log only its size.
        let body_len = response.bytes().await.map(|b| b.len()).unwrap_or(0);
        tracing::warn!(%status, body_len, action, "GitHub API request failed");
        bail!("GitHub returned {status} {action}");
    }
    response
        .json::<T>()
        .await
        .with_context(|| format!("GitHub returned an unexpected response {action}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn missing_permissions_compares_levels_with_new_apps() {
        let all =
            "actions:read,checks:read,contents:read,issues:write,metadata:read,pull_requests:write";
        assert!(missing_permissions(Some(all), AppNeeds::default()).is_empty());
        // An agent that pushes code needs Contents write on top.
        let pushes = AppNeeds {
            pushes_code: true,
            ..AppNeeds::default()
        };
        assert_eq!(
            missing_permissions(Some(all), pushes),
            vec!["contents:write"]
        );
        // An agent that merges needs Contents write (GitHub's merge endpoint),
        // Actions write, so it can re-run failed jobs, and Workflows write, so
        // a workflow-editing PR merges.
        let merges = AppNeeds {
            reruns_ci: true,
            ..AppNeeds::default()
        };
        assert_eq!(
            missing_permissions(Some(all), merges),
            vec!["actions:write", "contents:write", "workflows:write"]
        );
        // An App created before CI triggers.
        assert_eq!(
            missing_permissions(
                Some("contents:read,issues:write,metadata:read,pull_requests:write"),
                AppNeeds::default()
            ),
            vec!["actions:read", "checks:read"]
        );
        // Write covers read; read does not cover write.
        assert_eq!(
            missing_permissions(
                Some(
                    "actions:write,checks:read,contents:write,issues:read,metadata:read,pull_requests:write"
                ),
                AppNeeds::default()
            ),
            vec!["issues:write"]
        );
        assert_eq!(missing_permissions(None, AppNeeds::default()).len(), 6);
    }

    #[test]
    fn github_mcp_alert_tools_ask_for_alert_reads() {
        let mut needs = AppNeeds::default();
        needs.add_mcp_tools(["get_pull_request", "list_issues"]);
        assert_eq!(needs, AppNeeds::default());
        needs.add_mcp_tools(["list_dependabot_alerts", "get_dependabot_alert"]);
        let all =
            "actions:read,checks:read,contents:read,issues:write,metadata:read,pull_requests:write";
        // The Housekeeping case: alert tools attached, App never asked for them.
        assert_eq!(
            missing_permissions(Some(all), needs),
            vec!["vulnerability_alerts:read"]
        );
        needs.add_mcp_tools(["list_code_scanning_alerts", "list_secret_scanning_alerts"]);
        assert_eq!(
            missing_permissions(Some(all), needs),
            vec![
                "secret_scanning_alerts:read",
                "security_events:read",
                "vulnerability_alerts:read"
            ]
        );
        let mut merged = AppNeeds::default();
        merged.merge(needs);
        assert_eq!(merged, needs);
    }

    #[test]
    fn scopes_are_sorted_name_level_pairs() {
        assert_eq!(
            scopes_from_permissions(&json!({"metadata": "read", "actions": "read"})).as_deref(),
            Some("actions:read,metadata:read")
        );
        assert_eq!(scopes_from_permissions(&json!({})), None);
    }

    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn source_reads_allow_base64_envelopes_but_reject_unbounded_responses() {
        let remote = MockServer::start().await;
        let content = base64::engine::general_purpose::STANDARD
            .encode(vec![0; everruns_core::agent_package::MAX_PACKAGE_BYTES]);
        Mock::given(method("GET"))
            .and(path("/blob"))
            .and(header("authorization", "Bearer fixture-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "encoding":"base64", "content":content
            })))
            .mount(&remote)
            .await;
        Mock::given(method("GET"))
            .and(path("/oversized"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b' '; 20 * 1024 * 1024]))
            .mount(&remote)
            .await;
        let api = GitHubAppApi::new(GitHubEndpoints {
            api_url: remote.uri(),
            web_url: "https://github.com".into(),
        });
        let value = api
            .read_source_json("/blob", "fixture-token")
            .await
            .unwrap();
        assert_eq!(value["content"].as_str().unwrap().len(), content.len());
        let error = api
            .read_source_json("/oversized", "fixture-token")
            .await
            .unwrap_err();
        assert!(error.to_string().contains("exceeds 15 MiB"));
        assert!(!error.to_string().contains("fixture-token"));
    }

    #[tokio::test]
    async fn source_writes_accept_large_repository_trees_but_bound_other_acknowledgments() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let remote = MockServer::start().await;
        let entries: Vec<_> = (0..1000)
            .map(|index| {
                json!({
                    "path": format!("repository-file-{index:04}.txt"), "mode":"100644",
                    "type":"blob", "sha":"a".repeat(40), "size":128,
                })
            })
            .collect();
        let value = json!({"sha":"b".repeat(40), "tree":entries, "truncated":false});
        assert!(serde_json::to_vec(&value).unwrap().len() > 64 * 1024);
        for endpoint in ["trees", "blobs"] {
            Mock::given(method("POST"))
                .and(path(format!("/repos/acme/agents/git/{endpoint}")))
                .respond_with(ResponseTemplate::new(201).set_body_json(value.clone()))
                .mount(&remote)
                .await;
        }
        let api = GitHubAppApi::new(GitHubEndpoints {
            api_url: remote.uri(),
            web_url: "https://github.com".into(),
        });
        let tree = api
            .write_source_json(
                reqwest::Method::POST,
                "/repos/acme/agents/git/trees",
                "fixture-token",
                &json!({}),
            )
            .await
            .unwrap();
        assert_eq!(tree["tree"].as_array().unwrap().len(), 1000);
        let error = api
            .write_source_json(
                reqwest::Method::POST,
                "/repos/acme/agents/git/blobs",
                "fixture-token",
                &json!({}),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("oversized write response"));
        assert!(!error.to_string().contains("fixture-token"));
    }

    fn encryption() -> EncryptionService {
        EncryptionService::new(
            &crate::storage::encryption::generate_encryption_key("github-apps-test"),
            &[],
        )
        .unwrap()
    }

    #[test]
    fn manifest_has_webhook_and_callbacks_on_a_public_url() {
        let id = Uuid::from_u128(7);
        let manifest = build_manifest(&ManifestInput {
            name: "pr-bot-abc123",
            api_base_url: "https://app.everruns.com/api/",
            frontend_url: "https://app.everruns.com",
            app_row_id: id,
            needs: AppNeeds::default(),
        });
        assert_eq!(
            manifest["hook_attributes"]["url"],
            format!("https://app.everruns.com/api/v1/github/apps/{id}/webhook")
        );
        assert_eq!(
            manifest["setup_url"],
            format!("https://app.everruns.com/api/v1/github/apps/{id}/setup")
        );
        assert_eq!(
            manifest["redirect_url"],
            "https://app.everruns.com/api/v1/github/app-manifest/callback"
        );
        assert_eq!(manifest["default_permissions"]["pull_requests"], "write");
        assert_eq!(manifest["default_permissions"]["contents"], "read");
        let pushing = build_manifest(&ManifestInput {
            name: "coder-abc123",
            api_base_url: "https://app.everruns.com/api/",
            frontend_url: "https://app.everruns.com",
            app_row_id: id,
            needs: AppNeeds {
                pushes_code: true,
                ..AppNeeds::default()
            },
        });
        assert_eq!(pushing["default_permissions"]["contents"], "write");
        assert_eq!(pushing["default_permissions"]["actions"], "read");
        assert_eq!(manifest["default_permissions"]["actions"], "read");
        let merging = build_manifest(&ManifestInput {
            name: "housekeeper-abc123",
            api_base_url: "https://app.everruns.com/api/",
            frontend_url: "https://app.everruns.com",
            app_row_id: id,
            needs: AppNeeds {
                reruns_ci: true,
                ..AppNeeds::default()
            },
        });
        assert_eq!(merging["default_permissions"]["actions"], "write");
        assert_eq!(merging["default_permissions"]["workflows"], "write");
        assert!(manifest["default_permissions"].get("workflows").is_none());
        assert_eq!(merging["default_permissions"]["contents"], "write");
        assert_eq!(manifest["public"], false);
        assert!(
            manifest["default_events"]
                .as_array()
                .unwrap()
                .contains(&json!("pull_request"))
        );
    }

    #[test]
    fn manifest_omits_webhook_on_a_local_url() {
        let manifest = build_manifest(&ManifestInput {
            name: "local",
            api_base_url: "http://localhost:27100/api",
            frontend_url: "http://localhost:27100",
            app_row_id: Uuid::nil(),
            needs: AppNeeds::default(),
        });
        assert!(manifest.get("hook_attributes").is_none());
        assert_eq!(manifest["default_events"], json!([]));
    }

    #[test]
    fn reachability_rejects_local_and_plain_http() {
        assert!(is_publicly_reachable("https://app.everruns.com/api"));
        assert!(!is_publicly_reachable("http://app.everruns.com/api"));
        assert!(!is_publicly_reachable("https://localhost/api"));
        assert!(!is_publicly_reachable("https://10.0.0.4/api"));
        assert!(!is_publicly_reachable("https://127.0.0.1/api"));
        assert!(!is_publicly_reachable("https://box.local/api"));
    }

    #[test]
    fn app_names_are_short_and_github_safe() {
        assert_eq!(
            app_name_base("My PR Summarizer (prod)!"),
            "My-PR-Summarizer-prod"
        );
        assert_eq!(app_name_base("!!!"), "agent");
        let long = app_name_base("A very long agent name that GitHub would refuse outright");
        assert!(long.len() <= 34, "{long}");
        assert!(!long.ends_with('-'), "{long}");
        let suffixed = suffixed_app_name(&long);
        assert!(suffixed.len() <= 34, "{suffixed}");
        assert!(
            suffixed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        );
        assert_ne!(suffixed_app_name("x"), suffixed_app_name("x"));
    }

    #[test]
    fn settings_url_follows_the_owner() {
        assert_eq!(
            app_settings_url("https://github.com/", "pr-bot", None),
            "https://github.com/settings/apps/pr-bot"
        );
        assert_eq!(
            app_settings_url("https://github.com", "pr-bot", Some("acme")),
            "https://github.com/organizations/acme/settings/apps/pr-bot"
        );
    }

    /// The name chosen for "PR Summarizer" when GitHub answers the slug probe
    /// with `status`.
    async fn name_with_probe(status: u16) -> String {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/apps/pr-summarizer"))
            .respond_with(ResponseTemplate::new(status))
            .expect(1)
            .mount(&server)
            .await;
        let api = GitHubAppApi::new(GitHubEndpoints {
            api_url: server.uri(),
            web_url: "https://github.com".to_string(),
        });
        default_app_name(&api, "PR Summarizer").await
    }

    #[tokio::test]
    async fn a_free_name_is_the_agent_name() {
        assert_eq!(name_with_probe(404).await, "PR-Summarizer");
    }

    #[tokio::test]
    async fn a_taken_name_gets_a_suffix() {
        let name = name_with_probe(200).await;
        assert!(name.starts_with("PR-Summarizer-"), "{name}");
        assert_eq!(name.len(), "PR-Summarizer-".len() + 6, "{name}");
    }

    #[tokio::test]
    async fn a_failed_probe_gets_a_suffix() {
        let name = name_with_probe(503).await;
        assert!(name.starts_with("PR-Summarizer-"), "{name}");
        assert_eq!(name.len(), "PR-Summarizer-".len() + 6, "{name}");
    }

    #[test]
    fn form_action_targets_account_or_org() {
        assert_eq!(
            manifest_form_action("https://github.com", None, "s t"),
            "https://github.com/settings/apps/new?state=s%20t"
        );
        assert_eq!(
            manifest_form_action("https://github.com/", Some("acme"), "s"),
            "https://github.com/organizations/acme/settings/apps/new?state=s"
        );
    }

    #[test]
    fn setup_state_round_trips_and_rejects_tampering_and_expiry() {
        let encryption = encryption();
        let state = SetupState::new(
            1,
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            Uuid::from_u128(4),
            Some("/agents/agent_1".to_string()),
        );
        let sealed = state.seal(&encryption).unwrap();
        assert_eq!(SetupState::open(&sealed, &encryption).unwrap(), state);

        let mut tampered = sealed.clone().into_bytes();
        let last = tampered.len() - 2;
        tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
        assert!(SetupState::open(&String::from_utf8(tampered).unwrap(), &encryption).is_err());

        let expired = SetupState {
            expires_at: Utc::now().timestamp() - 1,
            ..state
        };
        assert!(SetupState::open(&expired.seal(&encryption).unwrap(), &encryption).is_err());
    }

    #[test]
    fn return_paths_must_stay_on_origin() {
        assert!(is_safe_return_path("/agents/agent_1?tab=triggers"));
        assert!(!is_safe_return_path("https://evil.example"));
        assert!(!is_safe_return_path("//evil.example"));
        assert!(!is_safe_return_path("/\\evil.example"));
        let state = SetupState::new(
            1,
            Uuid::nil(),
            Uuid::nil(),
            Uuid::nil(),
            Some("//evil.example".to_string()),
        );
        assert_eq!(state.return_to, None);
    }

    #[tokio::test]
    async fn converts_a_manifest_code() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/app-manifests/abc123/conversions"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({
                "id": 42,
                "slug": "pr-bot",
                "name": "pr-bot",
                "html_url": "https://github.com/apps/pr-bot",
                "owner": {"id": 9, "login": "acme"},
                "client_id": "Iv1.x",
                "client_secret": "cs",
                "webhook_secret": "whs",
                "pem": "-----BEGIN RSA PRIVATE KEY-----\n...",
            })))
            .mount(&server)
            .await;
        let api = GitHubAppApi::new(GitHubEndpoints {
            api_url: server.uri(),
            web_url: "https://github.com".to_string(),
        });
        let app = api.convert_manifest("abc123").await.unwrap();
        assert_eq!(app.id, 42);
        assert_eq!(app.webhook_secret.as_deref(), Some("whs"));
        assert_eq!(app.owner.unwrap().login, "acme");
        assert!(api.convert_manifest("../etc").await.is_err());
    }

    #[tokio::test]
    async fn lists_repositories_with_an_installation_token() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/installation/repositories"))
            .and(header("authorization", "Bearer ghs_token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "total_count": 2,
                "repositories": [
                    {"full_name": "acme/web", "private": true, "html_url": "https://github.com/acme/web"},
                    {"full_name": "acme/api", "private": false, "html_url": "https://github.com/acme/api"},
                ],
            })))
            .mount(&server)
            .await;
        let api = GitHubAppApi::new(GitHubEndpoints {
            api_url: server.uri(),
            web_url: "https://github.com".to_string(),
        });
        let repos = api
            .list_installation_repositories("ghs_token")
            .await
            .unwrap();
        let names: Vec<_> = repos.iter().map(|r| r.full_name.as_str()).collect();
        assert_eq!(names, vec!["acme/api", "acme/web"]);
    }

    #[tokio::test]
    async fn api_errors_do_not_echo_the_body() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/app-manifests/abc/conversions"))
            .respond_with(ResponseTemplate::new(404).set_body_string("secret-ish detail"))
            .mount(&server)
            .await;
        let api = GitHubAppApi::new(GitHubEndpoints {
            api_url: server.uri(),
            web_url: "https://github.com".to_string(),
        });
        let error = api.convert_manifest("abc").await.unwrap_err().to_string();
        assert!(error.contains("404"));
        assert!(!error.contains("secret-ish"));
    }

    #[test]
    fn a_session_token_holds_only_its_own_agents_rights() {
        // The identity's App was granted for a developer that pushes and merges.
        let installation = "actions:write,checks:read,contents:write,issues:write,metadata:read,pull_requests:write,vulnerability_alerts:read,workflows:write";
        let none = std::collections::BTreeMap::new();

        // A review-only coordinator on the same identity gets read contents
        // and no CI or workflow writes.
        let reviewer = agent_permissions(AppNeeds {
            reads_dependabot_alerts: true,
            ..AppNeeds::default()
        });
        let got = session_token_permissions(Some(installation), &reviewer, &none).unwrap();
        assert_eq!(got["contents"], "read");
        assert_eq!(got["actions"], "read");
        assert_eq!(got["pull_requests"], "write");
        assert_eq!(got["vulnerability_alerts"], "read");
        assert!(!got.contains_key("workflows"));

        // The developer keeps what it needs.
        let developer = agent_permissions(AppNeeds {
            pushes_code: true,
            reruns_ci: true,
            ..AppNeeds::default()
        });
        let got = session_token_permissions(Some(installation), &developer, &none).unwrap();
        assert_eq!(got["contents"], "write");
        assert_eq!(got["workflows"], "write");

        // Never more than the installation grants, nor than the use asked for.
        let older = "contents:read,metadata:read,pull_requests:write";
        let got = session_token_permissions(Some(older), &developer, &none).unwrap();
        assert_eq!(got["contents"], "read");
        assert!(!got.contains_key("workflows"));
        let asked =
            std::collections::BTreeMap::from([("contents".to_string(), "read".to_string())]);
        let got = session_token_permissions(Some(installation), &developer, &asked).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got["contents"], "read");

        // Nothing in common still never mints an unlimited token.
        let got =
            session_token_permissions(Some("administration:write"), &reviewer, &none).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got["metadata"], "read");

        // Unknown grants: no guess.
        assert!(session_token_permissions(None, &reviewer, &none).is_none());
    }

    #[test]
    fn a_merging_agent_that_never_pushes_can_still_merge() {
        // GitHub's merge endpoint needs Contents write. A merging agent
        // without the `repositories` capability got Contents read and every
        // merge failed with 403 (Housekeeping Developer, 2026-12-11).
        let merger = agent_permissions(AppNeeds {
            reruns_ci: true,
            ..AppNeeds::default()
        });
        assert_eq!(merger["contents"], "write");
        let installation = "actions:write,checks:read,contents:write,issues:write,metadata:read,pull_requests:write,workflows:write";
        let asked = std::collections::BTreeMap::from([
            ("contents".to_string(), "write".to_string()),
            ("pull_requests".to_string(), "write".to_string()),
        ]);
        let got = session_token_permissions(Some(installation), &merger, &asked).unwrap();
        assert_eq!(got["contents"], "write");
        assert_eq!(got["pull_requests"], "write");
    }
}
