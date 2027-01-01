//! The control plane's half of the event tap (data plane v2, step 11.5).
//!
//! A v2 org's session events live on its data plane. Observers and
//! trace exports work from events, so the org's policy names the
//! types they need (`TenantPolicy::events`), the data plane puts a pointer
//! to those it commits on the feed (`agentd/src/state/tap.rs`), and feed ingest
//! reads them from the session's history and hands each one here.
//!
//! Decisions:
//! - The policy asks only for what the org uses: observer types while it
//!   has an active observer, trace types while it has a destination, and
//!   every type while the warehouse export is on (`warehouse.rs`). It is set again whenever one of
//!   those changes (`sync`), and an equal policy is no change.
//! - The listeners are the ones v1 runs (`LISTENERS`), so a v2 org's
//!   observers and exports behave as a v1 org's. Reports are deprecated and
//!   get nothing from v2.
//! - The feed delivers each record once, by position. A listener's own
//!   failure is logged and never fails the record: retrying it would hand
//!   the event to every other listener a second time.
//! - THREAT[TM-TENANT]: an event is delivered only for a session of the
//!   org the record names; anything else is dropped.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::BTreeSet;
use std::sync::Arc;

use everruns_contracts::dataplane::{ConfigChange, TenantPolicy};
use everruns_contracts::typed_id::SessionId;
use everruns_core::{Event, EventListener};
use serde_json::Value;

use super::{ControlPlane, put_policy};
use crate::storage::StorageBackend;

/// The control plane listeners, by name, that a v2 org's events go to.
pub const LISTENERS: &[&str] = &[
    "ObserverMatchListener",
    "CustomerTracing",
    "room_posts",
    crate::domains::health_issues::agent_reports::ProblemReportListener::NAME,
    crate::domains::agents::view_publication::LISTENER,
    crate::domains::sessions::turn_watch::TurnWatchListener::NAME,
];

/// The event types `org_id`'s data plane should copy onto the feed, under
/// its current `policy`: every type while the warehouse export is on.
pub async fn wanted(
    db: &StorageBackend,
    org_id: i64,
    policy: &TenantPolicy,
) -> anyhow::Result<Vec<String>> {
    if super::warehouse::enabled(policy) {
        return Ok(vec!["*".into()]);
    }
    // Explicit messages from Room agents must reach the same posting listener
    // as v1. The listener checks the live Room membership before posting.
    // An agent's own problem reports open Health issues on the control plane
    // (`health_issues::agent_reports`); rare, so always asked for.
    let mut types = BTreeSet::from([
        everruns_contracts::runtime::events::CONVERSATION_MESSAGE,
        everruns_contracts::runtime::events::AGENT_PROBLEM_REPORTED,
        everruns_contracts::runtime::events::TURN_COMPLETED,
        // Delivery history and checked events for channel conversations
        // (`agent_triggers::wake_check`); one per checked message.
        everruns_contracts::runtime::events::WAKE_CHECKED,
    ]);
    // Which runs wait, stopped or went silent (`sessions::turn_watch`): a few
    // small events a turn.
    types.extend(crate::domains::sessions::turn_watch::EVENT_TYPES);
    // Uncached: called right after an observer changed.
    if db.count_active_observers(org_id).await? > 0 {
        types.extend(crate::domains::observers::OBSERVED_EVENT_TYPES);
    }
    if crate::domains::observers::system::policy(db, org_id)
        .await?
        .enabled
    {
        types.extend(
            crate::domains::observers::system::EVENT_TYPES
                .iter()
                .copied(),
        );
    }
    if !db.tracing_export_destinations(org_id).await?.is_empty() {
        types.extend(crate::domains::trace_exports::router::TRACED_EVENT_TYPES);
    }
    if db.has_agent_views(org_id).await? {
        types.extend(crate::domains::agents::view_publication::EVENT_TYPES);
    }
    Ok(types.into_iter().map(str::to_owned).collect())
}

/// `org_id`'s policy as last put (the default before the first).
pub async fn policy(db: &StorageBackend, org_id: i64) -> anyhow::Result<TenantPolicy> {
    Ok(db
        .dp_item(org_id, "policy", "policy")
        .await?
        .and_then(|item| item.body)
        .and_then(|body| match ConfigChange::parse(&body) {
            Some(ConfigChange::Policy(policy)) => Some(policy),
            _ => None,
        })
        .unwrap_or_default())
}

/// Ask `org_id`'s data plane for the events it now needs; nothing for an
/// org the platform's workers run.
pub async fn sync(db: &StorageBackend, org_id: i64) -> anyhow::Result<()> {
    if db.dp_org(org_id).await?.is_none() {
        return Ok(());
    }
    let mut policy = policy(db, org_id).await?;
    policy.events = wanted(db, org_id, &policy).await?;
    put_policy(db, org_id, &policy).await
}

/// [`sync`] for a caller that has already made its change: a failure is
/// logged, and the next change (or the org's next enable) sets it again.
pub async fn resync(db: &StorageBackend, org_id: i64) {
    if let Err(error) = sync(db, org_id).await {
        tracing::warn!(org_id, error = %error.with_causes(), "data plane event types not updated");
    }
}

/// Ask again for orgs whose policy predates an event type every org is tapped
/// for: a policy is otherwise only set when something of the org's changes.
pub async fn resync_outdated(db: &StorageBackend) -> anyhow::Result<()> {
    for org_id in db
        .dp_orgs_without_event(everruns_contracts::runtime::events::TURN_SEALED, 50)
        .await?
    {
        resync(db, org_id).await;
    }
    Ok(())
}

/// One byte/row-bounded page of a pointer. The durable worker checkpoints
/// `next` after delivery; no attempt gathers an entire long-session range.
pub(super) struct TapPage {
    pub events: Vec<Value>,
    pub next: Option<i32>,
}

#[cfg(test)]
pub(super) async fn read_page(
    cp: &ControlPlane,
    org_id: i64,
    session_id: &str,
    from: i32,
    to: i32,
    types: &[String],
) -> anyhow::Result<TapPage> {
    let Ok(session) = session_id.parse::<SessionId>() else {
        return Ok(TapPage {
            events: Vec::new(),
            next: None,
        });
    };
    match cp.db.session_org_id(session).await? {
        Some(owner) if owner != org_id => {
            return Ok(TapPage {
                events: Vec::new(),
                next: None,
            });
        }
        None => anyhow::bail!("tapped session {session_id} has no control plane projection yet"),
        _ => {}
    }
    let plane = super::for_org(cp, org_id).await?;
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("from", &from.to_string())
        .append_pair("to", &to.to_string())
        .append_pair("types", &types.join(","))
        .append_pair("paged", "1")
        .finish();
    let value = plane
        .feed_events(&super::org_public(org_id), session, &query)
        .await?;
    let page: everruns_contracts::dataplane::SessionEventPage = if value.is_array() {
        let events: Vec<everruns_contracts::dataplane::SessionEventRow> =
            serde_json::from_value(value)?;
        let more = events.len() >= everruns_contracts::dataplane::SESSION_EVENTS_MAX_ROWS;
        everruns_contracts::dataplane::SessionEventPage { events, more }
    } else {
        serde_json::from_value(value)?
    };
    let next = if page.more {
        let next = page
            .events
            .last()
            .and_then(|row| row.sequence.checked_add(1))
            .ok_or_else(|| anyhow::anyhow!("tapped event page did not advance"))?;
        anyhow::ensure!(next > from, "tapped event page did not advance");
        (next <= to).then_some(next)
    } else {
        None
    };
    let events = page
        .events
        .into_iter()
        .map(|row| {
            serde_json::json!({
                "id": row.id, "type": row.event_type, "ts": row.ts,
                "session_id": session_id, "context": row.context, "data": row.data,
                "sequence": row.sequence,
            })
        })
        .collect();
    Ok(TapPage { events, next })
}

/// A durable record's page, from its original authenticated plane and exact
/// immutable escrow context. The source is the raw shard, never the CP cursor.
pub(super) async fn read_record_page(
    cp: &ControlPlane,
    batch: &everruns_contracts::dataplane::FeedBatch,
    record: &everruns_contracts::dataplane::FeedRecord,
    from: i32,
) -> anyhow::Result<TapPage> {
    let pointer = super::feed_custody::pointer(batch, record, from)?;
    match cp.db.session_org_id(pointer.session).await? {
        Some(owner) => anyhow::ensure!(
            owner == pointer.org,
            "tapped session belongs to another organization"
        ),
        None => anyhow::bail!("tapped session has no control plane projection yet"),
    }
    let plane = super::feed_custody::original_plane(cp, &batch.data_plane).await?;
    let page = super::feed_custody::page(
        plane
            .feed_events(
                &super::org_public(pointer.org),
                pointer.session,
                &pointer.query,
            )
            .await?,
    )?;
    super::feed_custody::validates_rows(&pointer, &page.events)?;
    let next = if page.more {
        let next = page
            .events
            .last()
            .and_then(|row| row.sequence.checked_add(1))
            .ok_or_else(|| anyhow::anyhow!("event custody page did not advance"))?;
        (next <= pointer.to).then_some(next)
    } else {
        None
    };
    let events=page.events.into_iter().map(|row|serde_json::json!({
        "id":row.id,"type":row.event_type,"ts":row.ts,"session_id":pointer.session.to_string(),
        "context":row.context,"data":row.data,"sequence":row.sequence,
    })).collect();
    Ok(TapPage { events, next })
}

/// Hand one tapped event of `org_id` to the listeners that take its type.
pub async fn deliver(
    cp: &ControlPlane,
    listeners: &[Arc<dyn EventListener>],
    org_id: i64,
    session_id: &str,
    event: &Value,
) -> anyhow::Result<()> {
    let event = match serde_json::from_value::<Event>(event.clone()) {
        Ok(event) => event,
        Err(error) => {
            tracing::warn!(org_id, session_id, error = %error.with_causes(), "tapped event not readable; dropped");
            return Ok(());
        }
    };
    let session = session_id.parse::<SessionId>().ok();
    if session != Some(event.session_id)
        || cp.db.session_org_id(event.session_id).await? != Some(org_id)
    {
        tracing::warn!(
            org_id,
            session_id,
            "tapped event of another org's session; dropped"
        );
        return Ok(());
    }
    let kind = event.event_type.as_str();
    super::dreaming::observe(&cp.db, org_id, &event).await?;
    crate::domains::rooms::dispatch::queue_event(&cp.db, &event).await?;
    // A lost result would hold a checked event back from its conversation.
    crate::domains::agent_triggers::wake_check::record(&cp.db, &event).await?;
    // Persist system matching before handing the record to best-effort user
    // listeners. A storage failure retries this feed position, idempotently.
    crate::domains::observers::system::enqueue_event(&cp.db, &event).await?;
    for listener in listeners {
        if LISTENERS.contains(&listener.name())
            && listener
                .event_types()
                .is_none_or(|types| types.contains(&kind))
        {
            listener.on_event(&event).await;
        }
    }
    Ok(())
}
