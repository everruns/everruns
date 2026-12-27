use super::*;

pub(super) fn anthropic_profile_data_inner(model_id: &str) -> Option<ModelProfile> {
    match model_id {
        // Claude Fable 5.2 (newest — top tier above Opus; successor to Fable 5.1)
        // Source: platform.claude.com models overview and "What's new in Claude
        // Fable 5.2" (2026-11-09). Cheaper than Fable 5.1: $8/$40, cache reads
        // $0.20 (the same 0.025x multiplier). 1M context (bare id is the 200K
        // profile by repo convention, `[1m]` is the twin), 128K output, Opus 4.7
        // tokenizer, API default effort `high`. Same request surface as Fable
        // 5.1: adaptive thinking only (`disabled` and `budget_tokens` return
        // 400), sampling parameters removed, forced `tool_choice` returns 400
        // (the driver only sends `auto`). Differences that touch the driver:
        // the preserved-thinking prefix check applies on every account, and
        // computer use is only `computer_toolset_20260801` (except Bedrock).
        "claude-fable-5-2" => Some(ModelProfile {
            name: "Claude Fable 5.2".into(),
            family: "claude-fable-5-2".into(),
            description: None,
            release_date: None,
            last_updated: None,
            attachment: true,
            reasoning: true,
            temperature: false,
            knowledge: None,
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 8.00,
                output: 40.00,
                cache_read: Some(0.20),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                // Bare id is the 200K profile; `claude-fable-5-2[1m]` is the 1M twin.
                context: 200_000,
                input: None,
                output: 128_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image, Modality::Pdf],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_adaptive_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        // Claude Mythos 5.2: the same model, specs and price as Fable 5.2, served
        // only to organizations in Anthropic's verification programs (Cyber,
        // Life Sciences). Its own family because the driver gates on the id.
        "claude-mythos-5-2" => {
            anthropic_profile_data_inner("claude-fable-5-2").map(|p| ModelProfile {
                name: "Claude Mythos 5.2".into(),
                family: "claude-mythos-5-2".into(),
                ..p
            })
        }

        // Claude Fable 5.1 (previous Fable release; still served, below Fable 5.2)
        // Source: Anthropic model card (claude-api skill `shared/models.md`) and
        // docs.claude.com — Fable 5.1 is not yet in models.dev. Same tier, limits
        // and per-token price as Fable 5 ($10/$50); cache reads drop to $0.25/MTok
        // (a quarter of Fable 5's $1.00). Same request surface as Fable 5:
        // adaptive thinking only (an explicit `thinking: {type: "disabled"}`
        // returns 400, so the param is omitted when no effort is set), sampling
        // parameters removed (`temperature: false`). Fable 5.1 additionally
        // rejects forced tool use (`tool_choice` `any`/`tool` return 400); the
        // Anthropic driver only ever sends `auto`, so no driver change is needed.
        // Release/knowledge dates are not published in the model card; the
        // Models API exposes them at runtime.
        "claude-fable-5-1" => Some(ModelProfile {
            name: "Claude Fable 5.1".into(),
            family: "claude-fable-5-1".into(),
            description: None,
            release_date: None,
            last_updated: None,
            attachment: true,
            reasoning: true,
            temperature: false,
            knowledge: None,
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 10.00,
                output: 50.00,
                cache_read: Some(0.25),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                // Bare id is the 200K profile; `claude-fable-5-1[1m]` is the 1M twin.
                context: 200_000,
                input: None,
                output: 128_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image, Modality::Pdf],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_adaptive_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        // Claude Fable 5 (previous Fable release; still served, below Fable 5.1)
        // Source: Anthropic model card (claude-api skill `shared/models.md`) and
        // docs.claude.com — Fable 5 is not yet in models.dev. Same API surface as
        // Opus 4.8: adaptive thinking only, sampling parameters removed (temperature
        // returns 400, hence `temperature: false`). One extra restriction vs Opus
        // 4.8: an explicit `thinking: {type: "disabled"}` also returns 400 — the
        // param must be omitted entirely (our driver already omits it when no
        // reasoning effort is set). Release/knowledge dates are not published in
        // the model card; the Models API exposes them at runtime.
        "claude-fable-5" => Some(ModelProfile {
            name: "Claude Fable 5".into(),
            family: "claude-fable-5".into(),
            description: None,
            release_date: None,
            last_updated: None,
            attachment: true,
            reasoning: true,
            temperature: false,
            knowledge: None,
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 10.00,
                output: 50.00,
                cache_read: Some(1.00),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                // Bare id is the 200K profile; `claude-fable-5[1m]` is the 1M twin.
                context: 200_000,
                input: None,
                output: 128_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image, Modality::Pdf],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_adaptive_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        // Claude Opus 5.6 (current Opus; successor to Opus 5.5 at the same price)
        // Source: platform.claude.com "What's new in Claude Opus 5.6" and pricing
        // (2026-12-21). Same limits, prices, effort levels and request rules as
        // Opus 5.5, so it shares that payload; `anthropic_capabilities` holds the
        // differences (no first-party fast mode). Needs 30-day data retention:
        // organizations on zero data retention get a 400 unless Anthropic
        // authorized them.
        "claude-opus-5-6" => {
            anthropic_profile_data_inner("claude-opus-5-5").map(|p| ModelProfile {
                name: "Claude Opus 5.6".into(),
                family: "claude-opus-5-6".into(),
                ..p
            })
        }

        // Claude Opus 5.5 (previous Opus; successor to Opus 5 at a lower price)
        // Source: Anthropic model card (claude-api skill). Same 200K/1M-twin context,
        // 128K output, and tokenizer as Opus 5 at $4/$20 (cache-read $0.20).
        // Thinking cannot be disabled (adaptive only; omitting `thinking` still
        // runs adaptive), sampling parameters are removed (`temperature: false`),
        // and forced `tool_choice` any/tool returns 400 — the driver only sends
        // `auto`. The API's default effort is `medium`, one below Opus 5's `high`;
        // the driver sends this profile's `high` when the caller picks no effort.
        "claude-opus-5-5" => Some(ModelProfile {
            name: "Claude Opus 5.5".into(),
            family: "claude-opus-5-5".into(),
            description: None,
            release_date: None,
            last_updated: None,
            attachment: true,
            reasoning: true,
            temperature: false,
            knowledge: None,
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 4.00,
                output: 20.00,
                cache_read: Some(0.20),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                // Bare id is the 200K profile; `claude-opus-5-5[1m]` is the 1M twin.
                context: 200_000,
                input: None,
                output: 128_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image, Modality::Pdf],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_adaptive_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        // Claude Opus 5 (previous Opus; below Opus 5.5, above Opus 4.8)
        // Source: Anthropic model card (claude-api skill `shared/models.md`) and
        // docs.claude.com — Opus 5 is not yet in models.dev. A drop-in upgrade at
        // Opus 4.8's pricing ($5/$25, cache-read $0.50) with the same 200K/1M-twin
        // context and 128K output. Adaptive thinking is on by default and sampling
        // parameters are removed (temperature returns 400, hence `temperature:
        // false`), matching the Opus 4.8/4.7 surface. Release/knowledge dates are
        // not published in the model card; the Models API exposes them at runtime.
        "claude-opus-5" => Some(ModelProfile {
            name: "Claude Opus 5".into(),
            family: "claude-opus-5".into(),
            description: None,
            release_date: None,
            last_updated: None,
            attachment: true,
            reasoning: true,
            temperature: false,
            knowledge: None,
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 5.00,
                output: 25.00,
                cache_read: Some(0.50),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                // Bare id is the 200K profile; `claude-opus-5[1m]` is the 1M twin.
                context: 200_000,
                input: None,
                output: 128_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image, Modality::Pdf],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_adaptive_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        // Claude 4.8 series
        // Source: Anthropic model card (claude-api skill `shared/models.md`) and
        // docs.claude.com — Opus 4.8 is not yet in models.dev. Same API surface as
        // Opus 4.7: adaptive thinking only, sampling parameters removed (temperature
        // returns 400, hence `temperature: false`). Release/knowledge dates are not
        // published in the model card; the Models API exposes them at runtime.
        "claude-opus-4-8" => Some(ModelProfile {
            name: "Claude Opus 4.8".into(),
            family: "claude-opus-4-8".into(),
            description: None,
            release_date: None,
            last_updated: None,
            attachment: true,
            reasoning: true,
            temperature: false,
            knowledge: None,
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 5.00,
                output: 25.00,
                cache_read: Some(0.50),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                // Bare id is the 200K profile; `claude-opus-4-8[1m]` is the 1M twin.
                context: 200_000,
                input: None,
                output: 128_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image, Modality::Pdf],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_adaptive_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        // Claude 4.7 series
        // Sampling parameters were removed starting with Opus 4.7: the API
        // rejects `temperature` with "`temperature` is deprecated for this
        // model" (verified live), hence `temperature: false`.
        "claude-opus-4-7" => Some(ModelProfile {
            name: "Claude Opus 4.7".into(),
            family: "claude-opus-4-7".into(),
            description: None,
            release_date: Some("2026-04-16".into()),
            last_updated: Some("2026-04-16".into()),
            attachment: true,
            reasoning: true,
            temperature: false,
            knowledge: Some("2026-01-01".into()),
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 5.00,
                output: 25.00,
                cache_read: Some(0.50),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                // Bare id is the 200K profile; `claude-opus-4-7[1m]` is the 1M twin.
                context: 200_000,
                input: None,
                output: 128_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image, Modality::Pdf],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_adaptive_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        // Claude 4.6 series
        "claude-opus-4-6" => Some(ModelProfile {
            name: "Claude Opus 4.6".into(),
            family: "claude-opus-4-6".into(),
            description: None,
            release_date: Some("2026-02-05".into()),
            last_updated: Some("2026-02-05".into()),
            attachment: true,
            reasoning: true,
            temperature: true,
            knowledge: Some("2025-05-01".into()),
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 5.00,
                output: 25.00,
                cache_read: Some(0.50),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                // Bare id is the 200K profile; `claude-opus-4-6[1m]` is the 1M twin.
                context: 200_000,
                input: None,
                output: 128_000,
                max_media: Some(600),
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_adaptive_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        // 1M-context twins of the base profiles above. Same pricing and
        // capabilities; only the context limit and display name differ.
        "claude-fable-5-2[1m]" => {
            anthropic_profile_data("claude-fable-5-2").map(anthropic_1m_variant)
        }
        "claude-mythos-5-2[1m]" => {
            anthropic_profile_data("claude-mythos-5-2").map(anthropic_1m_variant)
        }
        "claude-fable-5-1[1m]" => {
            anthropic_profile_data("claude-fable-5-1").map(anthropic_1m_variant)
        }
        "claude-fable-5[1m]" => anthropic_profile_data("claude-fable-5").map(anthropic_1m_variant),
        "claude-opus-5-6[1m]" => {
            anthropic_profile_data("claude-opus-5-6").map(anthropic_1m_variant)
        }
        "claude-opus-5-5[1m]" => {
            anthropic_profile_data("claude-opus-5-5").map(anthropic_1m_variant)
        }
        "claude-opus-5[1m]" => anthropic_profile_data("claude-opus-5").map(anthropic_1m_variant),
        "claude-opus-4-8[1m]" => {
            anthropic_profile_data("claude-opus-4-8").map(anthropic_1m_variant)
        }
        "claude-opus-4-7[1m]" => {
            anthropic_profile_data("claude-opus-4-7").map(anthropic_1m_variant)
        }
        "claude-opus-4-6[1m]" => {
            anthropic_profile_data("claude-opus-4-6").map(anthropic_1m_variant)
        }
        "claude-sonnet-5-6[1m]" => {
            anthropic_profile_data("claude-sonnet-5-6").map(anthropic_1m_variant)
        }
        "claude-sonnet-5-5[1m]" => {
            anthropic_profile_data("claude-sonnet-5-5").map(anthropic_1m_variant)
        }
        "claude-sonnet-5[1m]" => {
            anthropic_profile_data("claude-sonnet-5").map(anthropic_1m_variant)
        }
        "claude-haiku-5-5[1m]" => {
            anthropic_profile_data("claude-haiku-5-5").map(anthropic_1m_variant)
        }

        // Claude Sonnet 5.6 (current Sonnet; successor to Sonnet 5.5 at the same price)
        // Source: platform.claude.com "What's new in Claude Sonnet 5.6" and
        // pricing (2026-12-21). Same limits and prices as Sonnet 5.5. Thinking has
        // no off mode at all (`between_tools` returns 400 too) and the API default
        // effort drops to `medium`; the driver always sends an explicit effort.
        "claude-sonnet-5-6" => {
            anthropic_profile_data_inner("claude-sonnet-5-5").map(|p| ModelProfile {
                name: "Claude Sonnet 5.6".into(),
                family: "claude-sonnet-5-6".into(),
                ..p
            })
        }

        // Claude Sonnet 5.5 (previous Sonnet; successor to Sonnet 5 at the same price)
        // Source: Anthropic model card (claude-api skill). Same tokenizer, 200K/1M-twin
        // context, and 128K output as Sonnet 5 at $2/$10 (cache-read $0.10).
        // `thinking: disabled` returns 400 (the thinking-off mode is `between_tools`,
        // which the driver does not send), so the driver treats thinking as always
        // on. Non-default sampling parameters are rejected (`temperature: false`),
        // and forced `tool_choice` any/tool returns 400 — the driver only sends
        // `auto`. API default effort stays `high`, with levels recalibrated from
        // Sonnet 5.
        "claude-sonnet-5-5" => Some(ModelProfile {
            name: "Claude Sonnet 5.5".into(),
            family: "claude-sonnet-5-5".into(),
            description: None,
            release_date: None,
            last_updated: None,
            attachment: true,
            reasoning: true,
            temperature: false,
            knowledge: None,
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 2.00,
                output: 10.00,
                cache_read: Some(0.10),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                // Bare id is the 200K profile; `claude-sonnet-5-5[1m]` is the 1M twin.
                context: 200_000,
                input: None,
                output: 128_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image, Modality::Pdf],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_adaptive_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        // Claude Sonnet 5
        // Source: Anthropic model card and docs.claude.com — Sonnet 5 is not yet
        // in models.dev. Same API surface as Opus 4.8: adaptive thinking only
        // (budget-based thinking returns 400) and non-default sampling parameters
        // rejected, hence `temperature: false`. Pricing is the $3/$15 sticker; the
        // introductory $2/$10 through 2026-08-31 is deliberately not encoded so
        // the profile stays correct after it lapses. Release/knowledge dates are
        // not published in the model card; the Models API exposes them at runtime.
        "claude-sonnet-5" => Some(ModelProfile {
            name: "Claude Sonnet 5".into(),
            family: "claude-sonnet-5".into(),
            description: None,
            release_date: None,
            last_updated: None,
            attachment: true,
            reasoning: true,
            temperature: false,
            knowledge: None,
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 3.00,
                output: 15.00,
                cache_read: Some(0.30),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                // Bare id is the 200K profile; `claude-sonnet-5[1m]` is the 1M twin.
                context: 200_000,
                input: None,
                output: 128_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image, Modality::Pdf],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_adaptive_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        "claude-sonnet-4-6" => Some(ModelProfile {
            name: "Claude Sonnet 4.6".into(),
            family: "claude-sonnet-4-6".into(),
            description: None,
            release_date: Some("2026-02-17".into()),
            last_updated: Some("2026-02-17".into()),
            attachment: true,
            reasoning: true,
            temperature: true,
            knowledge: Some("2025-08-01".into()),
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 3.00,
                output: 15.00,
                cache_read: Some(0.30),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                context: 200_000,
                input: None,
                output: 64_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_adaptive_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        // Claude 4.5 series
        // Opus 4.5: deprecated 2026-11-23, retires on the Claude API 2027-01-22
        // (`claude-opus-4-5-20251101` and the dateless id); Anthropic names Opus 5.5
        // as the replacement. Source: platform.claude.com model-deprecations page.
        "claude-opus-4-5" => Some(ModelProfile {
            name: "Claude Opus 4.5".into(),
            family: "claude-opus-4-5".into(),
            description: None,
            release_date: Some("2025-11-24".into()),
            last_updated: Some("2025-11-24".into()),
            attachment: true,
            reasoning: true,
            temperature: true,
            knowledge: Some("2025-04-01".into()),
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 5.00,
                output: 25.00,
                cache_read: Some(0.50),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                context: 200_000,
                input: None,
                output: 64_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_extended_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: Some(ModelDeprecation {
                retires_on: Some("2027-01-22".into()),
                replacement: Some("claude-opus-5-5".into()),
            }),
        }),

        // Claude Haiku 5.5 (current Haiku; successor to Haiku 4.5)
        // Source: anthropic.com/claude-haiku-5-5, the Models API (`max_input_tokens`
        // 1M, `max_tokens` 128K, `thinking.enabled` unsupported), and the claude-api
        // skill. Two rate cards picked by prompt length: $0.10/$0.50 up to 100K
        // tokens, $0.50/$2.50 above (cache read 0.1x, 5-minute cache write 1.25x).
        // Adaptive thinking only and on by default; `budget_tokens` and non-default
        // sampling parameters return 400, hence `temperature: false`. API default
        // effort is `medium`, mirrored here so an unset effort costs what the API
        // would charge anyway.
        "claude-haiku-5-5" => Some(ModelProfile {
            name: "Claude Haiku 5.5".into(),
            family: "claude-haiku-5-5".into(),
            description: None,
            release_date: Some("2026-10-07".into()),
            last_updated: Some("2026-10-07".into()),
            attachment: true,
            reasoning: true,
            temperature: false,
            knowledge: None,
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 0.10,
                output: 0.50,
                cache_read: Some(0.01),
                cache_write: Some(0.125),
                cost_tiers: vec![CostTier {
                    above_tokens: 100_000,
                    input: 0.50,
                    output: 2.50,
                    cache_read: Some(0.05),
                    cache_write: Some(0.625),
                }],
            }),
            limits: Some(ModelLimits {
                // Bare id is the 200K profile; `claude-haiku-5-5[1m]` is the 1M twin.
                context: 200_000,
                input: None,
                output: 128_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image, Modality::Pdf],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(ReasoningEffortConfig {
                default: ReasoningEffort::Medium,
                ..reasoning_effort_anthropic_adaptive_thinking()
            }),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        "claude-haiku-4-5" => Some(ModelProfile {
            name: "Claude Haiku 4.5".into(),
            family: "claude-haiku-4-5".into(),
            description: None,
            release_date: Some("2025-10-15".into()),
            last_updated: Some("2025-10-15".into()),
            attachment: true,
            reasoning: true,
            temperature: true,
            knowledge: Some("2025-04-01".into()),
            tool_call: true,
            structured_output: true,
            open_weights: false,
            cost: Some(ModelCost {
                input: 1.00,
                output: 5.00,
                cache_read: Some(0.10),
                cache_write: None,
                cost_tiers: vec![],
            }),
            limits: Some(ModelLimits {
                context: 200_000,
                input: None,
                output: 16_000,
                max_media: None,
            }),
            modalities: Some(ModelModalities {
                input: vec![Modality::Text, Modality::Image],
                output: vec![Modality::Text],
            }),
            reasoning_effort: Some(reasoning_effort_anthropic_extended_thinking()),
            speed: None,
            verbosity: None,
            tool_search: false,
            supported_parameters: Vec::new(),
            supports_phases: false,
            supports_server_compaction: false,
            model_card_url: None,
            decisions: None,
            images: None,
            deprecation: None,
        }),

        _ => None,
    }
}
