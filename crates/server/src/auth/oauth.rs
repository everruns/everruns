// OAuth service for Google and GitHub authentication (OpenID Connect: oidc.rs)
// Decision: Manual OAuth2 implementation to avoid http crate version conflicts
// Decision: Support account linking by email

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::config::{GitHubConnectionConfig, GitHubOAuthConfig, GoogleOAuthConfig};

/// OAuth provider type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OAuthProvider {
    Google,
    GitHub,
    Oidc,
}

impl OAuthProvider {
    pub fn as_str(&self) -> &'static str {
        match self {
            OAuthProvider::Google => "google",
            OAuthProvider::GitHub => "github",
            OAuthProvider::Oidc => super::oidc::OIDC_ROUTE_ID,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "google" => Some(OAuthProvider::Google),
            "github" => Some(OAuthProvider::GitHub),
            super::oidc::OIDC_ROUTE_ID => Some(OAuthProvider::Oidc),
            _ => None,
        }
    }
}

/// User info from OAuth provider
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthUserInfo {
    /// Provider user ID
    pub provider_id: String,
    /// User email
    pub email: String,
    /// User name
    pub name: String,
    /// Avatar URL
    pub avatar_url: Option<String>,
    /// Email verified status
    pub email_verified: bool,
}

/// OAuth authorization URL with state
#[derive(Debug)]
pub struct OAuthAuthorizationUrl {
    pub url: String,
    pub state: String,
}

/// Google OAuth service
pub struct GoogleOAuthService {
    client_id: String,
    client_secret: String,
    redirect_uri: String,
}

impl GoogleOAuthService {
    pub fn new(config: &GoogleOAuthConfig) -> Result<Self> {
        Ok(Self {
            client_id: config.base.client_id.clone(),
            client_secret: config.base.client_secret.clone(),
            redirect_uri: config.base.redirect_uri.clone(),
        })
    }

    /// Generate authorization URL for OAuth flow
    pub fn authorization_url(&self, state: &str) -> OAuthAuthorizationUrl {
        let params = [
            ("client_id", self.client_id.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("response_type", "code"),
            ("scope", "openid email profile"),
            ("state", state),
            ("access_type", "offline"),
        ];

        let query = params
            .iter()
            .map(|(k, v)| format!("{}={}", k, urlencoding::encode(v)))
            .collect::<Vec<_>>()
            .join("&");

        OAuthAuthorizationUrl {
            url: format!("https://accounts.google.com/o/oauth2/v2/auth?{}", query),
            state: state.to_string(),
        }
    }

    /// Exchange authorization code for user info
    pub async fn exchange_code(&self, code: &str) -> Result<OAuthUserInfo> {
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(60))
            .build()
            .unwrap_or_default();

        // Exchange code for token
        let token_response: GoogleTokenResponse = client
            .post("https://oauth2.googleapis.com/token")
            .form(&[
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.as_str()),
                ("code", code),
                ("redirect_uri", self.redirect_uri.as_str()),
                ("grant_type", "authorization_code"),
            ])
            .send()
            .await
            .context("Failed to exchange code")?
            .json()
            .await
            .context("Failed to parse token response")?;

        // Fetch user info
        let user_info: GoogleUserInfo = client
            .get("https://www.googleapis.com/oauth2/v3/userinfo")
            .bearer_auth(&token_response.access_token)
            .send()
            .await
            .context("Failed to fetch user info")?
            .json()
            .await
            .context("Failed to parse user info")?;

        Ok(OAuthUserInfo {
            provider_id: user_info.sub,
            email: user_info.email,
            name: user_info.name.unwrap_or_default(),
            avatar_url: user_info.picture,
            email_verified: user_info.email_verified.unwrap_or(false),
        })
    }
}

#[derive(Debug, Deserialize)]
struct GoogleTokenResponse {
    access_token: String,
    #[allow(dead_code)]
    token_type: String,
    #[allow(dead_code)]
    expires_in: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct GoogleUserInfo {
    sub: String,
    email: String,
    name: Option<String>,
    picture: Option<String>,
    email_verified: Option<bool>,
}

/// GitHub OAuth service
pub struct GitHubOAuthService {
    client_id: String,
    client_secret: String,
    redirect_uri: String,
}

impl GitHubOAuthService {
    pub fn new(config: &GitHubOAuthConfig) -> Result<Self> {
        Ok(Self {
            client_id: config.base.client_id.clone(),
            client_secret: config.base.client_secret.clone(),
            redirect_uri: config.base.redirect_uri.clone(),
        })
    }

    /// Generate authorization URL for OAuth flow
    pub fn authorization_url(&self, state: &str) -> OAuthAuthorizationUrl {
        let params = [
            ("client_id", self.client_id.as_str()),
            ("redirect_uri", self.redirect_uri.as_str()),
            ("scope", "user:email read:user"),
            ("state", state),
        ];

        let query = params
            .iter()
            .map(|(k, v)| format!("{}={}", k, urlencoding::encode(v)))
            .collect::<Vec<_>>()
            .join("&");

        OAuthAuthorizationUrl {
            url: format!("https://github.com/login/oauth/authorize?{}", query),
            state: state.to_string(),
        }
    }

    /// Exchange authorization code for user info
    pub async fn exchange_code(&self, code: &str) -> Result<OAuthUserInfo> {
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(60))
            .build()
            .unwrap_or_default();

        // Exchange code for token
        let token_response: GitHubTokenResponse = client
            .post("https://github.com/login/oauth/access_token")
            .header("Accept", "application/json")
            .form(&[
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.as_str()),
                ("code", code),
                ("redirect_uri", self.redirect_uri.as_str()),
            ])
            .send()
            .await
            .context("Failed to exchange code")?
            .json()
            .await
            .context("Failed to parse token response")?;

        let access_token = &token_response.access_token;

        // Fetch user info
        let user_info: GitHubUserInfo = client
            .get("https://api.github.com/user")
            .header("User-Agent", "Everruns")
            .bearer_auth(access_token)
            .send()
            .await
            .context("Failed to fetch user info")?
            .json()
            .await
            .context("Failed to parse user info")?;

        // GitHub's /user endpoint returns the public profile email but carries
        // no verification bit, and the public email may be absent entirely.
        // Always consult /user/emails (granted by the user:email scope) so the
        // real `verified` flag drives the identity gate instead of assuming
        // verification (EVE-702).
        let emails: Vec<GitHubEmail> = client
            .get("https://api.github.com/user/emails")
            .header("User-Agent", "Everruns")
            .bearer_auth(access_token)
            .send()
            .await
            .context("Failed to fetch user emails")?
            .json()
            .await
            .unwrap_or_default();

        let (email, email_verified) = select_github_email(user_info.email, &emails)
            .ok_or_else(|| anyhow::anyhow!("No email available from GitHub"))?;

        Ok(OAuthUserInfo {
            provider_id: user_info.id.to_string(),
            email,
            name: user_info.name.unwrap_or_else(|| user_info.login.clone()),
            avatar_url: Some(user_info.avatar_url),
            email_verified,
        })
    }
}

/// Choose which GitHub email to trust and its verification status.
///
/// GitHub's public `/user` email carries no verification flag, so we look it up
/// in the `/user/emails` list to learn whether it is verified — a public email
/// absent from that list is treated as unverified, failing closed. When no
/// public email is exposed we fall back to the account's primary address. The
/// caller gate rejects unverified addresses, so an honest `false` here blocks
/// account pre-emption via an unverified GitHub identity. Returns `None` only
/// when GitHub surfaces no usable email at all.
fn select_github_email(public: Option<String>, emails: &[GitHubEmail]) -> Option<(String, bool)> {
    if let Some(public) = public {
        let verified = emails
            .iter()
            .any(|e| e.email.eq_ignore_ascii_case(&public) && e.verified);
        return Some((public, verified));
    }
    emails
        .iter()
        .find(|e| e.primary)
        .map(|e| (e.email.clone(), e.verified))
}

#[derive(Debug, Deserialize)]
struct GitHubTokenResponse {
    access_token: String,
    #[allow(dead_code)]
    token_type: String,
    #[allow(dead_code)]
    scope: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubUserInfo {
    id: i64,
    login: String,
    name: Option<String>,
    email: Option<String>,
    avatar_url: String,
}

#[derive(Debug, Deserialize)]
struct GitHubEmail {
    email: String,
    primary: bool,
    verified: bool,
}

/// Result of GitHub App installation verification
#[derive(Debug, Clone)]
pub struct GitHubInstallationResult {
    /// GitHub App installation ID
    pub installation_id: i64,
    /// Account (user/org) that installed the app
    pub account_id: String,
    /// Account login (username or org name)
    pub account_login: String,
    /// GitHub's `account.type`: `User` or `Organization`.
    pub account_type: Option<String>,
    /// Permissions granted to the installation (e.g. "contents: read")
    pub permissions: String,
    /// `all` or `selected`, when GitHub reports it.
    pub repository_selection: Option<String>,
}

/// GitHub App service for installation-based repo access.
///
/// Unlike OAuth Apps, GitHub Apps use:
/// 1. App installation flow (user installs app on repos, not OAuth consent)
/// 2. Short-lived installation access tokens (1h TTL, minted on demand)
/// 3. Granular per-repo permissions instead of broad OAuth scopes
pub struct GitHubAppService {
    app_id: String,
    private_key: String,
    app_slug: String,
    setup_url: String,
    client_id: Option<String>,
    client_secret: Option<String>,
    endpoints: crate::github_apps::GitHubEndpoints,
}

/// Upper bound on `/user/installations` pages scanned (100 per page).
const MAX_USER_INSTALLATION_PAGES: u32 = 10;

impl GitHubAppService {
    pub fn new(config: &GitHubConnectionConfig) -> Self {
        Self {
            app_id: config.app_id.clone(),
            private_key: config.private_key.clone(),
            app_slug: config.app_slug.clone(),
            setup_url: config.setup_url.clone(),
            client_id: config.client_id.clone(),
            client_secret: config.client_secret.clone(),
            endpoints: config.endpoints.clone(),
        }
    }

    fn api_url(&self, path: &str) -> String {
        format!("{}{path}", self.endpoints.api_url.trim_end_matches('/'))
    }

    fn web_url(&self, path: &str) -> String {
        format!("{}{path}", self.endpoints.web_url.trim_end_matches('/'))
    }

    fn http_client() -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .unwrap_or_default()
    }

    /// Generate URL for GitHub App installation.
    /// User clicks this to install the app on their repos.
    pub fn installation_url(&self, state: &str) -> OAuthAuthorizationUrl {
        let url = self.web_url(&format!(
            "/apps/{}/installations/new?state={}",
            self.app_slug,
            urlencoding::encode(state)
        ));
        OAuthAuthorizationUrl {
            url,
            state: state.to_string(),
        }
    }

    /// Create a JWT for authenticating as the GitHub App.
    /// Valid for up to 10 minutes. Used to call GitHub API as the App.
    pub fn create_app_jwt(&self) -> Result<String> {
        use jsonwebtoken::{Algorithm, EncodingKey, Header};

        let now = chrono::Utc::now().timestamp();
        let claims = serde_json::json!({
            "iat": now - 60,          // 60s in past for clock drift
            "exp": now + (10 * 60),   // 10 minute max
            "iss": self.app_id,
        });

        let key = EncodingKey::from_rsa_pem(self.private_key.as_bytes())
            .context("Invalid GitHub App private key (must be PEM-encoded RSA)")?;
        let header = Header::new(Algorithm::RS256);
        let token = jsonwebtoken::encode(&header, &claims, &key)
            .context("Failed to sign GitHub App JWT")?;
        Ok(token)
    }

    /// Verify an installation exists and return its details.
    /// Called during the installation callback to validate the installation_id.
    pub async fn verify_installation(
        &self,
        installation_id: i64,
    ) -> Result<GitHubInstallationResult> {
        let jwt = self.create_app_jwt()?;
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(60))
            .build()
            .unwrap_or_default();

        let response = client
            .get(self.api_url(&format!("/app/installations/{installation_id}")))
            .header("Authorization", format!("Bearer {jwt}"))
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "Everruns")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await
            .context("Failed to verify GitHub App installation")?;

        if !response.status().is_success() {
            let status = response.status();
            let body = everruns_contracts::http_body::error_text(response).await;
            anyhow::bail!(
                "GitHub API returned {status} verifying installation {installation_id}: {body}"
            );
        }

        let installation: GitHubInstallation = response
            .json()
            .await
            .context("Failed to parse installation response")?;

        let permissions = format_installation_permissions(&installation.permissions);

        Ok(GitHubInstallationResult {
            installation_id,
            account_id: installation.account.id.to_string(),
            account_login: installation.account.login,
            account_type: installation.account.account_type,
            permissions,
            repository_selection: installation.repository_selection,
        })
    }

    /// Mint a short-lived installation access token (1h TTL).
    /// Called at tool execution time to get a fresh token for git operations.
    pub async fn mint_installation_token(&self, installation_id: i64) -> Result<String> {
        let jwt = self.create_app_jwt()?;
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(60))
            .build()
            .unwrap_or_default();

        let response = client
            .post(self.api_url(&format!(
                "/app/installations/{installation_id}/access_tokens"
            )))
            .header("Authorization", format!("Bearer {jwt}"))
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "Everruns")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await
            .context("Failed to mint GitHub installation token")?;

        if !response.status().is_success() {
            let status = response.status();
            let body = everruns_contracts::http_body::error_text(response).await;
            anyhow::bail!(
                "GitHub API returned {status} minting installation token for {installation_id}: {body}"
            );
        }

        let token_response: GitHubInstallationTokenResponse = response
            .json()
            .await
            .context("Failed to parse installation token response")?;

        Ok(token_response.token)
    }

    fn client_credentials(&self) -> Result<(&str, &str)> {
        match (self.client_id.as_deref(), self.client_secret.as_deref()) {
            (Some(id), Some(secret)) => Ok((id, secret)),
            _ => anyhow::bail!(
                "GitHub App user authorization requires GITHUB_APP_CLIENT_ID and GITHUB_APP_CLIENT_SECRET"
            ),
        }
    }

    /// URL that asks the signed-in GitHub user to authorize this App, so the
    /// callback receives a `code` bound to that GitHub user. Already-authorized
    /// users are sent straight back without a prompt.
    pub fn user_authorization_url(&self, state: &str) -> Result<String> {
        let (client_id, _) = self.client_credentials()?;
        Ok(self.web_url(&format!(
            "/login/oauth/authorize?client_id={}&state={}&redirect_uri={}",
            urlencoding::encode(client_id),
            urlencoding::encode(state),
            urlencoding::encode(&self.setup_url)
        )))
    }

    /// Prove that the GitHub user who produced `code` can access
    /// `installation_id`.
    ///
    /// THREAT[TM-GITHUB-005]: installation IDs are guessable integers and the
    /// install callback is a browser redirect, so `installation_id` in the
    /// query is only a claim. GitHub lists an installation under
    /// `GET /user/installations` only for users who can access it, which makes
    /// the user-to-server token the ownership proof.
    pub async fn user_can_access_installation(
        &self,
        code: &str,
        installation_id: i64,
    ) -> Result<bool> {
        let token = self.exchange_user_code(code).await?;
        let client = Self::http_client();
        for page in 1..=MAX_USER_INSTALLATION_PAGES {
            let response = client
                .get(self.api_url(&format!("/user/installations?per_page=100&page={page}")))
                .bearer_auth(&token)
                .header("Accept", "application/vnd.github+json")
                .header("User-Agent", "Everruns")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .send()
                .await
                .context("Failed to list GitHub user installations")?;
            if !response.status().is_success() {
                anyhow::bail!(
                    "GitHub API returned {} listing user installations",
                    response.status()
                );
            }
            let body: GitHubUserInstallations = response
                .json()
                .await
                .context("Failed to parse user installations response")?;
            if body.installations.iter().any(|i| i.id == installation_id) {
                return Ok(true);
            }
            if body.installations.len() < 100 {
                break;
            }
        }
        Ok(false)
    }

    /// Exchange a user-authorization `code` for a user-to-server token.
    async fn exchange_user_code(&self, code: &str) -> Result<String> {
        let (client_id, client_secret) = self.client_credentials()?;
        let response = Self::http_client()
            .post(self.web_url("/login/oauth/access_token"))
            .header("Accept", "application/json")
            .header("User-Agent", "Everruns")
            .json(&serde_json::json!({
                "client_id": client_id,
                "client_secret": client_secret,
                "code": code,
            }))
            .send()
            .await
            .context("Failed to exchange GitHub user authorization code")?;
        if !response.status().is_success() {
            anyhow::bail!(
                "GitHub returned {} exchanging user authorization code",
                response.status()
            );
        }
        // GitHub reports a bad or expired code as 200 with an `error` field.
        let body: GitHubUserTokenResponse = response
            .json()
            .await
            .context("Failed to parse GitHub user token response")?;
        body.access_token.ok_or_else(|| {
            anyhow::anyhow!(
                "GitHub rejected the user authorization code: {}",
                body.error.unwrap_or_else(|| "no access token".into())
            )
        })
    }
}

#[derive(Debug, Deserialize)]
struct GitHubUserInstallations {
    installations: Vec<GitHubUserInstallation>,
}

#[derive(Debug, Deserialize)]
struct GitHubUserInstallation {
    id: i64,
}

#[derive(Debug, Deserialize)]
struct GitHubUserTokenResponse {
    access_token: Option<String>,
    error: Option<String>,
}

/// A shared App installation's permissions as stored on its connection, e.g.
/// `contents: read, issues: write`.
pub fn format_installation_permissions(permissions: &serde_json::Value) -> String {
    permissions
        .as_object()
        .map(|obj| {
            obj.iter()
                .map(|(k, v)| format!("{k}: {}", v.as_str().unwrap_or("unknown")))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

#[derive(Debug, Deserialize)]
struct GitHubInstallation {
    account: GitHubInstallationAccount,
    permissions: serde_json::Value,
    #[serde(default)]
    repository_selection: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubInstallationAccount {
    id: i64,
    login: String,
    #[serde(default, rename = "type")]
    account_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubInstallationTokenResponse {
    token: String,
}

/// URL encoding helper
mod urlencoding {
    pub fn encode(s: &str) -> String {
        let mut result = String::new();
        for c in s.chars() {
            match c {
                'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => result.push(c),
                ' ' => result.push_str("%20"),
                _ => {
                    for byte in c.to_string().as_bytes() {
                        result.push_str(&format!("%{:02X}", byte));
                    }
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_oauth_provider_from_str() {
        assert_eq!(OAuthProvider::parse("google"), Some(OAuthProvider::Google));
        assert_eq!(OAuthProvider::parse("GOOGLE"), Some(OAuthProvider::Google));
        assert_eq!(OAuthProvider::parse("github"), Some(OAuthProvider::GitHub));
        assert_eq!(OAuthProvider::parse("GITHUB"), Some(OAuthProvider::GitHub));
        assert_eq!(OAuthProvider::parse("invalid"), None);
    }

    #[test]
    fn github_user_authorization_fails_closed_without_client_credentials() {
        let mut config = GitHubConnectionConfig {
            app_id: "1".into(),
            private_key: String::new(),
            app_slug: "everruns".into(),
            setup_url: "https://everruns.example/api/v1/user/connections/github/callback".into(),
            client_id: Some("Iv1.abc".into()),
            client_secret: None,
            webhook_secret: None,
            endpoints: Default::default(),
        };
        assert!(
            GitHubAppService::new(&config)
                .user_authorization_url("s")
                .is_err()
        );
        config.client_secret = Some("secret".into());
        assert_eq!(
            GitHubAppService::new(&config)
                .user_authorization_url("s 1")
                .unwrap(),
            "https://github.com/login/oauth/authorize?client_id=Iv1.abc&state=s%201&redirect_uri=https%3A%2F%2Feverruns.example%2Fapi%2Fv1%2Fuser%2Fconnections%2Fgithub%2Fcallback"
        );
    }

    #[test]
    fn test_oauth_provider_as_str() {
        assert_eq!(OAuthProvider::Google.as_str(), "google");
        assert_eq!(OAuthProvider::GitHub.as_str(), "github");
    }

    fn gh_email(email: &str, primary: bool, verified: bool) -> GitHubEmail {
        GitHubEmail {
            email: email.to_string(),
            primary,
            verified,
        }
    }

    // EVE-702: a public profile email inherits the verified flag from the
    // matching /user/emails entry.
    #[test]
    fn github_email_uses_verified_flag_of_public_email() {
        let emails = vec![gh_email("Pub@x.com", true, true)];
        assert_eq!(
            select_github_email(Some("pub@x.com".to_string()), &emails),
            Some(("pub@x.com".to_string(), true))
        );
    }

    // EVE-702: a public email GitHub does not list as verified fails closed.
    #[test]
    fn github_email_public_absent_from_list_is_unverified() {
        let emails = vec![gh_email("other@x.com", true, true)];
        assert_eq!(
            select_github_email(Some("pub@x.com".to_string()), &emails),
            Some(("pub@x.com".to_string(), false))
        );
    }

    // EVE-702: with no public email, fall back to the primary and carry its
    // real verified flag (here: primary but unverified).
    #[test]
    fn github_email_falls_back_to_primary_with_real_flag() {
        let emails = vec![
            gh_email("sec@x.com", false, true),
            gh_email("primary@x.com", true, false),
        ];
        assert_eq!(
            select_github_email(None, &emails),
            Some(("primary@x.com".to_string(), false))
        );
    }

    // EVE-702: no usable email at all yields None (surfaced as an error).
    #[test]
    fn github_email_none_when_no_email_available() {
        assert_eq!(select_github_email(None, &[]), None);
    }
}
