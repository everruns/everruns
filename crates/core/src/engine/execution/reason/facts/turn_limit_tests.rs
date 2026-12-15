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

fn message(role: RuntimeMessageRole, minute: i64) -> RuntimeMessage {
    let mut message = RuntimeMessage::user("m");
    message.role = role;
    message.created_at = at(minute);
    message
}

#[test]
fn ordinary_calls_get_no_trailing_notice() {
    assert!(notice(1, 500, clock(0, 0)).is_none());
    assert!(notice(497, 500, clock(0, 5)).is_none());
    assert!(notice(40, 500, clock(0, 109)).is_none());
}

#[test]
fn the_last_three_calls_turn_into_a_wrap_up() {
    let c = clock(0, 5);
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
    let input = message(RuntimeMessageRole::User, 0);
    let answer = message(RuntimeMessageRole::Agent, 30);
    let result = message(RuntimeMessageRole::ToolResult, 20);
    let id = input.id;
    let read = TurnClock::from_history(&[input, result, answer], &id);
    assert_eq!(read, clock(0, 20));
}

#[test]
fn the_notice_is_turn_scoped_and_trails_the_request() {
    let mut messages = vec![RuntimeMessage::user("task")];
    assert_eq!(
        append_notice(&mut messages, 500, 500, TurnClock::default()),
        1
    );
    let last = messages.last().unwrap();
    assert!(last.is_turn_scoped_reminder());
    assert!(last.text().unwrap_or_default().contains("last model call"));
}
