//! Show the model the turn's real limits: model calls and wall-clock time.
//!
//! A turn stops at `max_iterations` model calls or after
//! [`MAX_TURN_DURATION`], even when the model asked for more tools. A long
//! unattended run (a scheduled agent) used to end mid-work with no report and
//! no continuation scheduled (Housekeeping agent, 2026-11-24, 500 calls).
//!
//! Decision (2026-12-09, "Unhobbling agent harnesses"): a model cannot plan
//! around a limit it cannot see. Every request carries one short line with the
//! call count, the elapsed time and the time limit, so the model can pace the
//! work, run work in parallel or schedule a continuation early. Near either
//! limit the line turns into a wrap-up notice. The hard stops stay as
//! backstops; this only makes them visible.
//!
//! Times come from stored messages (the turn's input and the latest input),
//! never from the clock, so a replayed request renders the same text. The
//! input can predate the turn's own start when it waited in a queue, which
//! makes the shown deadline slightly early, never late.
//!
//! The line trails the request, is not stored and is counted in the volatile
//! suffix, so the prompt-cache breakpoint stays in front of it and earlier
//! requests' cached prefixes are unchanged.

use chrono::{DateTime, TimeDelta, Utc};

use crate::engine::MAX_TURN_DURATION;
use crate::engine::message::{RuntimeMessage, RuntimeMessageRole};

/// Calls, counting the current one, that carry the call wrap-up notice.
const WARN_WITHIN_CALLS: u32 = 3;

/// Time left at which the line turns into a wrap-up notice.
const WARN_WITHIN_TIME: TimeDelta = TimeDelta::minutes(10);

/// How far into the turn this request is, read from stored messages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::engine::execution::reason) struct TurnClock {
    /// When the turn's input arrived.
    pub started: Option<DateTime<Utc>>,
    /// When the latest input (user message or tool result) arrived.
    pub as_of: Option<DateTime<Utc>>,
}

impl TurnClock {
    /// Read the clock from the request's history.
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

    fn elapsed(&self) -> Option<TimeDelta> {
        let (started, as_of) = (self.started?, self.as_of?);
        Some((as_of - started).max(TimeDelta::zero()))
    }
}

/// The line for `iteration` (1-based) of a turn limited to `max` calls.
pub(super) fn notice(iteration: u32, max: usize, clock: TurnClock) -> Option<String> {
    let max = u32::try_from(max).unwrap_or(u32::MAX);
    if max == 0 || iteration > max {
        return None;
    }
    let calls_left = max - iteration + 1;
    let elapsed = clock.elapsed();
    let time_left = elapsed.map(|e| (MAX_TURN_DURATION - e).max(TimeDelta::zero()));
    let deadline = clock.started.map(|s| s + MAX_TURN_DURATION);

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
    if let Some(left) = time_left
        && left <= WARN_WITHIN_TIME
    {
        return Some(format!(
            "Turn limit: {} left before this turn stops at its {} time limit. \
Tool calls that would still be running then do not finish. Wrap up now: if work \
remains, schedule a continuation if you can, then answer with a report of what you \
did and what is unfinished.",
            minutes(left),
            hours(MAX_TURN_DURATION),
        ));
    }

    let mut line = format!("Turn budget: model call {iteration} of {max}");
    if let (Some(elapsed), Some(deadline)) = (elapsed, deadline) {
        line.push_str(&format!(
            "; {} elapsed of a {} limit (stops at {} UTC)",
            minutes(elapsed),
            hours(MAX_TURN_DURATION),
            deadline.format("%H:%M"),
        ));
    }
    line.push_str(
        ". Plan the work to fit; longer work can continue in a background task or a later turn.",
    );
    Some(line)
}

fn minutes(delta: TimeDelta) -> String {
    match delta.num_minutes() {
        0 => "less than a minute".to_string(),
        1 => "1 minute".to_string(),
        n => format!("{n} minutes"),
    }
}

fn hours(delta: TimeDelta) -> String {
    match delta.num_hours() {
        1 => "1-hour".to_string(),
        n => format!("{n}-hour"),
    }
}

/// Append the line to interleaved messages and extend their volatile
/// suffix, which context updates stay in front of. The clock reads the
/// turn input and the latest user or tool message; interleaved facts are
/// system messages and do not move it.
pub(in crate::engine::execution::reason) fn with_notice(
    (mut messages, volatile): (Vec<RuntimeMessage>, usize),
    (iteration, max): (u32, usize),
    input_message_id: &everruns_contracts::typed_id::MessageId,
) -> (Vec<RuntimeMessage>, usize) {
    let clock = TurnClock::from_history(&messages, input_message_id);
    let added = append_notice(&mut messages, iteration, max, clock);
    (messages, volatile + added)
}

/// Append the line when it applies. Returns how many trailing messages it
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
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(minute: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 9, 10, 0, 0).unwrap() + TimeDelta::minutes(minute)
    }

    fn clock(started: i64, as_of: i64) -> TurnClock {
        TurnClock {
            started: Some(at(started)),
            as_of: Some(at(as_of)),
        }
    }

    #[test]
    fn every_call_shows_the_budget_from_the_first() {
        let first = notice(1, 500, clock(0, 0)).unwrap();
        assert!(
            first.starts_with("Turn budget: model call 1 of 500"),
            "{first}"
        );
        assert!(
            first.contains("less than a minute elapsed of a 2-hour limit"),
            "{first}"
        );
        assert!(first.contains("stops at 12:00 UTC"), "{first}");

        let later = notice(37, 500, clock(0, 25)).unwrap();
        assert!(later.contains("model call 37 of 500"), "{later}");
        assert!(later.contains("25 minutes elapsed"), "{later}");
    }

    #[test]
    fn without_timestamps_the_line_shows_calls_only() {
        let line = notice(5, 500, TurnClock::default()).unwrap();
        assert!(line.contains("model call 5 of 500"), "{line}");
        assert!(!line.contains("elapsed"), "{line}");
    }

    #[test]
    fn the_last_three_calls_turn_into_a_wrap_up() {
        let c = clock(0, 5);
        assert!(notice(497, 500, c).unwrap().starts_with("Turn budget"));
        assert!(
            notice(498, 500, c)
                .unwrap()
                .contains("3 model calls are left")
        );
        assert!(
            notice(499, 500, c)
                .unwrap()
                .contains("2 model calls are left")
        );
        assert!(notice(500, 500, c).unwrap().contains("last model call"));
        assert!(notice(501, 500, c).is_none());
    }

    #[test]
    fn the_last_ten_minutes_turn_into_a_wrap_up() {
        assert!(
            notice(40, 500, clock(0, 109))
                .unwrap()
                .starts_with("Turn budget")
        );
        let near = notice(40, 500, clock(0, 112)).unwrap();
        assert!(near.contains("8 minutes left"), "{near}");
        assert!(near.contains("2-hour time limit"), "{near}");
        let over = notice(40, 500, clock(0, 130)).unwrap();
        assert!(over.contains("less than a minute left"), "{over}");
    }

    #[test]
    fn tiny_limits_warn_from_the_first_call_and_zero_never_warns() {
        let c = TurnClock::default();
        assert!(notice(1, 1, c).unwrap().contains("last model call"));
        assert!(notice(1, 2, c).unwrap().contains("2 model calls are left"));
        assert!(notice(1, 0, c).is_none());
    }

    #[test]
    fn the_clock_reads_the_turn_input_and_the_latest_input() {
        let mut input = RuntimeMessage::user("task");
        input.created_at = at(0);
        let mut answer = RuntimeMessage::assistant("calling");
        answer.created_at = at(30);
        let mut result = RuntimeMessage::user("result");
        result.role = RuntimeMessageRole::ToolResult;
        result.created_at = at(20);
        let id = input.id;
        let read = TurnClock::from_history(&[input, result, answer], &id);
        assert_eq!(read, clock(0, 20));
    }

    #[test]
    fn the_line_is_turn_scoped_and_trails_the_request() {
        let mut messages = vec![RuntimeMessage::user("task")];
        assert_eq!(
            append_notice(&mut messages, 500, 500, TurnClock::default()),
            1
        );
        let last = messages.last().unwrap();
        assert!(last.is_turn_scoped_reminder());
        assert!(last.text().unwrap_or_default().contains("last model call"));
    }
}
