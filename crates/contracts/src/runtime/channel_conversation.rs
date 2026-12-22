//! Conversations of a coordinated channel ("one agent, with threads").
//!
//! A channel with [`SessionBinding::Coordinated`](super::channel::SessionBinding)
//! has one coordinator session for the whole channel. Work runs in threads
//! (child sessions of the coordinator, started with `start_thread`). A
//! *conversation* is one place people talk on the platform: a Slack thread,
//! a top-level message, a DM. The record here says which work a conversation
//! is linked to and what was said in it lately, so every message can be routed
//! to the session that should take it and arrive with what that session
//! missed.
//!
//! Decisions (design "Channel conversations: one coordinator, many work
//! threads", 2026-12-18):
//! - Not one-to-one. A conversation can carry several pieces of work and a
//!   piece of work can speak in several conversations, so a conversation holds
//!   a list of linked work and an *owner*: the work that spoke there last.
//!   The owner is the default answer, not the only one.
//! - The platform routes; the model decides what work exists. A message goes
//!   to the coordinator unless the conversation has linked work; with linked
//!   work a router (a decision model) picks one of them or the coordinator,
//!   and anything unsure goes to the coordinator.
//! - Threads share memory, not history. A routed message carries the lines of
//!   its conversation the receiving session has not seen (capped), not a
//!   copy of anyone's history.
//! - The coordinator is aware without being woken: each message routed to a
//!   thread leaves a one-line notice in the coordinator's quiet inbox, which
//!   rides along with the coordinator's next real input. Notices never start
//!   a turn.
//! - Lines are bounded ([`CONVERSATION_LOG_CAP`], [`CONVERSATION_LINE_CHARS`])
//!   so a record stays small enough to rewrite whole on every message.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::channel::DeliveryTarget;

/// Lines a conversation keeps.
pub const CONVERSATION_LOG_CAP: usize = 20;
/// Characters a line keeps.
pub const CONVERSATION_LINE_CHARS: usize = 280;
/// Work a conversation keeps linked, newest first.
pub const CONVERSATION_WORK_CAP: usize = 8;
/// Notices the coordinator's inbox keeps.
pub const COORDINATOR_INBOX_CAP: usize = 30;
/// The record key of the coordinator's quiet inbox.
pub const COORDINATOR_INBOX_KEY: &str = "@coordinator-inbox";
/// Input metadata key carrying a routed message's conversation context.
pub const CONVERSATION_CONTEXT_KEY: &str = "conversation";

/// The key of the conversation a message belongs to: the platform, the
/// platform conversation and the thread in it. A message with no thread (a
/// DM answered inline) is the conversation itself.
pub fn conversation_key(platform: &str, target: &DeliveryTarget) -> String {
    if target.thread_ref.is_empty() {
        format!("{platform}:conv:{}", target.channel_id)
    } else {
        format!(
            "{platform}:conv:{}:{}",
            target.channel_id, target.thread_ref
        )
    }
}

/// Work linked to a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationWork {
    /// The thread's session id.
    pub session_id: String,
    /// The thread's title, for the router and the digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// One line of a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationEntry {
    pub seq: u64,
    /// Who wrote it, as people would name them.
    pub author: String,
    pub text: String,
    /// The session the line was delivered to, when one was. A session is
    /// never told what it was given itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Platform message reference (a Slack ts), when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}

/// What a coordinated channel remembers about one conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationRecord {
    pub key: String,
    /// Where replies to this conversation go.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<DeliveryTarget>,
    /// The work that spoke here last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Work linked to this conversation, newest first.
    #[serde(default)]
    pub work: Vec<ConversationWork>,
    /// The latest lines, oldest first.
    #[serde(default)]
    pub log: Vec<ConversationEntry>,
    /// The last line each session has seen.
    #[serde(default)]
    pub seen: BTreeMap<String, u64>,
    #[serde(default)]
    pub seq: u64,
    /// A DM: the platform actor it belongs to. Work started from a DM is
    /// private to that person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_to: Option<String>,
}

impl ConversationRecord {
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            ..Self::default()
        }
    }

    /// Add a line, bounded, and return its sequence number.
    pub fn append(
        &mut self,
        author: &str,
        text: &str,
        session_id: Option<&str>,
        reference: Option<&str>,
    ) -> u64 {
        self.seq += 1;
        self.log.push(ConversationEntry {
            seq: self.seq,
            author: bounded(author, 80),
            text: bounded(text, CONVERSATION_LINE_CHARS),
            session_id: session_id.map(str::to_string),
            reference: reference.map(str::to_string),
        });
        if self.log.len() > CONVERSATION_LOG_CAP {
            let drop = self.log.len() - CONVERSATION_LOG_CAP;
            self.log.drain(..drop);
        }
        self.seq
    }

    /// Lines `session` has not seen and was not given itself, oldest first,
    /// excluding line `upto` and later.
    pub fn missed_by(&self, session: &str, upto: u64) -> Vec<&ConversationEntry> {
        let seen = self.seen.get(session).copied().unwrap_or(0);
        self.log
            .iter()
            .filter(|entry| entry.seq > seen && entry.seq < upto)
            .filter(|entry| entry.session_id.as_deref() != Some(session))
            .collect()
    }

    /// `session` has seen everything up to `seq`.
    pub fn mark_seen(&mut self, session: &str, seq: u64) {
        let seen = self.seen.entry(session.to_string()).or_default();
        *seen = (*seen).max(seq);
    }

    /// Link work, newest first; `owner` makes it the conversation's owner.
    pub fn link(&mut self, session_id: &str, title: Option<&str>, owner: bool) {
        let title = title.map(|title| bounded(title, 120)).or_else(|| {
            self.work
                .iter()
                .find(|work| work.session_id == session_id)
                .and_then(|work| work.title.clone())
        });
        self.work.retain(|work| work.session_id != session_id);
        self.work.insert(
            0,
            ConversationWork {
                session_id: session_id.to_string(),
                title,
            },
        );
        self.work.truncate(CONVERSATION_WORK_CAP);
        if owner {
            self.owner = Some(session_id.to_string());
        }
    }

    /// Forget work that ended (a closed thread).
    pub fn unlink(&mut self, session_id: &str) {
        self.work.retain(|work| work.session_id != session_id);
        if self.owner.as_deref() == Some(session_id) {
            self.owner = None;
        }
    }

    /// Whether more than one piece of work spoke here, so replies say which
    /// work they come from.
    pub fn is_shared(&self) -> bool {
        self.work.len() > 1
    }
}

/// What a router chooses between for one message.
#[derive(Debug, Clone)]
pub struct ConversationRoute<'a> {
    /// The coordinator session.
    pub coordinator: &'a str,
    pub record: &'a ConversationRecord,
    /// The new message.
    pub text: &'a str,
    pub author: &'a str,
}

/// Where a message goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteChoice {
    Coordinator,
    /// One of the conversation's linked work threads.
    Work(String),
}

/// The default route: the conversation's owner when it still is linked
/// work, otherwise the coordinator.
pub fn default_route(route: &ConversationRoute<'_>) -> RouteChoice {
    match &route.record.owner {
        Some(owner)
            if route
                .record
                .work
                .iter()
                .any(|work| &work.session_id == owner) =>
        {
            RouteChoice::Work(owner.clone())
        }
        _ => RouteChoice::Coordinator,
    }
}

/// The context a routed message carries, as input metadata under
/// [`CONVERSATION_CONTEXT_KEY`].
///
/// `missed` are the conversation's lines the session did not see; `work`
/// lists the conversation's linked work (`↳` lines name it), and `notices`
/// are the coordinator's quiet-inbox lines (only on the coordinator's input).
pub fn conversation_context(
    record: &ConversationRecord,
    receiver: &str,
    coordinator: &str,
    missed: &[&ConversationEntry],
    notices: &[ConversationEntry],
) -> Value {
    let role = if receiver == coordinator {
        "coordinator"
    } else {
        "thread"
    };
    let mut context = json!({
        "key": record.key,
        "role": role,
        "missed": missed
            .iter()
            .map(|entry| json!({"author": entry.author, "text": entry.text}))
            .collect::<Vec<_>>(),
        "work": record
            .work
            .iter()
            .map(|work| json!({
                "session_id": work.session_id,
                "title": work.title,
                "owner": record.owner.as_deref() == Some(work.session_id.as_str()),
                "you": work.session_id == receiver,
            }))
            .collect::<Vec<_>>(),
    });
    if let Some(thread) = record.target.as_ref().map(|t| t.thread_ref.clone())
        && !thread.is_empty()
    {
        context["thread_ts"] = json!(thread);
    }
    if record.private_to.is_some() {
        context["private"] = json!(true);
    }
    if !notices.is_empty() {
        context["notices"] = json!(
            notices
                .iter()
                .map(|entry| entry.text.clone())
                .collect::<Vec<_>>()
        );
    }
    context
}

/// What a coordinator is told with each message it takes.
pub const COORDINATOR_HINT: &str = "You coordinate this channel. Answer quick questions yourself. For real work, start_thread with a complete brief: the thread answers people in this conversation itself, and their next messages here go to it. Do not do threaded work yourself as well.";
/// What a thread is told with each message routed to it.
pub const THREAD_HINT: &str = "This message was routed to you, the thread doing this work. Answer the person here yourself; the coordinator is not relaying it.";

/// Render the context for the model: one short block, never the whole log.
pub fn render_conversation_context(context: &Value) -> Option<String> {
    let mut lines = Vec::new();
    match context["role"].as_str() {
        Some("coordinator") => lines.push(COORDINATOR_HINT.to_string()),
        Some("thread") => lines.push(THREAD_HINT.to_string()),
        _ => {}
    }
    if let Some(notices) = context["notices"].as_array()
        && !notices.is_empty()
    {
        lines.push("While you were away, threads took these messages (for your awareness; nobody is waiting on you for them):".to_string());
        for notice in notices.iter().filter_map(Value::as_str) {
            lines.push(format!("- {notice}"));
        }
    }
    if let Some(missed) = context["missed"].as_array()
        && !missed.is_empty()
    {
        lines.push("Earlier in this conversation (you did not see these):".to_string());
        for entry in missed {
            lines.push(format!(
                "- {}: {}",
                entry["author"].as_str().unwrap_or("someone"),
                entry["text"].as_str().unwrap_or_default()
            ));
        }
    }
    if let Some(work) = context["work"].as_array()
        && !work.is_empty()
    {
        let others: Vec<String> = work
            .iter()
            .filter(|work| !work["you"].as_bool().unwrap_or(false))
            .map(|work| {
                format!(
                    "{} ({}){}",
                    work["title"].as_str().unwrap_or("untitled thread"),
                    work["session_id"].as_str().unwrap_or_default(),
                    if work["owner"].as_bool().unwrap_or(false) {
                        ", spoke last"
                    } else {
                        ""
                    }
                )
            })
            .collect();
        if !others.is_empty() {
            lines.push(format!(
                "Other work in this conversation: {}",
                others.join("; ")
            ));
        }
    }
    if context["private"].as_bool().unwrap_or(false) {
        lines.push(
            "This is a direct message: keep what you learn here out of shared channels and shared memory."
                .to_string(),
        );
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn bounded(text: &str, chars: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= chars {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(chars.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(thread: &str) -> DeliveryTarget {
        DeliveryTarget::new("C1", thread)
    }

    #[test]
    fn keys_name_the_thread_or_the_conversation() {
        assert_eq!(
            conversation_key("slack", &target("1.2")),
            "slack:conv:C1:1.2"
        );
        assert_eq!(conversation_key("slack", &target("")), "slack:conv:C1");
    }

    #[test]
    fn the_log_is_bounded_and_lines_are_cut() {
        let mut record = ConversationRecord::new("k");
        for n in 0..(CONVERSATION_LOG_CAP + 5) {
            record.append("Ann", &format!("line {n}"), None, None);
        }
        assert_eq!(record.log.len(), CONVERSATION_LOG_CAP);
        assert_eq!(record.log[0].text, "line 5");
        let seq = record.append("Ann", &"x".repeat(1000), None, None);
        let last = record.log.last().unwrap();
        assert_eq!(last.seq, seq);
        assert_eq!(last.text.chars().count(), CONVERSATION_LINE_CHARS);
    }

    #[test]
    fn a_session_misses_only_what_it_was_not_given() {
        let mut record = ConversationRecord::new("k");
        record.append("Ann", "to coordinator", Some("coord"), None);
        record.append("Bob", "to thread", Some("t1"), None);
        let now = record.append("Ann", "new", Some("t1"), None);
        let missed: Vec<_> = record
            .missed_by("t1", now)
            .into_iter()
            .map(|e| e.text.clone())
            .collect();
        assert_eq!(missed, vec!["to coordinator"]);
        record.mark_seen("t1", now);
        assert!(record.missed_by("t1", now + 1).is_empty());
    }

    #[test]
    fn the_owner_routes_only_while_linked() {
        let mut record = ConversationRecord::new("k");
        let route = |record: &ConversationRecord| {
            default_route(&ConversationRoute {
                coordinator: "coord",
                record,
                text: "hi",
                author: "Ann",
            })
        };
        assert_eq!(route(&record), RouteChoice::Coordinator);
        record.link("t1", Some("Fix CI"), true);
        record.link("t2", Some("Report"), false);
        assert_eq!(route(&record), RouteChoice::Work("t1".into()));
        assert!(record.is_shared());
        record.unlink("t1");
        assert_eq!(route(&record), RouteChoice::Coordinator);
        assert_eq!(record.work[0].title.as_deref(), Some("Report"));
    }

    #[test]
    fn relinking_keeps_the_title_and_moves_to_the_front() {
        let mut record = ConversationRecord::new("k");
        record.link("t1", Some("Fix CI"), false);
        record.link("t2", None, false);
        record.link("t1", None, true);
        assert_eq!(record.work[0].session_id, "t1");
        assert_eq!(record.work[0].title.as_deref(), Some("Fix CI"));
        assert_eq!(record.owner.as_deref(), Some("t1"));
    }

    #[test]
    fn the_rendered_context_names_missed_lines_other_work_and_notices() {
        let mut record = ConversationRecord::new("k");
        record.target = Some(target("1.2"));
        record.append("Ann", "please fix CI", Some("coord"), None);
        record.link("t1", Some("Fix CI"), true);
        record.link("t2", Some("Weekly report"), false);
        let now = record.append("Bob", "and the report?", Some("t1"), None);
        let missed = record.missed_by("t1", now);
        let notices = vec![ConversationEntry {
            seq: 1,
            author: "platform".into(),
            text: "Bob in 1.3 -> Fix CI".into(),
            session_id: None,
            reference: None,
        }];
        let context = conversation_context(&record, "t1", "coord", &missed, &notices);
        assert_eq!(context["role"], "thread");
        assert_eq!(context["thread_ts"], "1.2");
        let text = render_conversation_context(&context).unwrap();
        assert!(text.contains("Ann: please fix CI"), "{text}");
        assert!(text.contains("Weekly report (t2)"), "{text}");
        assert!(!text.contains("Fix CI (t1)"), "{text}");
        assert!(text.contains("Bob in 1.3 -> Fix CI"), "{text}");
    }

    #[test]
    fn an_empty_context_renders_only_the_role() {
        let record = ConversationRecord::new("k");
        let context = conversation_context(&record, "coord", "coord", &[], &[]);
        assert_eq!(
            render_conversation_context(&context).as_deref(),
            Some(COORDINATOR_HINT)
        );
        assert_eq!(render_conversation_context(&json!({})), None);
    }
}
