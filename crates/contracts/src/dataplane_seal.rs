//! Sealing of tenant secrets between the control plane and the data plane
//! (cp-dp-protocol.md, "Secrets"). One implementation for both sides, so
//! what the control plane seals the executors can open.
//!
//! Decisions:
//! - Two layers: the data plane's key (one per data plane) wraps each org's
//!   data key, and the org's data key seals that org's secrets. Rotating
//!   the data plane's key rewraps data keys only; secrets stay as sealed.
//! - AES-256-GCM, 12-byte random nonces. The additional data binds every
//!   ciphertext to where it belongs: a secret to its org, id and revision,
//!   a data key to its org and id. A ciphertext copied to another org,
//!   another secret or an older revision fails to open.
//! - A wrapped data key is base64(nonce ‖ ciphertext); a sealed secret
//!   carries its nonce and ciphertext as separate base64 fields.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use rand::Rng;

use crate::dataplane::{SealedSecret, SecretSource};

/// A 32-byte AES-256 key.
pub type Key = [u8; 32];

/// Why something didn't open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealError(pub String);

impl std::fmt::Display for SealError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SealError {}

fn err(what: impl Into<String>) -> SealError {
    SealError(what.into())
}

/// The additional data of a sealed secret.
pub fn secret_aad(org: &str, secret_id: &str, revision: u64) -> String {
    format!("everruns/dp/v1/secret/{org}/{secret_id}/{revision}")
}

fn source_aad(org: &str, secret_id: &str, revision: u64, source: SecretSource) -> String {
    match source {
        SecretSource::Stored => secret_aad(org, secret_id, revision),
        SecretSource::Env => format!("everruns/dp/v2/secret/{org}/{secret_id}/{revision}/env"),
        SecretSource::Resolve => {
            format!("everruns/dp/v2/secret/{org}/{secret_id}/{revision}/resolve")
        }
    }
}

/// The additional data of a wrapped data key.
pub fn data_key_aad(org: &str, data_key_id: &str) -> String {
    format!("everruns/dp/v1/data-key/{org}/{data_key_id}")
}

/// A key from its base64 form (`AGENTD_DP_KEY`, a control plane's setting).
pub fn key_from_base64(encoded: &str) -> Result<Key, SealError> {
    let raw = B64
        .decode(encoded.trim())
        .map_err(|e| err(format!("the key is not base64: {e}")))?;
    raw.try_into().map_err(|_| err("the key is not 32 bytes"))
}

/// A fresh random key (an org's data key).
pub fn random_key() -> Key {
    let mut key = [0u8; 32];
    rand::rng().fill_bytes(&mut key);
    key
}

/// A fresh random nonce.
pub fn random_nonce() -> [u8; 12] {
    let mut nonce = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce);
    nonce
}

fn cipher(key: &Key) -> Result<Aes256Gcm, SealError> {
    Aes256Gcm::new_from_slice(key).map_err(|e| err(e.to_string()))
}

fn encrypt(key: &Key, nonce: &[u8; 12], aad: &str, plain: &[u8]) -> Result<Vec<u8>, SealError> {
    let nonce = Nonce::try_from(&nonce[..]).map_err(|e| err(e.to_string()))?;
    cipher(key)?
        .encrypt(
            &nonce,
            Payload {
                msg: plain,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| err("sealing failed"))
}

fn decrypt(key: &Key, nonce: &[u8], aad: &str, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
    let nonce = Nonce::try_from(nonce).map_err(|_| err("the nonce is not 12 bytes"))?;
    cipher(key)?
        .decrypt(
            &nonce,
            Payload {
                msg: sealed,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| err("the ciphertext does not open under this key and place"))
}

/// Wrap `org`'s data key under the data plane's key.
pub fn wrap_data_key(
    dp_key: &Key,
    org: &str,
    data_key_id: &str,
    data_key: &Key,
    nonce: [u8; 12],
) -> Result<String, SealError> {
    let sealed = encrypt(dp_key, &nonce, &data_key_aad(org, data_key_id), data_key)?;
    let mut out = nonce.to_vec();
    out.extend(sealed);
    Ok(B64.encode(out))
}

/// Unwrap `org`'s data key with the data plane's key.
pub fn unwrap_data_key(
    dp_key: &Key,
    org: &str,
    data_key_id: &str,
    wrapped: &str,
) -> Result<Key, SealError> {
    let raw = B64
        .decode(wrapped)
        .map_err(|e| err(format!("the wrapped key is not base64: {e}")))?;
    if raw.len() < 12 {
        return Err(err("the wrapped key is too short"));
    }
    let (nonce, sealed) = raw.split_at(12);
    decrypt(dp_key, nonce, &data_key_aad(org, data_key_id), sealed)?
        .try_into()
        .map_err(|_| err("the data key is not 32 bytes"))
}

/// Seal `plain` as revision `revision` of `org`'s secret `secret_id`.
pub fn seal(
    data_key: &Key,
    data_key_id: &str,
    org: &str,
    secret_id: &str,
    revision: u64,
    plain: &[u8],
    nonce: [u8; 12],
) -> Result<SealedSecret, SealError> {
    seal_with_source(
        data_key,
        data_key_id,
        org,
        secret_id,
        revision,
        SecretPlaintext {
            bytes: plain,
            source: SecretSource::Stored,
        },
        nonce,
    )
}

/// Bytes and authenticated source type of a secret before sealing.
pub struct SecretPlaintext<'a> {
    pub bytes: &'a [u8],
    pub source: SecretSource,
}

/// Seal an explicit source. The source type is bound to the ciphertext.
pub fn seal_with_source(
    data_key: &Key,
    data_key_id: &str,
    org: &str,
    secret_id: &str,
    revision: u64,
    plain: SecretPlaintext<'_>,
    nonce: [u8; 12],
) -> Result<SealedSecret, SealError> {
    let sealed = encrypt(
        data_key,
        &nonce,
        &source_aad(org, secret_id, revision, plain.source),
        plain.bytes,
    )?;
    Ok(SealedSecret {
        secret_id: secret_id.to_owned(),
        revision,
        ciphertext: B64.encode(sealed),
        nonce: B64.encode(nonce),
        data_key_id: data_key_id.to_owned(),
        source: plain.source,
    })
}

/// Open `org`'s sealed secret with its data key.
pub fn unseal(data_key: &Key, org: &str, secret: &SealedSecret) -> Result<Vec<u8>, SealError> {
    let nonce = B64
        .decode(&secret.nonce)
        .map_err(|e| err(format!("the nonce is not base64: {e}")))?;
    let sealed = B64
        .decode(&secret.ciphertext)
        .map_err(|e| err(format!("the ciphertext is not base64: {e}")))?;
    decrypt(
        data_key,
        &nonce,
        &source_aad(org, &secret.secret_id, secret.revision, secret.source),
        &sealed,
    )
}

/// The secret id a session secret is sealed under: binds its ciphertext
/// to the session and the name, so it opens nowhere else.
pub fn session_secret_id(session: &str, name: &str) -> String {
    format!("session/{session}/{name}")
}

/// The secret id a task push config's signing secret is sealed under:
/// binds it to the session and the config.
pub fn push_secret_id(session: &str, config: &str) -> String {
    format!("push/{session}/{config}")
}

/// Seal a session secret's value as it is kept in the session's state on
/// its shard (design.md, "Session secrets ... sealed with the same org data
/// key"): the JSON of its [`SealedSecret`]. Whoever writes it (the control
/// plane for a person, an executor for the agent) seals; shard nodes only
/// store it.
pub fn seal_session_secret(
    data_key: &Key,
    data_key_id: &str,
    org: &str,
    session: &str,
    name: &str,
    plain: &str,
) -> Result<String, SealError> {
    let sealed = seal(
        data_key,
        data_key_id,
        org,
        &session_secret_id(session, name),
        0,
        plain.as_bytes(),
        random_nonce(),
    )?;
    serde_json::to_string(&sealed).map_err(|e| err(e.to_string()))
}

/// Open a session secret kept by [`seal_session_secret`].
pub fn open_session_secret(
    data_key: &Key,
    data_key_id: &str,
    org: &str,
    session: &str,
    name: &str,
    stored: &str,
) -> Result<String, SealError> {
    let sealed: SealedSecret =
        serde_json::from_str(stored).map_err(|_| err("the session secret is not sealed"))?;
    if sealed.secret_id != session_secret_id(session, name) {
        return Err(err("the session secret belongs elsewhere"));
    }
    if sealed.data_key_id != data_key_id {
        return Err(err(format!(
            "the session secret is sealed under {}, the org's key is {data_key_id}",
            sealed.data_key_id
        )));
    }
    let plain = unseal(data_key, org, &sealed)?;
    String::from_utf8(plain).map_err(|_| err("the session secret is not UTF-8"))
}

/// The issuer of the session tokens a data plane signs for injected
/// capabilities (injected-capabilities.md, "Session tokens").
pub const SESSION_TOKEN_ISSUER: &str = "everruns-data-plane";

/// The HMAC key (HS256) a data plane signs session tokens with, derived from
/// the data plane's key.
///
/// Decision: derived, not generated and stored. Every executor already
/// holds the data plane's key and the control plane holds the same one
/// (`EVERRUNS_DP_KEY`), so executors sign with one key without sharing
/// state, and the control plane trusts its data planes' tokens without a
/// JWKS fetch or a key to distribute. Rotating the data plane's key
/// rotates this one. The derivation is a SHA-256 of a domain label and the
/// key, which is a sound KDF for a uniformly random 32-byte key; the label
/// keeps it unrelated to anything else the key does.
///
/// Decision: symmetric. Signer and verifier already hold the same secret, so
/// a public-key signature proved nothing more and tied these tokens to
/// Ed25519, which NIST and CISA ask to replace (2026-12-30).
pub fn session_token_secret(dp_key: &Key) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"everruns/dp/v1/session-token/hs256\0");
    hash.update(dp_key);
    hash.finalize().into()
}

/// The Ed25519 key data planes signed session tokens with before
/// [`session_token_secret`], as PKCS#8 v1 (RFC 8410). The control plane still
/// accepts it, so nodes of the previous version keep working while an install
/// upgrades, and its key id names a data plane's credentials.
pub fn session_token_pkcs8(dp_key: &Key) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    const PKCS8_ED25519_PREFIX: [u8; 16] = [
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    let mut hash = Sha256::new();
    hash.update(b"everruns/dp/v1/session-token/ed25519\0");
    hash.update(dp_key);
    let mut pkcs8 = PKCS8_ED25519_PREFIX.to_vec();
    pkcs8.extend_from_slice(&hash.finalize());
    pkcs8
}

#[cfg(test)]
mod tests {
    use super::*;

    const DP_KEY: Key = [7u8; 32];
    const DATA_KEY: Key = [9u8; 32];

    #[test]
    fn the_session_token_secret_follows_the_data_plane_key() {
        let one = session_token_secret(&DP_KEY);
        assert_eq!(one, session_token_secret(&DP_KEY));
        assert_ne!(one, session_token_secret(&DATA_KEY));
        assert_ne!(one, DP_KEY, "never the data plane key itself");
        assert_ne!(&session_token_pkcs8(&DP_KEY)[16..], &one[..]);
    }

    #[test]
    fn the_session_token_key_follows_the_data_plane_key() {
        let one = session_token_pkcs8(&DP_KEY);
        assert_eq!(one.len(), 48);
        assert_eq!(
            one,
            session_token_pkcs8(&DP_KEY),
            "every executor derives the same"
        );
        assert_ne!(one, session_token_pkcs8(&DATA_KEY));
        assert_ne!(&one[16..], &DP_KEY[..], "never the data plane key itself");
    }

    /// Fixed vectors: a change to the format breaks these, and with them
    /// every data key and secret already sealed.
    #[test]
    fn the_format_matches_its_vectors() {
        let wrapped = wrap_data_key(&DP_KEY, "org-1", "dk-1", &DATA_KEY, [1u8; 12]).unwrap();
        let sealed = seal(&DATA_KEY, "dk-1", "org-1", "s-1", 3, b"hunter2", [2u8; 12]).unwrap();
        assert_eq!(wrapped, WRAPPED_VECTOR);
        assert_eq!(sealed.ciphertext, SEALED_VECTOR);
        assert_eq!(sealed.nonce, "AgICAgICAgICAgIC");
        let key = unwrap_data_key(&DP_KEY, "org-1", "dk-1", WRAPPED_VECTOR).unwrap();
        assert_eq!(key, DATA_KEY);
        assert_eq!(unseal(&key, "org-1", &sealed).unwrap(), b"hunter2");
    }

    #[test]
    fn external_secret_source_is_authenticated() {
        let sealed = seal_with_source(
            &DATA_KEY,
            "dk-1",
            "org-1",
            "s-1",
            3,
            SecretPlaintext {
                bytes: br#"{"source":"env","var":"MY_KEY"}"#,
                source: SecretSource::Env,
            },
            [3u8; 12],
        )
        .unwrap();
        assert_eq!(
            unseal(&DATA_KEY, "org-1", &sealed).unwrap(),
            br#"{"source":"env","var":"MY_KEY"}"#
        );
        let mut changed = sealed.clone();
        changed.source = SecretSource::Stored;
        assert!(unseal(&DATA_KEY, "org-1", &changed).is_err());
        changed.source = SecretSource::Resolve;
        assert!(unseal(&DATA_KEY, "org-1", &changed).is_err());
        let json = serde_json::to_string(&sealed).unwrap();
        assert_eq!(serde_json::from_str::<SealedSecret>(&json).unwrap(), sealed);
    }

    #[test]
    fn old_sealed_secrets_remain_stored_values() {
        let old = seal(
            &DATA_KEY,
            "dk-1",
            "org-1",
            "s-1",
            3,
            b"\0agentd-source\0{}",
            [4u8; 12],
        )
        .unwrap();
        let json = serde_json::to_value(&old).unwrap();
        assert!(json.get("source").is_none());
        let read: SealedSecret = serde_json::from_value(json).unwrap();
        assert_eq!(read.source, SecretSource::Stored);
        assert_eq!(
            unseal(&DATA_KEY, "org-1", &read).unwrap(),
            b"\0agentd-source\0{}"
        );
    }

    const WRAPPED_VECTOR: &str =
        "AQEBAQEBAQEBAQEBf+iAvpm25QfY3dUoeT55OKHyHf0RnjIaUThKa2+9P7LM/2DOuniNe7JR+6A/sqga";
    const SEALED_VECTOR: &str = "kmGIADswov2BWSgZp49ypfnv8VXO8zU=";

    #[test]
    fn a_session_secret_opens_only_in_its_session_under_its_name() {
        let key = random_key();
        let stored = seal_session_secret(&key, "k1", "org-a", "s1", "TOKEN", "hunter2").unwrap();
        assert!(!stored.contains("hunter2"));
        assert_eq!(
            open_session_secret(&key, "k1", "org-a", "s1", "TOKEN", &stored).unwrap(),
            "hunter2"
        );
        for (org, session, name, key_id) in [
            ("org-b", "s1", "TOKEN", "k1"),
            ("org-a", "s2", "TOKEN", "k1"),
            ("org-a", "s1", "OTHER", "k1"),
            ("org-a", "s1", "TOKEN", "k2"),
        ] {
            assert!(open_session_secret(&key, key_id, org, session, name, &stored).is_err());
        }
        assert!(open_session_secret(&key, "k1", "org-a", "s1", "TOKEN", "plain").is_err());
    }

    #[test]
    fn a_ciphertext_opens_only_where_it_belongs() {
        let sealed = seal(&DATA_KEY, "dk-1", "org-1", "s-1", 3, b"x", random_nonce()).unwrap();
        assert!(unseal(&DATA_KEY, "org-2", &sealed).is_err(), "another org");
        let mut older = sealed.clone();
        older.revision = 2;
        assert!(
            unseal(&DATA_KEY, "org-1", &older).is_err(),
            "another revision"
        );
        let mut moved = sealed.clone();
        moved.secret_id = "s-2".into();
        assert!(
            unseal(&DATA_KEY, "org-1", &moved).is_err(),
            "another secret"
        );
        assert!(
            unseal(&random_key(), "org-1", &sealed).is_err(),
            "another key"
        );
        let wrapped = wrap_data_key(&DP_KEY, "org-1", "dk-1", &DATA_KEY, random_nonce()).unwrap();
        assert!(unwrap_data_key(&DP_KEY, "org-2", "dk-1", &wrapped).is_err());
        assert!(unwrap_data_key(&DP_KEY, "org-1", "dk-2", &wrapped).is_err());
        assert!(key_from_base64("c2hvcnQ=").is_err());
        assert_eq!(key_from_base64(&B64.encode(DP_KEY)).unwrap(), DP_KEY);
    }
}
