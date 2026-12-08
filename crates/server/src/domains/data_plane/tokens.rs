//! Org tokens (cp-dp-protocol.md, "Org tokens"): short EdDSA JWTs that tell
//! a data plane's gateways which org a caller acts for, checked there with
//! this server's JWKS and no call back.
//!
//! Decisions:
//! - One signing key at a time, generated on first use and stored under the
//!   server's secrets key. A retired key stays in the JWKS for a day, longer
//!   than any token it signed lives. An emergency-revoked key is omitted
//!   immediately and is never selected for signing again.
//! - A token lives ten minutes. A caller (the console, the CLI, an API key
//!   at the edge) exchanges its own credential for one at
//!   `POST /v1/platform/auth/token` and refreshes it before it ends, so a revoked
//!   user or key stops within ten minutes.
//! - The scope is `sessions:write`: the org's members drive the org's
//!   sessions. A data plane's `admin` scope is for operators and is never
//!   minted here.

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::Engine as _;
use everruns_contracts::dataplane::OrgTokenClaims;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde_json::{Value, json};

use super::ControlPlane;
use crate::storage::{DpSigningKeyRow, EncryptionService};

/// How long an org token lives, unless `DATA_PLANE_TOKEN_TTL_SECS` says
/// otherwise (the expiry checks run with a short one).
pub const TOKEN_TTL_SECS: i64 = 600;

fn token_ttl_secs() -> i64 {
    std::env::var("DATA_PLANE_TOKEN_TTL_SECS")
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|ttl| *ttl > 0)
        .unwrap_or(TOKEN_TTL_SECS)
}
/// The scope members get.
pub const SESSIONS_SCOPE: &str = "sessions:write";
/// How long a retired key stays published.
const RETIRED_KEPT: chrono::Duration = chrono::Duration::hours(24);

fn generate(encryption: &EncryptionService) -> anyhow::Result<DpSigningKeyRow> {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .map_err(|_| anyhow::anyhow!("could not generate an Ed25519 key"))?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|_| anyhow::anyhow!("could not read the generated Ed25519 key"))?;
    let x = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(pair.public_key().as_ref());
    let kid = format!("dpk_{}", uuid::Uuid::new_v4().simple());
    Ok(DpSigningKeyRow {
        public_jwk: json!({
            "kty": "OKP", "crv": "Ed25519", "alg": "EdDSA", "use": "sig", "kid": kid, "x": x,
        }),
        kid,
        private_key_encrypted: encryption.encrypt(pkcs8.as_ref())?,
        retired_at: None,
        revoked_at: None,
    })
}

/// The current signing key, made on first use.
async fn current(cp: &ControlPlane) -> anyhow::Result<DpSigningKeyRow> {
    if let Some(row) = cp
        .db
        .dp_signing_keys()
        .await?
        .into_iter()
        .find(|k| k.retired_at.is_none() && k.revoked_at.is_none())
    {
        return Ok(row);
    }
    cp.db
        .dp_insert_signing_key(&generate(cp.encryption()?)?)
        .await?;
    cp.db
        .dp_signing_keys()
        .await?
        .into_iter()
        .find(|k| k.retired_at.is_none() && k.revoked_at.is_none())
        .ok_or_else(|| anyhow::anyhow!("no org token signing key"))
}

/// `GET /.well-known/jwks.json`. A server with no secrets key has no data
/// planes and publishes no keys.
pub async fn jwks(cp: &ControlPlane) -> anyhow::Result<Value> {
    if cp.encryption.is_none() {
        return Ok(json!({ "keys": [] }));
    }
    current(cp).await?;
    let now = chrono::Utc::now();
    let keys: Vec<Value> = cp
        .db
        .dp_signing_keys()
        .await?
        .into_iter()
        .filter(|k| k.revoked_at.is_none() && k.retired_at.is_none_or(|at| now - at < RETIRED_KEPT))
        .map(|k| k.public_jwk)
        .collect();
    Ok(json!({ "keys": keys }))
}

/// An org token for `sub` acting in `org_id`, on the org's data plane.
pub async fn issue(cp: &ControlPlane, org_id: i64, sub: &str) -> anyhow::Result<(String, i64)> {
    let org = cp
        .db
        .dp_org(org_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("the org is not on a data plane"))?;
    let key = current(cp).await?;
    let pkcs8 = cp.encryption()?.decrypt(&key.private_key_encrypted)?;
    let now = chrono::Utc::now().timestamp();
    let claims = OrgTokenClaims {
        sub: sub.to_owned(),
        org: super::org_public(org_id),
        dp: org.data_plane_id,
        scope: SESSIONS_SCOPE.to_owned(),
        iat: now,
        exp: now + token_ttl_secs(),
        jti: uuid::Uuid::new_v4().to_string(),
    };
    let mut header = Header::new(Algorithm::EdDSA);
    header.kid = Some(key.kid);
    let token = jsonwebtoken::encode(&header, &claims, &EncodingKey::from_ed_der(&pkcs8))?;
    Ok((token, claims.exp))
}
