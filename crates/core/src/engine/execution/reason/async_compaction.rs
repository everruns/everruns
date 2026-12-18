//! A new Messages epoch can reduce completed history before async dispatch.
use super::*;
use crate::compaction_checkpoint::{
    CompactionCheckpointPayload, PORTABLE_COMPACTION_FORMAT_VERSION as FORMAT,
    PORTABLE_COMPACTION_MODEL as MODEL, PORTABLE_COMPACTION_PROVIDER as PROVIDER,
};

impl ReasonAtom {
    pub(super) async fn compact_async_history(
        &self,
        call: ModelCall<'_>,
        assembled: &AssembledTurnContext,
    ) -> Result<Option<(i64, Vec<RuntimeMessage>)>> {
        let (Some(policy), Some(store), Some(driver)) = (
            assembled.compaction_policy.as_deref(),
            self.compaction_checkpoint_store.as_ref(),
            self.async_summary_driver.as_ref(),
        ) else {
            return Ok(None);
        };
        let model = &assembled.model;
        if policy.proactive_enabled()
            && context_plan::raw_history_allowed(
                driver.as_ref(),
                &self.capability_registry,
                &assembled.resolved_capability_configs,
            )
            && let (Some(working_budget), Some(source_sequence)) = (
                policy.working_context_tokens(),
                assembled.message_source_sequence,
            )
        {
            let window = driver
                .effective_context_window(&model.model)
                .unwrap_or(128_000);
            let budget = working_budget
                .min(
                    window.saturating_sub(assembled.turn_agent.max_tokens.unwrap_or(4096) as usize)
                        / 2,
                )
                .max(1024);
            let config =
                crate::engine::llm_conversions::llm_call_config_from_agent(&assembled.turn_agent);
            // This is the bound ordinary driver, before native_async_driver
            // adds selected tools. A summary has neither tools nor async jobs.
            context_plan::Planner {
                store,
                retriever: self.message_retriever.as_ref(),
                driver: driver.as_ref(),
                policy,
                emitter: self.event_emitter.as_ref(),
                event_context: &EventContext::from_execution_context(call.context),
                session_id: call.session_id,
                provider: model.provider_type.as_str(),
                provider_id: model.provider.as_str(),
                model: &model.model,
                source_config: &config,
                reason: crate::events::CompactionReason::ProactiveBudget,
                source_sequence,
                budget,
                fallback_summary_window: window,
            }
            .run_unmasked()
            .await?;
        }
        let Some(checkpoint) = store
            .get_latest_format(call.session_id, PROVIDER, MODEL, FORMAT)
            .await?
            .filter(crate::CompactionCheckpoint::is_portable)
        else {
            return Ok(None);
        };
        let CompactionCheckpointPayload::Portable { continuity } = &checkpoint.payload else {
            unreachable!("portable checkpoint validated above");
        };
        // Bootstrap filters and masking cannot choose the async protocol's
        // suffix: every canonical exchange after this exact cut is retained.
        let history = context_plan::load_suffix(
            self.message_retriever.as_ref(),
            crate::message_filter::MessageQuery::new(call.session_id)
                .after_sequence(checkpoint.source_sequence),
        )
        .await?;
        let mut messages = history.messages;
        messages.insert(0, context_plan::continuity_message(continuity));
        context_plan::restore_input(
            &mut messages,
            self.message_retriever.as_ref(),
            call.session_id,
            Some(call.context.input_message_id),
        )
        .await?;
        Ok(Some((checkpoint.source_sequence, messages)))
    }
}
