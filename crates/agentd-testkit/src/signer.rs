//! A control plane's org token signing key and its JWKS, for tests of the
//! gateway's org token check (`everruns_agentd::org_token`).

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use base64::Engine as _;
use everruns_agentd::org_token::OrgTokenClaims;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, EncodingKey, Header};

/// A P-384 signing key named `kid`.
pub struct Signer {
    pkcs8: Vec<u8>,
    public: Vec<u8>,
    pub kid: String,
}

impl Signer {
    pub fn new(kid: &str) -> anyhow::Result<Self> {
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, &SystemRandom::new())
                .map_err(|e| anyhow::anyhow!("{e}"))?;
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, pkcs8.as_ref())
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(Self {
            public: pair.public_key().as_ref().to_vec(),
            pkcs8: pkcs8.as_ref().to_vec(),
            kid: kid.into(),
        })
    }

    /// The JWKS the control plane serves at `/.well-known/jwks.json`.
    pub fn jwks(&self) -> anyhow::Result<JwkSet> {
        let b64 = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        // SEC 1 uncompressed point: 0x04, then x and y.
        let (x, y) = (b64(&self.public[1..49]), b64(&self.public[49..]));
        Ok(serde_json::from_value(serde_json::json!({
            "keys": [{ "kty": "EC", "crv": "P-384", "x": x, "y": y, "kid": self.kid, "alg": "ES384", "use": "sig" }]
        }))?)
    }

    /// A token for `org` on data plane `dp` with `scope`, valid `ttl_secs`
    /// (negative: already expired).
    pub fn token(&self, org: &str, dp: &str, scope: &str, ttl_secs: i64) -> anyhow::Result<String> {
        let now = chrono::Utc::now().timestamp();
        let claims = OrgTokenClaims {
            sub: "user-1".into(),
            org: org.into(),
            dp: dp.into(),
            scope: scope.into(),
            iat: now,
            exp: now + ttl_secs,
            jti: uuid::Uuid::new_v4().to_string(),
        };
        let mut header = Header::new(Algorithm::ES384);
        header.kid = Some(self.kid.clone());
        Ok(jsonwebtoken::encode(
            &header,
            &claims,
            &EncodingKey::from_ec_der(&self.pkcs8),
        )?)
    }
}
