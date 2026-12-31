//! Org tokens at the gateway (cp-dp-protocol.md, "Org tokens"): a JWT the
//! control plane signs (ES384) that names the org a caller acts for.
//!
//! Decisions:
//! - Checked against the control plane's JWKS, fetched and cached; an
//!   new keys are picked up without a restart. After the remote cache
//!   expires, verification requires a successful refresh.
//! - ES384 keys, and the Ed25519 keys control planes signed with before. Each
//!   key verifies only its own algorithm. A control plane drops a retired key
//!   from its JWKS after a day, and with it goes the last Ed25519 trust.
//! - Off unless configured (`AGENTD_JWKS_URL`): a test fleet and the step 6
//!   suites run open, as before. Configured, every `/v1/sessions` call
//!   needs a token with the `sessions:write` scope (or `admin`).
//! - The token's org is the session's tenant. A create bills the session to
//!   it (a different `org` or `tenant` in the body is refused), and every
//!   later call on a session checks the session's tenant against it. A
//!   session with no tenant is reachable only with `admin`.
//! - `dp` must name this data plane when one is configured
//!   (`AGENTD_DATA_PLANE`): a token minted for another data plane is refused.
//!   The variable may list several ids, comma-separated: the first is the
//!   plane's own, the rest are former ids still accepted while the control
//!   plane renames it ([`data_plane_ids`]).

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use jsonwebtoken::jwk::{AlgorithmParameters, EllipticCurve, Jwk, JwkSet, KeyAlgorithm};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use parking_lot::Mutex;

use everruns_contracts::dataplane::ORG_TOKEN_KID_PREFIX;
pub use everruns_contracts::dataplane::OrgTokenClaims;

/// The scope that may create and drive sessions.
pub const SESSIONS: &str = "sessions:write";
/// The scope that may do anything, including tenantless sessions.
pub const ADMIN: &str = "admin";
/// Minimum time between refresh attempts, including failed requests.
const REFETCH: Duration = Duration::from_secs(10);
/// Maximum age of remotely fetched keys used to verify a token.
const KEYS_FOR: Duration = Duration::from_secs(300);
/// Clock skew allowed on an org token's expiry, in seconds.
const LEEWAY_SECS: u64 = 5;

type ApiError = (StatusCode, String);

/// The ids in an `AGENTD_DATA_PLANE` value: the plane's own first, then
/// former ones.
///
/// Decision: renaming a data plane must not take it down. The control plane
/// renames its rows in one transaction and mints tokens for the new id from
/// then on, so the fleet first accepts both (`new,old` or `old,new`), then
/// reports the new one, then drops the old.
pub fn data_plane_ids(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}

pub struct OrgTokens {
    jwks_url: Option<String>,
    /// Ids a token may name; empty: any.
    data_planes: Vec<String>,
    http: reqwest::Client,
    keys: Mutex<Keys>,
    last_attempt: tokio::sync::Mutex<Option<Instant>>,
}

#[derive(Default)]
struct Keys {
    by_kid: HashMap<String, (Algorithm, DecodingKey)>,
    fetched: Option<Instant>,
}

impl OrgTokens {
    /// From `AGENTD_JWKS_URL` and `AGENTD_DATA_PLANE`; none when unset.
    pub fn from_env() -> Option<Arc<Self>> {
        let url = std::env::var("AGENTD_JWKS_URL")
            .ok()
            .filter(|u| !u.is_empty())?;
        let data_plane = std::env::var("AGENTD_DATA_PLANE")
            .ok()
            .filter(|d| !d.is_empty());
        Some(Arc::new(Self::new(Some(url), data_plane)))
    }

    pub fn new(jwks_url: Option<String>, data_plane: Option<String>) -> Self {
        Self {
            jwks_url,
            data_planes: data_plane
                .as_deref()
                .map(data_plane_ids)
                .unwrap_or_default(),
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .read_timeout(std::time::Duration::from_secs(60))
                .build()
                .unwrap_or_default(),
            keys: Mutex::default(),
            last_attempt: tokio::sync::Mutex::new(None),
        }
    }

    /// Whether a token for data plane `dp` is for this one (any of its ids).
    fn accepts(&self, dp: &str) -> bool {
        self.data_planes.is_empty() || self.data_planes.iter().any(|id| id == dp)
    }

    /// Trust `set` (tests, and a JWKS handed over at start).
    pub fn trust(&self, set: &JwkSet) -> Result<(), String> {
        self.replace_keys(set, Instant::now())
    }

    fn replace_keys(&self, set: &JwkSet, fetched: Instant) -> Result<(), String> {
        let mut by_kid = HashMap::new();
        for jwk in &set.keys {
            let Some(kid) = jwk.common.key_id.clone() else {
                continue;
            };
            // During a rollout the issuer can publish keys for newer verifiers.
            let Some(algorithm) = supported(jwk) else {
                continue;
            };
            let key = DecodingKey::from_jwk(jwk).map_err(|e| e.to_string())?;
            if by_kid.insert(kid, (algorithm, key)).is_some() {
                return Err("duplicate org token signing key id".into());
            }
        }
        *self.keys.lock() = Keys {
            by_kid,
            fetched: Some(fetched),
        };
        Ok(())
    }

    async fn refresh(&self, url: &str, kid: &str) -> Result<(), String> {
        // Recheck after taking the lock so one fetch serves concurrent requests.
        let mut last_attempt = self.last_attempt.lock().await;
        if matches!(self.key(kid), Ok(Some(_)))
            || last_attempt.is_some_and(|at| at.elapsed() < REFETCH)
        {
            return Ok(());
        }
        let started = Instant::now();
        *last_attempt = Some(started);
        let set: JwkSet = self
            .http
            .get(url)
            .header(axum::http::header::CACHE_CONTROL, "no-cache")
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        self.replace_keys(&set, started)
    }

    fn key(&self, kid: &str) -> Result<Option<(Algorithm, DecodingKey)>, ApiError> {
        let keys = self.keys.lock();
        if self.jwks_url.is_some() && keys.fetched.is_none_or(|at| at.elapsed() >= KEYS_FOR) {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "org token: signing keys unavailable".into(),
            ));
        }
        Ok(keys.by_kid.get(kid).cloned())
    }

    /// The claims of `token`, checked: signature, expiry, data plane.
    pub async fn verify(&self, token: &str) -> Result<OrgTokenClaims, ApiError> {
        let header = jsonwebtoken::decode_header(token).map_err(unauthorized)?;
        if !is_org_token_algorithm(header.alg) {
            return Err(unauthorized("org tokens are ES384"));
        }
        let kid = header
            .kid
            .ok_or_else(|| unauthorized("the token names no key"))?;
        if let Some(url) = &self.jwks_url
            && !matches!(self.key(&kid), Ok(Some(_)))
            && let Err(error) = self.refresh(url, &kid).await
        {
            tracing::warn!(error = %error.with_causes(), "the control plane's keys were not fetched");
        }
        let (algorithm, key) = self
            .key(&kid)?
            .ok_or_else(|| unauthorized("the token's key is not known"))?;
        // The key's algorithm, never the token's: decoding refuses another.
        let mut validation = Validation::new(algorithm);
        validation.validate_aud = false;
        // Decision: 5 s of clock skew, not jsonwebtoken's 60 s or a
        // generous 30: an org token lives minutes (30 s in the expiry
        // drill), and leeway is extra life for a token nobody refreshed.
        validation.leeway = LEEWAY_SECS;
        let claims = jsonwebtoken::decode::<OrgTokenClaims>(token, &key, &validation)
            .map_err(unauthorized)?
            .claims;
        if !self.accepts(&claims.dp) {
            return Err(unauthorized("the token is for another data plane"));
        }
        Ok(claims)
    }
}

/// The algorithm a published key verifies org tokens with; `None` for a key
/// this verifier does not use.
fn supported(jwk: &Jwk) -> Option<Algorithm> {
    match (&jwk.algorithm, jwk.common.key_algorithm) {
        (AlgorithmParameters::EllipticCurve(key), None | Some(KeyAlgorithm::ES384))
            if key.curve == EllipticCurve::P384 =>
        {
            Some(Algorithm::ES384)
        }
        (AlgorithmParameters::OctetKeyPair(key), None | Some(KeyAlgorithm::EdDSA))
            if key.curve == EllipticCurve::Ed25519 =>
        {
            Some(Algorithm::EdDSA)
        }
        _ => None,
    }
}

fn is_org_token_algorithm(algorithm: Algorithm) -> bool {
    matches!(algorithm, Algorithm::ES384 | Algorithm::EdDSA)
}

/// Whether `token` claims to be an org token: signed with an org token
/// algorithm by a key named like a control plane's. A hint for telling
/// credentials apart, not a check.
pub fn looks_like_org_token(token: &str) -> bool {
    jsonwebtoken::decode_header(token).is_ok_and(|header| {
        is_org_token_algorithm(header.alg)
            && header
                .kid
                .is_some_and(|kid| kid.starts_with(ORG_TOKEN_KID_PREFIX))
    })
}

impl OrgTokenClaimsExt for OrgTokenClaims {
    fn has(&self, scope: &str) -> bool {
        self.scope.split_whitespace().any(|s| s == scope)
    }

    fn may_drive(&self, tenant: Option<&str>) -> bool {
        if self.has(ADMIN) {
            return true;
        }
        self.has(SESSIONS) && tenant == Some(self.org.as_str())
    }
}

/// What a checked token allows.
pub trait OrgTokenClaimsExt {
    fn has(&self, scope: &str) -> bool;
    /// May this caller act on a session of `tenant`?
    fn may_drive(&self, tenant: Option<&str>) -> bool;
}

fn unauthorized(why: impl std::fmt::Display) -> ApiError {
    (StatusCode::UNAUTHORIZED, format!("org token: {why}"))
}

/// The header a client that also sends its own `Authorization` (a browser
/// with a console session) puts its org token in.
pub const HEADER: &str = "x-everruns-org-token";
/// The cookie a browser keeps its org token in (an `EventSource` sets no
/// headers).
pub const COOKIE: &str = "everruns_org_token";

/// The org token of a request, if any: the `X-Everruns-Org-Token` header,
/// the `everruns_org_token` cookie, or the bearer token, in that order.
pub fn bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    if let Some(token) = headers.get(HEADER).and_then(|v| v.to_str().ok()) {
        return Some(token.trim());
    }
    if let Some(token) = cookie(headers, COOKIE) {
        return Some(token);
    }
    headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

/// The value of cookie `name`, if the request carries it.
pub fn cookie<'a>(headers: &'a axum::http::HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue, header};
    use axum::response::IntoResponse;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn jwks(include_ed25519: bool) -> JwkSet {
        let mut keys = vec![serde_json::json!({
            "kty": "AKP", "alg": "ML-DSA-44", "kid": "future", "pub": "AA",
        })];
        if include_ed25519 {
            keys.push(serde_json::json!({
                "kty": "OKP", "alg": "EdDSA", "crv": "Ed25519", "kid": "current",
                "x": "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo",
            }));
        }
        serde_json::from_value(serde_json::json!({ "keys": keys })).unwrap()
    }

    #[test]
    fn mixed_jwks_keeps_supported_keys_and_removes_keys_no_longer_published() {
        let tokens = OrgTokens::new(None, None);
        tokens.trust(&jwks(true)).unwrap();
        assert!(tokens.key("current").unwrap().is_some());
        assert!(tokens.key("future").unwrap().is_none());
        tokens.trust(&jwks(false)).unwrap();
        assert!(tokens.key("current").unwrap().is_none());
    }

    fn token(algorithm: Algorithm, kid: &str, key: &jsonwebtoken::EncodingKey) -> String {
        let mut header = jsonwebtoken::Header::new(algorithm);
        header.kid = Some(kid.into());
        let claims = OrgTokenClaims {
            sub: "user".into(),
            org: "org".into(),
            dp: "dp".into(),
            scope: SESSIONS.into(),
            iat: 0,
            exp: 4_102_444_800,
            jti: "test".into(),
        };
        jsonwebtoken::encode(&header, &claims, key).unwrap()
    }

    #[tokio::test]
    async fn an_es384_key_and_an_older_ed25519_key_each_verify_only_their_own_algorithm() {
        use aws_lc_rs::signature::{ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
        use base64::Engine as _;
        let pair = EcdsaKeyPair::generate(&ECDSA_P384_SHA384_FIXED_SIGNING).unwrap();
        let point = pair.public_key().as_ref();
        let b64 = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        let mut set = jwks(true);
        set.keys.push(
            serde_json::from_value(serde_json::json!({
                "kty": "EC", "crv": "P-384", "alg": "ES384", "kid": "new",
                "x": b64(&point[1..49]), "y": b64(&point[49..]),
            }))
            .unwrap(),
        );
        let tokens = OrgTokens::new(None, None);
        tokens.trust(&set).unwrap();

        let der = pair.to_pkcs8v1().unwrap();
        let ec = jsonwebtoken::EncodingKey::from_ec_der(der.as_ref());
        let mut ed = hex::decode("302e020100300506032b657004220420").unwrap();
        ed.extend(
            hex::decode("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
                .unwrap(),
        );
        let ed = jsonwebtoken::EncodingKey::from_ed_der(&ed);
        // The public key as an HMAC secret: the classic confusion.
        let hmac = jsonwebtoken::EncodingKey::from_secret(point).unwrap();
        for (algorithm, kid, key, ok) in [
            (Algorithm::ES384, "new", &ec, true),
            (Algorithm::EdDSA, "current", &ed, true),
            (Algorithm::ES384, "current", &ec, false),
            (Algorithm::EdDSA, "new", &ed, false),
            (Algorithm::HS256, "new", &hmac, false),
        ] {
            let token = token(algorithm, kid, key);
            assert_eq!(
                tokens.verify(&token).await.is_ok(),
                ok,
                "{algorithm:?} with key {kid}"
            );
        }
    }

    #[tokio::test]
    async fn remote_keys_expire_when_jwks_refresh_fails() {
        let available = Arc::new(AtomicBool::new(false));
        let app = axum::Router::new()
            .route("/jwks", axum::routing::get(
                |axum::extract::State(available): axum::extract::State<Arc<AtomicBool>>| async move {
                    if available.load(Ordering::Relaxed) {
                        axum::Json(jwks(false)).into_response()
                    } else {
                        StatusCode::SERVICE_UNAVAILABLE.into_response()
                    }
                },
            ))
            .with_state(available.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let tokens = OrgTokens::new(Some(format!("http://{addr}/jwks")), None);
        // Start with only the supported key to reproduce the old verifier's behavior.
        let mut set = jwks(true);
        set.keys.remove(0);
        tokens.trust(&set).unwrap();
        let mut der = hex::decode("302e020100300506032b657004220420").unwrap();
        der.extend(
            hex::decode("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
                .unwrap(),
        );
        let token = token(
            Algorithm::EdDSA,
            "current",
            &jsonwebtoken::EncodingKey::from_ed_der(&der),
        );
        assert!(tokens.verify(&token).await.is_ok());
        tokens.keys.lock().fetched = Some(Instant::now() - KEYS_FOR);
        assert_eq!(
            tokens.verify(&token).await.unwrap_err().0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        available.store(true, Ordering::Relaxed);
        assert_eq!(
            tokens.verify(&token).await.unwrap_err().0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        *tokens.last_attempt.lock().await = Some(Instant::now() - REFETCH);
        assert_eq!(
            tokens.verify(&token).await.unwrap_err().0,
            StatusCode::UNAUTHORIZED
        );
        server.abort();
    }

    #[test]
    fn the_org_token_header_wins_then_the_cookie_then_the_bearer() {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer b"));
        assert_eq!(bearer(&headers), Some("b"));
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("a=1; everruns_org_token=c; z=2"),
        );
        assert_eq!(bearer(&headers), Some("c"));
        headers.insert(HEADER, HeaderValue::from_static("h"));
        assert_eq!(bearer(&headers), Some("h"));
    }

    #[test]
    fn a_renamed_plane_accepts_its_former_id_until_dropped() {
        assert_eq!(data_plane_ids(" new , old,,"), ["new", "old"]);
        let renaming = OrgTokens::new(None, Some("new,old".into()));
        assert!(renaming.accepts("new") && renaming.accepts("old"));
        assert!(!renaming.accepts("other"));
        let renamed = OrgTokens::new(None, Some("new".into()));
        assert!(renamed.accepts("new") && !renamed.accepts("old"));
        assert!(OrgTokens::new(None, None).accepts("anything"));
    }
}
