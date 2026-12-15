//! Atomic epoch event batches and their bounded retry receipt.

use super::*;
use everruns_contracts::typed_id::SessionId;

pub const MAX_EVENTS: usize = 128;
/// Protocol-4 entries-array JSON limit, including brackets, commas and
/// escaping. Fixed for this wire version; aligns with the existing 4 MiB
/// session-event page budget without inheriting future page-limit changes.
pub const MAX_ENCODED_BYTES: usize = 4 << 20;

/// Count encoded JSON with a hard stop, without retaining serialized bytes
/// or building a Value. HashMap iteration order cannot change this length.
pub(crate) fn bounded_encoded_len<T: Serialize + ?Sized>(
    value: &T,
    limit: usize,
) -> std::result::Result<usize, serde_json::Error> {
    struct Count {
        bytes: usize,
        limit: usize,
    }
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let Some(next) = self
                .bytes
                .checked_add(bytes.len())
                .filter(|next| *next <= self.limit)
            else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "encoded event batch exceeds byte limit",
                ));
            };
            self.bytes = next;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count { bytes: 0, limit };
    serde_json::to_writer(&mut count, value)?;
    Ok(count.bytes)
}

#[cfg(test)]
thread_local! {
    // Records the actual full-payload canonical conversion boundary, so
    // an oversize refusal can prove it made no such payload allocation.
    static CANONICAL_VALUE_CONVERSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchEntry {
    pub id: EventId,
    pub request: EventRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventPosition {
    pub id: EventId,
    pub sequence: i32,
}

/// One receipt per session, not one per historical batch. A pipe serializes
/// its batches and advances the ordinal only after receiving the result.
/// An older ordinal is refused even when its event IDs have left the tail.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchReceipt {
    pub fence: u64,
    pub ordinal: u64,
    pub id: EventId,
    pub fingerprint: Value,
    pub positions: Vec<EventPosition>,
}

fn terminal_turn(data: &EventData) -> Option<TurnId> {
    match data {
        EventData::TurnCompleted(data) => Some(data.turn_id),
        EventData::TurnFailed(data) => Some(data.turn_id),
        EventData::TurnCancelled(data) => Some(data.turn_id),
        EventData::TurnSealed(data) => Some(data.turn_id),
        _ => None,
    }
}

impl crate::state::SessionState {
    pub(crate) fn append_batch(
        &mut self,
        session: SessionId,
        fence: u64,
        ordinal: u64,
        id: EventId,
        entries: Vec<BatchEntry>,
        now_ms: i64,
    ) -> Applied {
        if entries.is_empty() || entries.len() > MAX_EVENTS {
            return Applied::Refused("event batch must contain 1..=128 requests".into());
        }
        if bounded_encoded_len(&entries, MAX_ENCODED_BYTES).is_err() {
            return Applied::Refused("event batch exceeds 4 MiB encoded entries; offload large content or split the batch".into());
        }
        #[cfg(test)]
        CANONICAL_VALUE_CONVERSIONS.with(|count| count.set(count.get() + 1));
        // Typed request payloads contain HashMaps. Their serialization order
        // differs across deserializations and replicas; only a canonical
        // semantic digest is valid replicated state (TM-DURABLE-019).
        let Ok(value) = serde_json::to_value((fence, ordinal, id, &entries)) else {
            return Applied::Refused("event batch cannot be fingerprinted".into());
        };
        let fingerprint = everruns_core::session_commands::fingerprint_digest(&value);
        drop(value);
        if let Some(previous) = &self.authority.batch_reply {
            if previous.fence == fence && previous.ordinal == ordinal {
                return if previous.id == id && previous.fingerprint == fingerprint {
                    // A committed receipt survives lease expiry and tail eviction.
                    Applied::Done(json!(previous), Vec::new())
                } else {
                    Applied::Refused("event batch identity was reused".into())
                };
            }
            if fence < previous.fence || (fence == previous.fence && ordinal <= previous.ordinal) {
                return Applied::Refused("event batch receipt was superseded".into());
            }
        }
        if !self.authority.current(fence, now_ms) {
            return Applied::Fenced;
        }
        let previous = self
            .authority
            .batch_reply
            .as_ref()
            .filter(|receipt| receipt.fence == fence)
            .map_or(0, |receipt| receipt.ordinal);
        if previous.checked_add(1) != Some(ordinal) {
            return Applied::Refused("event batches must commit in ordinal order".into());
        }

        // Validate every outcome before journaling any event. No external
        // command interleaves inside this one replicated apply operation.
        let mut terminals: HashMap<TurnId, (Value, EventPosition)> = HashMap::new();
        for entry in &entries {
            if let Some(turn) = terminal_turn(&entry.request.data)
                && let Some(event) = self.authority.terminal.get(&turn)
            {
                let Some(sequence) = event.sequence.filter(|sequence| *sequence > 0) else {
                    return Applied::Refused("stored terminal has no canonical sequence".into());
                };
                terminals.entry(turn).or_insert_with(|| {
                    (
                        json!(event.data),
                        EventPosition {
                            id: event.id,
                            sequence,
                        },
                    )
                });
            }
        }
        let mut unique = HashSet::new();
        let mut positions = Vec::with_capacity(entries.len());
        let mut fresh = Vec::with_capacity(entries.len());
        let mut high = self.last_sequence().unwrap_or(0);
        for entry in entries {
            if entry.request.session_id != session
                || entry.request.is_ephemeral()
                || !unique.insert(entry.id)
            {
                return Applied::Refused(
                    "event batch has an invalid scope, ephemeral event or repeated id".into(),
                );
            }
            let terminal = terminal_turn(&entry.request.data);
            if terminal.is_some()
                && entry.request.context.turn_id.is_some()
                && terminal != entry.request.context.turn_id
            {
                return Applied::Refused("terminal event context names a different turn".into());
            }
            if let Some((data, position)) = terminal.and_then(|turn| terminals.get(&turn)) {
                if data != &json!(entry.request.data) {
                    return Applied::Refused("conflicting turn terminal outcome".into());
                }
                positions.push(position.clone());
                continue;
            }
            let Some(sequence) = high.checked_add(1) else {
                return Applied::Refused("event sequence exhausted".into());
            };
            high = sequence;
            let position = EventPosition {
                id: entry.id,
                sequence,
            };
            if let Some(turn) = terminal {
                terminals.insert(turn, (json!(entry.request.data), position.clone()));
            }
            positions.push(position);
            fresh.push(entry);
        }
        let events = fresh
            .into_iter()
            .map(|entry| self.journal(entry.request, entry.id))
            .collect();
        let receipt = BatchReceipt {
            fence,
            ordinal,
            id,
            fingerprint,
            positions,
        };
        let reply = json!(receipt);
        self.authority.batch_reply = Some(receipt);
        Applied::Done(reply, events)
    }
}

#[cfg(test)]
#[path = "authority_batches_tests.rs"]
mod tests;
