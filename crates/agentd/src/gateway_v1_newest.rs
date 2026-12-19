//! Newest-first event reads for [`super::gather`].

use everruns_core::events::Event;

use everruns_contracts::typed_id::SessionId;

use std::sync::Arc;

use super::{ApiError, EVENTS_READ_MAX_BYTES, EventsQuery, Gathered, each_event_page};
use crate::gateway::Gateway;

impl EventsQuery {
    /// Whether the read wants the newest events and can find them walking
    /// back from the head ([`gather_newest`]).
    pub(super) fn reads_newest_first(&self) -> bool {
        self.search.around.is_none()
            && self.stream.since_id.is_none()
            && (self.limit.is_some() || self.order_desc)
    }

    /// Whether `event` passes the type and search filters and
    /// `before_sequence`.
    pub(super) fn matches(&self, event: &Event) -> bool {
        self.stream.passes(&event.event_type)
            && self.search.passes(event)
            && self
                .before_sequence
                .is_none_or(|before| event.sequence.is_some_and(|s| s < before))
    }
}

/// [`super::gather`] for a read [`EventsQuery::reads_newest_first`] accepts.
pub(super) async fn read(
    gateway: &Arc<Gateway>,
    session: SessionId,
    query: &EventsQuery,
) -> Result<Gathered, ApiError> {
    let head = crate::gateway_reads::last_sequence(gateway, session).await?;
    gather_newest(query, head, EVENTS_READ_MAX_BYTES, |lo, hi| async move {
        let mut events = Vec::new();
        each_event_page(gateway, session, lo.saturating_sub(1), hi, |page| {
            events.extend(page);
            true
        })
        .await?;
        Ok(events)
    })
    .await
}

/// [`super::gather`] for a read of the newest events (a `limit` or `order_desc`,
/// without `since_id` or `around`): back from the head a window at a time,
/// stopping once it holds `limit` matches or the byte bound.
///
/// Decision (2026-12-19): this read walked forward from the cursor over the
/// whole log and kept the tail, so its cost grew with the session. The prod
/// long-session canary's `events?limit=20` reached 5 s at 4,600 events (one
/// `llm.generation` per turn carries a prompt reference list that grows
/// with the conversation). `total` is still every event after the cursor:
/// committed sequences are contiguous, so it is the head minus the cursor.
pub(super) async fn gather_newest<F, Fut>(
    query: &EventsQuery,
    head: i32,
    max_bytes: usize,
    mut read: F,
) -> Result<Gathered, ApiError>
where
    F: FnMut(i32, i32) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<Event>, ApiError>>,
{
    use crate::gateway_reads::{NEWEST_FIRST_START, NEWEST_FIRST_WINDOW};
    let after = query.stream.after_sequence.unwrap_or(0).max(0);
    let total = usize::try_from(head.saturating_sub(after)).unwrap_or(0);
    let limit = query.limit.unwrap_or(usize::MAX);
    let mut hi = query
        .before_sequence
        .map_or(head, |before| head.min(before.saturating_sub(1)));
    let mut size = NEWEST_FIRST_START;
    // Newest first while collecting.
    let mut kept: Vec<Event> = Vec::new();
    let mut bytes = 0usize;
    let mut more = false;
    'windows: while hi > after && kept.len() < limit {
        let lo = hi.saturating_sub(size - 1).max(after + 1);
        for event in read(lo, hi).await?.into_iter().rev() {
            if !query.matches(&event) {
                continue;
            }
            let event_bytes = crate::event_pages::json_size(&event);
            if !kept.is_empty() && bytes + event_bytes > max_bytes {
                // Older matches exist that this read does not return.
                more = true;
                break 'windows;
            }
            bytes += event_bytes;
            kept.push(event);
            if kept.len() >= limit {
                break 'windows;
            }
        }
        hi = lo - 1;
        size = size.saturating_mul(4).min(NEWEST_FIRST_WINDOW);
    }
    kept.reverse();
    Ok(Gathered {
        events: kept,
        total,
        more,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{events, gathered, seqs};
    use super::*;

    /// [`gather_newest`] over `all`, and the ranges it read.
    fn newest(raw: &str, all: &[Event], max_bytes: usize) -> (Gathered, Vec<(i32, i32)>) {
        let query = EventsQuery::parse(Some(raw)).unwrap();
        assert!(query.reads_newest_first());
        let head = all.last().and_then(|e| e.sequence).unwrap_or(0);
        let reads = std::sync::Mutex::new(Vec::new());
        let gathered =
            futures::executor::block_on(gather_newest(&query, head, max_bytes, |lo, hi| {
                reads.lock().unwrap().push((lo, hi));
                let page: Vec<Event> = all
                    .iter()
                    .filter(|e| e.sequence.is_some_and(|s| (lo..=hi).contains(&s)))
                    .cloned()
                    .collect();
                async move { Ok(page) }
            }))
            .unwrap();
        (gathered, reads.into_inner().unwrap())
    }

    #[test]
    fn a_newest_read_answers_as_the_forward_fold_did() {
        let all = events(300);
        let tail = all[290..].iter().map(crate::event_pages::json_size).sum();
        for (raw, bound) in [
            ("limit=1", usize::MAX),
            ("limit=20", usize::MAX),
            ("limit=500", usize::MAX),
            ("limit=5&before_sequence=100", usize::MAX),
            ("limit=5&after_sequence=297", usize::MAX),
            ("limit=5&types=session.activated", usize::MAX),
            ("limit=5&types=turn.completed", usize::MAX),
            ("order_desc=true", tail),
            ("order_desc=true&limit=3", usize::MAX),
        ] {
            let (walked, _) = newest(raw, &all, bound);
            // The forward read starts after the cursor, as `each_event_page` does.
            let after = EventsQuery::parse(Some(raw))
                .unwrap()
                .stream
                .after_sequence
                .unwrap_or(0);
            let from_cursor = all
                .iter()
                .filter(|e| e.sequence > Some(after))
                .cloned()
                .collect();
            let forward = gathered(raw, from_cursor, bound);
            assert_eq!(seqs(&walked.events), seqs(&forward.events), "{raw}");
            assert_eq!(walked.total, forward.total, "{raw}");
            assert_eq!(walked.more, forward.more, "{raw}");
        }
    }

    #[test]
    fn a_newest_read_reads_only_the_tail_it_needs() {
        let all = events(10_000);
        let (read, ranges) = newest("limit=20", &all, usize::MAX);
        assert_eq!(seqs(&read.events), (9_981..=10_000).collect::<Vec<_>>());
        assert_eq!(read.total, 10_000);
        assert_eq!(
            ranges,
            vec![(9_969, 10_000)],
            "one small window from the head"
        );
    }

    #[test]
    fn reads_with_a_since_id_or_around_still_walk_forward() {
        for raw in [
            "limit=2&since_id=x",
            "limit=2&around=x",
            "",
            "after_sequence=3",
        ] {
            assert!(
                !EventsQuery::parse(Some(raw)).unwrap().reads_newest_first(),
                "{raw}"
            );
        }
    }
}
