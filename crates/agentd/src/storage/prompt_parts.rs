//! Model-call prompts kept apart from their `llm.generation` events
//! (knowledge/execution/llm-request-store.md).
//!
//! Decisions:
//! - The session's epoch splits an appended `llm.generation` before it is
//!   proposed ([`detach`], from `hosting.rs`): the event keeps its
//!   output, metadata and a list of parts (one message, the tool list, one
//!   element of the provider body), each with its digest and its place. The
//!   parts go to the object store before the entry that names them. This
//!   replaces dropping the prompt (`elide_prompt`), so a v2 session's Trace
//!   shows what each call was sent, at no cost to the log or to node memory.
//! - A part repeats in every later call of a turn, so the process
//!   remembers where it wrote recent parts ([`KNOWN`]), writes only new
//!   ones, and writes a call's new parts as one object (`prompt_packs.rs`):
//!   at most one object per call. A process that starts over writes a
//!   session's parts once more.
//! - Best effort: if the parts cannot be written, the event goes on without
//!   its prompt, as before this store existed.
//! - Parts sit under the session's key prefix, so a move keeps them, and
//!   [`read`] serves only the session's own parts.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::HashMap;

use everruns_contracts::typed_id::SessionId;
use everruns_core::events::{EventData, EventRequest};
use parking_lot::Mutex;
use serde_json::Value;

use crate::prompt_packs::{Digest, Locator, Place, parse_digest};
use crate::store::Store;

/// Where parts were written recently, by session and digest; cleared when
/// full.
static KNOWN: Mutex<Option<HashMap<(SessionId, Digest), Place>>> = Mutex::new(None);
/// Entries [`KNOWN`] holds before it starts over (about 10 MB).
const KNOWN_MAX: usize = 100_000;

fn known(session: SessionId, digest: &Digest) -> Option<Place> {
    KNOWN.lock().as_ref()?.get(&(session, *digest)).copied()
}

fn remember(session: SessionId, places: &HashMap<Digest, Place>) {
    let mut guard = KNOWN.lock();
    let map = guard.get_or_insert_with(HashMap::new);
    if map.len() >= KNOWN_MAX {
        map.clear();
    }
    map.extend(places.iter().map(|(digest, at)| ((session, *digest), *at)));
}

/// Move an `llm.generation`'s prompt to `store` and leave its parts' digests
/// and places in the event. Any other event is left as it is.
pub async fn detach(store: &Store, session: SessionId, request: &mut EventRequest) {
    let EventData::LlmGeneration(data) = &mut request.data else {
        return;
    };
    let mut places = HashMap::new();
    let mut new = Vec::new();
    for part in data.detach_request() {
        match parse_digest(&part.digest).and_then(|d| Some((d, known(session, &d)?))) {
            Some((digest, place)) => {
                places.insert(digest, place);
            }
            None => new.push(part),
        }
    }
    if !new.is_empty() {
        match store.put_prompt_pack(session, &new).await {
            Ok(written) => {
                remember(session, &written);
                places.extend(written);
            }
            Err(error) => {
                tracing::warn!(session = %session, error = %error.with_causes(), "prompt parts not stored; event kept without its prompt");
                data.request = None;
                return;
            }
        }
    }
    if let Some(request) = &mut data.request
        && !places.is_empty()
    {
        request.place(|digest| Some(places.get(&parse_digest(digest)?)?.at()));
    }
}

/// The stored parts of `session`'s prompts named by `wanted` (digests, or
/// locators: `LlmRequestRef::locators`), as JSON by digest. A part that is
/// missing or does not parse is left out.
pub async fn read(store: &Store, session: SessionId, wanted: &[String]) -> HashMap<String, Value> {
    let wanted: Vec<Locator> = wanted.iter().filter_map(|w| Locator::parse(w)).collect();
    store
        .prompt_parts(session, &wanted)
        .await
        .into_iter()
        .filter_map(|(digest, bytes)| {
            let value = serde_json::from_slice(&bytes).ok()?;
            Some((hex::encode(digest), value))
        })
        .collect()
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
        let digests = refs.locators();
        assert!(digests.iter().all(|d| d.contains('@')), "every part placed");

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

    /// A turn of ten calls writes ten objects, whatever the calls hold, and
    /// each call reads back whole: a part of an earlier call from its pack.
    #[tokio::test]
    async fn each_call_writes_one_object_and_reads_back_from_several() {
        let store = Store::open("memory://").unwrap();
        let session = SessionId::new();
        let mut history = vec![RuntimeMessage::system("be brief")];
        let mut calls = Vec::new();
        for turn in 0..10 {
            history.push(RuntimeMessage::user(format!("question {turn}")));
            history.push(RuntimeMessage::assistant(format!("answer {turn}")));
            let mut request = generation(history.clone());
            detach(&store, session, &mut request).await;
            calls.push((history.clone(), request));
        }
        let listed = store.names().await;
        assert_eq!(listed.len(), 10, "{listed:?}");

        for (sent, request) in calls {
            let mut whole = data(&request).clone();
            let refs = whole.request.clone().unwrap();
            let parts = read(&store, session, &refs.locators()).await;
            assert!(whole.attach_request(&parts));
            assert_eq!(
                serde_json::to_value(&whole.messages).unwrap(),
                serde_json::to_value(&sent).unwrap()
            );
        }
    }

    /// The same call again is nothing new: no object, same places.
    #[tokio::test]
    async fn a_repeated_call_writes_nothing() {
        let store = Store::open("memory://").unwrap();
        let session = SessionId::new();
        let messages = vec![RuntimeMessage::user("hi")];
        let mut first = generation(messages.clone());
        let mut second = generation(messages);
        detach(&store, session, &mut first).await;
        detach(&store, session, &mut second).await;
        assert_eq!(data(&first).request, data(&second).request);
        assert_eq!(store.names().await.len(), 1);
    }
}
