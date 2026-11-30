//! Room content is projected through the same participant boundary on every
//! read, including replay, file versions, facts, and delivery acknowledgements.
use super::collaboration::{Actor, owned};
use super::*;
use crate::domains::{common::Command, rooms::*};
use everruns_contracts::typed_id::RoomId;
use serde::Serialize;
use uuid::Uuid;

fn public(mut v: Value) -> Value {
    fn scrub(v: &mut Value) {
        match v {
            Value::Object(m) => {
                for k in ["session_id", "source_session_id", "url", "instructions"] {
                    m.remove(k);
                }
                for v in m.values_mut() {
                    scrub(v);
                }
            }
            Value::Array(v) => {
                for v in v {
                    scrub(v);
                }
            }
            _ => {}
        }
    }
    scrub(&mut v);
    v
}
fn result<T: Serialize>(v: T) -> Result<Value, StatusCode> {
    Ok(public(serde_json::to_value(v).map_err(internal)?))
}

pub async fn execute(
    state: &AppState,
    app: ApplicationId,
    a: &Actor,
    op: &str,
    mut args: Value,
) -> Result<Value, StatusCode> {
    let db = &state.rooms.db;
    let ctx = state.consumer_ctx(a.account.org_id);
    if op == "get_updates" {
        let after = args
            .get("after")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let limit = args
            .get("limit")
            .and_then(Value::as_i64)
            .unwrap_or(50)
            .clamp(1, 200);
        let rows:Vec<(i64,Value)>=sqlx::query_as("SELECT e.seq,jsonb_build_object('seq',e.seq,'type',e.event_type,'room_id','room_'||replace(e.room_id::text,'-',''),'slug',r.slug,'message_id','rmsg_'||replace(e.message_id::text,'-',''),'member_id','rmem_'||replace(e.member_id::text,'-',''),'created_at',e.created_at) FROM room_events e JOIN application_rooms r ON r.room_id=e.room_id JOIN rooms room ON room.id=r.room_id WHERE r.application_id=$1 AND room.archived_at IS NULL AND e.seq>$2 AND (r.visibility='application' OR EXISTS(SELECT 1 FROM application_room_members b JOIN room_members m ON m.id=b.member_id WHERE b.application_id=$1 AND b.virtual_user_id=$3 AND b.room_id=r.room_id AND m.left_at IS NULL)) AND NOT EXISTS(SELECT 1 FROM application_room_members b JOIN room_members m ON m.id=b.member_id WHERE b.application_id=$1 AND b.virtual_user_id=$3 AND b.room_id=r.room_id AND m.left_at IS NOT NULL) ORDER BY e.seq LIMIT $4")
            .bind(app.uuid()).bind(after).bind(a.account.id.uuid()).bind(limit).fetch_all(db.database().tx_pool()).await.map_err(internal)?;
        return Ok(
            json!({"next_after":rows.last().map_or(after,|r|r.0),"data":rows.into_iter().map(|r|r.1).collect::<Vec<_>>()}),
        );
    }
    if op == "get_deliveries" {
        let limit = args
            .get("limit")
            .and_then(Value::as_i64)
            .unwrap_or(50)
            .clamp(1, 100);
        let rows:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',d.id,'slug',r.slug,'created_at',d.created_at,'message',jsonb_build_object('id','rmsg_'||replace(msg.id::text,'-',''),'text',CASE WHEN msg.deleted_at IS NULL THEN msg.text ELSE '' END,'reply_to','rmsg_'||replace(msg.thread_id::text,'-',''),'author',author.handle,'author_kind',author.kind)) FROM application_deliveries d JOIN application_rooms r ON r.room_id=d.room_id AND r.application_id=d.application_id JOIN rooms room ON room.id=r.room_id JOIN room_messages msg ON msg.id=d.message_id LEFT JOIN room_members author ON author.id=msg.author_member_id JOIN application_room_members b ON b.application_id=d.application_id AND b.room_id=d.room_id AND b.virtual_user_id=$3 JOIN room_members m ON m.id=b.member_id WHERE d.application_id=$1 AND d.participant_id=$2 AND d.acknowledged_at IS NULL AND m.left_at IS NULL AND room.archived_at IS NULL ORDER BY d.created_at,d.id LIMIT $4")
            .bind(app.uuid()).bind(a.participant.id).bind(a.account.id.uuid()).bind(limit).fetch_all(db.database().tx_pool()).await.map_err(internal)?;
        return Ok(json!({"data":rows}));
    }
    if op == "ack_delivery" {
        let id: Uuid = args
            .get("delivery_id")
            .and_then(Value::as_str)
            .ok_or(StatusCode::BAD_REQUEST)?
            .parse()
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let room:Option<Uuid>=sqlx::query_scalar("SELECT room_id FROM application_deliveries WHERE application_id=$1 AND participant_id=$2 AND id=$3")
            .bind(app.uuid()).bind(a.participant.id).bind(id).fetch_optional(db.database().tx_pool()).await.map_err(internal)?;
        let room = room.ok_or(StatusCode::NOT_FOUND)?;
        if !db
            .application_room_visible(app, RoomId::from_uuid(room), a.account.id)
            .await
            .map_err(internal)?
        {
            return Err(StatusCode::NOT_FOUND);
        }
        sqlx::query("UPDATE application_deliveries SET acknowledged_at=COALESCE(acknowledged_at,now()) WHERE application_id=$1 AND participant_id=$2 AND id=$3")
            .bind(app.uuid()).bind(a.participant.id).bind(id).execute(db.database().tx_pool()).await.map_err(internal)?;
        return Ok(json!({"acknowledged":true}));
    }
    let writes = ["room_write_file", "room_edit_file", "room_remember"];
    if op == "room_write_file"
        && !args
            .get("if_version")
            .and_then(Value::as_i64)
            .is_some_and(|v| v >= 0)
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    if writes.contains(&op) && !a.participant.can_post {
        return Err(StatusCode::FORBIDDEN);
    }
    let slug = args
        .get("slug")
        .and_then(Value::as_str)
        .ok_or(StatusCode::BAD_REQUEST)?
        .to_owned();
    let (room, member) = owned(state, app, a, &slug).await?;
    let obj = args.as_object_mut().ok_or(StatusCode::BAD_REQUEST)?;
    for key in ["room_id", "as_member", "session_id", "organization_id"] {
        if obj.contains_key(key) {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    obj.remove("slug");
    obj.insert(
        "room_id".into(),
        Value::String(RoomId::from_uuid(room.room_id).to_string()),
    );
    obj.insert("as_member".into(), Value::String(member.id.to_string()));
    macro_rules! command {
        ($ty:ty) => {{
            let command: $ty = serde_json::from_value(args).map_err(|_| StatusCode::BAD_REQUEST)?;
            result(command.run(&ctx).await.map_err(command_error)?)
        }};
    }
    match op {
        "room_read" => {
            if let Some(thread) = obj.remove("thread_id") {
                obj.insert("message_id".into(), thread);
                command!(ListRoomReplies)
            } else {
                command!(ListRoomMessages)
            }
        }
        "room_read_unread" => command!(ReadRoomUnread),
        "room_mark_read" => command!(MarkRoomRead),
        "room_list_files" => command!(ListRoomFiles),
        "room_read_file" => command!(ReadRoomFile),
        "room_write_file" => command!(WriteRoomFile),
        "room_edit_file" => command!(EditRoomFile),
        "room_file_history" => command!(ListRoomFileHistory),
        "room_recall" => command!(RecallRoom),
        "room_facts" => command!(ListRoomFacts),
        "room_remember" => command!(RememberRoomFact),
        _ => Err(StatusCode::BAD_REQUEST),
    }
}
