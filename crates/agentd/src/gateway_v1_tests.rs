use super::*;
use everruns_core::events::{EventContext, SessionActivatedData};

pub(super) fn events(n: i32) -> Vec<Event> {
    let session = SessionId::new();
    (1..=n)
        .map(|seq| {
            let mut event = Event::new(
                session,
                EventContext::default(),
                SessionActivatedData {
                    turn_id: everruns_contracts::typed_id::TurnId::new(),
                    input_message_id: MessageId::new(),
                },
            );
            event.sequence = Some(seq);
            event
        })
        .collect()
}

pub(super) fn seqs(events: &[Event]) -> Vec<i32> {
    events.iter().filter_map(|e| e.sequence).collect()
}

pub(super) fn gathered(raw: &str, events: Vec<Event>, max_bytes: usize) -> Gathered {
    let query = EventsQuery::parse(Some(raw)).unwrap();
    let mut fold = Gather::new(&query, max_bytes);
    for event in events {
        if !fold.push(event) {
            break;
        }
    }
    fold.finish().unwrap()
}

#[test]
fn a_plain_read_stops_at_the_byte_bound_and_says_more() {
    // Timestamp precision varies. Measure the exact events being read.
    let page = events(10);
    let bound = page[..3].iter().map(crate::event_pages::json_size).sum();
    let read = gathered("", page, bound);
    // Stops once past the bound: four events (the fourth crosses it).
    assert_eq!(seqs(&read.events), vec![1, 2, 3, 4]);
    assert!(read.more);
    let all = gathered("", events(10), usize::MAX);
    assert_eq!(all.events.len(), 10);
    assert!(!all.more);
}

#[test]
fn a_newest_read_keeps_the_newest_within_the_bound() {
    let page = events(10);
    let bound = page[7..].iter().map(crate::event_pages::json_size).sum();
    let read = gathered("order_desc=true", page, bound);
    assert_eq!(seqs(&read.events), vec![8, 9, 10]);
    assert!(read.more, "older events were left out for size");
    let limited = gathered("limit=2", events(10), usize::MAX);
    assert_eq!(seqs(&limited.events), vec![9, 10]);
    assert_eq!(limited.total, 10);
    assert!(!limited.more, "the limit, not the bound, cut it");
}

#[test]
fn an_around_read_keeps_the_window_and_stops_after_it() {
    let all = events(20);
    let anchor = all[9].id.to_string();
    let read = gathered(&format!("around={anchor}&window=2"), all, usize::MAX);
    assert_eq!(seqs(&read.events), vec![8, 9, 10, 11, 12]);
    assert_eq!(read.total, 12, "stopped two past the anchor");
}

#[test]
fn an_unknown_since_id_is_refused() {
    let query = EventsQuery::parse(Some("since_id=nope")).unwrap();
    let mut fold = Gather::new(&query, usize::MAX);
    events(3).into_iter().for_each(|e| {
        fold.push(e);
    });
    assert!(fold.finish().is_err());
}

#[test]
fn limit_takes_the_last_events_oldest_first() {
    let query = EventsQuery::parse(Some("limit=2")).unwrap();
    assert_eq!(seqs(&query.select(events(5))), vec![4, 5]);
}

#[test]
fn order_desc_takes_the_newest_first() {
    let query = EventsQuery::parse(Some("limit=1&order_desc=true")).unwrap();
    assert_eq!(seqs(&query.select(events(5))), vec![5]);
}

#[test]
fn before_sequence_pages_backwards() {
    let query = EventsQuery::parse(Some("limit=2&before_sequence=4")).unwrap();
    assert_eq!(seqs(&query.select(events(5))), vec![2, 3]);
}

#[test]
fn types_and_exclude_filter() {
    let query = EventsQuery::parse(Some("types=session.activated&exclude=x")).unwrap();
    assert_eq!(query.select(events(3)).len(), 3);
    let query = EventsQuery::parse(Some("exclude=session.activated")).unwrap();
    assert!(query.select(events(3)).is_empty());
}

#[test]
fn summary_counts_by_type() {
    let summary = summary(&events(3));
    assert_eq!(summary["total"], 3);
    assert_eq!(summary["by_type"][0]["event_type"], "session.activated");
    assert_eq!(summary["by_type"][0]["count"], 3);
    assert_eq!(summary["turn_count"], 0);
}

#[test]
fn search_filters_match_the_control_planes() {
    let all = events(3);
    let anchor = all[1].id.to_string();
    let query = EventsQuery::parse(Some(&format!("around={anchor}&window=1"))).unwrap();
    assert_eq!(
        seqs(&query.search.around(all.clone()).unwrap()),
        vec![1, 2, 3]
    );
    let query = EventsQuery::parse(Some(&format!("around={anchor}&window=0"))).unwrap();
    assert_eq!(
        seqs(&query.search.around(all.clone()).unwrap()),
        vec![1, 2, 3]
    );
    let turn = serde_json::to_value(&all[1].data).unwrap()["turn_id"]
        .as_str()
        .unwrap()
        .to_uppercase();
    let query = EventsQuery::parse(Some(&format!("q={turn}"))).unwrap();
    assert_eq!(seqs(&query.select(all.clone())), vec![2]);
    let query = EventsQuery::parse(Some("turn_id=turn_x")).unwrap();
    assert!(query.select(all.clone()).is_empty());
    let query = EventsQuery::parse(Some("from_ts=2000-01-01T00:00:00Z")).unwrap();
    assert_eq!(query.select(all.clone()).len(), 3);
    assert!(EventsQuery::parse(Some("from_ts=yesterday")).is_err());
    assert!(EventsQuery::parse(Some(&format!("q={}", "a".repeat(513)))).is_err());
}
