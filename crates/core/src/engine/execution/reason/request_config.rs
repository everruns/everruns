//! Main request metadata is stamped after the shared summary-policy source.
use super::{ExecutionContext, HarnessId, SessionId};
use everruns_contracts::driver_registry::{LlmCallConfig, LlmCallConfigBuilder};
use std::collections::BTreeMap;

pub(super) fn builder(
    config: LlmCallConfig,
    embedder_metadata: &BTreeMap<String, String>,
    session_id: SessionId,
    harness_id: HarnessId,
    org_id: i64,
    context: &ExecutionContext,
) -> LlmCallConfigBuilder {
    let mut llm_config_builder = LlmCallConfigBuilder::from_config(config);
    // Inject embedder metadata first; system keys added below take precedence
    for (k, v) in embedder_metadata {
        llm_config_builder = llm_config_builder.with_metadata(k, v.clone());
    }

    // Correlation ids, stamped after embedder metadata (RESERVED_COMPLETION_METADATA_KEYS)
    // TypedId::to_string() produces prefixed format (e.g., "session_abc123")
    llm_config_builder
        .with_metadata("session_id", session_id.to_string())
        .with_metadata("harness_id", harness_id.to_string())
        .with_metadata("turn_id", context.turn_id.to_string())
        .with_metadata("exec_id", context.exec_id.to_string())
        .with_metadata("purpose", "reason")
        .with_metadata("org_id", format!("org_{:032x}", org_id))
}
