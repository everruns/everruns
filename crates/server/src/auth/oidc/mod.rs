// Sign-in through any OpenID Connect provider (Keycloak, Okta, Auth0, a
// company identity service).
// Decision: the provider proves identity only. Organizations, roles, personal
// access tokens and MCP grants stay in Everruns.
// Decision: authorization code + PKCE (S256), state, nonce, exact issuer and
// audience, and a public-key signature are mandatory; there is no setting that
// relaxes them (TM-AUTH-007).
// Decision: endpoints come from the issuer's discovery document, read on each
// sign-in. Sign-ins are rare, and a cache would outlive a key rotation.

use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use rand::RngExt;
use serde::{Deserialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use url::Url;

use super::config::OAuthProviderConfig;
use super::oauth::OAuthUserInfo;

/// Provider segment of the sign-in URLs, whatever `AUTH_OIDC_PROVIDER_ID` is.
pub const OIDC_ROUTE_ID: &str = "oidc";
const MAX_PICTURE_URL_LENGTH: usize = 2048;
const RETRY_DELAY: Duration = Duration::from_millis(200);

/// OpenID Connect provider configuration.
#[derive(Debug, Clone)]
pub struct OidcConfig {
    pub base: OAuthProviderConfig,
    /// Issuer exactly as the provider publishes it.
    pub issuer: String,
    /// Name on the sign-in button ("Continue with ...").
    pub display_name: String,
    /// Key that accounts are linked under in the database. Changing it on a
    /// running deployment orphans the existing links.
    pub provider_id: String,
}

impl OidcConfig {
    /// Read the `AUTH_OIDC_*` settings. `Ok(None)` when none of the required
    /// ones is set; an error when only some are, or one is invalid.
    pub fn from_vars(
        base_url: &str,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Self>, String> {
        let get = |key: &str| {
            get(key)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let (issuer, client_id, client_secret) = match (
            get("AUTH_OIDC_ISSUER"),
            get("AUTH_OIDC_CLIENT_ID"),
            get("AUTH_OIDC_CLIENT_SECRET"),
        ) {
            (None, None, None) => return Ok(None),
            (Some(issuer), Some(id), Some(secret)) => (issuer, id, secret),
            _ => {
                return Err(
                    "AUTH_OIDC_ISSUER, AUTH_OIDC_CLIENT_ID and AUTH_OIDC_CLIENT_SECRET \
                     must be set together"
                        .to_string(),
                );
            }
        };
        if !Url::parse(&issuer).is_ok_and(|url| is_trusted_endpoint(&url) && url.query().is_none())
        {
            return Err(
                "AUTH_OIDC_ISSUER must be an https URL without a query or fragment \
                 (http is accepted for localhost only)"
                    .to_string(),
            );
        }
        let provider_id = get("AUTH_OIDC_PROVIDER_ID").unwrap_or_else(|| OIDC_ROUTE_ID.to_string());
        let valid = provider_id.len() <= 64
            && provider_id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
        if !valid || matches!(provider_id.as_str(), "local" | "google" | "github") {
            return Err(
                "AUTH_OIDC_PROVIDER_ID must be up to 64 lowercase letters, digits, '-' or '_', \
                 and not local, google or github"
                    .to_string(),
            );
        }
        Ok(Some(Self {
            base: OAuthProviderConfig {
                client_id,
                client_secret,
                redirect_uri: get("AUTH_OIDC_REDIRECT_URI").unwrap_or_else(|| {
                    format!(
                        "{}/v1/auth/callback/{OIDC_ROUTE_ID}",
                        base_url.trim_end_matches('/')
                    )
                }),
            },
            issuer,
            display_name: get("AUTH_OIDC_NAME").unwrap_or_else(|| "SSO".to_string()),
            provider_id,
        }))
    }
}

/// HTTPS, or plain HTTP to this machine, with no embedded credentials.
fn is_trusted_endpoint(url: &Url) -> bool {
    let local = match url.host() {
        Some(url::Host::Domain(host)) => host == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => return false,
    };
    (url.scheme() == "https" || (url.scheme() == "http" && local))
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

/// An endpoint from the discovery document, refused when it is not secure.
fn endpoint(value: &str) -> Result<Url> {
    let url = Url::parse(value).context("OIDC discovery document has an invalid endpoint")?;
    ensure!(
        is_trusted_endpoint(&url),
        "OIDC discovery document lists an insecure endpoint: {url}"
    );
    Ok(url)
}

/// Per-attempt secrets, kept in an HttpOnly cookie between the redirect and
/// the callback.
pub struct OidcFlow {
    nonce: String,
    verifier: String,
}

impl OidcFlow {
    pub fn generate() -> Self {
        let token = || {
            let bytes: [u8; 32] = rand::rng().random();
            URL_SAFE_NO_PAD.encode(bytes)
        };
        Self {
            nonce: token(),
            verifier: token(),
        }
    }

    pub fn to_cookie_value(&self) -> String {
        format!("{}.{}", self.nonce, self.verifier)
    }

    pub fn from_cookie_value(value: &str) -> Option<Self> {
        let (nonce, verifier) = value.split_once('.')?;
        (!nonce.is_empty() && !verifier.is_empty()).then(|| Self {
            nonce: nonce.to_string(),
            verifier: verifier.to_string(),
        })
    }

    fn challenge(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()))
    }
}

#[derive(Debug, Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    userinfo_endpoint: Option<String>,
    #[serde(default)]
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct TokenResponse {
    id_token: String,
    access_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Claims {
    sub: String,
    aud: Audience,
    azp: Option<String>,
    nonce: Option<String>,
    #[serde(flatten)]
    profile: Profile,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

#[derive(Debug, Default, Deserialize)]
struct Profile {
    email: Option<String>,
    email_verified: Option<bool>,
    name: Option<String>,
    preferred_username: Option<String>,
    picture: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UserInfo {
    sub: String,
    #[serde(flatten)]
    profile: Profile,
}

pub struct OidcService<'a> {
    config: &'a OidcConfig,
}

impl<'a> OidcService<'a> {
    pub fn new(config: &'a OidcConfig) -> Self {
        Self { config }
    }

    async fn discover(&self) -> Result<Discovery> {
        let url = format!(
            "{}/.well-known/openid-configuration",
            self.config.issuer.trim_end_matches('/')
        );
        let discovery: Discovery = get_json(Url::parse(&url)?, None)
            .await
            .context("OIDC discovery failed")?;
        ensure!(
            discovery.issuer.trim_end_matches('/') == self.config.issuer.trim_end_matches('/'),
            "OIDC discovery document names a different issuer: {}",
            discovery.issuer
        );
        Ok(discovery)
    }

    pub async fn authorization_url(&self, state: &str, flow: &OidcFlow) -> Result<String> {
        let mut url = endpoint(&self.discover().await?.authorization_endpoint)?;
        url.query_pairs_mut().extend_pairs([
            ("client_id", self.config.base.client_id.as_str()),
            ("redirect_uri", self.config.base.redirect_uri.as_str()),
            ("response_type", "code"),
            ("scope", "openid profile email"),
            ("state", state),
            ("nonce", flow.nonce.as_str()),
            ("code_challenge", flow.challenge().as_str()),
            ("code_challenge_method", "S256"),
        ]);
        Ok(url.into())
    }

    pub async fn exchange_code(&self, code: &str, flow: &OidcFlow) -> Result<OAuthUserInfo> {
        let discovery = self.discover().await?;
        let tokens = self.redeem(&discovery, code, flow).await?;
        let jwks: JwkSet = get_json(endpoint(&discovery.jwks_uri)?, None)
            .await
            .context("OIDC key fetch failed")?;
        let claims = self.verify(&tokens.id_token, &jwks, &discovery.issuer, flow)?;

        // Some providers keep profile claims out of the ID token and serve them
        // from userinfo only.
        let mut profile = claims.profile;
        if profile.email.is_none()
            && let (Some(url), Some(token)) = (
                discovery.userinfo_endpoint.as_deref(),
                tokens.access_token.as_deref(),
            )
        {
            let info: UserInfo = get_json(endpoint(url)?, Some(token))
                .await
                .context("OIDC userinfo fetch failed")?;
            ensure!(
                info.sub == claims.sub,
                "OIDC userinfo describes another user"
            );
            profile = info.profile;
        }

        let email = profile
            .email
            .map(|email| email.trim().to_string())
            .filter(|email| !email.is_empty())
            .context("OIDC provider returned no email")?;
        let name = [profile.name, profile.preferred_username]
            .into_iter()
            .flatten()
            .map(|name| name.trim().to_string())
            .find(|name| !name.is_empty())
            .unwrap_or_else(|| email.clone());
        Ok(OAuthUserInfo {
            provider_id: claims.sub,
            email,
            name,
            avatar_url: profile.picture.as_deref().and_then(safe_picture_url),
            // Absent means unverified: the identity gate then refuses it.
            email_verified: profile.email_verified.unwrap_or(false),
        })
    }

    async fn redeem(
        &self,
        discovery: &Discovery,
        code: &str,
        flow: &OidcFlow,
    ) -> Result<TokenResponse> {
        let base = &self.config.base;
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", base.redirect_uri.as_str()),
            ("code_verifier", flow.verifier.as_str()),
        ];
        let post_auth = discovery
            .token_endpoint_auth_methods_supported
            .as_ref()
            .is_some_and(|methods| methods.iter().any(|m| m == "client_secret_post"));
        let mut request = http_client().post(endpoint(&discovery.token_endpoint)?);
        if post_auth {
            form.push(("client_id", base.client_id.as_str()));
            form.push(("client_secret", base.client_secret.as_str()));
        } else {
            // The specification's default. RFC 6749 section 2.3.1: both parts
            // are form-encoded before they go into the header.
            request = request.basic_auth(
                urlencoding::encode(&base.client_id),
                Some(urlencoding::encode(&base.client_secret)),
            );
        }
        let request = request.form(&form);
        // The code is single-use, so only a connection that was never
        // established is safe to repeat.
        let retry = request.try_clone();
        let response = match (request.send().await, retry) {
            (Err(error), Some(retry)) if error.is_connect() => {
                tokio::time::sleep(RETRY_DELAY).await;
                retry.send().await
            }
            (result, _) => result,
        }
        .context("OIDC token exchange failed")?;
        let status = response.status();
        if !status.is_success() {
            // The error code only: the body may echo request parameters.
            #[derive(Deserialize)]
            struct ErrorBody {
                error: String,
            }
            let code = response
                .json::<ErrorBody>()
                .await
                .map(|body| body.error)
                .unwrap_or_default();
            bail!("OIDC token endpoint answered {status} {code}");
        }
        response
            .json()
            .await
            .context("OIDC token response has no ID token")
    }

    fn verify(&self, token: &str, jwks: &JwkSet, issuer: &str, flow: &OidcFlow) -> Result<Claims> {
        let header = decode_header(token).context("OIDC ID token is malformed")?;
        ensure!(
            is_public_key_algorithm(header.alg),
            "OIDC ID token is signed with {:?}, not a public key",
            header.alg
        );
        // `kid` is optional when the provider publishes a single key.
        let key = match header.kid.as_deref() {
            Some(kid) => jwks.find(kid),
            None if jwks.keys.len() == 1 => jwks.keys.first(),
            None => None,
        }
        .context("OIDC ID token is signed with an unknown key")?;
        let key = DecodingKey::from_jwk(key).context("OIDC signing key is unusable")?;

        let client_id = self.config.base.client_id.as_str();
        let mut validation = Validation::new(header.alg);
        validation.set_issuer(&[issuer]);
        validation.set_audience(&[client_id]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        let claims = decode::<Claims>(token, &key, &validation)
            .context("OIDC ID token was rejected")?
            .claims;

        ensure!(
            claims.nonce.as_deref() == Some(flow.nonce.as_str()),
            "OIDC ID token belongs to another sign-in"
        );
        ensure!(
            !claims.sub.trim().is_empty(),
            "OIDC ID token has no subject"
        );
        // OIDC Core 3.1.3.7: when the token is also meant for others, `azp` must
        // name this client.
        let shared = match &claims.aud {
            Audience::One(audience) => audience != client_id,
            Audience::Many(audiences) => audiences.iter().any(|a| a != client_id),
        };
        ensure!(
            match claims.azp.as_deref() {
                Some(azp) => azp == client_id,
                None => !shared,
            },
            "OIDC ID token was issued to another client"
        );
        Ok(claims)
    }
}

fn is_public_key_algorithm(alg: Algorithm) -> bool {
    !matches!(alg, Algorithm::HS256 | Algorithm::HS384 | Algorithm::HS512)
}

fn http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            // No idle connections: sign-ins are rare, so a kept one is usually
            // dead by the next. In tests it also outlives the runtime that
            // made it, and a mock provider reusing the port then hits it.
            .pool_max_idle_per_host(0)
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default()
    })
}

/// GET a JSON document, repeating once when no response arrived. A provider's
/// edge may drop an idle connection, and the next sign-in would find it dead.
async fn get_json<T: DeserializeOwned>(url: Url, bearer: Option<&str>) -> Result<T> {
    let send = || {
        let mut request = http_client().get(url.clone());
        if let Some(token) = bearer {
            request = request.bearer_auth(token);
        }
        request.send()
    };
    let response = match send().await {
        Err(error) if error.is_request() => {
            tokio::time::sleep(RETRY_DELAY).await;
            send().await
        }
        result => result,
    }?;
    Ok(response.error_for_status()?.json().await?)
}

fn safe_picture_url(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() > MAX_PICTURE_URL_LENGTH {
        return None;
    }
    let url = Url::parse(value).ok()?;
    (url.scheme() == "https" && is_trusted_endpoint(&url)).then(|| url.into())
}

#[cfg(test)]
mod tests;
