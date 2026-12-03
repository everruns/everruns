use super::*;

struct PureProjection;
#[async_trait]
impl ChatDriver for PureProjection {
    fn history_summary_config(
        &self,
        endpoint: &crate::ProviderEndpoint,
        source: &LlmCallConfig,
        model: &str,
    ) -> Result<LlmCallConfig> {
        assert_eq!(endpoint.base_url(), Some("https://configured.example/v1"));
        let mut summary = source.for_history_summary(model);
        summary.max_tokens = Some(7);
        Ok(summary)
    }
    fn supports_history_summarization(&self) -> bool {
        false
    }
    fn tool_request_projection(
        &self,
        endpoint: &crate::ProviderEndpoint,
        _: &[Message],
        config: &LlmCallConfig,
    ) -> ToolRequestProjection {
        assert_eq!(endpoint.base_url(), Some("https://configured.example/v1"));
        assert!(
            config
                .extra_headers
                .iter()
                .any(|(key, value)| key == "x-plan" && value == "configured")
        );
        ToolRequestProjection::Current
    }
    async fn chat_completion_stream(
        &self,
        _: &crate::ProviderEndpoint,
        _: Vec<Message>,
        _: &LlmCallConfig,
    ) -> Result<LlmResponseStream> {
        panic!("request planning must not dispatch or summarize")
    }
}

#[test]
fn transparent_wrappers_keep_projection_configuration_and_summarization_refusal() {
    struct NoHostedLookup;
    #[async_trait]
    impl crate::hosted_mcp::HostedMcpResolver for NoHostedLookup {
        async fn resolve(&self, _: &str) -> Result<crate::hosted_mcp::ResolvedHostedMcp> {
            panic!("pure summary policy must not resolve hosted tool credentials")
        }
    }
    let options = crate::provider::ProviderRequestOptions {
        headers: vec![crate::provider::ProviderRequestHeader {
            name: "x-plan".into(),
            value: "configured".into(),
        }],
        ..Default::default()
    };
    let driver = RequestOptionsDriver::wrap(Box::new(PureProjection), &options);
    let driver: BoxedChatDriver = Box::new(CredentialGateDriver {
        inner: driver,
        message: "configure credentials".into(),
    });
    let driver =
        crate::hosted_mcp::HostedMcpDriver::new(Arc::from(driver), Arc::new(NoHostedLookup));
    let bound = crate::Provider::new("application-key", driver)
        .base_url("https://configured.example/v1")
        .into_boxed_driver();
    assert!(
        !bound.supports_history_summarization(),
        "wrappers cannot enable side-effecting summary calls"
    );
    let config = LlmCallConfig::new("application-model");
    assert_eq!(
        bound.tool_request_projection(&crate::ProviderEndpoint::default(), &[], &config),
        ToolRequestProjection::Current
    );
    assert!(
        config.extra_headers.is_empty(),
        "planning must not mutate caller config"
    );
    let summary = bound
        .history_summary_config(&crate::ProviderEndpoint::default(), &config, &config.model)
        .unwrap();
    assert_eq!(
        summary.max_tokens,
        Some(7),
        "all wrappers preserve the driver's policy seam"
    );
    assert!(
        summary.extra_headers.is_empty(),
        "connection headers are not copied into a call"
    );
}

#[test]
fn summary_policy_excludes_secrets_tools_and_conversation_state() {
    for enabled in [false, true] {
        let mut source = LlmCallConfig::new("original-model");
        source.prompt_cache = Some(PromptCacheConfig {
            enabled,
            strategy: PromptCacheStrategy::Explicit,
            retention: PromptCacheRetention::TwelveHours,
            gemini_cached_content: Some("cachedContents/private-transcript".into()),
        });
        source
            .extra_headers
            .push(("authorization".into(), "private-token".into()));
        source
            .metadata
            .insert("secret".into(), "private-metadata".into());
        source.driver_options.insert(
            "openrouter/routing".into(),
            serde_json::json!({"provider":{"zdr":true}}),
        );
        source.driver_options.insert(
            "gemini/interactions".into(),
            serde_json::json!({"store":false}),
        );
        source.previous_response_id = Some("private-response".into());
        source.tool_baseline = Some(Vec::new());
        source.system_prompt_baseline = Some("private-baseline".into());
        source.tools.push(ToolDefinition::function(
            "delete",
            "Delete",
            serde_json::json!({}),
        ));
        source.tool_search = Some(ToolSearchConfig {
            enabled: true,
            threshold: 1,
        });
        source.parallel_tool_calls = Some(true);
        source.capture_request = true;
        source.max_tokens = Some(9999);
        source.temperature = Some(0.8);
        source.cache_diagnostics = Some(CacheDiagnosticsConfig {
            enabled: true,
            previous_message_id: Some("private-message".into()),
        });
        for model in ["original-model", "different-model"] {
            let summary = source.for_history_summary(model);
            assert_eq!(summary.model, model);
            if model == source.model {
                assert_eq!(
                    summary.prompt_cache,
                    Some(PromptCacheConfig {
                        gemini_cached_content: None,
                        ..source.prompt_cache.clone().unwrap()
                    })
                );
            } else {
                assert!(summary.prompt_cache.is_none());
            }
            assert!(summary.extra_headers.is_empty());
            assert!(summary.metadata.is_empty());
            assert!(
                summary.driver_options.is_empty(),
                "a generic driver must not inherit another driver's policy"
            );
            assert!(summary.previous_response_id.is_none());
            assert!(summary.tool_baseline.is_none());
            assert!(summary.system_prompt_baseline.is_none());
            assert!(summary.tools.is_empty());
            assert!(summary.tool_search.is_none());
            assert!(summary.parallel_tool_calls.is_none());
            assert!(summary.cache_diagnostics.is_none());
            assert!(!summary.capture_request);
            assert!(summary.max_tokens.is_none());
            assert!(summary.temperature.is_none());
        }
    }
}

#[test]
fn a_custom_driver_that_does_not_opt_in_keeps_conservative_accounting() {
    struct DefaultProjection;
    #[async_trait]
    impl ChatDriver for DefaultProjection {
        async fn chat_completion_stream(
            &self,
            _: &crate::ProviderEndpoint,
            _: Vec<Message>,
            _: &LlmCallConfig,
        ) -> Result<LlmResponseStream> {
            unreachable!("planning only")
        }
    }
    let driver = DefaultProjection;
    assert_eq!(
        driver.tool_request_projection(
            &crate::ProviderEndpoint::default(),
            &[],
            &LlmCallConfig::new("custom")
        ),
        ToolRequestProjection::Conservative
    );
}
