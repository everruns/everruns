//! Agent definitions shared between sessions.
//!
//! Decision: every session carries its agent's definition, and most
//! sessions run one of a few agents. Identical definitions share one
//! allocation (interned by their JSON), so a shard holds each agent once in
//! memory and once per snapshot, however many sessions run it.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use sha2::Digest;

static TABLE: parking_lot::Mutex<Option<HashMap<String, Weak<Value>>>> =
    parking_lot::Mutex::new(None);

/// A stable content key for `definition`. Maps serialize in key order, so
/// equal definitions have equal JSON. Older snapshot keys remain readable:
/// snapshot references are resolved against the keys stored in that snapshot.
// THREAT[TM-TENANT-027]: a digest collision must not substitute an agent.
pub fn key(definition: &Value) -> String {
    let json = serde_json::to_vec(definition).unwrap_or_default();
    let digest = sha2::Sha256::digest(&json);
    format!("{}-{}", hex::encode(digest), json.len())
}

/// The key [`key`] gave `definition` before #5856 (FNV-1a of its JSON and
/// its length). Only to re-key a binding against its own session's
/// definition ([`crate::state::SessionState::adopt_current_build_key`]);
/// never to look a definition up, which is what TM-TENANT-027 forbids.
pub fn legacy_key(definition: &Value) -> String {
    let json = serde_json::to_vec(definition).unwrap_or_default();
    let hash = json.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}-{}", json.len())
}

/// Whether `key` has the shape of a [`legacy_key`]: 16 hex digits, a dash,
/// a length.
pub fn is_legacy_key(key: &str) -> bool {
    key.split_once('-')
        .is_some_and(|(hash, _)| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The definition interned under `key`, while any session holds it.
pub fn lookup(key: &str) -> Option<Arc<Value>> {
    TABLE.lock().as_ref()?.get(key).and_then(Weak::upgrade)
}

/// The shared copy of `definition`.
pub fn intern(definition: Value) -> Arc<Value> {
    if definition.is_null() {
        return Arc::new(Value::Null);
    }
    let key = key(&definition);
    let mut guard = TABLE.lock();
    let table = guard.get_or_insert_with(HashMap::new);
    if let Some(shared) = table.get(&key).and_then(Weak::upgrade)
        && *shared == definition
    {
        return shared;
    }
    if table.len() > 1024 {
        table.retain(|_, weak| weak.strong_count() > 0);
    }
    let shared = Arc::new(definition);
    table.insert(key, Arc::downgrade(&shared));
    shared
}

pub fn serialize<S: Serializer>(value: &Arc<Value>, s: S) -> Result<S::Ok, S::Error> {
    value.as_ref().serialize(s)
}

pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<Value>, D::Error> {
    Ok(intern(Value::deserialize(d)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definition_key_uses_full_digest_and_interning_keeps_distinct_values() {
        let first = serde_json::json!({"name": "a"});
        let second = serde_json::json!({"name": "b"});
        assert_eq!(key(&first).split('-').next().unwrap().len(), 64);
        assert_ne!(key(&first), key(&second));
        let first = intern(first);
        let same = intern(serde_json::json!({"name": "a"}));
        let second = intern(second);
        assert!(Arc::ptr_eq(&first, &same));
        assert!(!Arc::ptr_eq(&first, &second));
    }
}
