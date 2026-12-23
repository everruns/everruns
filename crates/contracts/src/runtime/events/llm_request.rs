//! The prompt of a model call, kept apart from its `llm.generation` event.
//!
//! Decisions:
//! - An `llm.generation` event keeps what the call did (`output`, `metadata`)
//!   and a [`LlmRequestRef`]: one entry per prompt message (digest, role,
//!   size, source message id), the tool list's digest, and the provider
//!   body's digests. The content goes to a per-session store, each distinct
//!   part once, so a session's stored prompts grow with the session instead
//!   of with the square of each turn.
//! - Parts are the exact bytes the runtime handed the driver, not links to
//!   the stored messages: masking, facts, notices, context updates and
//!   compaction change the prompt before every call, so a rebuilt prompt
//!   would show something that was never sent. Each message entry still
//!   names the session message it came from.
//! - A part is named by the SHA-256 (hex) of its JSON bytes. A part's
//!   bytes are the JSON of one message, of the whole tool list, of one
//!   element of a top-level array of the provider body (`messages`,
//!   `input`, `contents`, `tools`, ...), or of the body's remaining
//!   envelope. Splitting the body generically keeps driver code out of it
//!   and dedupes the provider's copy the way the runtime's copy dedupes.
//! - Events written before the split keep their prompt inline; readers
//!   accept both shapes ([`LlmRequestRef::of_event_value`] is `None` then).

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(feature = "openapi")]
use utoipa::ToSchema;

use super::LlmGenerationData;

/// Where a model call's prompt is kept: one entry per part, in order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmRequestRef {
    /// The messages sent, system prompt included, in order.
    #[serde(default)]
    pub messages: Vec<LlmRequestPart>,
    /// The tool list the call offered, as one part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<LlmRequestPart>,
    /// How many tools the call offered.
    #[serde(default)]
    pub tool_count: u32,
    /// The provider request body, when the driver captured it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<LlmRequestBodyRef>,
}

/// One stored part of a prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmRequestPart {
    /// SHA-256 (hex) of the part's JSON bytes, which names it in the store.
    #[cfg_attr(
        feature = "openapi",
        schema(example = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08")
    )]
    pub digest: String,
    /// Size of the part's JSON in bytes.
    pub bytes: u64,
    /// The message's role as stored (`system`, `user`, `agent`,
    /// `tool_result`); absent for parts that are not messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// The session message the part was built from; absent for parts that
    /// are not messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    /// Where the data plane stored the part, `<pack>.<offset>`: the object
    /// that holds a call's new parts and the byte the part starts at.
    /// Absent for a part stored on its own or by the control plane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "4be1c0a9d2f35e78.18204"))]
    pub at: Option<String>,
}

/// A captured provider body, split into parts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(ToSchema))]
pub struct LlmRequestBodyRef {
    /// The body with each split array left empty.
    pub envelope: LlmRequestPart,
    /// Each split top-level array, by key: one part per element.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub arrays: BTreeMap<String, Vec<LlmRequestPart>>,
}

/// A part's bytes, ready for the store.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestPartBytes {
    pub digest: String,
    pub bytes: Vec<u8>,
}

fn digest(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

/// Collects a request's parts, each distinct one once.
#[derive(Default)]
struct Parts {
    out: Vec<RequestPartBytes>,
    seen: std::collections::HashSet<String>,
}

impl Parts {
    fn add<T: Serialize + ?Sized>(&mut self, value: &T) -> LlmRequestPart {
        let bytes = serde_json::to_vec(value).unwrap_or_else(|_| b"null".to_vec());
        let digest = digest(&bytes);
        let part = LlmRequestPart {
            digest: digest.clone(),
            bytes: bytes.len() as u64,
            role: None,
            message_id: None,
            at: None,
        };
        if self.seen.insert(digest.clone()) {
            self.out.push(RequestPartBytes { digest, bytes });
        }
        part
    }
}

impl LlmRequestRef {
    /// Every distinct part the request names, in first-use order.
    fn distinct_parts(&self) -> impl Iterator<Item = &LlmRequestPart> {
        let mut seen = std::collections::HashSet::new();
        let body = self
            .body
            .iter()
            .flat_map(|body| std::iter::once(&body.envelope).chain(body.arrays.values().flatten()));
        self.messages
            .iter()
            .chain(self.tools.iter())
            .chain(body)
            .filter(move |part| seen.insert(part.digest.as_str()))
    }

    /// Every digest the request names, each once, in first-use order.
    pub fn digests(&self) -> Vec<&str> {
        self.distinct_parts()
            .map(|part| part.digest.as_str())
            .collect()
    }

    /// [`Self::digests`] with each part's place, as the data plane's
    /// `prompt-parts` read takes them: `<digest>@<pack>.<offset>.<bytes>`,
    /// or the bare digest of a part with no place.
    pub fn locators(&self) -> Vec<String> {
        self.distinct_parts()
            .map(|part| match &part.at {
                Some(at) => format!("{}@{at}.{}", part.digest, part.bytes),
                None => part.digest.clone(),
            })
            .collect()
    }

    /// Record where each part is stored, as `at` answers for its digest.
    pub fn place(&mut self, at: impl Fn(&str) -> Option<String>) {
        let body = self.body.iter_mut().flat_map(|body| {
            std::iter::once(&mut body.envelope).chain(body.arrays.values_mut().flatten())
        });
        for part in self
            .messages
            .iter_mut()
            .chain(self.tools.iter_mut())
            .chain(body)
        {
            part.at = at(&part.digest);
        }
    }

    /// The request recorded in a stored `llm.generation` payload, when its
    /// prompt was split off; `None` for an event that carries it inline.
    pub fn of_event_value(data: &Value) -> Option<Self> {
        let request = data.get("request").filter(|r| !r.is_null())?;
        serde_json::from_value(request.clone()).ok()
    }

    /// The messages, rebuilt from `parts`; `None` when a part is missing.
    pub fn messages_from(&self, parts: &HashMap<String, Value>) -> Option<Vec<Value>> {
        self.messages
            .iter()
            .map(|part| parts.get(&part.digest).cloned())
            .collect()
    }

    /// The tool list, rebuilt from `parts`: empty when the call offered
    /// none, `None` when its part is missing.
    pub fn tools_from(&self, parts: &HashMap<String, Value>) -> Option<Value> {
        match &self.tools {
            None => Some(Value::Array(Vec::new())),
            Some(part) => parts.get(&part.digest).cloned(),
        }
    }

    /// The provider body, rebuilt from `parts`: `Ok(None)` when none was
    /// captured, `Err(())` when a part is missing.
    #[allow(clippy::result_unit_err)]
    pub fn body_from(&self, parts: &HashMap<String, Value>) -> Result<Option<Value>, ()> {
        let Some(body) = &self.body else {
            return Ok(None);
        };
        let mut envelope = parts.get(&body.envelope.digest).cloned().ok_or(())?;
        for (key, items) in &body.arrays {
            let items = items
                .iter()
                .map(|part| parts.get(&part.digest).cloned())
                .collect::<Option<Vec<_>>>()
                .ok_or(())?;
            match envelope.as_object_mut() {
                Some(map) => {
                    map.insert(key.clone(), Value::Array(items));
                }
                None => return Err(()),
            }
        }
        Ok(Some(envelope))
    }
}

/// Put the prompt back into a stored `llm.generation` payload: `messages`,
/// `tools` and `request_body` from `parts`. Returns whether it did; a
/// payload without a split-off request, or with a part missing, is left as
/// it is.
pub fn hydrate_generation_value(data: &mut Value, parts: &HashMap<String, Value>) -> bool {
    let Some(request) = LlmRequestRef::of_event_value(data) else {
        return false;
    };
    let (Some(messages), Some(tools), Ok(body)) = (
        request.messages_from(parts),
        request.tools_from(parts),
        request.body_from(parts),
    ) else {
        return false;
    };
    let Some(map) = data.as_object_mut() else {
        return false;
    };
    map.insert("messages".into(), Value::Array(messages));
    map.insert("tools".into(), tools);
    if let Some(body) = body {
        map.insert("request_body".into(), body);
    }
    true
}

/// Drop the inline prompt from a serialized `llm.generation` payload whose
/// `request` names where it is stored: `messages` becomes empty, `tools`
/// and `request_body` go. A payload without `request` is left as it is.
pub fn slim_generation_value(data: &mut Value) {
    let Some(map) = data.as_object_mut() else {
        return;
    };
    if map.get("request").is_none_or(Value::is_null) {
        return;
    }
    map.insert("messages".into(), Value::Array(Vec::new()));
    map.remove("tools");
    map.remove("request_body");
}

/// Parse stored part bytes into JSON values, skipping any that do not parse.
pub fn parse_parts<I, B>(parts: I) -> HashMap<String, Value>
where
    I: IntoIterator<Item = (String, B)>,
    B: AsRef<[u8]>,
{
    parts
        .into_iter()
        .filter_map(|(digest, bytes)| {
            serde_json::from_slice(bytes.as_ref())
                .ok()
                .map(|value| (digest, value))
        })
        .collect()
}

impl LlmGenerationData {
    /// The [`LlmRequestRef`] for this call's prompt and the parts to store,
    /// each distinct one once, leaving the event as it is. `None` for a call
    /// with nothing to split off, or one already split.
    pub fn split_request(&self) -> Option<(LlmRequestRef, Vec<RequestPartBytes>)> {
        if self.request.is_some()
            || (self.messages.is_empty() && self.tools.is_empty() && self.request_body.is_none())
        {
            return None;
        }
        let mut parts = Parts::default();
        let messages = self
            .messages
            .iter()
            .map(|message| {
                let mut part = parts.add(message);
                part.role = serde_json::to_value(&message.role)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string));
                part.message_id = Some(message.id.to_string());
                part
            })
            .collect();
        let tools = (!self.tools.is_empty()).then(|| parts.add(&self.tools));
        let body = self
            .request_body
            .clone()
            .map(|body| split_body(body, &mut parts));
        let request = LlmRequestRef {
            messages,
            tools,
            tool_count: u32::try_from(self.tools.len()).unwrap_or(u32::MAX),
            body,
        };
        Some((request, parts.out))
    }

    /// Move the prompt (`messages`, `tools`, `request_body`) out of the
    /// event: record a [`LlmRequestRef`] in `request`, empty the three
    /// fields, and return the parts to store, each distinct one once. A
    /// call with nothing to move, or one already split, returns nothing.
    pub fn detach_request(&mut self) -> Vec<RequestPartBytes> {
        let Some((request, parts)) = self.split_request() else {
            return Vec::new();
        };
        self.request = Some(Box::new(request));
        self.clear_inline_request();
        parts
    }

    /// Empty the inline prompt fields, leaving `request` as it is.
    pub fn clear_inline_request(&mut self) {
        self.messages = Vec::new();
        self.tools = Vec::new();
        self.request_body = None;
    }

    /// Put the prompt back from `parts` (the inverse of
    /// [`Self::detach_request`]). Returns whether it did; with a part
    /// missing or not parsing, nothing changes.
    pub fn attach_request(&mut self, parts: &HashMap<String, Value>) -> bool {
        let Some(request) = &self.request else {
            return false;
        };
        let (Some(messages), Some(tools), Ok(body)) = (
            request.messages_from(parts),
            request.tools_from(parts),
            request.body_from(parts),
        ) else {
            return false;
        };
        let (Ok(messages), Ok(tools)) = (
            serde_json::from_value(Value::Array(messages)),
            serde_json::from_value(tools),
        ) else {
            return false;
        };
        self.messages = messages;
        self.tools = tools;
        self.request_body = body;
        true
    }
}

fn split_body(mut body: Value, parts: &mut Parts) -> LlmRequestBodyRef {
    let mut arrays = BTreeMap::new();
    if let Some(map) = body.as_object_mut() {
        for (key, value) in map.iter_mut() {
            if let Value::Array(items) = value
                && !items.is_empty()
            {
                let refs = items.iter().map(|item| parts.add(item)).collect();
                arrays.insert(key.clone(), refs);
                items.clear();
            }
        }
    }
    LlmRequestBodyRef {
        envelope: parts.add(&body),
        arrays,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::message::RuntimeMessage;

    fn tool(name: &str) -> super::super::ToolDefinitionSummary {
        serde_json::from_value(serde_json::json!({ "name": name, "description": "d" })).unwrap()
    }

    fn call(messages: Vec<RuntimeMessage>) -> LlmGenerationData {
        LlmGenerationData::success(
            messages,
            vec![tool("read_file"), tool("write_file")],
            Some("done".into()),
            vec![],
            "m".into(),
            Some("openai".into()),
            None,
            Some(10),
            None,
        )
        .with_request_body(Some(serde_json::json!({
            "model": "m",
            "input": [{"role": "user", "content": "hi"}, {"role": "user", "content": "hi"}],
            "tools": [{"name": "read_file"}],
            "store": false,
        })))
    }

    fn by_digest(parts: &[RequestPartBytes]) -> HashMap<String, Value> {
        parse_parts(parts.iter().map(|p| (p.digest.clone(), p.bytes.clone())))
    }

    #[test]
    fn detach_then_attach_restores_the_prompt_exactly() {
        let original = call(vec![
            RuntimeMessage::system("be brief"),
            RuntimeMessage::user("hi"),
            RuntimeMessage::assistant("hello"),
        ]);
        let mut data = original.clone();
        let parts = data.detach_request();
        assert!(data.messages.is_empty() && data.tools.is_empty());
        assert!(data.request_body.is_none());
        let request = data.request.clone().unwrap();
        assert_eq!(request.messages.len(), 3);
        assert_eq!(request.messages[0].role.as_deref(), Some("system"));
        assert_eq!(
            request.messages[1].message_id.as_deref(),
            Some(original.messages[1].id.to_string().as_str())
        );
        assert_eq!(request.tool_count, 2);
        // The two identical body items are one part.
        let body = request.body.as_ref().unwrap();
        assert_eq!(
            body.arrays["input"][0].digest,
            body.arrays["input"][1].digest
        );
        assert_eq!(parts.len(), request.digests().len());

        assert!(data.attach_request(&by_digest(&parts)));
        assert_eq!(
            serde_json::to_value(&data.messages).unwrap(),
            serde_json::to_value(&original.messages).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&data.tools).unwrap(),
            serde_json::to_value(&original.tools).unwrap()
        );
        assert_eq!(data.request_body, original.request_body);
    }

    #[test]
    fn a_placed_part_is_asked_for_by_its_place() {
        let mut data = call(vec![RuntimeMessage::user("hi")]);
        data.detach_request();
        let mut request = *data.request.unwrap();
        let first = request.messages[0].clone();
        // Unplaced, the event reads as it did before places existed.
        assert_eq!(request.locators(), request.digests());
        assert!(!serde_json::to_string(&request).unwrap().contains("\"at\""));

        request.place(|digest| (digest == first.digest).then(|| "00ff.12".into()));
        assert_eq!(
            request.locators()[0],
            format!("{}@00ff.12.{}", first.digest, first.bytes)
        );
        assert_eq!(request.locators()[1], request.digests()[1]);
    }

    #[test]
    fn hydrating_a_stored_payload_puts_the_prompt_back() {
        let original = call(vec![RuntimeMessage::user("hi")]);
        let mut data = original.clone();
        let parts = data.detach_request();
        let mut stored = serde_json::to_value(&data).unwrap();
        assert_eq!(stored["messages"], serde_json::json!([]));
        assert!(stored.get("request_body").is_none());

        assert!(hydrate_generation_value(&mut stored, &by_digest(&parts)));
        let full = serde_json::to_value(&original).unwrap();
        assert_eq!(stored["messages"], full["messages"]);
        assert_eq!(stored["tools"], full["tools"]);
        assert_eq!(stored["request_body"], full["request_body"]);
    }

    #[test]
    fn a_missing_part_changes_nothing() {
        let mut data = call(vec![RuntimeMessage::user("hi")]);
        let mut parts = data.detach_request();
        parts.pop();
        let mut stored = serde_json::to_value(&data).unwrap();
        let before = stored.clone();
        assert!(!hydrate_generation_value(&mut stored, &by_digest(&parts)));
        assert_eq!(stored, before);
        assert!(!data.attach_request(&by_digest(&parts)));
        assert!(data.messages.is_empty());
    }

    #[test]
    fn consecutive_calls_share_their_unchanged_parts() {
        let history = vec![RuntimeMessage::system("s"), RuntimeMessage::user("one")];
        let mut first = call(history.clone());
        let mut longer = history;
        longer.push(RuntimeMessage::assistant("two"));
        let mut second = call(longer);
        let a = first.detach_request();
        let b = second.detach_request();
        let known: std::collections::HashSet<_> = a.iter().map(|p| &p.digest).collect();
        let new: Vec<_> = b.iter().filter(|p| !known.contains(&p.digest)).collect();
        // Only the new message is new: the history, tools and body repeat.
        assert_eq!(new.len(), 1);
    }

    #[test]
    fn inline_events_and_empty_calls_are_left_alone() {
        let legacy =
            serde_json::json!({ "messages": [{"role": "user"}], "output": {}, "metadata": {} });
        assert!(LlmRequestRef::of_event_value(&legacy).is_none());
        let mut empty = call(vec![]);
        empty.tools.clear();
        empty.request_body = None;
        assert!(empty.detach_request().is_empty());
        assert!(empty.request.is_none());
    }
}
