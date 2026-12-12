//! CP-only authenticated provenance for canonical inputs held by another journal.
//! A reserved metadata key is not authority: the opaque envelope is authenticated
//! with the CP's rotating storage KEK and binds every security-relevant input.
use crate::storage::{EncryptionService, EventRow, StorageBackend};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use everruns_contracts::typed_id::{MessageId, SessionId};
use everruns_core::message::TRUSTED_PROVENANCE_METADATA_KEY as KEY;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
const DOMAIN: &str = "everruns/cp/admitted-input-provenance/v1";
const MAX_ENVELOPE_BYTES: usize = 64 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    domain: String,
    org: i64,
    session: SessionId,
    message: MessageId,
    digest: Vec<u8>,
    provenance: Value,
}
// Canonicalize object keys recursively; never rely on HashMap insertion order
// or serde_json's optional preserve_order feature to bind the same input.
fn canonical(v: Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, canonical(v)))
                .collect::<std::collections::BTreeMap<_, _>>()
                .into_iter()
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(canonical).collect()),
        other => other,
    }
}
// Match the shared admission kernel's business identity. These two top-level
// keys are telemetry hints, never authority; do not strip arbitrary reserved
// metadata, nested keys, or anything from the CP provenance object.
fn intent_metadata(metadata: &Value) -> Value {
    let Some(mut values) = metadata.as_object().cloned() else {
        return metadata.clone();
    };
    values.remove(everruns_core::causal::CAUSAL_LINKS_KEY);
    values.remove(everruns_core::causal::TURN_TRACEPARENT_KEY);
    if values.is_empty() {
        Value::Null
    } else {
        Value::Object(values)
    }
}
fn digest(parts: &Value, metadata: &Value, actor: &Value) -> anyhow::Result<Vec<u8>> {
    Ok(Sha256::digest(serde_json::to_vec(&canonical(
        json!({"parts":parts,"metadata":metadata,"external_actor":actor}),
    ))?)
    .to_vec())
}
/// The exact admitted input bound to the CP-authored provenance envelope.
/// Named fields keep body and identity values from being swapped at a call site.
pub(crate) struct Input<'a> {
    pub org: i64,
    pub session: SessionId,
    pub message: MessageId,
    pub parts: &'a Value,
    pub metadata: &'a Value,
    pub actor: &'a Value,
}
fn plaintext(input: Input<'_>, provenance: &Value) -> anyhow::Result<Vec<u8>> {
    let envelope = Envelope {
        domain: DOMAIN.into(),
        org: input.org,
        session: input.session,
        message: input.message,
        digest: digest(input.parts, &intent_metadata(input.metadata), input.actor)?,
        provenance: provenance.clone(),
    };
    // The receipt compares the FULL envelope, including its CP authority. Its
    // input digest uses the kernel's telemetry-free business identity; the
    // first canonical event still retains its original validated causal hints.
    // Canonicalize every object so insertion order cannot change a retry.
    let plaintext = serde_json::to_vec(&canonical(serde_json::to_value(&envelope)?))?;
    anyhow::ensure!(
        plaintext.len() <= MAX_ENVELOPE_BYTES / 2,
        "input provenance too large"
    );
    Ok(plaintext)
}
fn encrypt(encryption: &EncryptionService, plaintext: &[u8]) -> anyhow::Result<Vec<u8>> {
    let encrypted = encryption.encrypt(plaintext)?;
    anyhow::ensure!(
        encrypted.len() <= MAX_ENVELOPE_BYTES,
        "input provenance envelope too large"
    );
    Ok(encrypted)
}
/// Seal CP-authored provenance only after the placement durably supports it.
/// Shared by messages and the channel host; callers borrow the CP for admission
/// rather than retaining it in a channel event stream.
pub(crate) async fn seal_for_plane(
    cp: &crate::domains::data_plane::ControlPlane,
    plane: &dyn crate::domains::data_plane::DataPlane,
    input: Input<'_>,
    provenance: &Value,
) -> anyhow::Result<Option<Value>> {
    // The durable floor survives readiness loss and failover. Before
    // finalization retain the legacy wire without asserting new authority.
    let mut ready = if let Some(id) = plane.id() {
        cp.db.dp_runtime_protocol_floor(id).await? >= 5
    } else {
        false
    };
    if !ready
        && plane.supports_injected_runtime().await?
        && let Some(id) = plane.id()
    {
        anyhow::ensure!(
            cp.db.dp_record_runtime_protocol(id, 5).await?,
            "provenance placement disappeared"
        );
        ready = true;
    }
    if !ready {
        return Ok(None);
    }
    Ok(Some(
        seal(cp.db.as_ref(), cp.encryption()?, input, provenance).await?,
    ))
}

/// Commit one exact randomized stamp before another journal can admit it.
/// Contending creators may encrypt candidates; only the immutable SQL winner
/// is ever sent. Retained KEKs must remain readable for that original stamp.
pub(crate) async fn seal(
    db: &StorageBackend,
    encryption: &EncryptionService,
    input: Input<'_>,
    provenance: &Value,
) -> anyhow::Result<Value> {
    let (org, session, message) = (input.org, input.session, input.message);
    let plaintext = plaintext(input, provenance)?;
    let binding: [u8; 32] = Sha256::digest(&plaintext).into();
    let candidate = encrypt(encryption, &plaintext)?;
    let retained = db
        .dp_retain_input_provenance(org, session, message, &binding, &candidate)
        .await?
        .ok_or_else(|| crate::errors::ConflictError::new(
            "Message identity reused with different input or provenance, or session no longer live",
        ))?;
    // A missing retained key or corrupt receipt must fail before the DP send,
    // rather than emit a new stamp or claim authority we cannot verify.
    anyhow::ensure!(
        encryption.decrypt(&retained)? == plaintext,
        "retained input provenance does not match its binding"
    );
    Ok(Value::String(B64.encode(retained)))
}
#[cfg(test)]
fn seal_unretained(
    encryption: &EncryptionService,
    input: Input<'_>,
    provenance: &Value,
) -> anyhow::Result<Value> {
    Ok(Value::String(B64.encode(encrypt(
        encryption,
        &plaintext(input, provenance)?,
    )?)))
}
pub(crate) fn open(
    encryption: Option<&EncryptionService>,
    org: i64,
    row: &EventRow,
) -> Option<Value> {
    let encryption = encryption?;
    if row.event_type != "input.message" {
        return None;
    }
    let message = &row.data["message"];
    let mut metadata = message.get("metadata")?.as_object()?.clone();
    let envelope = metadata.remove(KEY)?;
    let encoded = envelope.as_str()?;
    if encoded.len() > MAX_ENVELOPE_BYTES * 2 {
        return None;
    }
    let ciphertext = B64.decode(encoded).ok()?;
    if ciphertext.len() > MAX_ENVELOPE_BYTES {
        return None;
    }
    let envelope: Envelope = serde_json::from_slice(&encryption.decrypt(&ciphertext).ok()?).ok()?;
    let message_id: MessageId = message["id"].as_str()?.parse().ok()?;
    let metadata = if metadata.is_empty() {
        Value::Null
    } else {
        Value::Object(metadata)
    };
    (envelope.domain == DOMAIN
        && envelope.org == org
        && envelope.session == row.session_id
        && envelope.message == message_id
        && (envelope.digest
            == digest(&message["content"], &intent_metadata(&metadata), &message["external_actor"]).ok()?
            // Keep earlier exact-input seals readable; their authenticated
            // digest also binds business metadata and all CP authority.
            || envelope.digest
                == digest(&message["content"], &metadata, &message["external_actor"]).ok()?))
    .then_some(envelope.provenance)
}
#[cfg(test)]
mod retry_tests;
#[cfg(test)]
mod tests;
