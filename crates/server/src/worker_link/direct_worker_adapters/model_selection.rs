//! The exact selection used for both legacy reads and execution snapshots.
use super::*;

pub(super) struct TurnModel {
    pub legacy: Option<ModelSpec>,
    pub binding: Option<(
        everruns_contracts::typed_id::ModelId,
        everruns_contracts::ModelBinding,
    )>,
}

impl DirectWorkerAdapters {
    pub(super) async fn resolve_turn_model(
        &self,
        org_id: i64,
        session: &Session,
        agent: Option<&Agent>,
        harness: Option<&Harness>,
    ) -> Result<TurnModel> {
        let selection = crate::domains::organizations::research_model::turn_model_selection(
            &self.db,
            org_id,
            session.model_id,
            agent,
            harness.map(|h| h.name.as_str()),
            harness.and_then(|h| h.default_model_id),
        )
        .await
        .map_err(|error| store_error(format!("Failed to resolve model: {error}")))?
        .with_session_id(&self.db, org_id, session.id)
        .await
        .map_err(|error| store_error(error.to_string()))?;
        let binding = selection
            .binding_for_invocation(
                &self.db,
                org_id,
                session.id,
                self.input_message_id
                    .map(everruns_contracts::typed_id::MessageId::from_uuid),
            )
            .await?;
        let legacy = match binding
            .as_ref()
            .map(|(id, _)| *id)
            .or(selection.catalog_id())
        {
            Some(id) => self.get_model_spec(org_id, id.uuid()).await?,
            None => self.get_default_model_spec(org_id).await?,
        };
        Ok(TurnModel { legacy, binding })
    }
}
