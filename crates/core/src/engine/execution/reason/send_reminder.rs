//! Turn-end send reminder for explicit agents ("forgotten sends" in the
//! explicit communication design).
//!
//! An explicit agent's assistant text is private notes, so a turn that answers
//! a person in notes and ends leaves that person with only the channel's
//! "finished without a reply" notice. Weaker models do this often, typically
//! when the history holds many scheduled wake-ups that rightly end in notes.
//! Decision (2026-10-09, built 2026-12-05): one automatic reminder, then the
//! notice. Notes are never forwarded as the reply.
//!
//! Shaped like `truncation_gate`: state lives in the transcript, not in
//! `TurnState`. The generation that ended silently carries [`METADATA_KEY`];
//! that stamp both limits the reminder to once per turn and renders the note
//! after the stamped message on every later request, so the cached prefix
//! stays stable.
//!
//! Only a person's message gets a reminder. Wake-ups, triggers, thread results
//! and other platform-written input (any message origin) may end quietly, and
//! the channel already stays silent for them.

use std::collections::HashMap;

use serde_json::Value;

use super::truncation_gate::METADATA_KEY as TRUNCATION_KEY;
use crate::conversation::{NO_REPLY_TOOL_NAME, SEND_MESSAGE_TOOL_NAME};
use crate::engine::message::{RuntimeMessage, RuntimeMessageRole};
use crate::engine::tool_types::ToolCall;

/// Assistant-message metadata marking a generation that ended a person's turn
/// without `send_message` or `no_reply`.
pub(super) const METADATA_KEY: &str = "send_reminder";

/// Name stored transcripts may still use for `send_message`.
const LEGACY_SEND_MESSAGE_TOOL_NAME: &str = "channel_post_message";

const NOTE: &str = "[Runtime notice] Your previous response ended the turn without calling \
`send_message`, so the person saw nothing: your assistant text is private notes. If you meant \
to answer, call `send_message` now with the complete answer, written for the person. If no reply \
is needed, call `no_reply`.";

/// Whether a silent ending of the generation being made now earns the
/// reminder, read from the history before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Gate {
    eligible: bool,
}

impl Gate {
    pub(super) fn new(history: &[RuntimeMessage]) -> Self {
        Self {
            eligible: eligible(history),
        }
    }

    /// Decide for a finished generation, and stamp its assistant metadata
    /// when it gets the reminder: an explicit agent, no tool calls left to
    /// run, and not already retried by the output-truncation gate (whose stamp
    /// is in `metadata` by now).
    pub(super) fn due(
        &self,
        explicit: bool,
        tool_calls: &[ToolCall],
        metadata: &mut HashMap<String, Value>,
    ) -> bool {
        let due = self.decide(
            explicit,
            !tool_calls.is_empty(),
            metadata.contains_key(TRUNCATION_KEY),
        );
        if due {
            metadata.insert(METADATA_KEY.to_string(), Value::Bool(true));
        }
        due
    }

    fn decide(&self, explicit: bool, has_tool_calls: bool, retrying: bool) -> bool {
        self.eligible && explicit && !has_tool_calls && !retrying
    }
}

/// Whether a stored answer without tool calls still leads to another reason
/// step in the same turn: the output-truncation gate retries it, or an explicit
/// agent gets the send reminder. The event emitter commits such an answer at
/// once instead of holding it for `turn.completed`, because the next step's
/// history must contain it (its stamp limits the retry and renders the note).
pub fn answer_continues_turn(message: &RuntimeMessage) -> bool {
    message.metadata.as_ref().is_some_and(|metadata| {
        metadata.contains_key(TRUNCATION_KEY) || metadata.contains_key(METADATA_KEY)
    })
}

fn stamped(message: &RuntimeMessage) -> bool {
    message.role == RuntimeMessageRole::Agent
        && message
            .metadata
            .as_ref()
            .is_some_and(|metadata| metadata.contains_key(METADATA_KEY))
}

fn spoke(message: &RuntimeMessage) -> bool {
    message.role == RuntimeMessageRole::Agent
        && message.tool_calls().iter().any(|call| {
            matches!(
                call.name.as_str(),
                SEND_MESSAGE_TOOL_NAME | LEGACY_SEND_MESSAGE_TOOL_NAME | NO_REPLY_TOOL_NAME
            )
        })
}

/// The latest input is a person's message, and since it the agent neither
/// spoke (`send_message` / `no_reply`) nor was already reminded.
fn eligible(history: &[RuntimeMessage]) -> bool {
    for message in history.iter().rev() {
        match message.role {
            RuntimeMessageRole::User => return message.origin().is_none(),
            RuntimeMessageRole::Agent if stamped(message) || spoke(message) => return false,
            _ => {}
        }
    }
    false
}

/// Insert the note after each stamped generation, before whatever follows.
pub(super) fn insert_notes(messages: Vec<RuntimeMessage>) -> Vec<RuntimeMessage> {
    if !messages.iter().any(stamped) {
        return messages;
    }
    let mut placed = Vec::with_capacity(messages.len() + 1);
    for message in messages {
        let note = stamped(&message).then(|| {
            let mut notice = RuntimeMessage::user(NOTE);
            // Rendered from stored history: keep its timestamp stable.
            notice.created_at = message.created_at;
            notice
        });
        placed.push(message);
        placed.extend(note);
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::message_origin::MESSAGE_ORIGIN_METADATA_KEY;
    use serde_json::json;

    fn person(text: &str) -> RuntimeMessage {
        RuntimeMessage::user(text)
    }

    fn wake(text: &str) -> RuntimeMessage {
        let mut message = RuntimeMessage::user(text);
        message.metadata = Some(HashMap::from([(
            MESSAGE_ORIGIN_METADATA_KEY.to_string(),
            json!({"kind": "schedule", "name": "Housekeeping"}),
        )]));
        message
    }

    fn calls(name: &str) -> RuntimeMessage {
        RuntimeMessage::assistant_with_tools(
            "",
            vec![ToolCall {
                id: "call_1".into(),
                name: name.into(),
                arguments: json!({}),
            }],
        )
    }

    fn reminded() -> RuntimeMessage {
        let mut message = RuntimeMessage::assistant("notes");
        message.metadata = Some(HashMap::from([(
            METADATA_KEY.to_string(),
            Value::Bool(true),
        )]));
        message
    }

    fn tool_result() -> RuntimeMessage {
        let mut message = RuntimeMessage::user("result");
        message.role = RuntimeMessageRole::ToolResult;
        message
    }

    #[test]
    fn a_person_answered_only_in_notes_gets_the_reminder() {
        let history = [person("How can B work?"), calls("read_file"), tool_result()];
        let gate = Gate::new(&history);
        assert!(gate.decide(true, false, false));
    }

    #[test]
    fn only_explicit_agents_ending_without_calls_are_reminded() {
        let gate = Gate::new(&[person("hi")]);
        assert!(
            !gate.decide(false, false, false),
            "direct agent text is the reply"
        );
        assert!(
            !gate.decide(true, true, false),
            "calls still run, the turn goes on"
        );
        assert!(
            !gate.decide(true, false, true),
            "another gate retries already"
        );
    }

    #[test]
    fn due_stamps_the_answer_that_gets_the_reminder() {
        let gate = Gate::new(&[person("hi")]);
        let mut metadata = HashMap::new();
        assert!(gate.due(true, &[], &mut metadata));
        let mut message = RuntimeMessage::assistant("notes");
        message.metadata = Some(metadata);
        assert!(answer_continues_turn(&message));
        assert!(!answer_continues_turn(&RuntimeMessage::assistant("final")));

        let mut retried = HashMap::from([(TRUNCATION_KEY.to_string(), json!({}))]);
        assert!(!gate.due(true, &[], &mut retried));
        assert!(!retried.contains_key(METADATA_KEY));
    }

    #[test]
    fn platform_written_input_may_end_quietly() {
        assert!(!Gate::new(&[wake("Housekeeping wake-up")]).decide(true, false, false));
        assert!(!Gate::new(&[]).decide(true, false, false));
    }

    #[test]
    fn a_turn_that_already_spoke_or_was_reminded_is_left_alone() {
        for name in ["send_message", "channel_post_message", "no_reply"] {
            let history = [person("hi"), calls(name), tool_result()];
            assert!(!Gate::new(&history).decide(true, false, false), "{name}");
        }
        let history = [person("hi"), reminded()];
        assert!(
            !Gate::new(&history).decide(true, false, false),
            "one reminder per turn, then the notice"
        );
    }

    #[test]
    fn a_new_person_message_starts_over() {
        let history = [
            person("first"),
            calls("send_message"),
            tool_result(),
            reminded(),
            person("second"),
        ];
        assert!(Gate::new(&history).decide(true, false, false));
    }

    #[test]
    fn the_note_follows_each_stamped_generation() {
        let messages = insert_notes(vec![person("hi"), reminded(), calls("send_message")]);
        let texts: Vec<_> = messages
            .iter()
            .map(|m| m.text().unwrap_or_default().to_string())
            .collect();
        assert_eq!(texts.len(), 4);
        assert_eq!(texts[1], "notes");
        assert!(texts[2].starts_with("[Runtime notice]"));
        assert_eq!(messages[2].created_at, messages[1].created_at);
        assert_eq!(insert_notes(vec![person("hi")]).len(), 1);
    }
}
