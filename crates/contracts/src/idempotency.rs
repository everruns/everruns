//! Session-scoped submission identity, separate from message content and transport IDs.
use crate::typed_id::{MessageId, SessionId};
use serde::{Deserialize, Serialize};

/// An opaque, case-sensitive key identifying one submission to one session.
///
/// Keep the same key after an uncertain reply. A new submission needs a new
/// key, even when its content is identical. Keys are not credentials.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct IdempotencyKey(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("idempotency key must contain 1 to 255 characters")]
pub struct InvalidIdempotencyKey;

impl IdempotencyKey {
    pub fn new(value: impl Into<String>) -> Result<Self, InvalidIdempotencyKey> {
        let value = value.into();
        if !(1..=255).contains(&value.chars().count()) {
            return Err(InvalidIdempotencyKey);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Stable, one-way admission identity. The raw key is never put in an event.
    /// This mapping is a persistence contract: changing it would rerun retries.
    pub fn message_id(&self, session: SessionId) -> MessageId {
        let namespace = uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_URL,
            b"https://everruns.com/admission/v1",
        );
        let namespace = uuid::Uuid::new_v5(&namespace, session.uuid().as_bytes());
        uuid::Uuid::new_v5(&namespace, self.0.as_bytes()).into()
    }
}

impl TryFrom<String> for IdempotencyKey {
    type Error = InvalidIdempotencyKey;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<IdempotencyKey> for String {
    fn from(key: IdempotencyKey) -> Self {
        key.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_bounded_opaque_and_session_scoped() {
        assert!(IdempotencyKey::new("").is_err());
        assert!(IdempotencyKey::new("x".repeat(256)).is_err());
        assert!(IdempotencyKey::new("🔑".repeat(255)).is_ok());
        assert!(serde_json::from_str::<IdempotencyKey>("\"\"").is_err());
        let session = SessionId::from_seed(1);
        let key = IdempotencyKey::new(" / opaque 🔑 ").unwrap();
        assert_eq!(
            key.message_id(session).to_string(),
            "message_85535668e4775be6ba1848e6c2f8db08"
        );
        let round: IdempotencyKey = serde_json::from_value(serde_json::json!(key)).unwrap();
        assert_eq!(key, round);
        assert_eq!(key.message_id(session), round.message_id(session));
        assert_ne!(
            key.message_id(session),
            key.message_id(SessionId::from_seed(2))
        );
        assert_ne!(
            IdempotencyKey::new("A").unwrap().message_id(session),
            IdempotencyKey::new("a").unwrap().message_id(session)
        );
    }
}
