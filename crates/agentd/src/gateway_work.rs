//! A v2 session's Work tab reads on the data plane (step 11.6): the work
//! report of a turn, and the session's registered resources.
//!
//! Decisions:
//! - The work report is computed on read from the turn's events with the
//!   one reducer every host uses (`WorkReport::from_events`), as the
//!   control plane does for a v1 session, so the two read the same.
//! - The resource registry belongs to the shard's session state, including
//!   resources registered by capabilities and leases.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use everruns_contracts::runtime::work_report::{WORK_REPORT_EVENT_TYPES, WorkReport};
use everruns_core::SessionResourceEntry;
use everruns_core::events::{Event, EventData};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::Lookup;
use crate::gateway::{Gateway, parse};
use crate::node::Node;

type ApiError = (StatusCode, String);

#[derive(Debug, Default, Deserialize)]
pub(crate) struct WorkQuery {
    turn_id: Option<String>,
}

/// The report of `turn` (the latest turn when none), or `None` when the
/// session ran no turn or the turn has no events.
pub fn report(
    events: &[Event],
    turn: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<WorkReport> {
    let turn = match turn {
        Some(turn) => turn.to_owned(),
        None => latest_turn(events)?,
    };
    WorkReport::from_events(events.iter().filter(|event| of_turn(event, &turn)), now)
}

/// The turn the last `turn.started` in `events` began.
fn latest_turn(events: &[Event]) -> Option<String> {
    events.iter().rev().find_map(|event| match &event.data {
        EventData::TurnStarted(data) => Some(data.turn_id.to_string()),
        _ => None,
    })
}

/// Whether `event` is one of `turn`'s work events.
fn of_turn(event: &Event, turn: &str) -> bool {
    WORK_REPORT_EVENT_TYPES.contains(&event.event_type.as_str())
        && event
            .context
            .turn_id
            .is_some_and(|id| id.to_string() == turn)
}

/// `GET /v1/sessions/{id}/work`: `{"report": ...}`; 404 for a named turn
/// with no events.
pub(crate) async fn work(
    State(gateway): State<Arc<Gateway>>,
    Path(session): Path<String>,
    Query(query): Query<WorkQuery>,
) -> Result<Json<Value>, ApiError> {
    let session = parse(&session)?;
    // A page at a time, keeping only the turn's work events (2026-12-04: a
    // long session's whole log can run a node out of memory). Without a
    // named turn, a first pass finds the latest one.
    let turn = match query.turn_id.clone() {
        Some(turn) => Some(turn),
        None => {
            let mut latest = None;
            crate::gateway_v1::each_event_page(&gateway, session, 0, i32::MAX, |page| {
                if let Some(turn) = latest_turn(&page) {
                    latest = Some(turn);
                }
                true
            })
            .await?;
            latest
        }
    };
    let mut events = Vec::new();
    if let Some(turn) = turn.as_deref() {
        crate::gateway_v1::each_event_page(&gateway, session, 0, i32::MAX, |page| {
            events.extend(page.into_iter().filter(|event| of_turn(event, turn)));
            true
        })
        .await?;
    }
    let report = turn.and_then(|turn| report(&events, Some(&turn), chrono::Utc::now()));
    if report.is_none() && query.turn_id.is_some() {
        return Err((StatusCode::NOT_FOUND, "Turn not found".into()));
    }
    Ok(Json(json!({ "report": report })))
}

/// `GET /v1/sessions/{id}/resources`: the session's resource registry.
pub(crate) async fn resources(
    State(gateway): State<Arc<Gateway>>,
    Path(session): Path<String>,
) -> Result<Json<Vec<SessionResourceEntry>>, ApiError> {
    let session = parse(&session)?;
    let gw = gateway.clone();
    let resources = gateway
        .with_shard(session, move |shard| {
            let gw = gw.clone();
            async move {
                gw.call::<Lookup<Vec<SessionResourceEntry>>>(
                    shard,
                    &format!("/shard/sessions/{session}/resources"),
                    None,
                )
                .await
            }
        })
        .await?;
    Ok(Json(resources))
}

/// Internal shard read for the same resource registry. Keep the moved/missing
/// distinction so the gateway can follow a session across shards.
pub(crate) async fn shard_resources(
    State(node): State<Arc<Node>>,
    Path(session): Path<String>,
) -> Result<Json<Lookup<Vec<SessionResourceEntry>>>, ApiError> {
    let session = parse(&session)?;
    Ok(Json(crate::api::lookup(&node, session, |state| {
        state.platform.records.resources.values().cloned().collect()
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::typed_id::{MessageId, SessionId, TurnId};
    use everruns_core::events::{EventContext, TurnCompletedData, TurnStartedData};

    fn started(session: SessionId, turn: TurnId) -> Event {
        let context = EventContext {
            turn_id: Some(turn),
            ..Default::default()
        };
        Event::new(
            session,
            context,
            TurnStartedData {
                turn_id: turn,
                input_message_id: MessageId::new(),
                input_content: None,
                agent_id: None,
                agent_name: None,
                agent_description: None,
                origin: None,
            },
        )
    }

    #[test]
    fn the_latest_turn_is_reported_unless_one_is_named() {
        let session = SessionId::new();
        let (first, second) = (TurnId::new(), TurnId::new());
        assert!(report(&[], None, chrono::Utc::now()).is_none());
        let mut done = Event::new(
            session,
            EventContext::default(),
            TurnCompletedData::default(),
        );
        done.context.turn_id = Some(first);
        let events = vec![started(session, first), done, started(session, second)];
        let latest = report(&events, None, chrono::Utc::now());
        let named = report(&events, Some(&first.to_string()), chrono::Utc::now());
        assert!(latest.is_some());
        assert!(named.is_some());
        assert_ne!(
            serde_json::to_value(&latest).unwrap(),
            serde_json::to_value(&named).unwrap()
        );
        assert!(
            report(
                &events,
                Some(&TurnId::new().to_string()),
                chrono::Utc::now()
            )
            .is_none()
        );
    }
}
