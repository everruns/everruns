//! Real committed event batches; Engine alone owns provisional events.

use super::*;
use crate::authority::batches::{
    BatchEntry, BatchReceipt, MAX_ENCODED_BYTES, MAX_EVENTS, bounded_encoded_len,
};

struct ReadyEntry {
    entry: BatchEntry,
    blobs: bool,
    bytes: usize,
}

impl ReadyEntry {
    fn new(entry: BatchEntry, blobs: bool) -> std::result::Result<Self, EventLogError> {
        let bytes = bounded_encoded_len(&entry, MAX_ENCODED_BYTES - 2).map_err(|_| EventLogError::InvalidAppend {
            detail: "one event exceeds the 4 MiB encoded atomic-batch budget after prompt/payload offload; reduce inline structured metadata or split the event".into(),
        })?;
        Ok(Self {
            entry,
            blobs,
            bytes,
        })
    }
}

struct BatchChunk {
    entries: Vec<BatchEntry>,
    blobs: bool,
    bytes: usize,
}

impl BatchChunk {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            blobs: false,
            bytes: 2,
        }
    }
    fn push(&mut self, ready: ReadyEntry) -> Option<ReadyEntry> {
        let bytes = self.bytes + ready.bytes + usize::from(!self.entries.is_empty());
        if self.entries.len() == MAX_EVENTS || bytes > MAX_ENCODED_BYTES {
            return Some(ready);
        }
        self.bytes = bytes;
        self.blobs |= ready.blobs;
        self.entries.push(ready.entry);
        None
    }
}

impl Inner {
    pub(super) fn batch_protocol(&self, session: SessionId) -> u32 {
        match &self.source {
            Source::Node(_) => self
                .node()
                .map_or(1, |node| node.shared.state.read().active_protocol_version()),
            Source::Remote(remote) => remote.active_protocol(session),
        }
    }
}

impl Ports {
    async fn batch_range(&self, first: i32, last: i32) -> Result<Vec<Event>> {
        let shared = self.inner.caught_up(self.session).await?;
        let (offloaded, segments, mut resident) = {
            let state = shared.state.read();
            let session = state
                .sessions
                .get(&self.session)
                .ok_or_else(|| missing(&state, self.session))?;
            let resident = session
                .resident_after(first - 1)
                .iter()
                .take_while(|event| event.sequence.is_some_and(|sequence| sequence <= last))
                .cloned()
                .collect::<Vec<_>>();
            (session.offloaded, session.segments.clone(), resident)
        };
        let mut events = if first <= offloaded {
            shared
                .store
                .load(self.session, &segments, first, last.min(offloaded))
                .await
                .map_err(store_err)?
        } else {
            Vec::new()
        };
        events.append(&mut resident);
        shared
            .resolved(self.session, &mut events)
            .await
            .map_err(store_err)?;
        Ok(events)
    }

    pub(super) async fn append_committed_batch(
        &self,
        requests: Vec<EventRequest>,
        waited: bool,
    ) -> std::result::Result<Vec<Event>, EventLogError> {
        if self.epoch.is_none() || self.inner.batch_protocol(self.session) < 4 {
            // The Engine can await this lane deep inside a Reason call. Keep
            // the atomic preparation poll frame off that inline legacy path.
            return self.append_compatibility_batch(requests).await;
        }
        // Wait for admission in the cancellable caller, so canceled queued
        // callers cannot accumulate detached tasks retaining their requests.
        // There is at most one owned batch task per epoch. Once admitted,
        // transfer the guard without an await gap: caller cancellation must
        // not release it while the already queued Pipe write is still alive.
        let guard = self
            .epoch()
            .map_err(|error| EventLogError::Backend {
                detail: error.to_string(),
            })?
            .pipe
            .batch
            .clone()
            .lock_owned()
            .await;
        let ports = self.clone();
        tokio::spawn(async move {
            let _guard = guard;
            ports.append_batch_owned(requests, waited).await
        })
        .await
        .map_err(|error| EventLogError::Backend {
            detail: format!("event batch worker stopped: {error}"),
        })?
    }

    fn validate_batch(&self, requests: &[EventRequest]) -> std::result::Result<(), EventLogError> {
        // Validate the whole input before even the compatibility lane can
        // append a prefix. Sink-only events never enter the authority.
        for request in requests {
            self.scope(request.session_id)
                .map_err(|error| EventLogError::Backend {
                    detail: error.to_string(),
                })?;
            if request.is_ephemeral() {
                return Err(EventLogError::InvalidAppend {
                    detail: "ephemeral events are sink-only".into(),
                });
            }
        }
        Ok(())
    }

    async fn append_compatibility_batch(
        &self,
        requests: Vec<EventRequest>,
    ) -> std::result::Result<Vec<Event>, EventLogError> {
        self.validate_batch(&requests)?;
        // Old voters must never receive the new command. Compatibility
        // keeps EventLog's documented prefix-on-failure behavior, and
        // every returned event still has a real committed sequence.
        let mut events = Vec::with_capacity(requests.len());
        for request in requests {
            events.push(Ports::append(self, request, None).await?);
        }
        Ok(events)
    }

    async fn append_batch_owned(
        &self,
        requests: Vec<EventRequest>,
        waited: bool,
    ) -> std::result::Result<Vec<Event>, EventLogError> {
        if self.inner.batch_protocol(self.session) < 4
            || requests.iter().any(EventRequest::is_dreaming_metadata)
        {
            return self.append_compatibility_batch(requests).await;
        }
        self.validate_batch(&requests)?;
        if requests.is_empty() {
            return Ok(Vec::new());
        }
        let backend = |detail: String| EventLogError::Backend { detail };
        let epoch = self.epoch().map_err(|e| backend(e.to_string()))?;
        let mut events = Vec::with_capacity(requests.len());
        let mut requests = requests.into_iter();
        let mut pending = None;
        let store = self
            .inner
            .store()
            .map_err(|error| backend(error.to_string()))?;
        let owner = self
            .inner
            .read(self.session, |session| session.tenant.clone())
            .await
            .map_err(|error| backend(error.to_string()))?;
        loop {
            let mut chunk = BatchChunk::new();
            while chunk.entries.len() < MAX_EVENTS {
                let ready = if let Some(ready) = pending.take() {
                    ready
                } else {
                    let Some(mut request) = requests.next() else {
                        break;
                    };
                    // Large prompts and strings retain their existing supported
                    // offload path; the byte budget applies to the prepared
                    // authority payload, not the original provider response.
                    crate::prompt_parts::detach(&store, self.session, &mut request).await;
                    let blobs =
                        crate::payload::offload_event(&store, owner.as_deref(), &mut request)
                            .await
                            .map_err(|error| backend(error.to_string()))?;
                    ReadyEntry::new(
                        BatchEntry {
                            id: EventId::new(),
                            request,
                        },
                        blobs,
                    )?
                };
                if let Some(ready) = chunk.push(ready) {
                    pending = Some(ready);
                    break;
                }
            }
            if chunk.entries.is_empty() {
                break;
            }
            let previous = self
                .inner
                .read(self.session, |s| {
                    s.authority
                        .batch_reply
                        .as_ref()
                        .filter(|r| r.fence == epoch.fence)
                        .map_or(0, |r| r.ordinal)
                })
                .await
                .map_err(|e| backend(e.to_string()))?;
            let ordinal = previous
                .checked_add(1)
                .ok_or_else(|| backend("batch ordinal exhausted".into()))?;
            let count = chunk.entries.len();
            let batch_id = EventId::new();
            let response = self
                .order_as(
                    Command::AppendBatch {
                        session: self.session,
                        fence: epoch.fence,
                        ordinal,
                        batch_id,
                        entries: chunk.entries,
                        now_ms: now_ms(),
                        blobs: chunk.blobs,
                    },
                    waited,
                )
                .await
                .map_err(|e| backend(e.to_string()))?;
            let receipt: BatchReceipt = match response {
                Response::Value { value } => {
                    serde_json::from_value(value).map_err(|e| backend(e.to_string()))?
                }
                Response::Fenced => return Err(backend(self.lost().to_string())),
                other => return Err(backend(refused(self.session, other).to_string())),
            };
            if receipt.id != batch_id
                || receipt.fence != epoch.fence
                || receipt.ordinal != ordinal
                || receipt.positions.len() != count
                || receipt
                    .positions
                    .iter()
                    .any(|position| position.sequence <= 0)
            {
                return Err(backend(
                    "authority returned an inconsistent event batch receipt".into(),
                ));
            }
            // Read by bounded sequence ranges. A replay can outlive tail
            // retention or refer to an older matching terminal; neither
            // requires loading a session's entire history.
            let mut position = 0;
            while position < receipt.positions.len() {
                let first = receipt.positions[position].sequence;
                let mut end = position + 1;
                while end < receipt.positions.len()
                    && Some(receipt.positions[end].sequence)
                        == first.checked_add((end - position) as i32)
                {
                    end += 1;
                }
                let stored = self
                    .batch_range(first, receipt.positions[end - 1].sequence)
                    .await
                    .map_err(|e| backend(e.to_string()))?;
                for (expected, event) in receipt.positions[position..end].iter().zip(stored.iter())
                {
                    if event.id != expected.id || event.sequence != Some(expected.sequence) {
                        return Err(backend(
                            "committed event batch history does not match its receipt".into(),
                        ));
                    }
                    self.appended(event, None);
                    events.push(event.clone());
                }
                if stored.len() < end - position {
                    return Err(backend(
                        "committed event batch history is incomplete".into(),
                    ));
                }
                position = end;
            }
        }
        Ok(events)
    }
}

#[cfg(test)]
#[path = "hosting_batches_tests.rs"]
mod tests;
