//! CP-only authenticated provenance for canonical inputs held by another journal.
//! A reserved metadata key is not authority: the opaque envelope is authenticated
//! with the CP's rotating storage KEK and binds every security-relevant input.
use crate::storage::{EncryptionService, EventRow};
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
pub(crate) fn seal(
    encryption: &EncryptionService,
    input: Input<'_>,
    provenance: &Value,
) -> anyhow::Result<Value> {
    let envelope = Envelope {
        domain: DOMAIN.into(),
        org: input.org,
        session: input.session,
        message: input.message,
        digest: digest(input.parts, input.metadata, input.actor)?,
        provenance: provenance.clone(),
    };
    let plaintext = serde_json::to_vec(&envelope)?;
    anyhow::ensure!(
        plaintext.len() <= MAX_ENVELOPE_BYTES / 2,
        "input provenance too large"
    );
    let encrypted = encryption.encrypt(&plaintext)?;
    anyhow::ensure!(
        encrypted.len() <= MAX_ENVELOPE_BYTES,
        "input provenance envelope too large"
    );
    Ok(Value::String(B64.encode(encrypted)))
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
        && envelope.digest
            == digest(&message["content"], &metadata, &message["external_actor"]).ok()?)
    .then_some(envelope.provenance)
}
#[cfg(test)]
mod tests;
