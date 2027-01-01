//! Events of a Framework session in the runtime's own form.
//!
//! Decision: the protocol code reads the runtime's `Event`, not the facade's
//! [`SessionEvent`](crate::SessionEvent), because hosts such as Yolop keep
//! their own event log of that type. A Framework session's events convert back
//! from their canonical JSON, whose only omission is the growing
//! `accumulated` prefix of streaming deltas.

use async_trait::async_trait;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_core::events::Event;
use serde_json::Value;

use super::host::HostError;
use crate::{EventStream, EventStreamError, Session, SessionEvent};

/// Live events of a session.
#[async_trait]
pub trait EventFeed: Send {
    /// Wait for the next event. Must be cancel safe.
    async fn next(&mut self) -> FeedItem;
}

/// What an [`EventFeed`] delivered.
pub enum FeedItem {
    /// The next event.
    Event(Box<Event>),
    /// Events were lost. The persisted ones are read again from the log.
    Lagged,
    /// No more events will come.
    Closed,
}

struct SessionFeed(EventStream);

#[async_trait]
impl EventFeed for SessionFeed {
    async fn next(&mut self) -> FeedItem {
        loop {
            match self.0.recv().await {
                Ok(Some(event)) => {
                    if let Some(event) = runtime_event(&event) {
                        return FeedItem::Event(Box::new(event));
                    }
                }
                Ok(None) => return FeedItem::Closed,
                Err(EventStreamError::Lagged { .. }) => return FeedItem::Lagged,
                Err(error) => {
                    tracing::warn!(error = %error.with_causes(), "acp: session events are unavailable");
                    return FeedItem::Closed;
                }
            }
        }
    }
}

pub(super) async fn watch(session: &Session) -> Box<dyn EventFeed> {
    let stream = match session.protocol_events().await {
        Ok(stream) => stream,
        Err(error) => {
            tracing::warn!(error = %error.with_causes(), "acp: following live events only");
            session.events()
        }
    };
    Box::new(SessionFeed(stream))
}

pub(super) async fn position(session: &Session) -> u64 {
    match session.event_page(None, 1).await {
        Ok(page) => u64::try_from(page.high_watermark).unwrap_or_default(),
        // A session without events has no log yet.
        Err(_) => 0,
    }
}

pub(super) async fn since(session: &Session, position: u64) -> Result<Vec<Event>, HostError> {
    let after = i32::try_from(position).unwrap_or(i32::MAX);
    Ok(session
        .events_after(after)
        .await?
        .iter()
        .filter_map(runtime_event)
        .collect())
}

fn runtime_event(event: &SessionEvent) -> Option<Event> {
    let mut value = event.canonical_json().clone();
    if event.event_type().ends_with(".delta")
        && let Some(data) = value.get_mut("data").and_then(Value::as_object_mut)
        && data.contains_key("delta")
    {
        data.entry("accumulated")
            .or_insert_with(|| Value::String(String::new()));
    }
    serde_json::from_value(value)
        .inspect_err(|error| {
            tracing::warn!(kind = event.event_type(), error = %error.with_causes(), "acp: skipping an event");
        })
        .ok()
}
