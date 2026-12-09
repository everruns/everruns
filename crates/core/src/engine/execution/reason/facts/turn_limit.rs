//! Show the model the turn's real limits: model calls and wall-clock time.
//!
//! A turn stops at `max_iterations` model calls or after
//! [`MAX_TURN_DURATION`], even when the model asked for more tools. A long
//! unattended run (a scheduled agent) used to end mid-work with no report and
//! no continuation scheduled (Housekeeping agent, 2026-11-24, 500 calls).
//!
//! Decision (2026-12-09, "Unhobbling agent harnesses"): a model cannot plan
//! around a limit it cannot see. In the last [`WARN_WITHIN_CALLS`] calls or
//! the last [`WARN_WITHIN_TIME`] of the time limit the request ends with a
//! turn-scoped wrap-up notice. It trails the request, is not stored and is
//! counted in the volatile suffix, which compaction also leaves out.
//!
//! The notice is rare on purpose. A line on every call would change the
//! request's tail each time: Claude message threads and stateful
//! continuations lose their prefix, drivers that fold system messages into
//! the system prompt lose the prompt cache, and scripted models that read
//! the last message misread it. Stating the limits from the first call
//! belongs in the system prompt, where it does not change between calls.
//!
//! Times come from stored messages (the turn's input and the latest input),
//! never from the clock, so a replayed request renders the same text. The
//! input can predate the turn's own start when it waited in a queue, which
//! makes the notice slightly early, never late.

use chrono::{DateTime, TimeDelta, Utc};

use crate::engine::MAX_TURN_DURATION;
use crate::engine::message::{RuntimeMessage, RuntimeMessageRole};

/// Calls, counting the current one, that carry the call wrap-up notice.
const WARN_WITHIN_CALLS: u32 = 3;

/// Time left at which the wrap-up notice starts.
const WARN_WITHIN_TIME: TimeDelta = TimeDelta::minutes(10);

/// How far into the turn this request is, read from stored messages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TurnClock {
    /// When the turn's input arrived.
    started: Option<DateTime<Utc>>,
    /// When the latest input (user message or tool result) arrived.
    as_of: Option<DateTime<Utc>>,
}

impl TurnClock {
    fn from_history(
        messages: &[RuntimeMessage],
        input_message_id: &everruns_contracts::typed_id::MessageId,
    ) -> Self {
        let started = messages
            .iter()
            .find(|m| &m.id == input_message_id)
            .map(|m| m.created_at);
        let as_of = messages
            .iter()
            .filter(|m| {
                matches!(
                    m.role,
                    RuntimeMessageRole::User | RuntimeMessageRole::ToolResult
                )
            })
            .map(|m| m.created_at)
            .max();
        Self { started, as_of }
    }

    fn time_left(&self) -> Option<TimeDelta> {
        let (started, as_of) = (self.started?, self.as_of?);
        let elapsed = (as_of - started).max(TimeDelta::zero());
        Some((MAX_TURN_DURATION - elapsed).max(TimeDelta::zero()))
    }
}

/// The wrap-up notice for `iteration` (1-based) of a turn limited to `max`
/// calls, when the turn is near either limit.
fn notice(iteration: u32, max: usize, clock: TurnClock) -> Option<String> {
    let max = u32::try_from(max).unwrap_or(u32::MAX);
    if max == 0 || iteration > max {
        return None;
    }
    let calls_left = max - iteration + 1;
    if calls_left == 1 {
        return Some(format!(
            "Turn limit: this is the last model call of this turn ({max} calls). \
Tool calls you request now will not run. Answer now with a report of what you did, \
what is unfinished and what should happen next."
        ));
    }
    if calls_left <= WARN_WITHIN_CALLS {
        return Some(format!(
            "Turn limit: {calls_left} model calls are left in this turn, including this one \
(limit {max}). After the last one the turn stops and requested tool calls do not run. \
Wrap up now: if work remains, schedule a continuation if you can, then answer with a \
report of what you did and what is unfinished."
        ));
    }
    let left = clock.time_left().filter(|left| *left <= WARN_WITHIN_TIME)?;
    Some(format!(
        "Turn limit: {} left before this turn stops at its {} time limit. \
Tool calls that would still be running then do not finish. Wrap up now: if work \
remains, schedule a continuation if you can, then answer with a report of what you \
did and what is unfinished.",
        minutes(left),
        hours(MAX_TURN_DURATION),
    ))
}

fn minutes(delta: TimeDelta) -> String {
    match delta.num_minutes() {
        0 => "less than a minute".to_string(),
        1 => "1 minute".to_string(),
        n => format!("{n} minutes"),
    }
}

fn hours(delta: TimeDelta) -> String {
    format!("{}-hour", delta.num_hours())
}

/// Interleave facts into the history, then append the wrap-up notice when it
/// applies. Returns the messages and their volatile
/// suffix length, which context updates stay in front of.
pub(in crate::engine::execution::reason) fn render(
    (messages, facts, turn_scoped): (
        Vec<RuntimeMessage>,
        impl Fn(DateTime<Utc>) -> Option<String>,
        bool,
    ),
    (iteration, max): (u32, usize),
    input_message_id: &everruns_contracts::typed_id::MessageId,
) -> (Vec<RuntimeMessage>, usize) {
    let (mut messages, volatile) = super::interleave_facts(messages, facts, turn_scoped);
    let clock = TurnClock::from_history(&messages, input_message_id);
    let added = append_notice(&mut messages, iteration, max, clock);
    (messages, volatile + added)
}

/// Append the notice when it applies. Returns how many trailing messages it
/// added.
fn append_notice(
    messages: &mut Vec<RuntimeMessage>,
    iteration: u32,
    max: usize,
    clock: TurnClock,
) -> usize {
    match notice(iteration, max, clock) {
        Some(text) => {
            messages.push(RuntimeMessage::turn_scoped_system(text));
            1
        }
        None => 0,
    }
}

#[cfg(test)]
#[path = "turn_limit_tests.rs"]
mod tests;
