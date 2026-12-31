//! Org tokens (cp-dp-protocol.md, "Org tokens"): short ES384 JWTs that tell
//! a data plane's gateways which org a caller acts for, checked there with
//! this server's JWKS and no call back.
//!
//! Decisions:
//! - One signing key at a time, generated on first use and stored under the
//!   server's secrets key. A retired key stays in the JWKS for a day, longer
//!   than any token it signed lives. An emergency-revoked key is omitted
//!   immediately and is never selected for signing again.
//! - ES384 (P-384): Ed25519 and P-256 are on the list NIST and CISA ask to
//!   replace (2026-12-30), and `jsonwebtoken` cannot sign ML-DSA yet. A key of
//!   another algorithm left by an earlier version is retired on first use, so
//!   its tokens still verify until they expire.
//! - A token lives ten minutes. A caller (the console, the CLI, an API key
//!   at the edge) exchanges its own credential for one at
//!   `POST /v1/platform/auth/token` and refreshes it before it ends, so a revoked
//!   user or key stops within ten minutes.
//! - The scope is `sessions:write`: the org's members drive the org's
//!   sessions. A data plane's `admin` scope is for operators and is never
//!   minted here.

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use base64::Engine as _;
use everruns_contracts::dataplane::{ORG_TOKEN_KID_PREFIX, OrgTokenClaims};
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

/// The JWK `alg` of the keys this server signs with.
const ALG: &str = "ES384";

fn usable(key: &DpSigningKeyRow) -> bool {
    key.retired_at.is_none() && key.revoked_at.is_none() && key.public_jwk["alg"] == ALG
}

fn generate(encryption: &EncryptionService) -> anyhow::Result<DpSigningKeyRow> {
    let algorithm = &ECDSA_P384_SHA384_FIXED_SIGNING;
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(algorithm, &SystemRandom::new())
        .map_err(|_| anyhow::anyhow!("could not generate a P-384 key"))?;
    let pair = EcdsaKeyPair::from_pkcs8(algorithm, pkcs8.as_ref())
        .map_err(|_| anyhow::anyhow!("could not read the generated P-384 key"))?;
    // SEC 1 uncompressed point: 0x04, then x and y of 48 bytes each.
    let point = pair.public_key().as_ref();
    anyhow::ensure!(
        point.len() == 97 && point[0] == 4,
        "unexpected P-384 public key encoding"
    );
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let kid = format!("{ORG_TOKEN_KID_PREFIX}{}", uuid::Uuid::new_v4().simple());
    Ok(DpSigningKeyRow {
        public_jwk: json!({
            "kty": "EC", "crv": "P-384", "alg": ALG, "use": "sig", "kid": kid,
            "x": b64(&point[1..49]), "y": b64(&point[49..]),
        }),
        kid,
        private_key_encrypted: encryption.encrypt(pkcs8.as_ref())?,
        retired_at: None,
        revoked_at: None,
    })
}

/// The current signing key, made on first use.
async fn current(cp: &ControlPlane) -> anyhow::Result<DpSigningKeyRow> {
    if let Some(row) = cp.db.dp_signing_keys().await?.into_iter().find(usable) {
        return Ok(row);
    }
    cp.db
        .dp_insert_signing_key(&generate(cp.encryption()?)?, ALG)
        .await?;
    cp.db
        .dp_signing_keys()
        .await?
        .into_iter()
        .find(usable)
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
    let mut header = Header::new(Algorithm::ES384);
    header.kid = Some(key.kid);
    let token = jsonwebtoken::encode(&header, &claims, &EncodingKey::from_ec_der(&pkcs8))?;
    Ok((token, claims.exp))
}
