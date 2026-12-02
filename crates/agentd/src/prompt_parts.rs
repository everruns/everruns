//! Model-call prompts kept apart from their `llm.generation` events
//! (knowledge/execution/llm-request-store.md).
//!
//! Decisions:
//! - The session's epoch splits an appended `llm.generation` before it is
//!   proposed ([`detach`], from `hosting.rs`): the event keeps its
//!   output, metadata and a list of part digests; each part (one message,
//!   the tool list, one element of the provider body) goes to the object
//!   store at `sessions/{session}/prompt/{digest}`, written before the entry
//!   that names it. This replaces dropping the prompt (`elide_prompt`), so a
//!   v2 session's Trace shows what each call was sent, at no cost to the log
//!   or to node memory.
//! - A part repeats in every later call of a turn, so the process
//!   remembers which parts it wrote recently ([`KNOWN`]) and writes only new
//!   ones: about one object per call, not one per message.
//! - Best effort: if a part cannot be written, the event goes on without
//!   its prompt, as before this store existed.
//! - Parts sit under the session's key prefix, so a move keeps them, and
//!   [`read`] serves only the session's own parts.

use std::collections::{HashMap, HashSet};

use everruns_contracts::typed_id::SessionId;
use everruns_core::events::{EventData, EventRequest};
use futures::StreamExt;
use parking_lot::Mutex;
use serde_json::Value;

use crate::store::Store;

/// Parts written recently, by session and digest; cleared when full.
static KNOWN: Mutex<Option<HashSet<(SessionId, String)>>> = Mutex::new(None);
/// Entries [`KNOWN`] holds before it starts over (about 10 MB).
const KNOWN_MAX: usize = 100_000;
/// Object writes or reads one call runs at once.
const CONCURRENCY: usize = 16;

fn known(session: SessionId, digest: &str) -> bool {
    KNOWN
        .lock()
        .as_ref()
        .is_some_and(|set| set.contains(&(session, digest.to_string())))
}

fn remember(session: SessionId, digests: impl IntoIterator<Item = String>) {
    let mut guard = KNOWN.lock();
    let set = guard.get_or_insert_with(HashSet::new);
    if set.len() >= KNOWN_MAX {
        set.clear();
    }
    set.extend(digests.into_iter().map(|digest| (session, digest)));
}

/// Move an `llm.generation`'s prompt to `store` and leave its digests in the
/// event. Any other event is left as it is.
pub async fn detach(store: &Store, session: SessionId, request: &mut EventRequest) {
    let EventData::LlmGeneration(data) = &mut request.data else {
        return;
    };
    let parts = data.detach_request();
    let new: Vec<_> = parts
        .into_iter()
        .filter(|part| !known(session, &part.digest))
        .collect();
    if new.is_empty() {
        return;
    }
    let digests: Vec<String> = new.iter().map(|p| p.digest.clone()).collect();
    let written = futures::stream::iter(new)
        .map(|part| async move {
            store
                .put_prompt_part(session, &part.digest, part.bytes)
                .await
        })
        .buffer_unordered(CONCURRENCY)
        .collect::<Vec<_>>()
        .await;
    if let Some(Err(error)) = written.into_iter().find(Result::is_err) {
        tracing::warn!(session = %session, error = %error, "prompt parts not stored; event kept without its prompt");
        data.request = None;
        return;
    }
    remember(session, digests);
}

/// The stored parts of `session`'s prompts named by `digests`, as JSON by
/// digest. A part that is missing or does not parse is left out.
pub async fn read(store: &Store, session: SessionId, digests: &[String]) -> HashMap<String, Value> {
    futures::stream::iter(digests.iter().cloned())
        .map(|digest| async move {
            let bytes = store.get_prompt_part(session, &digest).await.ok()?;
            let value = serde_json::from_slice::<Value>(&bytes).ok()?;
            Some((digest, value))
        })
        .buffer_unordered(CONCURRENCY)
        .filter_map(|found| async move { found })
        .collect()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_core::RuntimeMessage;
    use everruns_core::events::{EventContext, LlmGenerationData};

    fn generation(messages: Vec<RuntimeMessage>) -> EventRequest {
        let data = LlmGenerationData::success(
            messages,
            vec![],
            Some("done".into()),
            vec![],
            "m".into(),
            Some("openai".into()),
            None,
            Some(10),
            None,
        );
        EventRequest::new(SessionId::new(), EventContext::empty(), data)
    }

    fn data(request: &EventRequest) -> &LlmGenerationData {
        match &request.data {
            EventData::LlmGeneration(data) => data,
            other => panic!("not a generation: {other:?}"),
        }
    }

    /// The event leaves with digests only; the session's parts read back
    /// into the same prompt; another session cannot read them.
    #[tokio::test]
    async fn detached_prompt_reads_back_for_its_session_only() {
        let store = Store::open("memory://").unwrap();
        let session = SessionId::new();
        let mut request = generation(vec![
            RuntimeMessage::system("be brief"),
            RuntimeMessage::user("hi"),
        ]);
        let original = data(&request).messages.clone();

        detach(&store, session, &mut request).await;
        let slim = data(&request);
        assert!(slim.messages.is_empty());
        let refs = slim.request.clone().expect("digests on the event");
        let digests: Vec<String> = refs.digests().into_iter().map(String::from).collect();

        let parts = read(&store, session, &digests).await;
        assert_eq!(parts.len(), digests.len());
        let mut whole = slim.clone();
        assert!(whole.attach_request(&parts));
        assert_eq!(
            serde_json::to_value(&whole.messages).unwrap(),
            serde_json::to_value(&original).unwrap()
        );

        assert!(read(&store, SessionId::new(), &digests).await.is_empty());
    }
}
