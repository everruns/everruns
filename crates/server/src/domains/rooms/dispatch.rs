//! Application rooms cross process/runtime boundaries through durable work.
//! Leases allow restart recovery; admissions and posts retain stable source IDs.
use super::{
    queries::RoomView,
    wake::{RelevanceRun, Waker, wake_agents},
};
use crate::{
    domains::{messages::MessageService, sessions::SessionService},
    storage::StorageBackend,
};
use everruns_contracts::{
    runtime::events::EventData,
    typed_id::{RoomId, RoomMessageId, SessionId},
};
use std::sync::Arc;
use uuid::Uuid;

pub async fn is_application_room(db: &StorageBackend, room: RoomId) -> anyhow::Result<bool> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM application_rooms WHERE room_id=$1)")
            .bind(room.uuid())
            .fetch_one(db.database().tx_pool())
            .await?,
    )
}

/// V2 calls before acknowledging the feed. Failure retries the source event.
/// V1's listener calls the same insert, so both runtimes share posting recovery.
pub async fn queue_event(
    db: &StorageBackend,
    event: &everruns_core::Event,
) -> anyhow::Result<bool> {
    let EventData::ConversationMessage(sent) = &event.data else {
        return Ok(false);
    };
    let Some(binding) = db
        .find_room_agent_session_by_session(event.session_id)
        .await?
    else {
        return Ok(false);
    };
    if !is_application_room(db, binding.room_id).await? {
        return Ok(false);
    }
    sqlx::query("INSERT INTO application_room_outbound(source_ref,session_id,text) VALUES($1,$2,$3) ON CONFLICT(source_ref) DO NOTHING")
        .bind(sent.message_id.to_string()).bind(event.session_id.uuid()).bind(&sent.text).execute(db.database().tx_pool()).await?;
    Ok(true)
}

/// One bounded dispatch tick. Safe to run on every replica; no in-memory cursor.
pub async fn tick(
    db: &Arc<StorageBackend>,
    sessions: &SessionService,
    messages: &MessageService,
) -> anyhow::Result<bool> {
    tick_with_relevance(db, sessions, messages, None).await
}

/// Keep configured relevance checks on the existing background path; explicit
/// mentions and participating threads use the durable job and admission receipt.
pub async fn tick_with_relevance(
    db: &Arc<StorageBackend>,
    sessions: &SessionService,
    messages: &MessageService,
    relevance: Option<RelevanceRun>,
) -> anyhow::Result<bool> {
    let outbound_lease = Uuid::now_v7();
    let outbound:Option<(String,Uuid,String)>=sqlx::query_as("UPDATE application_room_outbound SET lease_id=$1,lease_until=now()+interval '60 seconds',attempts=attempts+1 WHERE source_ref=(SELECT source_ref FROM application_room_outbound WHERE delivered_at IS NULL AND next_attempt<=now() AND (lease_until IS NULL OR lease_until<now()) ORDER BY next_attempt,source_ref FOR UPDATE SKIP LOCKED LIMIT 1) RETURNING source_ref,session_id,text")
        .bind(outbound_lease).fetch_optional(db.database().tx_pool()).await?;
    if let Some((reference, session, text)) = outbound {
        // The room post's unique source_ref deduplicates concurrent dispatchers.
        let result = super::listener::post_from_session(
            db,
            None,
            SessionId::from_uuid(session),
            &text,
            &reference,
        )
        .await;
        sqlx::query("UPDATE application_room_outbound SET delivered_at=CASE WHEN $3 THEN now() ELSE NULL END,lease_until=NULL,next_attempt=now()+interval '10 seconds' WHERE source_ref=$1 AND lease_id=$2")
            .bind(reference).bind(outbound_lease).bind(result.is_ok())
            .execute(db.database().tx_pool())
            .await?;
        result?;
        return Ok(true);
    }
    let lease = Uuid::now_v7();
    let job:Option<(Uuid,Uuid)>=sqlx::query_as("UPDATE application_room_wakes SET lease_id=$1,lease_until=now()+interval '60 seconds',attempts=attempts+1 WHERE message_id=(SELECT message_id FROM application_room_wakes WHERE delivered_at IS NULL AND next_attempt<=now() AND (lease_until IS NULL OR lease_until<now()) ORDER BY next_attempt,message_id FOR UPDATE SKIP LOCKED LIMIT 1) RETURNING message_id,room_id")
        .bind(lease).fetch_optional(db.database().tx_pool()).await?;
    let Some((message, room)) = job else {
        return Ok(false);
    };
    let result = async {
        let org: Option<i64> = sqlx::query_scalar("SELECT a.org_id FROM application_rooms r JOIN applications a ON a.id=r.application_id JOIN rooms room ON room.id=r.room_id WHERE r.room_id=$1 AND a.status='published' AND room.archived_at IS NULL")
            .bind(room)
            .fetch_optional(db.database().tx_pool())
            .await?;
        let Some(org) = org else { return Ok::<_, anyhow::Error>(()); };
        let Some(room) = db.get_room(org, RoomId::from_uuid(room)).await? else { return Ok(()); };
        let Some(message) = db.get_room_message(room.id, RoomMessageId::from_uuid(message)).await? else { return Ok(()); };
        if message.deleted_at.is_some() { return Ok(()); }
        let view = RoomView::load(db, room).await.map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let wakes = wake_agents(
            &Waker { db, sessions, messages, relevance: relevance.clone() }, &view, &message,
        ).await.map_err(|e| anyhow::anyhow!(e.to_string()))?;
        if wakes.iter().any(|w| w.outcome == "failed") {
            anyhow::bail!("Room agent unavailable");
        }
        Ok(())
    }.await;
    sqlx::query("UPDATE application_room_wakes SET delivered_at=CASE WHEN $3 THEN now() ELSE NULL END,lease_until=NULL,next_attempt=now()+interval '10 seconds' WHERE message_id=$1 AND lease_id=$2")
        .bind(message).bind(lease).bind(result.is_ok()).execute(db.database().tx_pool()).await?;
    result?;
    Ok(true)
}
