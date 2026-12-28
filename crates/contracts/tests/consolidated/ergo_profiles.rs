#![allow(clippy::unwrap_used)]

use everruns_contracts::model_profile_data::{
    ReasoningEffort, estimate_cost_usd, get_model_profile, get_model_profile_key, get_model_vendor,
    provider_model_id,
};

#[test]
fn ergo_identity_limits_and_required_reasoning_follow_the_serving_surface() {
    for (provider, id) in [
        ("bedrock", "global.amazon.ergo-1.0"),
        ("bedrock", "us.amazon.ergo-1.0"),
        ("openrouter", "amazon/ergo-1.0"),
        ("openai_completions", "amazon/ergo-1.0"),
    ] {
        assert_eq!(
            get_model_profile_key(provider, id).as_deref(),
            Some("amazon/ergo-1.0")
        );
        assert_eq!(get_model_vendor(provider, id).unwrap().slug(), "amazon");
        let profile = get_model_profile(provider, id).unwrap();
        assert!(profile.tool_call && profile.reasoning && profile.open_weights);
        assert!(!profile.attachment);
        assert!(!profile.temperature);
        let limits = profile.limits.unwrap();
        assert_eq!((limits.context, limits.output), (1_048_568, 131_072));
        let effort = profile.reasoning_effort.unwrap();
        assert_eq!(effort.default, ReasoningEffort::Medium);
        assert_eq!(
            effort.values.iter().map(|v| v.value).collect::<Vec<_>>(),
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High,
                ReasoningEffort::Xhigh,
                ReasoningEffort::Max
            ]
        );
        assert!(profile.structured_output);
    }
    assert_eq!(
        provider_model_id("bedrock", "amazon/ergo-1.0"),
        Some("global.amazon.ergo-1.0")
    );
    assert_eq!(
        provider_model_id("openrouter", "amazon/ergo-1.0"),
        Some("amazon/ergo-1.0")
    );
    assert!(get_model_profile("anthropic", "amazon/ergo-1.0").is_none());
}

#[test]
fn ergo_prices_distinguish_us_and_global_routing_and_cache_buckets() {
    for (id, input, output, read, write) in [
        ("global.amazon.ergo-1.0", 1.0, 3.0, 0.03, 1.25),
        ("us.amazon.ergo-1.0", 1.1, 3.3, 0.033, 1.375),
    ] {
        let cost = get_model_profile("bedrock", id).unwrap().cost.unwrap();
        assert_eq!(
            (cost.input, cost.output, cost.cache_read, cost.cache_write),
            (input, output, Some(read), Some(write))
        );
        let total = estimate_cost_usd("bedrock", id, 1000, 100, 2000, 3000).unwrap();
        assert!(
            (total - (input * 1000.0 + output * 100.0 + read * 2000.0 + write * 3000.0) / 1e6)
                .abs()
                < 1e-12
        );
    }
    // OpenRouter reports cache reads; it has no separately priced cache-write bucket.
    assert_eq!(
        get_model_profile("openrouter", "amazon/ergo-1.0")
            .unwrap()
            .cost
            .unwrap()
            .cache_write,
        None
    );
}
