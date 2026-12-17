// Envelope encryption with key rotation support for sensitive database fields.
// Uses AES-256-GCM with per-value DEKs wrapped by versioned KEKs.
// See knowledge/security/encryption.md for full specification.

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit},
};
use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use moka::sync::Cache;
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

const NONCE_SIZE: usize = 12;
const KEY_SIZE: usize = 32;
const DEK_SIZE: usize = 32;
const PAYLOAD_VERSION: u8 = 1;
const ALGORITHM: &str = "AES-256-GCM";

/// Encrypted payload stored in database
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedPayload {
    /// Payload format version
    pub version: u8,
    /// Encryption algorithm identifier
    pub alg: String,
    /// Key ID of the KEK used to wrap the DEK
    pub key_id: String,
    /// Base64-encoded wrapped DEK
    pub dek_wrapped: String,
    /// Base64-encoded nonce
    pub nonce: String,
    /// Base64-encoded ciphertext (includes auth tag)
    pub ciphertext: String,
}

/// Key Encryption Key with identifier
#[derive(Clone)]
struct VersionedKey {
    id: String,
    cipher: Aes256Gcm,
}

/// Default TTL for cached unwrapped DEKs (30 minutes).
/// Keys change only on rotation, but a bounded TTL limits exposure if
/// a cache reference leaks or rotation invalidation is delayed.
const DEK_CACHE_TTL: Duration = Duration::from_secs(30 * 60);

/// Max entries in the DEK cache. Each entry is ~32 bytes (DEK) + key overhead.
const DEK_CACHE_MAX_CAPACITY: u64 = 10_000;

/// Encryption service supporting envelope encryption with key rotation.
/// Thread-safe and designed for concurrent use.
///
/// Includes an in-memory cache for unwrapped DEKs keyed on wrapped DEK bytes.
/// This avoids repeated AES-GCM KEK decryption for the same encrypted values.
#[derive(Clone)]
pub struct EncryptionService {
    /// Primary key for new encryptions
    primary_key: Arc<VersionedKey>,
    /// Map of all available keys (including primary) for decryption
    keys: Arc<HashMap<String, Aes256Gcm>>,
    /// Cache: wrapped DEK (base64) -> unwrapped DEK bytes.
    /// Avoids re-decrypting the same DEK on every request.
    dek_cache: Cache<String, Vec<u8>>,
    /// HMAC key for secret fingerprints in entity history, derived from the
    /// primary key so a leaked history row reveals only "changed or not".
    fingerprint_key: Arc<[u8; 32]>,
}

impl EncryptionService {
    /// Create from versioned key strings in format "key_id:base64_key".
    /// The first key is used for new encryptions, all keys are available for decryption.
    pub fn new(primary_key: &str, previous_keys: &[&str]) -> Result<Self> {
        let (primary_id, primary_cipher) = Self::parse_versioned_key(primary_key)?;
        let fingerprint_key = Arc::new(Self::fingerprint_key(primary_key)?);

        let mut keys = HashMap::new();
        keys.insert(primary_id.clone(), primary_cipher.clone());

        for key_str in previous_keys {
            let (id, cipher) = Self::parse_versioned_key(key_str)?;
            if keys.contains_key(&id) {
                anyhow::bail!("Duplicate key ID: {}", id);
            }
            keys.insert(id, cipher);
        }

        let dek_cache = Cache::builder()
            .max_capacity(DEK_CACHE_MAX_CAPACITY)
            .time_to_live(DEK_CACHE_TTL)
            .build();

        Ok(Self {
            primary_key: Arc::new(VersionedKey {
                id: primary_id,
                cipher: primary_cipher,
            }),
            keys: Arc::new(keys),
            dek_cache,
            fingerprint_key,
        })
    }

    fn fingerprint_key(primary_key: &str) -> Result<[u8; 32]> {
        use hmac::{Hmac, KeyInit, Mac};
        let raw = primary_key.split_once(':').map_or("", |(_, key)| key);
        let raw = BASE64
            .decode(raw)
            .context("Failed to decode key from base64")?;
        let mut mac = <Hmac<sha2::Sha256> as KeyInit>::new_from_slice(&raw)
            .map_err(|e| anyhow::anyhow!("fingerprint key: {e}"))?;
        mac.update(b"everruns.entity-history.secret-fingerprint.v1");
        Ok(mac.finalize().into_bytes().into())
    }

    /// Keyed fingerprint of a secret value: equal for equal values under the
    /// same primary key, and not guessable offline from a short secret the
    /// way a plain hash is. Rotating the primary key changes every
    /// fingerprint, so history then reads each secret as changed once.
    pub fn fingerprint(&self, plaintext: &[u8]) -> String {
        use hmac::{Hmac, KeyInit, Mac};
        // HMAC accepts a key of any length, so this never takes the else.
        let Ok(mut mac) =
            <Hmac<sha2::Sha256> as KeyInit>::new_from_slice(self.fingerprint_key.as_ref())
        else {
            return String::new();
        };
        mac.update(plaintext);
        let digest = mac.finalize().into_bytes();
        digest[..12]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Create from environment variables.
    /// - SECRETS_ENCRYPTION_KEY: Primary key (required)
    /// - SECRETS_ENCRYPTION_KEY_PREVIOUS: Legacy single previous key (optional)
    /// - SECRETS_ENCRYPTION_KEYS_PREVIOUS: JSON array of previous keys (optional)
    pub fn from_env() -> Result<Self> {
        let primary = std::env::var("SECRETS_ENCRYPTION_KEY").map_err(|_| {
            anyhow::anyhow!("SECRETS_ENCRYPTION_KEY must be set to a valid UTF-8 value")
        })?;
        let optional = |name| match std::env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(std::env::VarError::NotUnicode(_)) => {
                Err(anyhow::anyhow!("{name} must contain a valid UTF-8 value"))
            }
        };
        let previous = optional("SECRETS_ENCRYPTION_KEY_PREVIOUS")?;
        let previous_keys = optional("SECRETS_ENCRYPTION_KEYS_PREVIOUS")?;
        Self::from_key_config(&primary, previous.as_deref(), previous_keys.as_deref())
    }

    // Pure config parser: tests never mutate process environment, and errors
    // never echo key strings, key IDs, JSON values or chained parser failures.
    fn from_key_config(
        primary: &str,
        previous: Option<&str>,
        previous_keys: Option<&str>,
    ) -> Result<Self> {
        let mut keys = match previous_keys {
            Some(value) => serde_json::from_str::<Vec<String>>(value).map_err(|_| {
                anyhow::anyhow!(
                    "SECRETS_ENCRYPTION_KEYS_PREVIOUS must be a JSON array of versioned keys"
                )
            })?,
            None => Vec::new(),
        };
        if let Some(previous) = previous.filter(|value| !value.is_empty()) {
            keys.push(previous.to_owned());
        }
        let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
        Self::new(primary, &refs).map_err(|_| {
            anyhow::anyhow!("Invalid secrets encryption key configuration: check key formats, lengths and duplicate IDs")
        })
    }

    /// Parse a versioned key string in format "key_id:base64_key"
    fn parse_versioned_key(key_str: &str) -> Result<(String, Aes256Gcm)> {
        let parts: Vec<&str> = key_str.splitn(2, ':').collect();
        if parts.len() != 2 {
            anyhow::bail!("Invalid key format. Expected 'key_id:base64_key'");
        }

        let key_id = parts[0].to_string();
        let key_bytes = BASE64
            .decode(parts[1])
            .context("Failed to decode key from base64")?;

        if key_bytes.len() != KEY_SIZE {
            anyhow::bail!(
                "Key must be {} bytes, got {} bytes for key_id '{}'",
                KEY_SIZE,
                key_bytes.len(),
                key_id
            );
        }

        let cipher = Aes256Gcm::new_from_slice(&key_bytes)
            .map_err(|e| anyhow::anyhow!("Failed to create cipher for key '{}': {}", key_id, e))?;

        Ok((key_id, cipher))
    }

    /// Encrypt plaintext using envelope encryption.
    /// Returns JSON-encoded EncryptedPayload.
    pub fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        // Generate random DEK
        let mut dek_bytes = [0u8; DEK_SIZE];
        rand::rng().fill_bytes(&mut dek_bytes);

        // Wrap DEK with primary KEK
        let mut dek_nonce_bytes = [0u8; NONCE_SIZE];
        rand::rng().fill_bytes(&mut dek_nonce_bytes);
        let dek_nonce = Nonce::try_from(&dek_nonce_bytes[..])
            .map_err(|e| anyhow::anyhow!("Invalid DEK nonce length: {}", e))?;

        let wrapped_dek = self
            .primary_key
            .cipher
            .encrypt(&dek_nonce, dek_bytes.as_ref())
            .map_err(|e| anyhow::anyhow!("Failed to wrap DEK: {}", e))?;

        // Encrypt plaintext with DEK
        let dek_cipher = Aes256Gcm::new_from_slice(&dek_bytes)
            .map_err(|e| anyhow::anyhow!("Failed to create DEK cipher: {}", e))?;

        let mut data_nonce_bytes = [0u8; NONCE_SIZE];
        rand::rng().fill_bytes(&mut data_nonce_bytes);
        let data_nonce = Nonce::try_from(&data_nonce_bytes[..])
            .map_err(|e| anyhow::anyhow!("Invalid data nonce length: {}", e))?;

        let ciphertext = dek_cipher
            .encrypt(&data_nonce, plaintext)
            .map_err(|e| anyhow::anyhow!("Encryption failed: {}", e))?;

        // Build payload (combine DEK nonce + wrapped DEK for dek_wrapped field)
        let mut dek_wrapped_bytes = Vec::with_capacity(NONCE_SIZE + wrapped_dek.len());
        dek_wrapped_bytes.extend_from_slice(&dek_nonce_bytes);
        dek_wrapped_bytes.extend_from_slice(&wrapped_dek);

        let payload = EncryptedPayload {
            version: PAYLOAD_VERSION,
            alg: ALGORITHM.to_string(),
            key_id: self.primary_key.id.clone(),
            dek_wrapped: BASE64.encode(&dek_wrapped_bytes),
            nonce: BASE64.encode(data_nonce_bytes),
            ciphertext: BASE64.encode(&ciphertext),
        };

        serde_json::to_vec(&payload).context("Failed to serialize encrypted payload")
    }

    /// Decrypt data using the key referenced in the payload.
    pub fn decrypt(&self, data: &[u8]) -> Result<Vec<u8>> {
        let payload: EncryptedPayload =
            serde_json::from_slice(data).context("Failed to parse encrypted payload")?;

        if payload.version != PAYLOAD_VERSION {
            anyhow::bail!(
                "Unsupported payload version: {} (expected {})",
                payload.version,
                PAYLOAD_VERSION
            );
        }

        if payload.alg != ALGORITHM {
            anyhow::bail!(
                "Unsupported algorithm: {} (expected {})",
                payload.alg,
                ALGORITHM
            );
        }

        // Cache key includes key_id to preserve key validation semantics on cache hits.
        let dek_cache_key = format!("{}:{}", payload.key_id, payload.dek_wrapped);

        // Try cache first: (key_id + wrapped DEK) -> unwrapped DEK bytes
        let dek_bytes = if let Some(cached) = self.dek_cache.get(&dek_cache_key) {
            cached
        } else {
            // Cache miss: unwrap DEK using KEK
            let kek_cipher = self.keys.get(&payload.key_id).ok_or_else(|| {
                anyhow::anyhow!(
                    "Unknown key_id '{}'. Available keys: {:?}",
                    payload.key_id,
                    self.keys.keys().collect::<Vec<_>>()
                )
            })?;

            let dek_wrapped_bytes = BASE64
                .decode(&payload.dek_wrapped)
                .context("Failed to decode wrapped DEK")?;

            if dek_wrapped_bytes.len() < NONCE_SIZE {
                anyhow::bail!("Wrapped DEK too short");
            }

            let (dek_nonce_bytes, wrapped_dek) = dek_wrapped_bytes.split_at(NONCE_SIZE);
            let dek_nonce = Nonce::try_from(dek_nonce_bytes)
                .map_err(|e| anyhow::anyhow!("Invalid DEK nonce length: {}", e))?;

            let unwrapped = kek_cipher
                .decrypt(&dek_nonce, wrapped_dek)
                .map_err(|e| anyhow::anyhow!("Failed to unwrap DEK: {}", e))?;

            if unwrapped.len() != DEK_SIZE {
                anyhow::bail!("Invalid DEK size after unwrap");
            }

            self.dek_cache.insert(dek_cache_key, unwrapped.clone());
            unwrapped
        };

        // Decrypt data with DEK
        let dek_cipher = Aes256Gcm::new_from_slice(&dek_bytes)
            .map_err(|e| anyhow::anyhow!("Failed to create DEK cipher: {}", e))?;

        let data_nonce_bytes = BASE64
            .decode(&payload.nonce)
            .context("Failed to decode nonce")?;
        let data_nonce = Nonce::try_from(&data_nonce_bytes[..])
            .map_err(|e| anyhow::anyhow!("Invalid data nonce length: {}", e))?;

        let ciphertext = BASE64
            .decode(&payload.ciphertext)
            .context("Failed to decode ciphertext")?;

        let plaintext = dek_cipher
            .decrypt(&data_nonce, ciphertext.as_ref())
            .map_err(|e| anyhow::anyhow!("Decryption failed (data may be corrupted): {}", e))?;

        Ok(plaintext)
    }

    /// Encrypt a string, returns bytes for database storage.
    pub fn encrypt_string(&self, plaintext: &str) -> Result<Vec<u8>> {
        self.encrypt(plaintext.as_bytes())
    }

    /// Decrypt bytes to a string.
    pub fn decrypt_to_string(&self, data: &[u8]) -> Result<String> {
        let plaintext = self.decrypt(data)?;
        String::from_utf8(plaintext).context("Decrypted data is not valid UTF-8")
    }

    /// Get the key_id from encrypted data without decrypting.
    /// Useful for identifying which records need re-encryption.
    pub fn get_key_id(data: &[u8]) -> Result<String> {
        let payload: EncryptedPayload =
            serde_json::from_slice(data).context("Failed to parse encrypted payload")?;
        Ok(payload.key_id)
    }

    /// Check if data is encrypted with the current primary key.
    pub fn is_current_key(&self, data: &[u8]) -> Result<bool> {
        let key_id = Self::get_key_id(data)?;
        Ok(key_id == self.primary_key.id)
    }

    /// Re-encrypt data with the current primary key.
    /// Returns None if already encrypted with current key.
    pub fn reencrypt(&self, data: &[u8]) -> Result<Option<Vec<u8>>> {
        if self.is_current_key(data)? {
            return Ok(None);
        }

        let plaintext = self.decrypt(data)?;
        let new_ciphertext = self.encrypt(&plaintext)?;
        Ok(Some(new_ciphertext))
    }

    /// Get the primary key ID.
    pub fn primary_key_id(&self) -> &str {
        &self.primary_key.id
    }

    /// Get all available key IDs.
    pub fn available_key_ids(&self) -> Vec<&str> {
        self.keys.keys().map(|s| s.as_str()).collect()
    }

    /// Invalidate all cached DEKs.
    /// Call after key rotation to force re-decryption with new KEK.
    pub fn invalidate_dek_cache(&self) {
        self.dek_cache.invalidate_all();
    }

    /// Number of entries currently in the DEK cache.
    /// Exposed for monitoring and testing.
    pub fn dek_cache_entry_count(&self) -> u64 {
        self.dek_cache.entry_count()
    }
}

/// Generate a new random encryption key in versioned format.
/// Returns format: "key_id:base64_key"
pub fn generate_encryption_key(key_id: &str) -> String {
    let mut key = [0u8; KEY_SIZE];
    rand::rng().fill_bytes(&mut key);
    format!("{}:{}", key_id, BASE64.encode(key))
}

/// Metadata for an encrypted database column.
/// Used by the re-encryption CLI and coverage tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptedColumn {
    pub table: &'static str,
    pub column: &'static str,
    pub id_column: &'static str,
}

/// Immutable encrypted wire proofs whose exact bytes are a remote command's
/// identity. They cannot be re-encrypted in place: retain their original KEKs
/// for the owning session's lifetime. Coverage includes them, rotation does not.
pub const IMMUTABLE_ENCRYPTED_COLUMNS: &[(&str, &str)] =
    &[("dp_input_provenance", "stamp_encrypted")];

/// Registry of re-encryptable at-rest columns in the database.
///
/// **IMPORTANT**: When adding a new encrypted column to the schema:
/// 1. Add the column with suffix `_encrypted` (convention enforced by tests)
/// 2. Register it here, or explicitly as an immutable wire proof above
/// 3. The test `test_all_encrypted_columns_registered` will fail if you forget
///
/// This list is used by:
/// - `everruns-server reencrypt-secrets` subcommand for key rotation
/// - Tests to ensure all encrypted columns are properly registered
pub const ENCRYPTED_COLUMNS: &[EncryptedColumn] = &[
    EncryptedColumn {
        table: "workload_signers",
        column: "key_encrypted",
        id_column: "kid",
    },
    EncryptedColumn {
        table: "dp_link_credentials",
        column: "wrapping_key_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "dp_link_credentials",
        column: "token_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "email_inboxes",
        column: "signing_secret_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "sandbox_template_builds",
        column: "credential_snapshot_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "custom_workers",
        column: "endpoint_secret_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "custom_workers",
        column: "adapter_token_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "tracing_connections",
        column: "secrets_encrypted",
        id_column: "id",
    },
    // Private consolidation evidence/proposals and Memory-wide reservations.
    // The UUID is globally unique; tenant/key remains the maintenance CAS identity.
    EncryptedColumn {
        table: "dreaming_state",
        column: "value_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "org_slack_connections",
        column: "access_token_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "org_slack_connections",
        column: "refresh_token_encrypted",
        id_column: "id",
    },
    // An A2A push config's receiver token and credentials.
    EncryptedColumn {
        table: "a2a_push_configs",
        column: "secrets_encrypted",
        id_column: "id",
    },
    // The MCP Events client's webhook signing secret.
    EncryptedColumn {
        table: "mcp_event_subscriptions",
        column: "secret_encrypted",
        id_column: "id",
    },
    // The signing secret Everruns hands an MCP server for an mcp_event trigger.
    EncryptedColumn {
        table: "agent_trigger_mcp_subscriptions",
        column: "secret_encrypted",
        id_column: "trigger_id",
    },
    // Pending native calls contain private arguments and tool results.
    EncryptedColumn {
        table: "native_async_checkpoints",
        column: "payload_encrypted",
        id_column: "id",
    },
    // Rows of the removed OpenAI Agents API backend. Nothing reads them, but
    // the table stays (records are never purged), so key rotation still
    // re-encrypts them.
    EncryptedColumn {
        table: "agents_api_sessions",
        column: "payload_encrypted",
        id_column: "id",
    },
    // Provider-native compact context can contain opaque provider secrets.
    EncryptedColumn {
        table: "session_compaction_checkpoints",
        column: "payload_encrypted",
        id_column: "id",
    },
    // LLM Provider API keys are encrypted at rest
    EncryptedColumn {
        table: "providers",
        column: "api_key_encrypted",
        id_column: "id",
    },
    // MCP Server API keys are encrypted at rest
    EncryptedColumn {
        table: "mcp_servers",
        column: "api_key_encrypted",
        id_column: "id",
    },
    // Session secrets are encrypted at rest
    EncryptedColumn {
        table: "session_secrets",
        column: "value_encrypted",
        id_column: "id",
    },
    // Agent credentials (MCP tool parameters and HTTP bound secrets) are
    // encrypted at rest.
    EncryptedColumn {
        table: "credential_bindings",
        column: "value_encrypted",
        id_column: "id",
    },
    // User connection access tokens are encrypted at rest
    EncryptedColumn {
        table: "pending_user_connections",
        column: "access_token_encrypted",
        id_column: "id",
    },
    // User connection refresh tokens are encrypted at rest
    EncryptedColumn {
        table: "pending_user_connections",
        column: "refresh_token_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "agent_channels",
        column: "channel_config_encrypted",
        id_column: "id",
    },
    // Channel authentication can contain password hashes and provider secrets.
    EncryptedColumn {
        table: "agent_channels",
        column: "auth_encrypted",
        id_column: "id",
    },
    // Agent identity connection access tokens are encrypted at rest
    EncryptedColumn {
        table: "actor_connections",
        column: "access_token_encrypted",
        id_column: "id",
    },
    // Agent identity connection refresh tokens are encrypted at rest
    EncryptedColumn {
        table: "actor_connections",
        column: "refresh_token_encrypted",
        id_column: "id",
    },
    // Retired machine-payment wallets (feature removed 2026-11). The table is
    // kept, so key rotation still covers any row stored before removal.
    EncryptedColumn {
        table: "payment_accounts",
        column: "credential_encrypted",
        id_column: "id",
    },
    // Per-agent GitHub App credentials returned by the manifest flow
    EncryptedColumn {
        table: "github_apps",
        column: "client_secret_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "github_apps",
        column: "private_key_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "github_apps",
        column: "webhook_secret_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "dp_orgs",
        column: "data_key_encrypted",
        id_column: "id",
    },
    EncryptedColumn {
        table: "dp_signing_keys",
        column: "private_key_encrypted",
        id_column: "id",
    },
    // Signing secrets of v2 task push configs (`data_plane/task_webhooks.rs`)
    EncryptedColumn {
        table: "dp_task_push_secrets",
        column: "secret_encrypted",
        id_column: "id",
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn test_key(id: &str) -> String {
        generate_encryption_key(id)
    }

    #[test]
    fn test_encrypt_decrypt() {
        let key = test_key("kek-v1");
        let service = EncryptionService::new(&key, &[]).unwrap();

        let plaintext = "sk-test-api-key-12345";
        let encrypted = service.encrypt_string(plaintext).unwrap();
        let decrypted = service.decrypt_to_string(&encrypted).unwrap();

        assert_eq!(plaintext, decrypted);
    }

    #[test]
    fn test_different_ciphertext() {
        let key = test_key("kek-v1");
        let service = EncryptionService::new(&key, &[]).unwrap();

        let plaintext = "same-plaintext";
        let encrypted1 = service.encrypt_string(plaintext).unwrap();
        let encrypted2 = service.encrypt_string(plaintext).unwrap();

        // Same plaintext should produce different ciphertext (different DEKs and nonces)
        assert_ne!(encrypted1, encrypted2);

        // But both should decrypt to the same plaintext
        assert_eq!(plaintext, service.decrypt_to_string(&encrypted1).unwrap());
        assert_eq!(plaintext, service.decrypt_to_string(&encrypted2).unwrap());
    }

    #[test]
    fn configured_previous_keyring_supports_two_rotations_without_env_mutation() {
        let v1 = test_key("key-v1");
        let v2 = test_key("key-v2");
        let v3 = test_key("key-v3");
        let old = EncryptionService::from_key_config(&v1, None, None).unwrap();
        let first = old.encrypt(b"first retained proof").unwrap();
        let middle = EncryptionService::from_key_config(&v2, Some(&v1), None).unwrap();
        let second = middle.encrypt(b"second retained proof").unwrap();
        let plural = serde_json::to_string(&[&v1]).unwrap();
        let current = EncryptionService::from_key_config(&v3, Some(&v2), Some(&plural)).unwrap();
        assert_eq!(current.decrypt(&first).unwrap(), b"first retained proof");
        assert_eq!(current.decrypt(&second).unwrap(), b"second retained proof");
        assert_eq!(
            EncryptionService::get_key_id(&current.encrypt(b"new").unwrap()).unwrap(),
            "key-v3"
        );
        let all_previous = serde_json::to_string(&[&v1, &v2]).unwrap();
        let only_plural =
            EncryptionService::from_key_config(&v3, None, Some(&all_previous)).unwrap();
        assert_eq!(
            only_plural.decrypt(&first).unwrap(),
            b"first retained proof"
        );
        assert_eq!(
            only_plural.decrypt(&second).unwrap(),
            b"second retained proof"
        );
    }

    #[test]
    fn keyring_config_keeps_legacy_single_key_and_empty_optional_compatibility() {
        let primary = test_key("primary");
        let previous = test_key("previous");
        let old = EncryptionService::new(&previous, &[])
            .unwrap()
            .encrypt(b"old")
            .unwrap();
        let legacy =
            EncryptionService::from_key_config(&primary, Some(&previous), Some("[]")).unwrap();
        assert_eq!(legacy.decrypt(&old).unwrap(), b"old");
        assert!(EncryptionService::from_key_config(&primary, Some(""), None).is_ok());
    }

    #[test]
    fn invalid_keyring_config_rejects_duplicates_without_echoing_secrets() {
        let primary = test_key("do-not-log-primary-id");
        let previous = test_key("do-not-log-previous-id");
        let duplicates = serde_json::to_string(&[&previous]).unwrap();
        let cases = [
            (primary.as_str(), None, Some("do-not-log-json-secret")),
            (primary.as_str(), None, Some("null")),
            (primary.as_str(), None, Some("[1]")),
            (
                primary.as_str(),
                None,
                Some("[\"do-not-log-malformed-key\"]"),
            ),
            (primary.as_str(), Some(primary.as_str()), None),
            (
                primary.as_str(),
                Some(previous.as_str()),
                Some(duplicates.as_str()),
            ),
            ("édo-not-log-invalid-format-material", None, None),
        ];
        for (primary_value, legacy, plural) in cases {
            let error = EncryptionService::from_key_config(primary_value, legacy, plural)
                .err()
                .expect("invalid config must fail");
            let text = format!("{error:#}");
            for secret in [
                primary.as_str(),
                previous.as_str(),
                "do-not-log",
                primary_value,
            ] {
                assert!(
                    !text.contains(secret),
                    "configuration errors must not expose key input"
                );
            }
        }
    }

    #[test]
    fn test_key_rotation() {
        let key_v1 = test_key("kek-v1");
        let key_v2 = test_key("kek-v2");

        // Encrypt with v1
        let service_v1 = EncryptionService::new(&key_v1, &[]).unwrap();
        let plaintext = "secret-data";
        let encrypted_v1 = service_v1.encrypt_string(plaintext).unwrap();

        // Create service with v2 as primary and v1 as previous
        let service_v2 = EncryptionService::new(&key_v2, &[&key_v1]).unwrap();

        // Should still decrypt v1 data
        let decrypted = service_v2.decrypt_to_string(&encrypted_v1).unwrap();
        assert_eq!(plaintext, decrypted);

        // New encryption should use v2
        let encrypted_v2 = service_v2.encrypt_string(plaintext).unwrap();
        assert_eq!(
            EncryptionService::get_key_id(&encrypted_v2).unwrap(),
            "kek-v2"
        );

        // Old encryption should show v1
        assert_eq!(
            EncryptionService::get_key_id(&encrypted_v1).unwrap(),
            "kek-v1"
        );
    }

    #[test]
    fn test_reencrypt() {
        let key_v1 = test_key("kek-v1");
        let key_v2 = test_key("kek-v2");

        // Encrypt with v1
        let service_v1 = EncryptionService::new(&key_v1, &[]).unwrap();
        let plaintext = "secret-data";
        let encrypted_v1 = service_v1.encrypt_string(plaintext).unwrap();

        // Create service with v2 as primary
        let service_v2 = EncryptionService::new(&key_v2, &[&key_v1]).unwrap();

        // Re-encrypt to v2
        let encrypted_v2 = service_v2.reencrypt(&encrypted_v1).unwrap().unwrap();
        assert_eq!(
            EncryptionService::get_key_id(&encrypted_v2).unwrap(),
            "kek-v2"
        );

        // Verify decryption
        let decrypted = service_v2.decrypt_to_string(&encrypted_v2).unwrap();
        assert_eq!(plaintext, decrypted);

        // Re-encrypt again should return None (already current)
        assert!(service_v2.reencrypt(&encrypted_v2).unwrap().is_none());
    }

    #[test]
    fn test_is_current_key() {
        let key_v1 = test_key("kek-v1");
        let key_v2 = test_key("kek-v2");

        let service_v1 = EncryptionService::new(&key_v1, &[]).unwrap();
        let encrypted_v1 = service_v1.encrypt_string("test").unwrap();

        let service_v2 = EncryptionService::new(&key_v2, &[&key_v1]).unwrap();
        let encrypted_v2 = service_v2.encrypt_string("test").unwrap();

        // v1 data is not current in v2 service
        assert!(!service_v2.is_current_key(&encrypted_v1).unwrap());
        // v2 data is current
        assert!(service_v2.is_current_key(&encrypted_v2).unwrap());
    }

    #[test]
    fn test_invalid_key_format() {
        // Missing colon
        let result = EncryptionService::new("no-colon-here", &[]);
        assert!(result.is_err());

        // Invalid base64
        let result = EncryptionService::new("kek-v1:not-valid-base64!!!", &[]);
        assert!(result.is_err());

        // Wrong key length
        let short_key = format!("kek-v1:{}", BASE64.encode([0u8; 16]));
        let result = EncryptionService::new(&short_key, &[]);
        assert!(result.is_err());
    }

    #[test]
    fn test_duplicate_key_id() {
        let key1 = test_key("kek-v1");
        let key2 = test_key("kek-v1"); // Same ID, different key

        let result = EncryptionService::new(&key1, &[&key2]);
        assert!(result.is_err());
    }

    #[test]
    fn test_generate_key() {
        let key1 = generate_encryption_key("kek-v1");
        let key2 = generate_encryption_key("kek-v1");

        // Keys should be different
        assert_ne!(key1, key2);

        // Both should be valid
        assert!(EncryptionService::new(&key1, &[]).is_ok());
        assert!(EncryptionService::new(&key2, &[]).is_ok());
    }

    /// Parse migration files to find all columns ending with `_encrypted`.
    /// Returns set of (table_name, column_name) tuples.
    fn find_encrypted_columns_in_migrations() -> HashSet<(String, String)> {
        use std::fs;
        use std::path::Path;

        let mut found = HashSet::new();

        // The legacy history, then every migration after the baseline. The
        // baseline is a pg_dump of the legacy history, so it adds nothing and
        // its `public.`-qualified DDL would not parse the same way.
        let migrations_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../server/migrations");
        let sql_files = |dir: &Path| {
            let mut paths: Vec<_> = fs::read_dir(dir)
                .expect("Failed to read migrations directory")
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "sql"))
                .collect();
            // Sort by filename so RENAME migrations are processed after their
            // corresponding CREATE TABLE.
            paths.sort();
            paths
        };
        let baseline = format!("{}_", crate::setup::migrations::BASELINE_VERSION);
        let paths = sql_files(&migrations_dir.join("legacy")).into_iter().chain(
            sql_files(&migrations_dir).into_iter().filter(|p| {
                !p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&baseline))
            }),
        );

        for path in paths {
            let content = fs::read_to_string(&path).expect("Failed to read migration file");
            parse_encrypted_columns(&content, &mut found);
        }

        found
    }

    /// Simple parser to extract encrypted columns from SQL.
    /// Looks for column definitions ending with `_encrypted` in CREATE TABLE statements.
    fn parse_encrypted_columns(sql: &str, found: &mut HashSet<(String, String)>) {
        let mut current_table: Option<String> = None;
        let mut in_create_table = false;
        let mut paren_depth = 0;

        for line in sql.lines() {
            let line_lower = line.to_lowercase();
            let trimmed = line_lower.trim();

            // Detect ALTER TABLE ... ADD COLUMN ... _encrypted
            // Pattern: "alter table <table> add column <col>_encrypted <type>;"
            if trimmed.starts_with("alter table") && trimmed.contains("add column") {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                // Expected: ["alter", "table", "<table>", "add", "column", "<col>", "<type>", ...]
                if parts.len() >= 6 {
                    let table_name = parts[2];
                    let col_name = parts[5].trim_end_matches(';');
                    if col_name.ends_with("_encrypted") {
                        found.insert((table_name.to_string(), col_name.to_string()));
                    }
                }
            }

            // Detect ALTER TABLE ... DROP COLUMN [IF EXISTS] ... _encrypted
            if trimmed.starts_with("alter table") && trimmed.contains("drop column") {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                // Without IF EXISTS: ["alter", "table", "<table>", "drop", "column", "<col>", ...]
                // With IF EXISTS: ["alter", "table", "<table>", "drop", "column", "if", "exists", "<col>", ...]
                let col_idx = if parts.len() >= 8 && parts[5] == "if" && parts[6] == "exists" {
                    7
                } else {
                    5
                };
                if parts.len() > col_idx {
                    let col_name = parts[col_idx].trim_end_matches(';');
                    if col_name.ends_with("_encrypted") {
                        found.remove(&(parts[2].to_string(), col_name.to_string()));
                    }
                }
            }

            // Detect DROP TABLE [IF EXISTS] <table>
            // A dropped table's encrypted columns no longer exist, so they must not
            // stay registered for key rotation. `app_channels` is the case that
            // motivated this: EVE-1003 moved its rows into `agent_channels` and left
            // a read-only view behind, and rotating through that view would rewrite
            // the same underlying rows a second time.
            if trimmed.starts_with("drop table") {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                // ["drop", "table", "<table>"] or ["drop", "table", "if", "exists", "<table>"]
                let name_idx = if parts.len() >= 5 && parts[2] == "if" && parts[3] == "exists" {
                    4
                } else {
                    2
                };
                if parts.len() > name_idx {
                    // `cascade`/`restrict` land in a later part, so only the
                    // statement terminator can be attached to the name here.
                    let dropped = parts[name_idx].trim_end_matches(';').to_string();
                    found.retain(|(table, _)| *table != dropped);
                }
            }

            // Detect ALTER TABLE <old> RENAME TO <new>
            // When a table is renamed, move all tracked encrypted columns to the new name.
            if trimmed.starts_with("alter table")
                && trimmed.contains("rename to")
                && !trimmed.contains("rename constraint")
                && !trimmed.contains("rename column")
            {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                // ["alter", "table", "<old>", "rename", "to", "<new>"]
                if parts.len() >= 6 && parts[3] == "rename" && parts[4] == "to" {
                    let old_name = parts[2].to_string();
                    let new_name = parts[5].trim_end_matches(';').to_string();
                    let old_entries: Vec<_> = found
                        .iter()
                        .filter(|(t, _)| *t == old_name)
                        .cloned()
                        .collect();
                    for (_, col) in old_entries {
                        found.remove(&(old_name.clone(), col.clone()));
                        found.insert((new_name.clone(), col));
                    }
                }
            }

            // Detect CREATE TABLE
            if trimmed.starts_with("create table") {
                in_create_table = true;
                // Extract table name
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 3 {
                    let table_name = parts[2].trim_end_matches('(').to_string();
                    current_table = Some(table_name);
                }
            }

            if in_create_table {
                paren_depth += line.chars().filter(|c| *c == '(').count();
                paren_depth =
                    paren_depth.saturating_sub(line.chars().filter(|c| *c == ')').count());

                // Look for column definitions with _encrypted suffix
                // Pattern: column_name TYPE ... (where column_name ends with _encrypted)
                let words: Vec<&str> = trimmed.split_whitespace().collect();
                if !words.is_empty() {
                    let first_word = words[0].trim_start_matches('(').trim_end_matches(',');
                    if first_word.ends_with("_encrypted")
                        && let Some(ref table) = current_table
                    {
                        found.insert((table.clone(), first_word.to_string()));
                    }
                }

                // End of CREATE TABLE
                if paren_depth == 0 && trimmed.contains(')') {
                    in_create_table = false;
                    current_table = None;
                }
            }
        }
    }

    /// This test ensures all encrypted columns in migrations are registered
    /// in ENCRYPTED_COLUMNS. It will FAIL if you add a new `*_encrypted` column
    /// to a migration but forget to register it.
    #[test]
    fn test_all_encrypted_columns_registered() {
        let columns_in_migrations = find_encrypted_columns_in_migrations();

        // Build set of registered columns
        let registered: HashSet<(String, String)> = ENCRYPTED_COLUMNS
            .iter()
            .map(|ec| (ec.table.to_string(), ec.column.to_string()))
            .chain(IMMUTABLE_ENCRYPTED_COLUMNS.iter().map(|(table, column)| {
                assert!(
                    !ENCRYPTED_COLUMNS
                        .iter()
                        .any(|entry| { entry.table == *table && entry.column == *column }),
                    "immutable wire proof cannot be a rotation target"
                );
                (table.to_string(), column.to_string())
            }))
            .collect();

        // Find unregistered columns
        let unregistered: Vec<_> = columns_in_migrations.difference(&registered).collect();

        if !unregistered.is_empty() {
            panic!(
                "Found encrypted columns in migrations that are not registered in ENCRYPTED_COLUMNS!\n\
                 Unregistered columns: {:?}\n\n\
                 To fix this, add entries to ENCRYPTED_COLUMNS in encryption.rs:\n\
                 {}",
                unregistered,
                unregistered
                    .iter()
                    .map(|(table, column)| format!(
                        "EncryptedColumn {{ table: \"{}\", column: \"{}\", id_column: \"id\" }},",
                        table, column
                    ))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }

        // Also check for registered columns that don't exist in migrations
        // (helps catch typos or removed columns)
        let orphaned: Vec<_> = registered.difference(&columns_in_migrations).collect();

        if !orphaned.is_empty() {
            panic!(
                "Found registered columns that don't exist in migrations!\n\
                 Orphaned entries: {:?}\n\n\
                 These columns are in ENCRYPTED_COLUMNS but not found in any migration.\n\
                 Either add the column to migrations or remove the entry from ENCRYPTED_COLUMNS.",
                orphaned
            );
        }
    }

    #[test]
    fn test_parse_encrypted_columns() {
        let mut found = HashSet::new();

        let sql = r#"
            CREATE TABLE providers (
                id UUID PRIMARY KEY DEFAULT uuidv7(),
                name TEXT NOT NULL,
                api_key_encrypted BYTEA,
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
            );

            CREATE TABLE other_table (
                id UUID PRIMARY KEY,
                secret_encrypted BYTEA NOT NULL,
                plaintext_value TEXT
            );
        "#;

        parse_encrypted_columns(sql, &mut found);

        assert!(
            found.contains(&("providers".to_string(), "api_key_encrypted".to_string())),
            "Expected providers.api_key_encrypted, found: {:?}",
            found
        );
        assert!(
            found.contains(&("other_table".to_string(), "secret_encrypted".to_string())),
            "Expected other_table.secret_encrypted, found: {:?}",
            found
        );
        assert_eq!(found.len(), 2, "Expected 2 columns, found: {:?}", found);
    }

    // --- DEK cache tests ---

    #[test]
    fn test_cache_hit_avoids_re_decryption() {
        let key = test_key("kek-v1");
        let service = EncryptionService::new(&key, &[]).unwrap();

        let encrypted = service.encrypt_string("secret").unwrap();

        // First decrypt populates cache
        let result1 = service.decrypt_to_string(&encrypted).unwrap();
        service.dek_cache.run_pending_tasks();
        assert_eq!(service.dek_cache_entry_count(), 1);

        // Second decrypt hits cache, same result
        let result2 = service.decrypt_to_string(&encrypted).unwrap();
        assert_eq!(result1, result2);

        // Still one entry (not duplicated)
        service.dek_cache.run_pending_tasks();
        assert_eq!(service.dek_cache_entry_count(), 1);
    }

    #[test]
    fn test_different_encrypted_values_cached_independently() {
        let key = test_key("kek-v1");
        let service = EncryptionService::new(&key, &[]).unwrap();

        let enc1 = service.encrypt_string("secret-a").unwrap();
        let enc2 = service.encrypt_string("secret-b").unwrap();

        let _ = service.decrypt_to_string(&enc1).unwrap();
        let _ = service.decrypt_to_string(&enc2).unwrap();

        service.dek_cache.run_pending_tasks();
        assert_eq!(service.dek_cache_entry_count(), 2);

        // Both still decrypt correctly
        assert_eq!(service.decrypt_to_string(&enc1).unwrap(), "secret-a");
        assert_eq!(service.decrypt_to_string(&enc2).unwrap(), "secret-b");
    }

    #[test]
    fn test_invalidate_dek_cache_clears_all() {
        let key = test_key("kek-v1");
        let service = EncryptionService::new(&key, &[]).unwrap();

        let enc1 = service.encrypt_string("a").unwrap();
        let enc2 = service.encrypt_string("b").unwrap();

        let _ = service.decrypt(&enc1).unwrap();
        let _ = service.decrypt(&enc2).unwrap();
        service.dek_cache.run_pending_tasks();
        assert_eq!(service.dek_cache_entry_count(), 2);

        // Invalidate
        service.invalidate_dek_cache();
        service.dek_cache.run_pending_tasks();
        assert_eq!(service.dek_cache_entry_count(), 0);

        // Decryption still works (re-populates cache)
        assert_eq!(service.decrypt_to_string(&enc1).unwrap(), "a");
        assert_eq!(service.decrypt_to_string(&enc2).unwrap(), "b");
        service.dek_cache.run_pending_tasks();
        assert_eq!(service.dek_cache_entry_count(), 2);
    }

    #[test]
    fn test_cache_works_across_key_rotation() {
        let key_v1 = test_key("kek-v1");
        let key_v2 = test_key("kek-v2");

        // Encrypt with v1
        let svc_v1 = EncryptionService::new(&key_v1, &[]).unwrap();
        let encrypted = svc_v1.encrypt_string("rotated-secret").unwrap();

        // New service with v2 primary, v1 still available
        let svc_v2 = EncryptionService::new(&key_v2, &[&key_v1]).unwrap();

        // Decrypt populates cache
        let result = svc_v2.decrypt_to_string(&encrypted).unwrap();
        assert_eq!(result, "rotated-secret");
        svc_v2.dek_cache.run_pending_tasks();
        assert_eq!(svc_v2.dek_cache_entry_count(), 1);

        // Invalidate after rotation
        svc_v2.invalidate_dek_cache();
        svc_v2.dek_cache.run_pending_tasks();
        assert_eq!(svc_v2.dek_cache_entry_count(), 0);

        // Still decrypts correctly
        assert_eq!(
            svc_v2.decrypt_to_string(&encrypted).unwrap(),
            "rotated-secret"
        );
    }

    // =========================================================================
    // Encrypted DB key sync negative tests (EVE-57 / EVE-61)
    // =========================================================================

    #[test]
    fn test_tampered_ciphertext_fails() {
        let key = test_key("kek-v1");
        let service = EncryptionService::new(&key, &[]).unwrap();
        let encrypted = service.encrypt_string("secret").unwrap();
        let mut payload: EncryptedPayload = serde_json::from_slice(&encrypted).unwrap();
        let mut chars: Vec<char> = payload.ciphertext.chars().collect();
        if !chars.is_empty() {
            chars[0] = if chars[0] == 'A' { 'B' } else { 'A' };
        }
        payload.ciphertext = chars.into_iter().collect();
        let tampered = serde_json::to_vec(&payload).unwrap();
        assert!(
            service.decrypt(&tampered).is_err(),
            "tampered ciphertext must fail"
        );
    }

    #[test]
    fn test_tampered_dek_fails() {
        let key = test_key("kek-v1");
        let service = EncryptionService::new(&key, &[]).unwrap();
        let encrypted = service.encrypt_string("secret").unwrap();
        let mut payload: EncryptedPayload = serde_json::from_slice(&encrypted).unwrap();
        let mut chars: Vec<char> = payload.dek_wrapped.chars().collect();
        if !chars.is_empty() {
            chars[0] = if chars[0] == 'A' { 'B' } else { 'A' };
        }
        payload.dek_wrapped = chars.into_iter().collect();
        let tampered = serde_json::to_vec(&payload).unwrap();
        assert!(
            service.decrypt(&tampered).is_err(),
            "tampered DEK must fail"
        );
    }

    #[test]
    fn test_truncated_payload_fails() {
        let key = test_key("kek-v1");
        let service = EncryptionService::new(&key, &[]).unwrap();
        let encrypted = service.encrypt_string("secret").unwrap();
        let truncated = &encrypted[..encrypted.len() / 2];
        assert!(
            service.decrypt(truncated).is_err(),
            "truncated payload must fail"
        );
    }

    #[test]
    fn test_empty_payload_fails() {
        let key = test_key("kek-v1");
        let service = EncryptionService::new(&key, &[]).unwrap();
        assert!(service.decrypt(&[]).is_err(), "empty payload must fail");
    }

    #[test]
    fn test_non_json_payload_fails() {
        let key = test_key("kek-v1");
        let service = EncryptionService::new(&key, &[]).unwrap();
        assert!(service.decrypt(b"not json").is_err(), "non-JSON must fail");
    }

    #[test]
    fn test_cross_key_without_registration_fails() {
        let key_v1 = test_key("kek-v1");
        let key_v2 = test_key("kek-v2");
        let key_v3 = test_key("kek-v3");
        let svc_v1 = EncryptionService::new(&key_v1, &[]).unwrap();
        let encrypted = svc_v1.encrypt_string("secret").unwrap();
        let svc_v3 = EncryptionService::new(&key_v3, &[&key_v2]).unwrap();
        assert!(
            svc_v3.decrypt(&encrypted).is_err(),
            "unknown key_id must fail"
        );
    }

    #[test]
    fn test_cached_dek_still_rejects_unknown_key_id() {
        let key = test_key("kek-v1");
        let service = EncryptionService::new(&key, &[]).unwrap();
        let encrypted = service.encrypt_string("secret").unwrap();

        // Populate DEK cache with a valid payload.
        assert_eq!(service.decrypt_to_string(&encrypted).unwrap(), "secret");
        service.dek_cache.run_pending_tasks();
        assert_eq!(service.dek_cache_entry_count(), 1);

        // Tamper key_id; decrypt must still fail even if wrapped DEK was cached.
        let mut payload: EncryptedPayload = serde_json::from_slice(&encrypted).unwrap();
        payload.key_id = "kek-unknown".to_string();
        let tampered = serde_json::to_vec(&payload).unwrap();

        assert!(
            service.decrypt(&tampered).is_err(),
            "unknown key_id must fail even when DEK was cached"
        );
    }
}
