use super::*;

// models.dev's Ergo entry is supplemented by AWS's model card and pricing:
// https://docs.aws.amazon.com/bedrock/latest/userguide/model-card-amazon-ergo-1-0.html
// https://aws.amazon.com/products/ergo/pricing/
pub(super) fn amazon_profile_data(id: &str) -> Option<ModelProfile> {
    if id != "ergo-1.0" {
        return None;
    }
    let mut profile = ModelProfile::minimal("Amazon Ergo 1.0");
    profile.family = "ergo".into();
    profile.description =
        Some("Open-weight reasoning model for coding and agentic workflows.".into());
    profile.release_date = Some("2026-12-01".into());
    profile.last_updated = Some("2026-12-01".into());
    profile.knowledge = Some("2026-05-01".into());
    profile.reasoning = true;
    profile.temperature = false;
    profile.tool_call = true;
    profile.structured_output = true;
    profile.open_weights = true;
    profile.cost = Some(ModelCost {
        input: 1.0,
        output: 3.0,
        cache_read: Some(0.03),
        cache_write: Some(1.25),
        cost_tiers: vec![],
    });
    profile.limits = Some(ModelLimits {
        context: 1_048_568,
        input: None,
        output: 131_072,
        max_media: None,
    });
    profile.modalities = Some(ModelModalities {
        input: vec![Modality::Text],
        output: vec![Modality::Text],
    });
    profile.reasoning_effort = Some(ReasoningEffortConfig {
        values: vec![
            effort(ReasoningEffort::Low, "Low"),
            effort(ReasoningEffort::Medium, "Medium"),
            effort(ReasoningEffort::High, "High"),
            effort(ReasoningEffort::Xhigh, "Extra High"),
            effort(ReasoningEffort::Max, "Max"),
        ],
        default: ReasoningEffort::Medium,
    });
    Some(profile)
}

pub(super) fn ergo_us_cost() -> ModelCost {
    ModelCost {
        input: 1.1,
        output: 3.3,
        cache_read: Some(0.033),
        cache_write: Some(1.375),
        cost_tiers: vec![],
    }
}
