use crate::services::EventService;
use crate::storage::StorageBackend;
use crate::storage::{UpsertSessionKeyValue, WaitingTurnResolutionClaim};
use anyhow::Result;
use everruns_contracts::error_causes::WithCauses as _;
use everruns_contracts::typed_id::SessionId;
use everruns_core::Event;
use everruns_core::host::TurnBackend;
use std::sync::Arc;

pub async fn execute_waiting_turn_resolution(
    db: &Arc<StorageBackend>,
    event_service: &EventService,
    runner: &Arc<dyn TurnBackend>,
    org_id: i64,
    session_id: SessionId,
    claim: &WaitingTurnResolutionClaim,
) -> Result<Vec<Event>> {
    let result: Result<Vec<Event>> = async {
        for value in &claim.plan.session_values {
            db.upsert_session_key_value(UpsertSessionKeyValue {
                session_id,
                key: value.key.clone(),
                value: value.value.clone(),
            })
            .await?;
        }

        let mut events = Vec::with_capacity(claim.plan.events.len());
        for (index, request) in claim.plan.events.iter().cloned().enumerate() {
            events.push(
                event_service
                    .emit_waiting_turn_resolution(request, claim.resolution_id, index as i32)
                    .await?,
            );
        }

        if claim
            .plan
            .response
            .get("resume")
            .and_then(serde_json::Value::as_bool)
            == Some(false)
        {
            anyhow::ensure!(
                db.park_waiting_turn_claim(
                    org_id,
                    session_id,
                    claim.resolution_id,
                    claim.claim_token
                )
                .await?,
                "waiting-turn resolution lease was lost before parking"
            );
            return Ok(events);
        }
        let request = crate::turns::recorded_tool_results(session_id, claim.resolution_id);
        crate::turns::start(&**runner, request).await?;
        anyhow::ensure!(
            db.complete_waiting_turn_claim(
                org_id,
                session_id,
                claim.resolution_id,
                claim.claim_token,
            )
            .await?,
            "waiting-turn resolution lease was lost before activation"
        );
        Ok(events)
    }
    .await;

    if result.is_err()
        && let Err(error) = db
            .abandon_waiting_turn_claim(org_id, session_id, claim.resolution_id, claim.claim_token)
            .await
    {
        tracing::warn!(
            session_id = %session_id,
            resolution_id = %claim.resolution_id,
            error = %error.with_causes(),
            "Failed to abandon waiting-turn resolution lease"
        );
    }
    result
}
