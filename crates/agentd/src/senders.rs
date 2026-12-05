//! Who sent a session's input messages, for the tools that act as that
//! person (data plane v2, step 11.6b): the platform tools (Platform Chat).
//!
//! On a v1 worker the control plane finds the person in its own record of
//! the turn (`runtime_invocations`), written when the message came through
//! its API. A v2 session's messages come through the edge to the shard, so
//! the control plane never sees them; the session's shard keeps the record.
//!
//! Decisions:
//! - THREAT[TM-AGENT-017]: the executor that runs a turn never names the
//!   person. It names the session and the turn's input message; the shard
//!   that forwards its lookup asks the session's shard who sent that message
//!   (`gateway_dp.rs`), and the control plane checks the person is still a
//!   member of the org, with their current role.
//!   An injected capability's session token names the person the same way:
//!   the executor that signs it reads the session's record (`act`), never
//!   anything the turn's tools pass (`mcp.rs`).
//! - A sender is recorded only by a trusted admission path: the gateway
//!   from the caller's verified org token (`sub`, a user), and the control
//!   plane for a message a person sent through it. A channel message, an
//!   agent trigger, a webhook have none, so their turns cannot act as a
//!   person, as on v1.
//! - A schedule's run or task wake has no person principal. It cannot borrow
//!   authority from an earlier user message in the session.
//! - A message the session sends to a child it started (a thread's
//!   assignment, a relay) acts as the person behind the sender's open turn
//!   ([`Senders::relayed`]), as a v1 worker's `create_message` runs as the
//!   turn's person. Sent outside a person's turn (a schedule's run, a task
//!   wake) it has none, and the child fails closed too.
//! - The record keeps the latest [`KEPT`] messages: a person's turn is
//!   recent when its tools run. An older one acts as no one (fail closed).

use std::collections::VecDeque;

use everruns_contracts::typed_id::MessageId;
use serde::{Deserialize, Serialize};

/// How many messages' senders a session keeps.
pub const KEPT: usize = 256;

/// A session's record of who sent its input messages.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Senders {
    /// Message id and the person's user id, oldest first.
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    sent: VecDeque<(MessageId, String)>,
}

impl Senders {
    pub fn is_empty(&self) -> bool {
        self.sent.is_empty()
    }

    /// `user` sent `message`. A retry of the same message keeps one entry.
    pub fn record(&mut self, message: MessageId, user: String) {
        self.keep(message, user);
    }

    /// Who sent `message`, when recorded.
    pub fn of(&self, message: MessageId) -> Option<&str> {
        self.sent
            .iter()
            .rev()
            .find(|(id, _)| *id == message)
            .map(|(_, user)| user.as_str())
    }

    /// Who a message this session sends to its child acts as: the person
    /// behind `turn`, the sender's open turn's input message.
    pub fn relayed(&self, turn: Option<MessageId>) -> Option<&str> {
        turn.and_then(|turn| self.of(turn))
    }

    fn keep(&mut self, message: MessageId, user: String) {
        if self.of(message).is_some() {
            return;
        }
        if self.sent.len() >= KEPT {
            self.sent.pop_front();
        }
        self.sent.push_back((message, user));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_acts_as_the_open_turns_person_only() {
        let mut senders = Senders::default();
        let a = MessageId::new();
        senders.record(a, "user-a".into());
        senders.record(MessageId::new(), "user-b".into());
        assert_eq!(senders.relayed(Some(a)), Some("user-a"), "the turn's own");
        assert_eq!(senders.relayed(None), None, "outside a turn: no one");
        assert_eq!(
            senders.relayed(Some(MessageId::new())),
            None,
            "a background turn borrows no one"
        );
    }

    #[test]
    fn retries_keep_the_original_sender_without_authorizing_background_inputs() {
        let mut senders = Senders::default();
        let mine = MessageId::new();
        senders.record(mine, "user-a".into());
        senders.record(mine, "user-b".into());
        assert_eq!(senders.of(mine), Some("user-a"), "a retry keeps the first");
        assert_eq!(senders.of(MessageId::new()), None, "unknown: no one");
    }

    #[test]
    fn old_snapshot_last_user_does_not_grant_background_authority() {
        let senders: Senders = serde_json::from_value(serde_json::json!({
            "last": "old-admin"
        }))
        .unwrap();
        assert!(senders.is_empty());
        assert_eq!(senders.of(MessageId::new()), None);
    }

    #[test]
    fn only_the_latest_messages_are_kept() {
        let mut senders = Senders::default();
        let first = MessageId::new();
        senders.record(first, "user-a".into());
        for _ in 0..KEPT {
            senders.record(MessageId::new(), "user-a".into());
        }
        assert_eq!(senders.of(first), None);
        assert_eq!(senders.sent.len(), KEPT);
    }
}
