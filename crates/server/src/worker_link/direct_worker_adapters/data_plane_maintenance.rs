//! CP-owned maintenance uses the same portable host, with only bounded history
//! and metadata writes crossing the execution boundary. No foreground authority.
use super::*;
use crate::domains::data_plane::session_plane::SessionPlane;
impl DirectWorkerAdapters {
    pub(crate) fn with_data_plane_maintenance(mut self, before: Option<i64>) -> Self {
        self.data_plane_maintenance = true;
        self.maintenance_before_sequence = before;
        self
    }
    async fn maintenance_plane(&self, session: SessionId) -> Result<Option<SessionPlane>> {
        let org = self
            .db
            .session_org_id(session)
            .await
            .map_err(|error| store_error(error.to_string()))?
            .ok_or_else(|| store_error("maintenance session not found"))?;
        SessionPlane::of(&self.db, org, session)
            .await
            .map_err(|error| store_error(error.to_string()))
    }
    pub(super) async fn data_plane_history(
        &self,
        query: everruns_core::MessageQuery,
    ) -> Result<Option<everruns_core::MessageHistory>> {
        let Some(plane) = self.maintenance_plane(query.session_id).await? else {
            return Ok(None);
        };
        let to = self
            .maintenance_before_sequence
            .or(query.before_sequence.map(|seq| seq.saturating_sub(1)))
            .unwrap_or(i64::from(i32::MAX))
            .clamp(0, i64::from(i32::MAX)) as i32;
        let from = query
            .after_sequence
            .unwrap_or(0)
            .saturating_add(1)
            .clamp(1, i64::from(i32::MAX)) as i32;
        let limit = query.limit.unwrap_or(256).clamp(1, 256) as usize;
        let rows = plane
            .events(
                from,
                to,
                &[
                    everruns_core::INPUT_MESSAGE,
                    everruns_core::OUTPUT_MESSAGE_COMPLETED,
                    everruns_core::TOOL_COMPLETED,
                ],
                Some(limit),
            )
            .await
            .map_err(|error| store_error(error.to_string()))?;
        let mut history = everruns_core::MessageHistory::default();
        let mut bytes = 0usize;
        // Bound the serialized messages too; a single provider result may be MB.
        for row in rows.into_iter().rev() {
            let sequence = i64::from(row.sequence);
            let event=serde_json::from_value::<Event>(serde_json::json!({"id":row.id,"type":row.event_type,"ts":row.ts,"session_id":query.session_id,"context":row.context,"data":row.data,"sequence":row.sequence})).map_err(|_|store_error("invalid maintenance history event"))?;
            if let Some(message) = super::message_projection::event_to_message(event) {
                let size = crate::domains::data_plane::session_plane::json_len(&message);
                if bytes.saturating_add(size) > 128 * 1024 {
                    break;
                }
                bytes += size;
                history.source_sequence = Some(history.source_sequence.unwrap_or(0).max(sequence));
                history.sequences.insert(message.id, sequence);
                history.messages.push(message);
            }
        }
        history.messages.reverse();
        Ok(Some(history))
    }
    pub(super) async fn emit_data_plane_metadata(
        &self,
        request: &EventRequest,
    ) -> Result<Option<Event>> {
        let Some(plane) = self.maintenance_plane(request.session_id).await? else {
            return Ok(None);
        };
        if !request.is_background_metadata()
            || request.context.turn_id.is_some()
            || request.context.exec_id.is_some()
            || request.context.input_message_id.is_some()
        {
            return Err(store_error(
                "maintenance cannot append foreground or content-bearing events",
            ));
        }
        let event_id = everruns_contracts::typed_id::EventId::new();
        let value = plane
            .command(
                &everruns_contracts::session_commands::RECORD,
                &serde_json::json!({"event_id":event_id,"event":request}),
            )
            .await
            .map_err(|error| store_error(error.to_string()))?;
        let event: Event = serde_json::from_value(value)
            .map_err(|_| store_error("invalid maintenance metadata acknowledgement"))?;
        // This is a payload-free CP model call; CP listeners own its billing.
        // The DP tap routes only configured domain observers, not usage listeners.
        self.event_service
            .emit(request.clone())
            .await
            .map_err(EventService::worker_emit_error)?;
        Ok(Some(event))
    }
}
