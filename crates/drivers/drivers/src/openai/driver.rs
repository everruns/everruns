// OpenAI Chat Drivers
//
// This module provides two separate drivers for OpenAI:
//
// 1. OpenAIChatDriver - Uses Open Responses API (https://www.openresponses.org/)
//    Recommended for new projects. Better performance with reasoning models.
//
// 2. OpenAICompletionsChatDriver - Uses Chat Completions API
//    For backward compatibility with /v1/chat/completions endpoint.

use async_trait::async_trait;
use chrono::TimeZone;

use everruns_contracts::OpenAIProtocolChatDriver;
use everruns_contracts::OpenResponsesProtocolChatDriver;
use everruns_contracts::credential_schema::CredentialFormSchema;
use everruns_contracts::driver_registry::{
    ChatDriver, DiscoveredModel, DriverDescriptor, DriverId, DriverRegistry, LlmCallConfig,
    LlmResponse, LlmResponseStream, Message, ServiceKind,
};
use everruns_contracts::error::{AgentLoopError, Result};
use everruns_contracts::openai_protocol::{
    is_azure_openai_api_url, is_openai_api_url, models_api_status_error, models_url_for_api_url,
};
use everruns_contracts::{
    BearerAuth, CompactRequest, CompactResponse, Provider, ProviderEndpoint, StaticHeaderAuth,
};

#[cfg(not(target_arch = "wasm32"))]
use everruns_contracts::EmbeddingsDriverFactory;
use serde::Deserialize;

/// Chat API used by an OpenAI provider connection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OpenAIApi {
    /// Responses, the default for new OpenAI connections.
    #[default]
    Responses,
    /// Chat Completions compatibility API.
    ChatCompletions,
}

impl OpenAIApi {
    /// Stable name accepted by hosted provider configuration.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::ChatCompletions => "chat_completions",
        }
    }
}

/// Assemble all OpenAI services, selecting the chat protocol explicitly.
pub fn provider_with_api(
    id: impl Into<everruns_contracts::ProviderKey>,
    api_key: impl Into<String>,
    api: OpenAIApi,
) -> Provider {
    let id = id.into();
    let provider = match api {
        OpenAIApi::Responses => Provider::new(id, OpenAIChatDriver::new()),
        OpenAIApi::ChatCompletions => Provider::new(id, OpenAICompletionsChatDriver::new()),
    };
    #[cfg(not(target_arch = "wasm32"))]
    let provider = provider
        .with_embeddings(crate::openai::embeddings::OpenAIEmbeddingsDriver::new())
        .with_decisions(crate::openai::decisions::OpenAIDecisionDriver::new())
        .with_realtime(crate::openai::realtime::OpenAIRealtimeDriver::new());
    provider
        .base_url("https://api.openai.com/v1")
        .auth(BearerAuth::new(api_key))
}

/// Ready-to-use OpenAI Responses provider assembly.
pub fn provider(
    id: impl Into<everruns_contracts::ProviderKey>,
    api_key: impl Into<String>,
) -> Provider {
    provider_with_api(id, api_key, OpenAIApi::default())
}

/// Ready-to-use Azure OpenAI Responses provider assembly.
pub fn azure_provider(
    id: impl Into<everruns_contracts::ProviderKey>,
    base_url: impl Into<String>,
    api_key: impl Into<String>,
) -> Provider {
    Provider::new(id, OpenAIChatDriver::new())
        .base_url(base_url)
        .auth(StaticHeaderAuth::new("api-key", api_key))
}

/// Ready-to-use OpenAI Chat Completions provider assembly.
pub fn completions_provider(
    id: impl Into<everruns_contracts::ProviderKey>,
    api_key: impl Into<String>,
) -> Provider {
    Provider::new(id, OpenAICompletionsChatDriver::new())
        .base_url("https://api.openai.com/v1")
        .auth(BearerAuth::new(api_key))
}

// ============================================================================
// OpenAI Chat Driver (Open Responses API)
// ============================================================================

/// OpenAI Chat Driver using Open Responses API
///
/// Production driver for OpenAI using the Open Responses specification
/// (<https://www.openresponses.org/>). This is the recommended driver for
/// new projects, offering:
/// - Better performance with reasoning models (o1, o3, GPT-5)
/// - Provider-agnostic streaming events
/// - Native agentic loop support
/// - 40-80% better cache utilization
///
/// For backward compatibility with the Chat Completions API, use
/// `OpenAICompletionsChatDriver` instead.
///
/// # Example
///
/// ```ignore
/// use everruns_drivers::openai::OpenAIChatDriver;
///
/// let driver = OpenAIChatDriver::new();
/// // Bind it to a runtime Provider for endpoint and authentication.
/// ```
#[derive(Clone)]
pub struct OpenAIChatDriver {
    pub(crate) inner: OpenResponsesProtocolChatDriver,
}

impl OpenAIChatDriver {
    /// Opt in only when the host consumes native call events with a durable coordinator.
    pub fn with_native_async_tools(
        mut self,
        options: crate::openai::async_tools::NativeAsyncTools,
    ) -> Self {
        self.inner = self
            .inner
            .with_request_extension(std::sync::Arc::new(options));
        self
    }

    /// Create an Open Responses wire-protocol driver.
    pub fn new() -> Self {
        Self {
            inner: OpenResponsesProtocolChatDriver::new()
                .with_stateful_responses(true)
                .with_native_features(true, true)
                .with_hosted_tools(true)
                .with_prompt_cache_options(true)
                .with_background_mode(true)
                .with_websocket_support(true)
                .with_inline_tool_changes(true),
        }
    }

    /// Stream every call over OpenAI's Responses WebSocket mode, keeping one
    /// connection open across the turns of a tool loop. Off by default; a
    /// single call can also opt in or out with the
    /// [`OPENAI_WEBSOCKET_OPTION`](everruns_contracts::OPENAI_WEBSOCKET_OPTION)
    /// driver option. Only `api.openai.com` is reached this way, and a socket
    /// that cannot connect or drops before the first event falls back to SSE.
    pub fn with_websocket_transport(mut self, enabled: bool) -> Self {
        self.inner = self.inner.with_websocket_default(enabled);
        self
    }

    /// Use an application-supplied HTTP transport, including host fetch on WASM.
    pub fn with_transport(
        mut self,
        transport: std::sync::Arc<dyn everruns_contracts::http_transport::HttpTransport>,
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
    /// use everruns_drivers::openai::OpenAIChatDriver;
    ///
    /// let driver = OpenAIChatDriver::new().with_retry_config(LlmRetryConfig::no_retry());
    /// # let _ = driver;
    /// ```
    pub fn with_retry_config(mut self, config: everruns_contracts::LlmRetryConfig) -> Self {
        self.inner = self.inner.with_retry_config(config);
        self
    }

    /// Compact a conversation to reduce context size
    ///
    /// This method calls the /v1/responses/compact endpoint to compress the conversation
    /// history. User messages are kept verbatim, while assistant messages, tool calls,
    /// and tool results are replaced by an encrypted compaction item.
    ///
    /// # Arguments
    ///
    /// * `request` - The compact request containing the model and input items
    ///
    /// # Returns
    ///
    /// Returns a `CompactResponse` containing the compacted output items.
    /// The output can be used directly as input for the next /v1/responses call.
    pub async fn compact_conversation(
        &self,
        endpoint: &ProviderEndpoint,
        request: CompactRequest,
    ) -> Result<CompactResponse> {
        self.inner.compact(endpoint, request).await
    }

    /// Check if this driver supports the compact endpoint
    ///
    /// Returns true for OpenAI's Responses API. Custom endpoints may or may not
    /// support compaction.
    pub fn can_compact(&self) -> bool {
        self.inner.supports_compact()
    }
}

#[async_trait]
impl ChatDriver for OpenAIChatDriver {
    fn tool_request_projection(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        messages: &[Message],
        config: &LlmCallConfig,
    ) -> everruns_contracts::ToolRequestProjection {
        self.inner
            .tool_request_projection(endpoint, messages, config)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn batch_driver(&self) -> Option<&dyn everruns_contracts::batch::BatchDriver> {
        Some(self)
    }

    fn native_async_driver(
        &self,
        model: &str,
        tools: std::collections::BTreeMap<String, Option<serde_json::Value>>,
        continuation: Option<everruns_contracts::native_async::Delivery>,
    ) -> Option<std::sync::Arc<dyn ChatDriver>> {
        if model != "gpt-6-astra" && !model.starts_with("gpt-6-astra-") {
            return None;
        }
        Some(std::sync::Arc::new(self.clone().with_native_async_tools(
            crate::openai::async_tools::NativeAsyncTools {
                tools,
                continuation,
            },
        )))
    }
    async fn chat_completion_stream(
        &self,
        endpoint: &ProviderEndpoint,
        messages: Vec<Message>,
        config: &LlmCallConfig,
    ) -> Result<LlmResponseStream> {
        // Background mode needs OpenAI's resume and cancel endpoints; a custom
        // gateway on this driver may reject or ignore them.
        let url = endpoint.url("responses");
        let openai = url.as_deref().is_some_and(is_openai_api_url);
        let azure = url.as_deref().is_some_and(is_azure_openai_api_url);
        if !openai && !azure {
            let foreground = self
                .inner
                .clone()
                .with_background_mode(false)
                .with_websocket_support(false);
            return foreground
                .chat_completion_stream(endpoint, messages, config)
                .await;
        }
        // Responses WebSocket mode is documented for api.openai.com only.
        if !openai {
            let sse = self.inner.clone().with_websocket_support(false);
            return sse.chat_completion_stream(endpoint, messages, config).await;
        }
        self.inner
            .chat_completion_stream(endpoint, messages, config)
            .await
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
        let mut config = config.clone();
        config.prefer_non_streaming = true;
        // Keep the endpoint-specific feature gates in `chat_completion_stream`
        // when a completion selects whole-response transport.
        self.chat_completion(endpoint, messages, &config).await
    }

    async fn list_models(
        &self,
        endpoint: &ProviderEndpoint,
    ) -> Result<Option<Vec<DiscoveredModel>>> {
        let Some(api_url) = endpoint.url("responses") else {
            return Ok(None);
        };
        // Skip discovery for non-standard custom URLs (proxies, self-hosted).
        //
        // This gate is a credential boundary, not just a capability check: the
        // base URL is org-configured and `models_url_for_api_url` derives a
        // request URL from it, so anything that reaches the network here
        // resolves this provider's key against a host that merely *looks* like
        // the vendor (`api.openai.com.evil.example`,
        // `resource.openai.azure.com@evil.example`). A generic
        // OpenAI-compatible fallback must not be attached here for that reason
        // — a caller that wants one for a host it trusts calls
        // `model_discovery::list_openai_compatible_models_best_effort`
        // itself. Covered by
        // `public_discovery_gates_both_protocols_before_accessing_credentials`.
        if !supports_model_listing(&api_url) {
            return Ok(None);
        }

        let models_url = models_url_for_api_url(&api_url);
        list_openai_models(&self.inner.http_client(), endpoint, &models_url).await
    }

    fn supports_compact(&self) -> bool {
        self.inner.supports_compact()
    }

    fn supports_stateful_responses(&self) -> bool {
        // The engine uses this to preserve tool results whose calls live in prior state.
        self.inner.supports_stateful_responses()
    }

    fn supports_parallel_tool_calls(&self, model: &str) -> bool {
        self.inner.supports_parallel_tool_calls(model)
    }

    fn supports_response_format(&self, model: &str) -> bool {
        self.inner.supports_response_format(model)
    }

    async fn compact(
        &self,
        endpoint: &ProviderEndpoint,
        request: CompactRequest,
    ) -> Result<Option<CompactResponse>> {
        Ok(Some(self.inner.compact(endpoint, request).await?))
    }
}

impl std::fmt::Debug for OpenAIChatDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAIChatDriver")
            .field("api", &"Open Responses")
            .finish()
    }
}

// ============================================================================
// OpenAI Completions Chat Driver (Chat Completions API)
// ============================================================================

/// OpenAI Chat Driver using Chat Completions API
///
/// Driver for OpenAI using the traditional Chat Completions API
/// (/v1/chat/completions). Use this for backward compatibility with
/// existing integrations or when Open Responses API is not suitable.
///
/// For new projects, prefer `OpenAIChatDriver` which uses the Open Responses
/// specification (<https://www.openresponses.org/>).
///
/// # Example
///
/// ```ignore
/// use everruns_drivers::openai::OpenAICompletionsChatDriver;
///
/// let driver = OpenAICompletionsChatDriver::new();
/// // Bind it to a runtime Provider for endpoint and authentication.
/// ```
#[derive(Clone)]
pub struct OpenAICompletionsChatDriver {
    pub(crate) inner: OpenAIProtocolChatDriver,
}

impl OpenAICompletionsChatDriver {
    /// Create a Chat Completions wire-protocol driver.
    pub fn new() -> Self {
        Self {
            inner: OpenAIProtocolChatDriver::new(),
        }
    }

    /// Use an application-supplied HTTP transport, including host fetch on WASM.
    pub fn with_transport(
        mut self,
        transport: std::sync::Arc<dyn everruns_contracts::http_transport::HttpTransport>,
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
    /// use everruns_drivers::openai::OpenAICompletionsChatDriver;
    ///
    /// let driver = OpenAICompletionsChatDriver::new().with_retry_config(LlmRetryConfig::no_retry());
    /// # let _ = driver;
    /// ```
    pub fn with_retry_config(mut self, config: everruns_contracts::LlmRetryConfig) -> Self {
        self.inner = self.inner.with_retry_config(config);
        self
    }
}

#[async_trait]
impl ChatDriver for OpenAICompletionsChatDriver {
    fn tool_request_projection(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        messages: &[Message],
        config: &LlmCallConfig,
    ) -> everruns_contracts::ToolRequestProjection {
        self.inner
            .tool_request_projection(endpoint, messages, config)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn batch_driver(&self) -> Option<&dyn everruns_contracts::batch::BatchDriver> {
        Some(self)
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
        let Some(api_url) = endpoint.url("chat/completions") else {
            return Ok(None);
        };
        // Skip discovery for non-standard custom URLs (proxies, self-hosted).
        //
        // This gate is a credential boundary, not just a capability check: the
        // base URL is org-configured and `models_url_for_api_url` derives a
        // request URL from it, so anything that reaches the network here
        // resolves this provider's key against a host that merely *looks* like
        // the vendor (`api.openai.com.evil.example`,
        // `resource.openai.azure.com@evil.example`). A generic
        // OpenAI-compatible fallback must not be attached here for that reason
        // — a caller that wants one for a host it trusts calls
        // `model_discovery::list_openai_compatible_models_best_effort`
        // itself. Covered by
        // `public_discovery_gates_both_protocols_before_accessing_credentials`.
        if !supports_model_listing(&api_url) {
            return Ok(None);
        }

        let models_url = models_url_for_api_url(&api_url);
        list_openai_models(&self.inner.http_client(), endpoint, &models_url).await
    }

    fn supports_parallel_tool_calls(&self, model: &str) -> bool {
        self.inner.supports_parallel_tool_calls(model)
    }

    fn supports_response_format(&self, model: &str) -> bool {
        self.inner.supports_response_format(model)
    }
}

impl std::fmt::Debug for OpenAICompletionsChatDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAICompletionsChatDriver")
            .field("api", &"Chat Completions")
            .finish()
    }
}

// ============================================================================
// Shared Utilities
// ============================================================================

/// Fetch and filter OpenAI models (shared between both OpenAI drivers)
async fn list_openai_models(
    client: &everruns_contracts::http_transport::HttpClient,
    endpoint: &ProviderEndpoint,
    models_url: &str,
) -> Result<Option<Vec<DiscoveredModel>>> {
    let resolved = endpoint.resolve("GET", models_url, &[]).await?;
    let mut request = client.get(&resolved.url);
    for (name, value) in resolved.headers {
        request = request.header(name, value);
    }
    let response = request
        .send()
        .await
        .map_err(|e| AgentLoopError::llm(format!("Failed to fetch models: {}", e)))?;

    if !response.status().is_success() {
        let status = response.status();
        let _ = response.bytes().await; // drain body to allow connection reuse
        return Err(models_api_status_error(status));
    }

    let models_response: OpenAiModelsResponse = response
        .json()
        .await
        .map_err(|e| AgentLoopError::llm(format!("Failed to parse models response: {}", e)))?;

    // Keep models supported by one of this driver's concrete services. The
    // provider supports both chat and embeddings, so filtering to chat here
    // made legitimate embedding models impossible to discover.
    let discovered: Vec<DiscoveredModel> = models_response
        .data
        .into_iter()
        .filter(|m| m.is_chat_model() || m.is_embedding_model())
        .map(|m| DiscoveredModel {
            capabilities: if m.is_embedding_model() {
                vec!["embeddings".to_string()]
            } else {
                vec!["chat".to_string()]
            },
            model_id: m.id,
            display_name: None, // OpenAI doesn't provide display names
            created_at: chrono::Utc.timestamp_opt(m.created, 0).single(),
            owned_by: Some(m.owned_by),
            discovered_profile: None,
        })
        .collect();

    Ok(Some(discovered))
}

/// Whether model discovery should run against `api_url`. Only OpenAI's hosted
/// API and Azure OpenAI expose a `/models` endpoint we can rely on; custom
/// proxy URLs are skipped to avoid requests against unknown infrastructure.
fn supports_model_listing(api_url: &str) -> bool {
    is_openai_api_url(api_url) || is_azure_openai_api_url(api_url)
}

#[derive(Debug, Clone, Deserialize)]
struct OpenAiModelsResponse {
    data: Vec<OpenAiModelInfo>,
}

#[derive(Debug, Clone, Deserialize)]
struct OpenAiModelInfo {
    id: String,
    created: i64,
    owned_by: String,
}

impl OpenAiModelInfo {
    fn is_embedding_model(&self) -> bool {
        self.id.starts_with("text-embedding-")
    }

    fn is_chat_model(&self) -> bool {
        let id = self.id.as_str();

        if id.starts_with("text-embedding")
            || id.starts_with("dall-e")
            || id.starts_with("tts-")
            || id.starts_with("whisper")
            || id.starts_with("davinci")
            || id.starts_with("babbage")
            || id.starts_with("omni-moderation")
            || id.starts_with("sora-")
            || id.starts_with("gpt-image")
            || id.starts_with("codex-")
            || id.contains("-transcribe")
            || id.contains("-realtime")
            || id.contains("-audio")
            || id.contains("-tts")
        {
            return false;
        }

        id.starts_with("gpt-")
            || id.starts_with("o1")
            || id.starts_with("o3")
            || id.starts_with("o4")
            || id.starts_with("chatgpt-")
    }
}

// ============================================================================
// Driver Registration
// ============================================================================

/// Register all OpenAI drivers with the driver registry
///
/// This registers:
/// - `DriverId::OpenAI` - Open Responses API (recommended)
/// - `DriverId::AzureOpenAI` - Azure OpenAI Responses API
/// - `DriverId::OpenAICompletions` - Chat Completions API (backward compatibility)
///
/// OpenRouter is registered separately by the sibling `openrouter` module.
///
/// # Example
///
/// ```ignore
/// use everruns_contracts::DriverRegistry;
/// use everruns_drivers::openai::register_driver;
///
/// let mut registry = DriverRegistry::new();
/// register_driver(&mut registry);
/// ```
pub fn register_driver(registry: &mut DriverRegistry) {
    registry.register_descriptor(descriptor());

    registry.register_descriptor(azure_descriptor());

    registry.register_descriptor(completions_descriptor());
}

/// The OpenAI Responses driver's descriptor: identity, services, and the
/// credential schema that declares its own environment variables.
///
/// OpenAI providers also power realtime voice sessions, text embeddings,
/// and calibrated decisions, so the descriptor declares those services
/// alongside Chat.
/// Curated model recommendations for this provider. Refresh when the vendor
/// rotates flagships; keep every role default inside `recommended_models`.
pub const OPENAI_RECOMMENDED: everruns_contracts::recommended_models::ProviderRecommendedModels =
    everruns_contracts::recommended_models::ProviderRecommendedModels {
        provider: "openai",
        recommended_models: &[
            "gpt-6.2-sol",
            "gpt-6.1-terra",
            "gpt-6-luna",
            "gpt-6.3-astra",
            "gpt-6-luna-decisions",
        ],
        coding_model: "gpt-6.2-sol",
        research_model: "gpt-6.3-astra",
        chat_model: "gpt-6-luna",
        small_model: "gpt-6-luna",
        decision_model: "gpt-6-luna-decisions",
    };

/// Curated model recommendations for this provider (Azure mirrors OpenAI's GPT family).
pub const AZURE_OPENAI_RECOMMENDED:
    everruns_contracts::recommended_models::ProviderRecommendedModels =
    everruns_contracts::recommended_models::ProviderRecommendedModels {
        provider: "azure_openai",
        recommended_models: &[
            "gpt-6.1-sol",
            "gpt-6.1-terra",
            "gpt-6-luna",
            "gpt-6-astra",
            "gpt-6-luna-decisions",
        ],
        coding_model: "gpt-6.1-sol",
        research_model: "gpt-6-astra",
        chat_model: "gpt-6-luna",
        small_model: "gpt-6-luna",
        decision_model: "gpt-6-luna-decisions",
    };

/// Curated model recommendations for this provider (legacy completions endpoint,
/// GPT-6.2 tool calling requires Responses, so retain compatible GPT-6.1/6 models here).
pub const OPENAI_COMPLETIONS_RECOMMENDED:
    everruns_contracts::recommended_models::ProviderRecommendedModels =
    everruns_contracts::recommended_models::ProviderRecommendedModels {
        provider: "openai_completions",
        recommended_models: &[
            "gpt-6.1-sol",
            "gpt-6.1-terra",
            "gpt-6-luna",
            "gpt-6-astra",
            "gpt-6-luna-decisions",
        ],
        coding_model: "gpt-6.1-sol",
        research_model: "gpt-6-astra",
        chat_model: "gpt-6-luna",
        small_model: "gpt-6-luna",
        decision_model: "gpt-6-luna-decisions",
    };

pub fn descriptor() -> DriverDescriptor {
    #[cfg(not(target_arch = "wasm32"))]
    let openai_embeddings_factory: EmbeddingsDriverFactory = std::sync::Arc::new(|config| {
        Provider::new(config.provider.clone(), OpenAIChatDriver::new())
            .base_url(
                config
                    .base_url
                    .as_deref()
                    .unwrap_or("https://api.openai.com/v1"),
            )
            .auth(BearerAuth::new(config.api_key.clone().unwrap_or_default()))
            .bind_embeddings(Box::new(
                crate::openai::embeddings::OpenAIEmbeddingsDriver::new(),
            ))
    });
    DriverDescriptor {
        display_name: "OpenAI".into(),
        apis: vec!["responses".into(), "chat_completions".into()],
        provider: Some(std::sync::Arc::new(|config| {
            provider_with_api(
                config.provider.clone(),
                config.api_key.clone().unwrap_or_default(),
                if config.api.as_deref() == Some("chat_completions") {
                    OpenAIApi::ChatCompletions
                } else {
                    OpenAIApi::Responses
                },
            )
            .base_url(
                config
                    .base_url
                    .as_deref()
                    .unwrap_or("https://api.openai.com/v1"),
            )
            .with_driver_id(DriverId::OpenAI)
        })),
        // Decisions is OpenAI's Decisions API on GPT-6 Luna, executed by
        // `openai::decisions` through the host's egress path.
        services: vec![
            ServiceKind::Chat,
            #[cfg(not(target_arch = "wasm32"))]
            ServiceKind::Realtime,
            #[cfg(not(target_arch = "wasm32"))]
            ServiceKind::Embeddings,
            #[cfg(not(target_arch = "wasm32"))]
            ServiceKind::Decisions,
            // GPT Image through `openai::images`, sent over the host's
            // images transport by the image generation capability.
            #[cfg(not(target_arch = "wasm32"))]
            ServiceKind::Images,
        ],
        // Matches the openai SDK's own variables.
        credential_schema: CredentialFormSchema::api_key(
            "OPENAI_API_KEY",
            "Create an API key at [platform.openai.com/api-keys](https://platform.openai.com/api-keys).",
        ),
        base_url_env: Some("OPENAI_BASE_URL".into()),
        #[cfg(not(target_arch = "wasm32"))]
        embeddings: Some(openai_embeddings_factory),
        recommended_models: Some(OPENAI_RECOMMENDED),
        ..DriverDescriptor::chat_only(DriverId::OpenAI, |config| {
            let api_key = config.api_key.as_deref().unwrap_or("");
            provider_with_api(
                config.provider.clone(),
                api_key,
                if config.api.as_deref() == Some("chat_completions") {
                    OpenAIApi::ChatCompletions
                } else {
                    OpenAIApi::Responses
                },
            )
            .base_url(
                config
                    .base_url
                    .as_deref()
                    .unwrap_or("https://api.openai.com/v1"),
            )
            .into_boxed_driver()
        })
    }
}

/// The Azure OpenAI driver's descriptor.
pub fn azure_descriptor() -> DriverDescriptor {
    DriverDescriptor {
        display_name: "Azure OpenAI".into(),
        // Matches the openai SDK's AzureOpenAI client for the key. No endpoint
        // variable: AZURE_OPENAI_ENDPOINT is the bare resource host, while this
        // driver appends bare operation paths to base_url and applies no
        // normalization (unlike MAI's `mai_api_base_url`), so the vendor value
        // would resolve to `https://<resource>.openai.azure.com/responses`.
        // Configure the resource endpoint explicitly as the base URL.
        credential_schema: CredentialFormSchema::api_key(
            "AZURE_OPENAI_API_KEY",
            "Use an API key for your Azure OpenAI resource and set the resource endpoint as the base URL.",
        ),
        base_url_env: None,
        recommended_models: Some(AZURE_OPENAI_RECOMMENDED),
        // Image model deployments on the resource's `/openai/v1` surface.
        services: vec![
            ServiceKind::Chat,
            #[cfg(not(target_arch = "wasm32"))]
            ServiceKind::Images,
        ],
        ..DriverDescriptor::chat_only(DriverId::AzureOpenAI, |config| {
            let api_key = config.api_key.as_deref().unwrap_or("");
            Provider::new(config.provider.clone(), OpenAIChatDriver::new())
                .base_url(
                    config
                        .base_url
                        .as_deref()
                        .unwrap_or("https://api.openai.com/v1"),
                )
                .auth(StaticHeaderAuth::new("api-key", api_key))
                .into_boxed_driver()
        })
    }
}

/// The OpenAI Chat Completions driver's descriptor.
pub fn completions_descriptor() -> DriverDescriptor {
    DriverDescriptor {
        display_name: "OpenAI (Chat Completions)".into(),
        // Same vendor account as the Responses driver above, so the same
        // variables: this is what the historical `OPENAI_*` fallback in the
        // resolver used to hardcode centrally.
        credential_schema: CredentialFormSchema::api_key(
            "OPENAI_API_KEY",
            "Create an API key at [platform.openai.com/api-keys](https://platform.openai.com/api-keys).",
        ),
        base_url_env: Some("OPENAI_BASE_URL".into()),
        recommended_models: Some(OPENAI_COMPLETIONS_RECOMMENDED),
        ..DriverDescriptor::chat_only(DriverId::OpenAICompletions, |config| {
            let api_key = config.api_key.as_deref().unwrap_or("");
            Provider::new(config.provider.clone(), OpenAICompletionsChatDriver::new())
                .base_url(
                    config
                        .base_url
                        .as_deref()
                        .unwrap_or("https://api.openai.com/v1"),
                )
                .auth(BearerAuth::new(api_key))
                .into_boxed_driver()
        })
    }
}

/// Build an OpenAI provider from this driver's declared environment variables
/// (`OPENAI_API_KEY`, and `OPENAI_BASE_URL` when set).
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

impl Default for OpenAIChatDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl Default for OpenAICompletionsChatDriver {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use everruns_contracts::runtime_provider::{ProviderAuth, ProviderAuthRequest};
    use serde_json::json;
    #[tokio::test]
    async fn public_discovery_gates_both_protocols_before_accessing_credentials() {
        struct Probe(Option<&'static str>);
        #[async_trait]
        impl ProviderAuth for Probe {
            async fn headers(
                &self,
                request: ProviderAuthRequest<'_>,
            ) -> Result<Vec<(String, String)>> {
                assert_eq!(request.method, "GET");
                assert_eq!(
                    Some(request.url),
                    self.0,
                    "unexpected credential destination"
                );
                Err(AgentLoopError::config("probe stopped before network"))
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }
        for completions in [false, true] {
            for (base, expected) in [
                (None, None),
                (Some("not a URL"), None),
                (
                    Some("https://api.openai.com:443/v1"),
                    Some("https://api.openai.com/v1/models"),
                ),
                (
                    Some("https://resource.openai.azure.com/openai/v1"),
                    Some("https://resource.openai.azure.com/openai/v1/models"),
                ),
                (
                    Some("https://resource.services.ai.azure.com/openai/v1"),
                    Some("https://resource.services.ai.azure.com/openai/v1/models"),
                ),
                (Some("https://openrouter.ai/api/v1"), None),
                (Some("https://api.openai.com.evil.example/v1"), None),
                (
                    Some("https://resource.openai.azure.com@evil.example/v1"),
                    None,
                ),
                (Some("https://evil.example/api.openai.com"), None),
            ] {
                let driver: Box<dyn ChatDriver> = if completions {
                    Box::new(OpenAICompletionsChatDriver::new())
                } else {
                    Box::new(OpenAIChatDriver::new())
                };
                let service = Provider::new("probe", driver).auth(Probe(expected));
                let service = if let Some(base) = base {
                    service.base_url(base)
                } else {
                    service
                };
                let result = service.list_models().await;
                if expected.is_some() {
                    assert!(
                        result
                            .unwrap_err()
                            .to_string()
                            .contains("probe stopped before network")
                    );
                } else {
                    assert!(result.unwrap().is_none(), "{base:?}");
                }
            }
        }
    }

    /// Background mode needs OpenAI's resume and cancel endpoints, so only the
    /// official hosts get it; a custom gateway on this driver stays foreground.
    #[tokio::test]
    async fn background_mode_is_limited_to_openai_and_azure_hosts() {
        struct Capture(std::sync::Mutex<Option<serde_json::Value>>);
        #[async_trait]
        impl ProviderAuth for Capture {
            async fn headers(
                &self,
                request: ProviderAuthRequest<'_>,
            ) -> Result<Vec<(String, String)>> {
                *self.0.lock().unwrap() = serde_json::from_slice(request.body).ok();
                Err(AgentLoopError::config("captured before network"))
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }
        for (base, background) in [
            ("https://api.openai.com/v1", true),
            ("https://resource.openai.azure.com/openai/v1", true),
            ("https://gateway.example/v1", false),
        ] {
            let capture = std::sync::Arc::new(Capture(std::sync::Mutex::new(None)));
            let mut config = LlmCallConfig::new("gpt-6-astra");
            config.reasoning_effort = Some(everruns_contracts::model::ReasoningEffort::Max);
            let _ = Provider::new("openai", OpenAIChatDriver::new())
                .base_url(base)
                .auth_arc(capture.clone())
                .chat_completion_stream(vec![], &config)
                .await;
            let body = capture.0.lock().unwrap().take().expect("request body");
            assert_eq!(body.get("background").is_some(), background, "{base}");
        }
    }

    /// The Responses WebSocket transport is documented for api.openai.com
    /// only. The handshake resolves auth with a bodiless `GET`; other hosts go
    /// straight to the SSE `POST`, even when the call opts in.
    #[tokio::test]
    async fn websocket_transport_is_limited_to_api_openai_com() {
        struct Methods(std::sync::Mutex<Vec<String>>);
        #[async_trait]
        impl ProviderAuth for Methods {
            async fn headers(
                &self,
                request: ProviderAuthRequest<'_>,
            ) -> Result<Vec<(String, String)>> {
                self.0.lock().unwrap().push(request.method.to_string());
                Err(AgentLoopError::config("captured before network"))
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }
        for (base, expected) in [
            ("https://api.openai.com/v1", vec!["GET", "POST"]),
            ("https://resource.openai.azure.com/openai/v1", vec!["POST"]),
            ("https://gateway.example/v1", vec!["POST"]),
        ] {
            for opt_in in [false, true] {
                let methods = std::sync::Arc::new(Methods(std::sync::Mutex::new(Vec::new())));
                let config = LlmCallConfig::new("gpt-6-astra");
                let driver = OpenAIChatDriver::new().with_websocket_transport(opt_in);
                let _ = Provider::new("openai", driver)
                    .base_url(base)
                    .auth_arc(methods.clone())
                    .chat_completion_stream(vec![], &config)
                    .await;
                let seen = methods.0.lock().unwrap().clone();
                let expected = if opt_in {
                    expected.clone()
                } else {
                    vec!["POST"]
                };
                assert_eq!(seen, expected, "{base} opt_in={opt_in}");
            }
        }
    }

    #[tokio::test]
    async fn catalog_http_maps_chat_and_embeddings_and_filters_unsupported_models() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::builder().start().await;
        let mut data = vec![
            json!({"id":"gpt-5","created":0,"owned_by":"openai"}),
            json!({"id":"text-embedding-3-small","created":9223372036854775807_i64,"owned_by":"system"}),
        ];
        for id in [
            "dall-e-3",
            "tts-1",
            "whisper-1",
            "davinci-002",
            "babbage-002",
            "omni-moderation-latest",
            "sora-2",
            "gpt-image-1",
            "codex-mini",
            "gpt-transcribe",
            "gpt-realtime",
            "gpt-audio",
            "gpt-tts",
            "unknown",
        ] {
            data.push(json!({"id":id,"created":0,"owned_by":"openai"}));
        }
        for id in ["o1-mini", "o3", "o4-mini", "chatgpt-latest"] {
            data.push(json!({"id":id,"created":0,"owned_by":"openai"}));
        }
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("authorization", "Bearer synthetic-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":data})))
            .expect(1)
            .mount(&server)
            .await;
        let service = provider("catalog", "synthetic-key").base_url(format!("{}/v1", server.uri()));
        let models = list_openai_models(
            &everruns_contracts::http_transport::HttpClient::new(std::sync::Arc::new(
                reqwest::Client::new(),
            )),
            service.endpoint(),
            &format!("{}/v1/models", server.uri()),
        )
        .await
        .unwrap()
        .unwrap();
        let actual:Vec<_>=models.into_iter().map(|m| json!({"id":m.model_id,"name":m.display_name,"owner":m.owned_by,"created":m.created_at.map(|t|t.to_rfc3339()),"capabilities":m.capabilities,"profile":m.discovered_profile})).collect();
        let mut expected = vec![
            json!({"id":"gpt-5","name":null,"owner":"openai","created":"1970-01-01T00:00:00+00:00","capabilities":["chat"],"profile":null}),
            json!({"id":"text-embedding-3-small","name":null,"owner":"system","created":null,"capabilities":["embeddings"],"profile":null}),
        ];
        expected.extend(["o1-mini","o3","o4-mini","chatgpt-latest"].map(|id|json!({"id":id,"name":null,"owner":"openai","created":"1970-01-01T00:00:00+00:00","capabilities":["chat"],"profile":null})));
        assert_eq!(actual, expected);
    }
}
