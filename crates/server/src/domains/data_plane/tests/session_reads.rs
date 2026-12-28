//! A v2 session's events and messages through the platform commands (the
//! CLI, MCP and Platform Chat): read from its shard, not from the
//! platform's table, which has none of them. Before, both answered an empty
//! session on prod (Housekeeping's report, 2026-12-03).

use crate::domains::common::{Command, Ctx};
use crate::domains::events::commands::ListEvents;

use super::*;

struct NoopRunner;

#[async_trait::async_trait]
impl everruns_core::host::TurnBackend for NoopRunner {
    async fn start_turn(
        &self,
        request: everruns_core::host::TurnRequest,
    ) -> everruns_contracts::error::Result<everruns_core::host::TurnTicket> {
        Ok(everruns_core::host::TurnTicket::new(
            request.session_id,
            request.turn_id,
            std::future::pending(),
        ))
    }

    async fn cancel(
        &self,
        _session_id: everruns_contracts::typed_id::SessionId,
    ) -> everruns_contracts::error::Result<bool> {
        Ok(false)
    }

    async fn is_running(&self, _session_id: everruns_contracts::typed_id::SessionId) -> bool {
        false
    }

    async fn active_count(&self) -> usize {
        0
    }
}

fn shard_row(sequence: i32, event_type: &str, data: Value) -> Value {
    json!({
        "id": everruns_contracts::typed_id::EventId::new().to_string(),
        "sequence": sequence,
        "event_type": event_type,
        "ts": chrono::Utc::now(),
        "context": { "turn_id": "turn_1" },
        "data": data,
    })
}

#[tokio::test]
async fn a_v2_sessions_events_and_messages_come_from_its_shard() {
    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let id = cp.db.create_session(row).await.unwrap().id;
    sessions::created(&cp, ORG, id, harness, None, &[], None)
        .await
        .unwrap();
    let message =
        everruns_contracts::runtime::message::RuntimeMessage::user("hello from the shard");
    seen.lock().reads.insert(
        "events".into(),
        json!([
            shard_row(1, "input.message", json!({ "message": message })),
            shard_row(
                2,
                "turn.completed",
                json!({ "turn_id": everruns_contracts::typed_id::TurnId::new(), "iterations": 1 }),
            ),
        ]),
    );
    let db = cp.db.clone();
    let ctx = Ctx::minimal_for_test(everruns_core::Caller::internal(ORG), db.clone(), None)
        .with_session_service(Arc::new(crate::domains::sessions::SessionService::new(
            db.clone(),
        )))
        .with_event_service(Arc::new(crate::services::EventService::new(
            db.clone(),
            crate::live_updates::event_delivery::EventDelivery::in_memory(),
        )));

    let listed = serde_json::from_value::<ListEvents>(json!({
        "session_id": id.to_string(),
        "limit": 10,
    }))
    .unwrap()
    .run(&ctx)
    .await
    .unwrap();
    let types: Vec<&str> = listed.data.iter().map(|e| e.event_type.as_str()).collect();
    assert_eq!(types, ["input.message", "turn.completed"]);

    let messages = crate::domains::messages::MessageService::new(
        db.clone(),
        Arc::new(NoopRunner),
        crate::live_updates::event_delivery::EventDelivery::in_memory(),
    )
    .list_limited(id.uuid(), Some(10))
    .await
    .unwrap();
    assert_eq!(messages.len(), 1, "{messages:?}");
}

/// The platform's row says how the last turn ended; only the shard knows that
/// another one runs. A stuck turn read as "idle, completed" (2026-12-28).
#[tokio::test]
async fn a_v2_session_reads_as_running_while_its_shard_is_at_work() {
    use crate::domains::sessions::GetSession;
    use crate::domains::sessions::record::{SessionActivity, SessionStatus};

    let (cp, seen, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    let mut row = crate::storage::test_database::test_session_row(ORG);
    row.harness_id = Some(harness);
    let id = cp.db.create_session(row).await.unwrap().id;
    sessions::created(&cp, ORG, id, harness, None, &[], None)
        .await
        .unwrap();
    let db = cp.db.clone();
    let ctx = Ctx::minimal_for_test(everruns_core::Caller::internal(ORG), db.clone(), None)
        .with_session_service(Arc::new(crate::domains::sessions::SessionService::new(db)));
    let read = async |work: Value| {
        seen.lock()
            .reads
            .insert("sandbox".into(), json!({ "work": work, "sandbox": null }));
        GetSession {
            session_id: id.to_string(),
        }
        .run(&ctx)
        .await
        .unwrap()
    };

    let stored = read(json!({ "turn_running": false, "inbox": 0 })).await;
    assert_ne!(stored.status, SessionStatus::Active);
    assert_ne!(stored.activity, SessionActivity::Running);

    let running = read(json!({ "turn_running": true, "inbox": 0 })).await;
    assert_eq!(running.status, SessionStatus::Active);
    assert_eq!(running.activity, SessionActivity::Running);

    // A report that does not say leaves the stored status.
    let unknown = read(json!(null)).await;
    assert_eq!(unknown.status, stored.status);
}
