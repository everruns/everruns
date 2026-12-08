//! Shared feed fixtures and explicit worker driving.
use super::*;
use crate::domains::data_plane::feed_custody as production_feed_custody;

pub(super) fn summary(version: u64, turns: u64) -> Record {
    Record::Session {
        session_id: "s1".into(),
        session_version: version,
        history_branch: None,
        projection_only: false,
        agent_id: "ak_1".into(),
        title: "A session".into(),
        status: "idle".into(),
        created_unix_ms: 0,
        last_activity_unix_ms: chrono::Utc::now().timestamp_millis(),
        turns,
        cost_micros: 0,
        last_turn: "completed".into(),
    }
}

/// Existing projection/effect tests drive the actual durable worker explicitly;
/// production ingest only persists custody and returns its Ack.
pub(super) async fn ingest_and_process(
    cp: &ControlPlane,
    budgets: &BudgetService,
    listeners: &[Arc<dyn everruns_core::EventListener>],
    batch: FeedBatch,
) -> anyhow::Result<everruns_contracts::dataplane::FeedAck> {
    let ack = feed::ingest(cp, budgets, listeners, batch.clone()).await?;
    for _ in 0..32 {
        feed_worker::process_one(cp, listeners, false).await?;
    }
    for _ in 0..64 {
        feed_worker::process_one(cp, listeners, true).await?;
    }
    if batch
        .records
        .iter()
        .any(|record| production_feed_custody::legacy_pointer(&record.record))
    {
        return feed::ingest(cp, budgets, listeners, batch).await;
    }
    Ok(ack)
}
