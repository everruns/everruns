---
type: Specification
title: "Encryption Specification"
description: "Envelope encryption for sensitive data."
tags:
  - everruns
  - security
---
# Encryption Specification

## Abstract

Everruns uses envelope encryption to protect sensitive data (API keys, credentials) stored in the database. The design supports key rotation, allowing old data to be decrypted with old keys while new data uses the latest key. A background re-encryption process migrates data to new keys over time.

## Requirements

### Encryption Architecture

1. **Envelope Encryption**: Two-layer encryption using DEK (Data Encryption Key) and KEK (Key Encryption Key)
   - DEK: Random per-value symmetric key used to encrypt plaintext
   - KEK: Master key used to wrap (encrypt) the DEK
   - Separation allows key rotation without re-encrypting all data immediately

2. **Algorithm**: AES-256-GCM (authenticated encryption with associated data)
   - 256-bit key size
   - 96-bit (12-byte) nonce
   - 128-bit authentication tag

3. **Key Versioning**: KEKs are identified by version (e.g., `kek-v1`, `kek-v2`)
   - Ciphertext includes key_id reference to the KEK used
   - Multiple KEK versions may be active during rotation periods
   - Only the latest version is used for new encryptions

### Encrypted Payload Format

Encrypted values are stored as JSON with the following structure:

```json
{
  "version": 1,
  "alg": "AES-256-GCM",
  "key_id": "kek-v3",
  "dek_wrapped": "<base64-encoded wrapped DEK>",
  "nonce": "<base64-encoded 12-byte nonce>",
  "ciphertext": "<base64-encoded ciphertext with auth tag>"
}
```

Field descriptions:
- `version`: Payload format version for future compatibility
- `alg`: Encryption algorithm identifier
- `key_id`: Identifier of the KEK used to wrap the DEK
- `dek_wrapped`: DEK encrypted with the KEK (base64)
- `nonce`: Random nonce used for data encryption (base64)
- `ciphertext`: Encrypted data including authentication tag (base64)

### Configuration

1. **Environment Variables**:
   - `SECRETS_ENCRYPTION_KEY`: Primary KEK in format `<key_id>:<base64_key>` (e.g., `kek-v1:base64...`)
   - `SECRETS_ENCRYPTION_KEY_PREVIOUS`: Optional legacy single previous KEK for rotation (same format)
   - `SECRETS_ENCRYPTION_KEYS_PREVIOUS`: Optional JSON array of versioned previous KEKs; combine with the legacy single key when retaining more than one generation. Duplicate key IDs across primary and previous settings are rejected. Configuration errors never echo the supplied keys.

2. **Key Format**: 32-byte key, base64-encoded, with version prefix
   - Example: `kek-v1:8B3uCQ4Znx45hl5nB+PKVriRrj/KtEVM+wBZ2VGa9vY=`

3. **Key Generation**: Use cryptographically secure random number generator
   - Example: `python3 -c "import os, base64; print('kek-v1:' + base64.b64encode(os.urandom(32)).decode())"`

### Key Rotation Process

1. **Preparation**:
   - Generate new KEK with incremented version (e.g., `kek-v2`)
   - Retain every KEK still used by readable data or immutable input proofs. The legacy single previous key remains supported; use `SECRETS_ENCRYPTION_KEYS_PREVIOUS` for additional retained generations.
   - Set new key as `SECRETS_ENCRYPTION_KEY`; do not duplicate an ID across the settings.

2. **Deployment**:
   - Deploy with both keys configured
   - New encryptions use the new key
   - Decryptions use whichever key matches the ciphertext's key_id

3. **Re-encryption**:
   - Background job reads encrypted values with old key_id
   - Decrypts with old key, re-encrypts with new key
   - Updates database record with new ciphertext

4. **Cleanup**:
   - Re-encryption completion covers only mutable registered columns. It does **not** authorize removing a KEK used by retained DP input provenance seals or CP admission receipts.
   - Immutable proofs keep their exact ciphertext because it is part of a remote admission's retry identity; they are never rewritten by the rotation job. Keep all referenced KEKs configured for their owning session lifetime, including soft-deleted sessions.
   - Remove a previous key only after no readable data or retained input proof needs it. Secure disaster-recovery archival alone does not make an online retained proof decryptable.

### Security Requirements

1. **Key Storage**: Production KEKs must never be committed to source control; the public local-development default is not valid for production
2. **Key Length**: Minimum 256 bits (32 bytes)
3. **Nonce**: Must be unique per encryption operation (12 bytes, randomly generated)
4. **DEK**: Fresh random DEK generated for each encryption operation
5. **Authentication**: All decryption must verify the GCM authentication tag

### API Integration

1. **EncryptionService**: Stateless service initialized with configured KEKs
2. **Thread Safety**: Safe for concurrent use across async tasks
3. **Error Handling**: Clear errors for key mismatch, tampering, or corruption
4. **Backwards Compatibility**: Supports legacy non-versioned ciphertext during migration

### Local Development

Local databases persist encrypted provider credentials across process and worktree restarts. When
`SECRETS_ENCRYPTION_KEY` is absent, local launchers generate a private per-prefix KEK under
`.local/agent-dev/` and retain the former public development key as a previous key for migration.
Changing or deleting the effective key requires migrating or resetting the corresponding local
database; otherwise encrypted records written with it cannot be unwrapped.

### Encrypted Fields

The [encrypted-column registry](../../crates/server/src/storage/encryption.rs) owns
coverage, including private background-maintenance state. Maintenance has a global
rotation identity independent of its tenant-scoped lookup key. The
[rotation implementation](../../crates/server/src/storage/encryption_rotation/mod.rs)
uses stable keyset traversal and compares the old ciphertext before replacing it,
so cleanup cannot skip retained rows and concurrent writes cannot be rolled back.
The CLI and database-backed regression tests use that same implementation.

The registry explicitly separates immutable admission ciphertext from re-encryptable
columns. CP atomically retains each input's original stamp before DP send; see
[the conversation provenance contract](../execution/injected-capabilities.md#conversation-sender)
and [storage owner](../../crates/server/src/storage/repositories/data_plane_input_provenance.rs).
