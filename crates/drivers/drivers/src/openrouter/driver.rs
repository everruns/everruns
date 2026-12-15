// OpenRouter Chat Driver
//
// OpenRouter exposes an OpenAI-compatible Responses API, so this driver wraps
// the core `OpenResponsesProtocolChatDriver` and tags it with
// `DriverId::OpenRouter` for model-profile lookup. The richer `/models`
// discovery metadata OpenRouter advertises is parsed here into capability
// profiles (notably reasoning support, which gates the UI's effort selector).

use std::sync::Arc;

use async_trait::async_trait;
use chrono::TimeZone;

use everruns_contracts::OpenResponsesProtocolChatDriver;
use everruns_contracts::credential_schema::CredentialFormSchema;
use everruns_contracts::driver_helpers::fetch_models;
use everruns_contracts::driver_registry::{
    ChatDriver, DiscoveredModel, DriverDescriptor, DriverId, DriverRegistry, LlmCallConfig,
    LlmResponse, LlmResponseStream, Message,
};
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::openai_protocol::{models_url_for_api_url, url_host_eq};
use everruns_contracts::provider_limit::CreditStatus;
use everruns_contracts::{BearerAuth, Provider, ProviderEndpoint};

use crate::openrouter::request_ext::OpenRouterRequestExtension;
use crate::openrouter::types::OpenRouterModelsResponse;

/// Ready-to-use OpenRouter provider assembly.
pub fn provider(
    id: impl Into<everruns_contracts::ProviderKey>,
    api_key: impl Into<String>,
) -> Provider {
    let provider = Provider::new(id, OpenRouterChatDriver::new());
    #[cfg(not(target_arch = "wasm32"))]
    let provider = provider
        .with_decisions(crate::systemone::OpenRouterDecisionDriver::default())
        .with_extractions(crate::extractions::openrouter::OpenRouterExtractionDriver::default());
    provider
        .base_url("https://openrouter.ai/api/v1")
        .auth(BearerAuth::new(api_key))
}

// ============================================================================
// OpenRouter Chat Driver (OpenAI-compatible Responses API)
// ============================================================================

/// OpenRouter driver using its OpenAI-compatible Responses API.
#[derive(Clone)]
pub struct OpenRouterChatDriver {
    inner: OpenResponsesProtocolChatDriver,
}

impl OpenRouterChatDriver {
    /// Create the OpenRouter Responses wire driver.
    pub fn new() -> Self {
        Self {
            inner: OpenResponsesProtocolChatDriver::new()
                .with_request_extension(Arc::new(OpenRouterRequestExtension)),
        }
    }

    /// Execute HTTP through the application's host (for example a Worker fetch).
    pub fn with_transport(
        mut self,
        transport: Arc<dyn everruns_contracts::http_transport::HttpTransport>,
    ) -> Self {
        self.inner = self.inner.with_transport(transport);
        self
    }

    /// Configure retries for `429` and transient `5xx` responses.
    ///
    /// Retry time counts against any timeout the caller wraps around the call;
    /// pass [`everruns_contracts::LlmRetryConfig::no_retry`] to own retries in the host.
    ///
    /// ```
    /// use everruns_contracts::LlmRetryConfig;
    /// use everruns_drivers::openrouter::OpenRouterChatDriver;
    ///
    /// let driver = OpenRouterChatDriver::new().with_retry_config(LlmRetryConfig::no_retry());
    /// # let _ = driver;
    /// ```
    pub fn with_retry_config(mut self, config: everruns_contracts::LlmRetryConfig) -> Self {
        self.inner = self.inner.with_retry_config(config);
        self
    }
}

#[async_trait]
impl ChatDriver for OpenRouterChatDriver {
    fn history_summary_config(
        &self,
        _endpoint: &ProviderEndpoint,
        source: &LlmCallConfig,
        model: &str,
    ) -> Result<LlmCallConfig> {
        let mut summary = source.for_history_summary(model);
        if source.model == model {
            crate::openrouter::request_ext::inherit_summary_policy(source, &mut summary)?;
        }
        Ok(summary)
    }

    fn supports_response_format(&self, model: &str) -> bool {
        self.inner.supports_response_format(model)
            && everruns_contracts::model_profile_data::get_model_profile("openrouter", model)
                .is_some_and(|profile| profile.structured_output)
    }

    fn tool_request_projection(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        messages: &[Message],
        config: &LlmCallConfig,
    ) -> everruns_contracts::ToolRequestProjection {
        self.inner
            .tool_request_projection(endpoint, messages, config)
    }

    async fn chat_completion_stream(
        &self,
        endpoint: &ProviderEndpoint,
        messages: Vec<Message>,
        config: &LlmCallConfig,
    ) -> Result<LlmResponseStream> {
        self.inner
            .chat_completion_stream(endpoint, messages, config)
            .await
    }

    fn supports_parallel_tool_calls(&self, model: &str) -> bool {
        self.inner.supports_parallel_tool_calls(model)
    }

    fn supports_native_non_streaming(&self) -> bool {
        self.inner.supports_native_non_streaming()
    }

    async fn chat_completion_non_streaming(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        messages: Vec<Message>,
        config: &LlmCallConfig,
    ) -> Result<LlmResponse> {
        self.inner
            .chat_completion_non_streaming(endpoint, messages, config)
            .await
    }

    async fn list_models(
        &self,
        endpoint: &ProviderEndpoint,
    ) -> Result<Option<Vec<DiscoveredModel>>> {
        let Some(api_url) = endpoint.url("responses") else {
            return Ok(None);
        };
        // OpenRouter discovery is only safe against OpenRouter's own host.
        // Custom proxy URLs may resolve to private infrastructure at request time.
        if !is_openrouter_api_url(&api_url) {
            return Ok(None);
        }

        let models_url = models_url_for_api_url(&api_url);
        list_openrouter_models(&self.inner.http_client(), endpoint, &models_url).await
    }

    async fn credit_status(&self, endpoint: &ProviderEndpoint) -> Result<Option<CreditStatus>> {
        // The key endpoint, like discovery, only against OpenRouter's own host.
        match endpoint.url("auth/key") {
            Some(url) if is_openrouter_api_url(&url) => {
                fetch_credit_status(&self.inner.http_client(), endpoint, &url)
                    .await
                    .map(Some)
            }
            _ => Ok(None),
        }
    }
}

// ============================================================================
// Credit balance
// ============================================================================

/// Read the key's balance from `GET /auth/key`, which spends no tokens.
async fn fetch_credit_status(
    client: &everruns_contracts::http_transport::HttpClient,
    endpoint: &ProviderEndpoint,
    url: &str,
) -> Result<CreditStatus> {
    let resolved = endpoint.resolve("GET", url, &[]).await?;
    let mut request = client.get(&resolved.url);
    for (name, value) in resolved.headers {
        request = request.header(name, value);
    }
    let response = request
        .send()
        .await
        .map_err(|e| AgentLoopError::llm(format!("Failed to read the OpenRouter key: {e}")))?;
    let status = response.status();
    if status.as_u16() == 402 {
        return Ok(CreditStatus::Exhausted);
    }
    if !status.is_success() {
        return Err(AgentLoopError::llm(format!(
            "OpenRouter key endpoint returned HTTP {status}"
        )));
    }
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| AgentLoopError::llm(format!("Failed to parse the OpenRouter key: {e}")))?;
    key_credit_status(&body)
        .ok_or_else(|| AgentLoopError::llm("OpenRouter key response has no usable balance"))
}

/// `limit: null` is an unlimited key. Otherwise `limit_remaining` (or
/// `limit - usage`) above zero means it can pay again. The account's own
/// credits are not readable with an inference key, so a key without a limit
/// reads as available and the resumed call is the final check.
fn key_credit_status(body: &serde_json::Value) -> Option<CreditStatus> {
    let data = body.get("data").unwrap_or(body);
    let limit = data.get("limit")?;
    if limit.is_null() {
        return Some(CreditStatus::Available);
    }
    let remaining = match data
        .get("limit_remaining")
        .and_then(serde_json::Value::as_f64)
    {
        Some(remaining) => remaining,
        None => limit.as_f64()? - data.get("usage")?.as_f64()?,
    };
    Some(if remaining > 0.0 {
        CreditStatus::Available
    } else {
        CreditStatus::Exhausted
    })
}

impl std::fmt::Debug for OpenRouterChatDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenRouterChatDriver")
            .field("api", &"OpenRouter Responses")
            .finish()
    }
}

// ============================================================================
// Model discovery
// ============================================================================

/// Fetch and filter OpenRouter models, building capability profiles from the
/// `supported_parameters` metadata OpenRouter advertises.
async fn list_openrouter_models(
    client: &everruns_contracts::http_transport::HttpClient,
    endpoint: &ProviderEndpoint,
    models_url: &str,
) -> Result<Option<Vec<DiscoveredModel>>> {
    let resolved = endpoint.resolve("GET", models_url, &[]).await?;
    let mut request = client.get(&resolved.url);
    for (name, value) in resolved.headers {
        request = request.header(name, value);
    }
    fetch_models::<OpenRouterModelsResponse, _>(
        request,
        "Failed to fetch models",
        "Failed to parse models response",
        &[],
        |models_response| {
            models_response
                .data
                .into_iter()
                .filter(|m| m.is_chat_model())
                .map(|m| {
                    let profile = m.to_discovered_profile();
                    DiscoveredModel {
                        capabilities: vec!["chat".to_string()],
                        created_at: m
                            .created
                            .and_then(|ts| chrono::Utc.timestamp_opt(ts, 0).single()),
                        display_name: m.name.clone(),
                        owned_by: m.id.split('/').next().map(str::to_owned),
                        model_id: m.id,
                        discovered_profile: Some(profile),
                    }
                })
                .collect()
        },
    )
    .await
}

/// OpenRouter exposes an OpenAI-compatible `/models` endpoint with richer
/// metadata; recognize its host so discovery (and capability profiling) runs.
fn is_openrouter_api_url(api_url: &str) -> bool {
    url_host_eq(api_url, "openrouter.ai")
}

// ============================================================================
// Driver Registration
// ============================================================================

/// Register the OpenRouter driver with the driver registry.
///
/// This registers `DriverId::OpenRouter` (OpenRouter Responses API).
///
/// # Example
///
/// ```ignore
/// use everruns_contracts::DriverRegistry;
/// use everruns_drivers::openrouter::register_driver;
///
/// let mut registry = DriverRegistry::new();
/// register_driver(&mut registry);
/// ```
/// This driver's descriptor: identity, services, and the credential schema
/// that declares its own environment variables.
/// Curated model recommendations for this provider. Refresh when the vendor
/// rotates flagships; keep every role default inside `recommended_models`.
pub const OPENROUTER_RECOMMENDED:
    everruns_contracts::recommended_models::ProviderRecommendedModels =
    everruns_contracts::recommended_models::ProviderRecommendedModels {
        provider: "openrouter",
        recommended_models: &[
            "muse-spark-1.3-contributor",
            "gpt-6.2-sol",
            "gpt-6-luna",
            "gpt-6.2-astra",
            "gpt-6-luna-decisions",
        ],
        coding_model: "muse-spark-1.3-contributor",
        research_model: "gpt-6.2-astra",
        chat_model: "gpt-6-luna",
        small_model: "gpt-6-luna",
        decision_model: "gpt-6-luna-decisions",
    };

pub fn descriptor() -> DriverDescriptor {
    DriverDescriptor {
        services: vec![
            everruns_contracts::ServiceKind::Chat,
            #[cfg(not(target_arch = "wasm32"))]
            everruns_contracts::ServiceKind::Decisions,
            #[cfg(not(target_arch = "wasm32"))]
            everruns_contracts::ServiceKind::Extractions,
            // `/api/v1/images` (GPT Image, Muse Image, Gemini image models).
            #[cfg(not(target_arch = "wasm32"))]
            everruns_contracts::ServiceKind::Images,
        ],
        provider: Some(Arc::new(|config| {
            let account = provider(
                config.provider.clone(),
                config.api_key.clone().unwrap_or_default(),
            );
            let account = match &config.base_url {
                Some(url) => account.base_url(url),
                None => account,
            };
            account.with_driver_id(DriverId::OpenRouter)
        })),
        display_name: "OpenRouter".into(),
        credential_schema: CredentialFormSchema::api_key(
            "OPENROUTER_API_KEY",
            "Create an API key at [openrouter.ai/settings/keys](https://openrouter.ai/settings/keys), \
             or use \"Connect with OpenRouter\" to authorize one without leaving the app.",
        ),
        base_url_env: Some("OPENROUTER_BASE_URL".into()),
        // OpenRouter supports a one-click PKCE flow that hands back a
        // user-controlled API key, so an admin can connect without minting and
        // pasting a key manually. The key is stored like any other credential.
        oauth: Some(everruns_contracts::DriverOAuthConfig::openrouter()),
        recommended_models: Some(OPENROUTER_RECOMMENDED),
        ..DriverDescriptor::chat_only(DriverId::OpenRouter, |config| {
            Provider::new(config.provider.clone(), OpenRouterChatDriver::new())
                .base_url(
                    config
                        .base_url
                        .as_deref()
                        .unwrap_or("https://openrouter.ai/api/v1"),
                )
                .auth(BearerAuth::new(config.api_key.clone().unwrap_or_default()))
                .into_boxed_driver()
        })
    }
}

/// Register the driver with a [`DriverRegistry`].
pub fn register_driver(registry: &mut DriverRegistry) {
    registry.register_descriptor(descriptor());
}

/// Build a provider from this driver's declared environment variables.
///
/// Standalone/CLI/dev only: server paths resolve credentials from storage and
/// must never read the environment.
pub fn from_env(
    id: impl Into<everruns_contracts::ProviderKey>,
) -> std::result::Result<
    everruns_contracts::Provider,
    everruns_contracts::credential_provider::EnvCredentialError,
> {
    everruns_contracts::credential_provider::provider_from_env(&descriptor(), id)
}

impl Default for OpenRouterChatDriver {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::driver_registry::{DriverId, ProviderConfig, ServiceKind};
    use everruns_contracts::error::{BillingPressureReason, LlmErrorKind};

    #[test]
    fn structured_output_requires_a_model_with_a_verified_schema_capability() {
        let driver = OpenRouterChatDriver::new();
        assert!(driver.supports_response_format("amazon/ergo-1.0"));
        assert!(!driver.supports_response_format("unknown/opaque-model"));
    }

    fn base_config(model: &str) -> LlmCallConfig {
        LlmCallConfig::new(model)
    }

    #[tokio::test]
    async fn direct_and_registered_providers_send_complete_authenticated_requests() {
        use everruns_contracts::driver_registry::MessageRole;
        use serde_json::{Value, json};
        use wiremock::matchers::{header, method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let mut registry = DriverRegistry::new();
        register_driver(&mut registry);
        let descriptor = registry.descriptor(&DriverId::OpenRouter).unwrap();
        assert_eq!(
            descriptor.services,
            vec![
                ServiceKind::Chat,
                ServiceKind::Decisions,
                ServiceKind::Extractions,
                ServiceKind::Images,
            ]
        );
        assert_eq!(descriptor.credential_schema.fields[0].name, "api_key");
        assert_eq!(
            provider("default", "synthetic-key")
                .endpoint()
                .url("responses")
                .as_deref(),
            Some("https://openrouter.ai/api/v1/responses")
        );
        for suffix in ["/api/v1", "/api/v1/responses"] {
            for registered in [false, true] {
                let server = MockServer::builder().start().await;
                Mock::given(method("POST")).and(path("/api/v1/responses")).and(query_param("route","custom")).and(header("authorization","Bearer synthetic-key"))
                    .respond_with(ResponseTemplate::new(200).insert_header("content-type","text/event-stream").set_body_string("data: {\"type\":\"response.output_text.delta\",\"delta\":\"answer\"}\n\ndata: {\"type\":\"response.completed\",\"sequence_number\":2,\"response\":{\"id\":\"resp-router\",\"object\":\"response\",\"created_at\":0,\"model\":\"vendor/model\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":2,\"total_tokens\":12}}}\n\n"))
                    .expect(1).mount(&server).await;
                let url = format!("{}{suffix}?route=custom", server.uri());
                let mut config = base_config("vendor/model");
                config.parallel_tool_calls = Some(false);
                let messages = vec![Message::text(MessageRole::User, "hello")];
                let response = if registered {
                    registry
                        .create_chat_driver(
                            &ProviderConfig::new(DriverId::OpenRouter)
                                .with_api_key("synthetic-key")
                                .with_base_url(url),
                        )
                        .unwrap()
                        .chat_completion(&ProviderEndpoint::default(), messages, &config)
                        .await
                } else {
                    provider("direct", "synthetic-key")
                        .base_url(url)
                        .chat_completion(messages, &config)
                        .await
                }
                .unwrap();
                assert_eq!(response.text, "answer");
                assert_eq!(
                    response.metadata.response_id.as_deref(),
                    Some("resp-router")
                );
                assert_eq!(
                    (
                        response.metadata.prompt_tokens,
                        response.metadata.completion_tokens,
                        response.metadata.total_tokens
                    ),
                    (Some(10), Some(2), Some(12))
                );
                assert!(response.tool_calls.is_none());
                assert!(response.reasoning.is_empty());
                let requests = server.received_requests().await.unwrap();
                assert_eq!(requests.len(), 1);
                let mut body = requests[0].body_json::<Value>().unwrap();
                // Responses requests always carry the session cache routing key.
                let cache_key = body.as_object_mut().unwrap().remove("prompt_cache_key");
                assert_eq!(
                    cache_key.and_then(|key| key.as_str().map(str::len)),
                    Some(64)
                );
                assert_eq!(
                    body,
                    json!({"model":"vendor/model","input":[{"type":"message","role":"user","content":"hello"}],"stream":true,"parallel_tool_calls":false,"reasoning":{"exclude":true}})
                );
            }
        }
        let server = MockServer::builder().start().await;
        let driver = registry
            .create_chat_driver(
                &ProviderConfig::new(DriverId::OpenRouter).with_base_url(server.uri()),
            )
            .unwrap();
        let error = driver
            .chat_completion(
                &ProviderEndpoint::default(),
                vec![],
                &base_config("vendor/model"),
            )
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "LLM error: API key is required. Configure the API key in provider settings."
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn billing_pressure_402_reaches_consumers_with_reason_and_retry_after() {
        use everruns_contracts::driver_registry::MessageRole;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let cases = [
            (
                "in_flight_budget_exhausted",
                Some("120"),
                BillingPressureReason::InFlightBudgetExhausted,
                Some(120),
            ),
            (
                "insufficient_credits",
                None,
                BillingPressureReason::InsufficientCredits,
                None,
            ),
        ];
        for (wire_reason, retry_after, reason, retry_after_secs) in cases {
            let server = MockServer::builder().start().await;
            let mut headers = serde_json::Map::new();
            if let Some(retry_after) = retry_after {
                headers.insert("Retry-After".into(), serde_json::json!(retry_after));
            }
            Mock::given(method("POST"))
                .and(path("/v1/responses"))
                .respond_with(ResponseTemplate::new(402).set_body_json(serde_json::json!({
                    "error": {
                        "message": "This request would exceed your available credits.",
                        "code": 402,
                        "metadata": {
                            "reason": wire_reason,
                            "headers": headers,
                        }
                    }
                })))
                .expect(1)
                .mount(&server)
                .await;

            let result = provider("billing-test", "synthetic-key")
                .base_url(format!("{}/v1", server.uri()))
                .chat_completion_stream(
                    vec![Message::text(MessageRole::User, "hello")],
                    &base_config("vendor/model"),
                )
                .await;
            let error = match result {
                Err(error) => error,
                Ok(_) => panic!("a 402 response must not start a stream"),
            };

            assert_eq!(
                error.llm_error_kind(),
                Some(LlmErrorKind::BillingPressure {
                    reason,
                    retry_after_secs,
                })
            );
            assert!(!error.is_transient_llm_error());
            assert!(error.to_string().contains(wire_reason));
        }
    }

    #[tokio::test]
    async fn discovery_preserves_the_approved_origin_before_resolving_credentials() {
        use everruns_contracts::runtime_provider::{ProviderAuth, ProviderAuthRequest};
        struct Probe(&'static str);
        #[async_trait]
        impl ProviderAuth for Probe {
            async fn headers(
                &self,
                request: ProviderAuthRequest<'_>,
            ) -> Result<Vec<(String, String)>> {
                assert_eq!(request.method, "GET");
                assert_eq!(
                    request.url, self.0,
                    "discovery must keep credentials on the approved origin"
                );
                Err(everruns_contracts::error::AgentLoopError::config(
                    "probe stops before network",
                ))
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }
        for base in [
            None,
            Some("not a URL"),
            Some("https://custom.example/v1"),
            Some("https://openrouter.ai.evil.example/api/v1"),
            Some("https://openrouter.ai@evil.example/api/v1"),
            Some("https://evil.example/openrouter.ai"),
        ] {
            let service = Provider::new("gate", OpenRouterChatDriver::new())
                .auth(Probe("auth must not be accessed"));
            let service = if let Some(base) = base {
                service.base_url(base)
            } else {
                service
            };
            assert!(service.list_models().await.unwrap().is_none(), "{base:?}");
        }
        for (base, expected) in [
            (
                "https://openrouter.ai/api/v1",
                "https://openrouter.ai/api/v1/models",
            ),
            (
                "https://openrouter.ai/api/v1/responses",
                "https://openrouter.ai/api/v1/models",
            ),
            (
                "https://openrouter.ai/api/v1/responses?route=custom",
                "https://openrouter.ai/api/v1/models?route=custom",
            ),
            (
                "https://openrouter.ai/custom",
                "https://openrouter.ai/custom/models",
            ),
        ] {
            let service = Provider::new("probe", OpenRouterChatDriver::new())
                .base_url(base)
                .auth(Probe(expected));
            assert!(
                service
                    .list_models()
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("probe stops before network")
            );
        }
    }

    #[tokio::test]
    async fn catalog_fetch_preserves_query_auth_and_model_mapping() {
        use serde_json::{Value, json};
        use wiremock::matchers::{header, method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::builder().start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/models"))
            .and(query_param("route", "custom"))
            .and(header("authorization", "Bearer synthetic-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[
                {"id":"vendor/chat","name":"Chat","created":0,"supported_parameters":["reasoning"]},
                {"id":"minimal","created":9223372036854775807_i64},
                {"id":"vendor/image","architecture":{"output_modalities":["image"]}}
            ]})))
            .expect(1)
            .mount(&server)
            .await;
        let service = provider("catalog", "synthetic-key")
            .base_url(format!("{}/api/v1?route=custom", server.uri()));
        let url = models_url_for_api_url(&service.endpoint().url("responses").unwrap());
        let models = list_openrouter_models(
            &everruns_contracts::http_transport::HttpClient::new(Arc::new(reqwest::Client::new())),
            service.endpoint(),
            &url,
        )
        .await
        .unwrap()
        .unwrap();
        let actual:Vec<Value>=models.into_iter().map(|m| {
            let profile=m.discovered_profile.expect("catalog model has a derived profile");
            json!({"id":m.model_id,"name":m.display_name,"owner":m.owned_by,"created":m.created_at.map(|t|t.to_rfc3339()),"capabilities":m.capabilities,"profile_name":profile.name,"profile_family":profile.family,"reasoning":profile.reasoning})
        }).collect();
        assert_eq!(
            actual,
            vec![
                json!({"id":"vendor/chat","name":"Chat","owner":"vendor","created":"1970-01-01T00:00:00+00:00","capabilities":["chat"],"profile_name":"Chat","profile_family":"vendor/chat","reasoning":true}),
                json!({"id":"minimal","name":null,"owner":"minimal","created":null,"capabilities":["chat"],"profile_name":"minimal","profile_family":"minimal","reasoning":false})
            ]
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[test]
    fn a_key_balance_reads_as_available_only_with_room_left() {
        use serde_json::json;
        let status = |body| key_credit_status(&body);
        assert_eq!(
            status(json!({"data": {"limit": null, "usage": 12.5}})),
            Some(CreditStatus::Available)
        );
        assert_eq!(
            status(json!({"data": {"limit": 10.0, "usage": 10.0, "limit_remaining": 0.0}})),
            Some(CreditStatus::Exhausted)
        );
        assert_eq!(
            status(json!({"data": {"limit": 10.0, "usage": 4.0}})),
            Some(CreditStatus::Available)
        );
        assert_eq!(
            status(json!({"data": {"limit": 10.0, "usage": 11.0}})),
            Some(CreditStatus::Exhausted)
        );
        assert_eq!(status(json!({"data": {"label": "no limit field"}})), None);
    }

    #[tokio::test]
    async fn the_balance_is_read_from_the_key_endpoint_with_the_providers_key() {
        use serde_json::json;
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::builder().start().await;
        Mock::given(method("GET"))
            .and(path("/api/v1/auth/key"))
            .and(header("authorization", "Bearer synthetic-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"data": {"limit": 5.0, "usage": 5.0, "limit_remaining": 0.0}}),
            ))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/auth/key"))
            .respond_with(ResponseTemplate::new(402))
            .mount(&server)
            .await;
        let service =
            provider("credits", "synthetic-key").base_url(format!("{}/api/v1", server.uri()));
        let url = service.endpoint().url("auth/key").unwrap();
        let client =
            everruns_contracts::http_transport::HttpClient::new(Arc::new(reqwest::Client::new()));
        for _ in 0..2 {
            assert_eq!(
                fetch_credit_status(&client, service.endpoint(), &url)
                    .await
                    .unwrap(),
                CreditStatus::Exhausted
            );
        }
        // Not OpenRouter's host: no balance API, the request is the check.
        assert_eq!(
            OpenRouterChatDriver::new()
                .credit_status(service.endpoint())
                .await
                .unwrap(),
            None
        );
    }
}
