// AWS Bedrock Runtime Chat Driver
//
// Implements ChatDriver over the Bedrock Runtime Converse and ConverseStream
// APIs. Requests and responses are the Converse JSON wire format built with
// serde_json; `transport.rs` signs them (SigV4) and decodes the event stream.
//
// Credential shape: typed credential fields (see credential.rs).
// base_url is unused.

use async_trait::async_trait;
use base64::prelude::*;
use everruns_contracts::credential_schema::{CredentialFormSchema, FormField};
use everruns_contracts::driver_registry::{
    BoxedChatDriver, ChatDriver, DiscoveredModel, DriverConfig, DriverDescriptor, DriverId,
    DriverRegistry, LlmCallConfig, LlmCompletionMetadata, LlmContentPart, LlmResponseStream,
    LlmStreamEvent, Message, MessageContent, MessageRole,
};
use everruns_contracts::error::{AgentLoopError, LlmErrorKind, Result};
use everruns_contracts::llm_telemetry;
use everruns_contracts::tool_types::{ToolCall, ToolDefinition};
use futures::StreamExt;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use tokio_stream::wrappers::ReceiverStream;
use tracing::warn;

mod non_streaming;
use non_streaming::native_converse_events;

const BEDROCK_STREAM_BUFFER_SIZE: usize = 64;

use crate::bedrock::cache::CachePlan;
use crate::bedrock::credential::BedrockCredential;
use crate::bedrock::transport::Transport;

/// Provider-owned Bedrock authentication: the credentials, region and
/// endpoint every request is signed for. The protocol driver itself stays
/// credential-free.
#[derive(Clone)]
pub struct BedrockAuth {
    transport: Transport,
}

impl BedrockAuth {
    pub fn new(credential: BedrockCredential) -> Self {
        Self {
            transport: Transport::from_credential(&credential),
        }
    }

    pub fn from_config(config: &DriverConfig) -> Result<Self> {
        let credential = BedrockCredential::from_driver_config(config)?;
        Ok(Self::new(credential))
    }

    /// Authenticate through the AWS default credential chain instead of static
    /// keys: environment, shared profile and SSO, web identity, ECS/AgentCore
    /// container credentials, then the EC2 instance profile.
    ///
    /// Region is `region` when given, else `AWS_REGION`, else
    /// `AWS_DEFAULT_REGION`, else `us-east-1`. Sync and I/O-free: the chain is
    /// built on the first request. Standalone hosts only; org-scoped server
    /// paths use [`from_config`](Self::from_config).
    ///
    /// ```no_run
    /// use everruns_drivers::bedrock::BedrockAuth;
    ///
    /// let auth = BedrockAuth::default_chain(Some("us-west-2".to_string()));
    /// # let _ = auth;
    /// ```
    #[cfg(feature = "bedrock-default-credentials")]
    pub fn default_chain(region: Option<String>) -> Self {
        let region =
            crate::bedrock::default_chain::resolve_region(region, |name| std::env::var(name).ok());
        let chain = crate::bedrock::default_chain::CachedChain::new(region.clone());
        Self {
            transport: Transport::new(
                crate::bedrock::transport::CredentialSource::Chain(std::sync::Arc::new(chain)),
                region,
            ),
        }
    }

    /// Point requests at another endpoint (a local mock in tests).
    #[cfg(test)]
    pub(crate) fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.transport = self.transport.with_endpoint(endpoint);
        self
    }
}

impl std::fmt::Debug for BedrockAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BedrockAuth")
            .field("configured", &true)
            .finish()
    }
}

#[async_trait]
impl everruns_contracts::ProviderAuth for BedrockAuth {
    async fn headers(
        &self,
        _request: everruns_contracts::ProviderAuthRequest<'_>,
    ) -> Result<Vec<(String, String)>> {
        Ok(Vec::new())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Credential-free Bedrock ConverseStream wire-protocol driver.
#[derive(Clone, Debug, Default)]
pub struct BedrockChatDriver;

impl BedrockChatDriver {
    pub fn new() -> Self {
        Self
    }
}

/// Ready-to-use AWS Bedrock provider assembly.
pub fn provider(
    id: impl Into<everruns_contracts::ProviderKey>,
    credential: BedrockCredential,
) -> everruns_contracts::Provider {
    everruns_contracts::Provider::new(id, BedrockChatDriver::new())
        .auth(BedrockAuth::new(credential))
}

/// Ready-to-use AWS Bedrock provider on the AWS default credential chain. See
/// [`BedrockAuth::default_chain`] for the chain and region resolution.
#[cfg(feature = "bedrock-default-credentials")]
pub fn provider_from_default_chain(
    id: impl Into<everruns_contracts::ProviderKey>,
    region: Option<String>,
) -> everruns_contracts::Provider {
    everruns_contracts::Provider::new(id, BedrockChatDriver::new())
        .auth(BedrockAuth::default_chain(region))
}

/// Map a failed Converse/ConverseStream call: an oversized input is its own
/// error kind; everything else is classified from the AWS code and message.
fn call_error(operation: &str, message: String) -> AgentLoopError {
    if is_too_large(&message) {
        AgentLoopError::request_too_large(message)
    } else {
        AgentLoopError::llm_kind(
            LlmErrorKind::from_error_text(&message),
            format!("Bedrock {operation} failed: {message}"),
        )
    }
}

/// Register the Bedrock driver with the given registry.
/// This driver's descriptor: identity, services, and the credential schema
/// that declares its own environment variables.
/// Curated model recommendations for this provider. Refresh when the vendor
/// rotates flagships; keep every role default inside `recommended_models`.
pub const BEDROCK_RECOMMENDED: everruns_contracts::recommended_models::ProviderRecommendedModels =
    everruns_contracts::recommended_models::ProviderRecommendedModels {
        // Bedrock hosts Anthropic Claude (among others); the driver maps these
        // canonical IDs to Bedrock wire IDs on sync.
        provider: "bedrock",
        recommended_models: &[
            "global.amazon.ergo-1.0",
            "claude-opus-5-6",
            "claude-sonnet-5-6",
            // Fallbacks until an organization enables the 5.6 models: discovery adds
            // new models disabled.
            "claude-opus-5-5",
            "claude-sonnet-5-5",
            "claude-fable-5-2",
            "claude-haiku-5-5",
        ],
        coding_model: "claude-opus-5-6",
        research_model: "claude-fable-5-2",
        chat_model: "claude-sonnet-5-6",
        small_model: "claude-haiku-5-5",
        decision_model: "claude-haiku-5-5",
    };

pub fn descriptor() -> DriverDescriptor {
    // Bedrock's multi-field credential is a declared schema of discrete typed
    // fields (knowledge/foundations/providers.md), not a JSON document smuggled through
    // `api_key`. The fields are assembled into the stored credential document
    // and parsed back into the typed `DriverConfig` credential map.
    DriverDescriptor {
        display_name: "AWS Bedrock".into(),
        // Environment names are the AWS SDK's own, so an operator with a
        // working AWS shell needs no Everruns-specific variables. There is no
        // endpoint variable: for Bedrock the region selects the endpoint.
        credential_schema: CredentialFormSchema {
            fields: vec![
                FormField::password("access_key_id", "Access Key ID")
                    .required()
                    .env("AWS_ACCESS_KEY_ID"),
                FormField::password("secret_access_key", "Secret Access Key")
                    .required()
                    .env("AWS_SECRET_ACCESS_KEY"),
                // Optional to match BedrockCredential, which defaults the
                // region to us-east-1 when omitted.
                FormField::text("region", "Region")
                    .with_placeholder("us-east-1")
                    .with_default("us-east-1")
                    .with_help("Defaults to us-east-1.")
                    .env("AWS_REGION")
                    .env_fallback("AWS_DEFAULT_REGION"),
                FormField::password("session_token", "Session Token")
                    .with_help("Only for temporary credentials.")
                    .env("AWS_SESSION_TOKEN"),
            ],
            instructions_markdown:
                "Create an IAM user or role with Bedrock invoke permissions and use its access keys."
                    .to_string(),
        },
        recommended_models: Some(BEDROCK_RECOMMENDED),
        ..DriverDescriptor::chat_only(DriverId::Bedrock, |config| {
            match BedrockAuth::from_config(config) {
                Ok(auth) => everruns_contracts::Provider::new(
                    config.provider.clone(),
                    BedrockChatDriver::new(),
                )
                .auth(auth)
                .into_boxed_driver(),
                Err(e) => Box::new(FailDriver(e.to_string())) as BoxedChatDriver,
            }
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

/// Driver that immediately fails with a credential error.
struct FailDriver(String);

#[async_trait]
impl ChatDriver for FailDriver {
    async fn chat_completion_stream(
        &self,
        _endpoint: &everruns_contracts::ProviderEndpoint,
        _messages: Vec<Message>,
        _config: &LlmCallConfig,
    ) -> Result<LlmResponseStream> {
        Err(AgentLoopError::llm(self.0.clone()))
    }
}

#[async_trait]
impl ChatDriver for BedrockChatDriver {
    fn tool_request_projection(
        &self,
        _endpoint: &everruns_contracts::ProviderEndpoint,
        _messages: &[Message],
        _config: &LlmCallConfig,
    ) -> everruns_contracts::ToolRequestProjection {
        everruns_contracts::ToolRequestProjection::Current
    }

    fn supports_native_non_streaming(&self) -> bool {
        true
    }

    fn supports_response_format(&self, model: &str) -> bool {
        super::ergo::is_ergo(model)
    }

    async fn chat_completion_non_streaming(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        messages: Vec<Message>,
        config: &LlmCallConfig,
    ) -> Result<everruns_contracts::driver_registry::LlmResponse> {
        let mut config = config.clone();
        config.prefer_non_streaming = true;
        self.chat_completion(endpoint, messages, &config).await
    }

    async fn chat_completion_stream(
        &self,
        endpoint: &everruns_contracts::ProviderEndpoint,
        messages: Vec<Message>,
        config: &LlmCallConfig,
    ) -> Result<LlmResponseStream> {
        let transport = endpoint
            .auth::<BedrockAuth>()
            .ok_or_else(|| AgentLoopError::config("Bedrock provider requires BedrockAuth"))?
            .transport
            .clone();
        let model_id = config.model.clone();
        let body = build_request(&messages, config)?;

        if config.prefer_non_streaming && !config.limits.needs_incremental_events() {
            let response = transport
                .post(&model_id, "converse", &body)
                .await
                .map_err(|message| call_error("Converse", message))?;
            let response: Value = response.json().await.map_err(|error| {
                AgentLoopError::llm(format!("Bedrock Converse answer is not JSON: {error}"))
            })?;
            return native_converse_events(&response, &model_id);
        }

        let response = transport
            .post(&model_id, "converse-stream", &body)
            .await
            .map_err(|message| call_error("ConverseStream", message))?;
        let mut event_stream = Box::pin(super::transport::events(response));
        let (tx, rx) =
            tokio::sync::mpsc::channel::<Result<LlmStreamEvent>>(BEDROCK_STREAM_BUFFER_SIZE);

        tokio::spawn(async move {
            let mut pending: HashMap<usize, PartialToolCall> = HashMap::new();
            let mut stopped: HashSet<usize> = HashSet::new();
            let mut reasoning: HashMap<usize, super::reasoning::PendingReasoning> = HashMap::new();
            let mut meta = LlmCompletionMetadata::default();

            loop {
                let event = match event_stream.next().await {
                    Some(Ok(event)) => event,
                    Some(Err(error)) => {
                        let _ = tx.send(Err(error)).await;
                        return;
                    }
                    None => {
                        let _ = tx.send(Ok(LlmStreamEvent::Done(Box::new(meta)))).await;
                        return;
                    }
                };
                let payload = &event.payload;
                let idx = payload["contentBlockIndex"].as_u64().unwrap_or(0) as usize;
                match event.kind.as_str() {
                    "contentBlockDelta" => {
                        let delta = &payload["delta"];
                        if let Some(text) = delta["text"].as_str() {
                            if tx
                                .send(Ok(LlmStreamEvent::TextDelta(text.to_string())))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        } else if let Some(input) = delta["toolUse"]["input"].as_str() {
                            if let Some(tc) = pending.get_mut(&idx) {
                                tc.input_json.push_str(input);
                            }
                        } else if let Some(delta) = delta.get("reasoningContent") {
                            reasoning.entry(idx).or_default().push(delta);
                            if let Some(text) = delta["text"].as_str()
                                && tx
                                    .send(Ok(LlmStreamEvent::ReasoningDelta {
                                        delta: text.to_string(),
                                        summary: false,
                                    }))
                                    .await
                                    .is_err()
                            {
                                return;
                            }
                        }
                    }
                    "contentBlockStart" => {
                        let tool_use = &payload["start"]["toolUse"];
                        if tool_use.is_object() {
                            pending.insert(
                                idx,
                                PartialToolCall {
                                    id: tool_use["toolUseId"].as_str().unwrap_or_default().into(),
                                    name: tool_use["name"].as_str().unwrap_or_default().into(),
                                    input_json: String::new(),
                                },
                            );
                        }
                    }
                    "contentBlockStop" => {
                        stopped.insert(idx);
                        if let Some(part) = reasoning.remove(&idx)
                            && tx
                                .send(Ok(LlmStreamEvent::ReasoningItem(part.finish())))
                                .await
                                .is_err()
                        {
                            return;
                        }
                    }
                    "messageStop" => {
                        let raw = payload["stopReason"].as_str().unwrap_or_default();
                        meta.finish_reason = Some(normalize_stop_reason(raw));
                        meta.provider_finish_reason = Some(raw.to_string());
                        let settled =
                            settle_tool_calls(std::mem::take(&mut pending), &stopped, raw);
                        meta.tool_calls_dropped = settled.dropped;
                        meta.tool_calls_truncated_executed = settled.truncated_executed;
                        llm_telemetry::warn_tool_calls_dropped(
                            "bedrock",
                            &model_id,
                            settled.dropped,
                            raw,
                        );
                        llm_telemetry::warn_tool_calls_truncated_executed(
                            "bedrock",
                            &model_id,
                            settled.truncated_executed,
                            raw,
                        );
                        if !settled.calls.is_empty()
                            && tx
                                .send(Ok(LlmStreamEvent::ToolCalls(settled.calls)))
                                .await
                                .is_err()
                        {
                            return;
                        }
                    }
                    "metadata" => apply_usage(&payload["usage"], &mut meta),
                    _ => {} // messageStart and future events: no action needed
                }
            }
        });

        Ok(Box::pin(ReceiverStream::new(rx)))
    }

    async fn list_models(
        &self,
        _endpoint: &everruns_contracts::ProviderEndpoint,
    ) -> Result<Option<Vec<DiscoveredModel>>> {
        // Converse-compatible model set is seeded statically; skip discovery.
        Ok(None)
    }
}

/// Record Converse token usage, including the 1-hour cache-write share.
pub(super) fn apply_usage(usage: &Value, meta: &mut LlmCompletionMetadata) {
    if !usage.is_object() {
        return;
    }
    let tokens = |key: &str| usage[key].as_u64().map(|value| value as u32);
    let prompt = tokens("inputTokens").unwrap_or(0);
    let completion = tokens("outputTokens").unwrap_or(0);
    let read = tokens("cacheReadInputTokens");
    let write = tokens("cacheWriteInputTokens");
    meta.prompt_tokens = Some(prompt);
    meta.completion_tokens = Some(completion);
    meta.cache_read_tokens = read;
    meta.cache_creation_tokens = write;
    meta.cache_creation_1h_tokens = usage["cacheDetails"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|detail| detail["ttl"] == "1h")
        .and_then(|detail| detail["inputTokens"].as_u64())
        .map(|value| value as u32);
    meta.total_tokens = Some(prompt + completion + read.unwrap_or(0) + write.unwrap_or(0));
}

/// The Converse request body shared by both operations.
fn build_request(messages: &[Message], config: &LlmCallConfig) -> Result<Value> {
    let (mut system_blocks, mut bedrock_messages) = build_messages(messages)?;
    let cache_plan = CachePlan::for_call(config);
    if let Some(plan) = &cache_plan {
        if !system_blocks.is_empty() {
            system_blocks.push(json!({"cachePoint": plan.point()}));
        }
        plan.mark_messages(&mut bedrock_messages);
    }

    let mut body = Map::new();
    body.insert(
        "messages".into(),
        Value::Array(
            bedrock_messages
                .into_iter()
                .map(WireMessage::into_json)
                .collect(),
        ),
    );
    if !system_blocks.is_empty() {
        body.insert("system".into(), Value::Array(system_blocks));
    }
    if !config.tools.is_empty() {
        let tool_point = cache_plan
            .as_ref()
            .filter(|plan| plan.tools)
            .map(CachePlan::point);
        body.insert(
            "toolConfig".into(),
            build_tool_config(&config.tools, tool_point),
        );
    }
    let (inference, output) = super::ergo::inference(config)?;
    body.insert("inferenceConfig".into(), inference);
    if let Some(output) = output {
        body.insert("outputConfig".into(), output);
    }
    Ok(Value::Object(body))
}

struct PartialToolCall {
    id: String,
    name: String,
    input_json: String,
}

/// One Converse message: a role and its content blocks (Converse JSON).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct WireMessage {
    pub role: &'static str,
    pub content: Vec<Value>,
}

impl WireMessage {
    fn into_json(self) -> Value {
        json!({"role": self.role, "content": self.content})
    }
}

fn build_messages(messages: &[Message]) -> Result<(Vec<Value>, Vec<WireMessage>)> {
    let mut system_blocks: Vec<Value> = Vec::new();
    let mut bedrock_messages: Vec<WireMessage> = Vec::new();

    let mut i = 0;
    while i < messages.len() {
        let msg = &messages[i];
        match msg.role {
            MessageRole::System => {
                match &msg.content {
                    MessageContent::Text(text) if !text.is_empty() => {
                        system_blocks.push(json!({"text": text}));
                    }
                    MessageContent::Parts(parts) => {
                        for part in parts {
                            if let LlmContentPart::Text { text } = part
                                && !text.is_empty()
                            {
                                system_blocks.push(json!({"text": text}));
                            }
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            MessageRole::Tool => {
                // Consecutive tool results travel in one user message.
                let mut tool_blocks: Vec<Value> = Vec::new();
                while i < messages.len() && messages[i].role == MessageRole::Tool {
                    if let Some(block) = build_tool_result_block(&messages[i]) {
                        tool_blocks.push(block);
                    }
                    i += 1;
                }
                if !tool_blocks.is_empty() {
                    bedrock_messages.push(WireMessage {
                        role: "user",
                        content: tool_blocks,
                    });
                }
            }
            MessageRole::User => {
                let blocks = build_user_content(msg)?;
                if !blocks.is_empty() {
                    bedrock_messages.push(WireMessage {
                        role: "user",
                        content: blocks,
                    });
                }
                i += 1;
            }
            MessageRole::Assistant => {
                let blocks = build_assistant_content(msg);
                if !blocks.is_empty() {
                    bedrock_messages.push(WireMessage {
                        role: "assistant",
                        content: blocks,
                    });
                }
                i += 1;
            }
        }
    }

    Ok((system_blocks, merge_consecutive_same_role(bedrock_messages)))
}

fn build_user_content(msg: &Message) -> Result<Vec<Value>> {
    let mut blocks = Vec::new();
    match &msg.content {
        MessageContent::Text(text) => {
            if !text.is_empty() {
                blocks.push(json!({"text": text}));
            }
        }
        MessageContent::Parts(parts) => {
            for part in parts {
                match part {
                    LlmContentPart::Text { text } => {
                        if !text.is_empty() {
                            blocks.push(json!({"text": text}));
                        }
                    }
                    LlmContentPart::Image { url } => {
                        if let Some(block) = parse_image_url(url) {
                            blocks.push(block);
                        }
                    }
                    LlmContentPart::Audio { .. } => {
                        warn!("Audio content is not supported by Bedrock ConverseStream; skipping");
                    }
                    LlmContentPart::File { url, filename } => {
                        if let Some(block) = parse_file_url(url, filename.as_deref()) {
                            blocks.push(block);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(blocks)
}

fn build_assistant_content(msg: &Message) -> Vec<Value> {
    // Bedrock reasoning blocks are replayed before the visible answer.
    let mut blocks: Vec<Value> = msg
        .reasoning
        .iter()
        .filter_map(super::reasoning::replay)
        .collect();

    match &msg.content {
        MessageContent::Text(text) if !text.is_empty() => {
            blocks.push(json!({"text": text}));
        }
        MessageContent::Parts(parts) => {
            for part in parts {
                if let LlmContentPart::Text { text } = part
                    && !text.is_empty()
                {
                    blocks.push(json!({"text": text}));
                }
            }
        }
        _ => {}
    }

    if let Some(calls) = &msg.tool_calls {
        for call in calls {
            blocks.push(json!({"toolUse": {
                "toolUseId": call.id,
                "name": call.name,
                "input": call.arguments,
            }}));
        }
    }

    blocks
}

fn build_tool_result_block(msg: &Message) -> Option<Value> {
    let tool_call_id = msg.tool_call_id.as_deref().unwrap_or("");
    if tool_call_id.is_empty() {
        warn!("Tool message is missing tool_call_id; skipping tool result block");
        return None;
    }
    let mut content = vec![json!({"text": msg.content.to_text()})];
    if let MessageContent::Parts(parts) = &msg.content {
        for part in parts {
            let block = match part {
                LlmContentPart::Image { url } => parse_image_url(url),
                LlmContentPart::File { url, filename } => parse_file_url(url, filename.as_deref()),
                _ => None,
            };
            content.extend(block);
        }
    }
    Some(json!({"toolResult": {"toolUseId": tool_call_id, "content": content}}))
}

fn merge_consecutive_same_role(messages: Vec<WireMessage>) -> Vec<WireMessage> {
    let mut result: Vec<WireMessage> = Vec::new();
    for msg in messages {
        match result.last_mut() {
            Some(last) if last.role == msg.role => last.content.extend(msg.content),
            _ => result.push(msg),
        }
    }
    result
}

fn build_tool_config(tools: &[ToolDefinition], cache_point: Option<Value>) -> Value {
    let mut tool_list: Vec<Value> = tools
        .iter()
        .map(|tool| {
            json!({"toolSpec": {
                "name": tool.name(),
                "description": tool.description(),
                "inputSchema": {"json": tool.parameters_for_model()},
            }})
        })
        .collect();
    tool_list.extend(cache_point.map(|point| json!({"cachePoint": point})));
    json!({"tools": tool_list})
}

/// Split a base64 `data:` URL into its MIME type and validated payload.
fn data_url<'a>(url: &'a str, kind: &str) -> Option<(&'a str, String)> {
    let Some(rest) = url.strip_prefix("data:") else {
        warn!(
            "HTTP {kind} URLs are not supported by Bedrock ConverseStream (use base64 data URLs)"
        );
        return None;
    };
    let (mime_b64, data) = rest.split_once(',')?;
    let mime = mime_b64.split(';').next()?;
    let bytes = BASE64_STANDARD.decode(data).ok()?;
    Some((mime, BASE64_STANDARD.encode(bytes)))
}

fn parse_image_url(url: &str) -> Option<Value> {
    let (mime, bytes) = data_url(url, "image")?;
    let format = match mime {
        "image/jpeg" | "image/jpg" => "jpeg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        other => {
            warn!("Unsupported image MIME type for Bedrock: {other}; skipping");
            return None;
        }
    };
    Some(json!({"image": {"format": format, "source": {"bytes": bytes}}}))
}

fn parse_file_url(url: &str, filename: Option<&str>) -> Option<Value> {
    let (mime, bytes) = data_url(url, "file")?;
    if mime != "application/pdf" {
        warn!("Unsupported file MIME type for Bedrock document: {mime}; skipping");
        return None;
    }
    let name = sanitize_document_name(filename);
    Some(json!({"document": {"format": "pdf", "name": name, "source": {"bytes": bytes}}}))
}

/// Bedrock document names allow alphanumerics, whitespace, hyphens, and a few
/// punctuation marks. Sanitize anything else to underscores.
fn sanitize_document_name(filename: Option<&str>) -> String {
    // Drop a trailing extension-like suffix, keep the stem readable while
    // staying within Bedrock's document-name charset.
    let stem = filename
        .map(|n| n.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(n))
        .unwrap_or("document");
    let sanitized: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' || c == '(' || c == ')' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        "document".to_string()
    } else {
        trimmed.chars().take(100).collect()
    }
}

// ============================================================================
// Error classification
// ============================================================================

/// Map Bedrock's Converse stop reason onto the shared finish-reason
/// vocabulary (`stop`, `length`, `tool_calls`, `content_filter`), as the other
/// drivers report it. The raw value travels separately as
/// `provider_finish_reason`. Unknown values pass through lower-cased.
fn normalize_stop_reason(raw: &str) -> String {
    match raw {
        "end_turn" | "stop_sequence" => "stop".to_string(),
        "max_tokens" | "model_context_window_exceeded" => "length".to_string(),
        "tool_use" => "tool_calls".to_string(),
        "guardrail_intervened" | "content_filtered" => "content_filter".to_string(),
        other => other.to_ascii_lowercase(),
    }
}

pub(super) fn is_too_large(msg: &str) -> bool {
    let lower = msg.to_lowercase();
    lower.contains("too long")
        || lower.contains("too large")
        || lower.contains("context length")
        || lower.contains("maximum tokens")
        || lower.contains("input is too long")
        || lower.contains("prompt is too long")
}

/// Parse a streamed tool call's accumulated input. Bedrock sends no
/// `toolUse` delta at all for a call with no arguments, so an empty input is
/// the empty object, not a parse error.
/// The tool calls one response settled on, and the ones it could not run.
#[derive(Debug, Default)]
struct SettledToolCalls {
    calls: Vec<ToolCall>,
    /// Started but unusable: input cut off mid-block, or not JSON.
    dropped: u32,
    /// Handed on from a response that did not stop on `tool_use`; their own
    /// input is complete.
    truncated_executed: u32,
}

/// Decide which pending calls may run.
///
/// A `tool_use` stop means the model ended on its calls: each runs if its input
/// parses (no input is a no-argument call, `{}`). Any other stop (`max_tokens`,
/// a guardrail, ...) can cut a call off mid-input, so a call runs only if its
/// block closed and its input parses. Everything else is dropped and counted,
/// never run with `{}` standing in for input the model did not finish, and
/// never failing the whole stream over one bad call.
fn settle_tool_calls(
    pending: HashMap<usize, PartialToolCall>,
    stopped: &HashSet<usize>,
    stop_reason: &str,
) -> SettledToolCalls {
    let ended_on_calls = stop_reason == "tool_use";
    let mut ordered: Vec<(usize, PartialToolCall)> = pending.into_iter().collect();
    ordered.sort_by_key(|(idx, _)| *idx);
    let mut settled = SettledToolCalls::default();
    for (idx, call) in ordered {
        let finished = ended_on_calls || stopped.contains(&idx);
        let arguments = if call.input_json.trim().is_empty() {
            Some(Value::Object(Default::default()))
        } else {
            serde_json::from_str(&call.input_json).ok()
        };
        match arguments.filter(|_| finished) {
            Some(arguments) => {
                settled.truncated_executed += u32::from(!ended_on_calls);
                settled.calls.push(ToolCall {
                    id: call.id,
                    name: call.name,
                    arguments,
                });
            }
            None => settled.dropped += 1,
        }
    }
    settled
}

#[cfg(test)]
mod wire_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn auth(server: &wiremock::MockServer, session: Option<&str>) -> BedrockAuth {
        let mut credential =
            BedrockCredential::new("synthetic-access", "synthetic-secret", "us-east-1");
        if let Some(session) = session {
            credential = credential.with_session_token(session);
        }
        BedrockAuth::new(credential).with_endpoint(server.uri())
    }

    #[test]
    fn tool_result_carries_images_and_pdfs() {
        let mut msg = Message::text(MessageRole::Tool, "");
        msg.tool_call_id = Some("call".into());
        msg.content = MessageContent::Parts(vec![
            LlmContentPart::text("read report.pdf"),
            LlmContentPart::file("data:application/pdf;base64,JVBERi0=", None),
            LlmContentPart::Image {
                url: "data:image/png;base64,iVBORw0KGgo=".into(),
            },
        ]);

        let block = build_tool_result_block(&msg).expect("a tool result block");
        let content = block["toolResult"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 3);
        assert!(content[0].get("text").is_some());
        assert!(content[1].get("document").is_some());
        assert!(content[2].get("image").is_some());
    }

    fn partial(id: &str, input: &str) -> PartialToolCall {
        PartialToolCall {
            id: id.into(),
            name: "bash".into(),
            input_json: input.into(),
        }
    }

    #[test]
    fn settled_calls_never_run_cut_off_or_unparseable_input() {
        let pending = || {
            HashMap::from([
                (0, partial("closed", r#"{"a":1}"#)),
                (1, partial("no_args", "")),
                (2, partial("open", r#"{"command":"rm -rf"#)),
                (3, partial("open_parses", r#"{"a":2}"#)),
            ])
        };
        let stopped = HashSet::from([0, 1]);

        let settled = settle_tool_calls(pending(), &stopped, "tool_use");
        let ids: Vec<_> = settled.calls.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["closed", "no_args", "open_parses"]);
        assert_eq!(settled.calls[1].arguments, json!({}));
        assert_eq!((settled.dropped, settled.truncated_executed), (1, 0));

        let settled = settle_tool_calls(pending(), &stopped, "max_tokens");
        let ids: Vec<_> = settled.calls.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["closed", "no_args"]);
        assert_eq!((settled.dropped, settled.truncated_executed), (2, 2));
        assert!(
            settled
                .calls
                .iter()
                .all(|call| call.id != "open" && call.id != "open_parses")
        );
    }

    #[test]
    fn stop_reasons_normalize_to_the_shared_vocabulary() {
        for (raw, normalized) in [
            ("end_turn", "stop"),
            ("stop_sequence", "stop"),
            ("max_tokens", "length"),
            ("model_context_window_exceeded", "length"),
            ("tool_use", "tool_calls"),
            ("guardrail_intervened", "content_filter"),
            ("content_filtered", "content_filter"),
            ("Some_Future_Reason", "some_future_reason"),
        ] {
            assert_eq!(normalize_stop_reason(raw), normalized, "{raw}");
        }
        assert_ne!(normalize_stop_reason("max_tokens"), "max_tokens");
    }

    #[test]
    fn test_is_too_large_detects_bedrock_messages() {
        assert!(is_too_large("ValidationException: Input is too long"));
        assert!(is_too_large("maximum tokens exceeded"));
        assert!(is_too_large("prompt is too long for this model"));
        assert!(!is_too_large("authentication failed"));
        assert!(!is_too_large("model not found"));
    }

    #[test]
    fn messages_preserve_full_system_conversation_and_tool_result_order() {
        let mut multipart = Message::text(MessageRole::System, "");
        multipart.content = MessageContent::Parts(vec![
            LlmContentPart::Text { text: "B".into() },
            LlmContentPart::Text { text: "".into() },
            LlmContentPart::Text { text: "C".into() },
        ]);
        let mut call = Message::text(MessageRole::Assistant, "calling");
        call.tool_calls = Some(vec![ToolCall {
            id: "call-one".into(),
            name: "inspect".into(),
            arguments: json!({"path":"a"}),
        }]);
        let mut result = Message::text(MessageRole::Tool, "result-one");
        result.tool_call_id = Some("call-one".into());
        let mut next_result = Message::text(MessageRole::Tool, "result-two");
        next_result.tool_call_id = Some("call-two".into());
        let mut blank_id = Message::text(MessageRole::Tool, "discard-empty-id");
        blank_id.tool_call_id = Some(String::new());
        let input = vec![
            Message::text(MessageRole::System, "A"),
            Message::text(MessageRole::User, "hello"),
            multipart,
            Message::text(MessageRole::User, "world"),
            call,
            result,
            Message::text(MessageRole::Tool, "discard-no-id"),
            blank_id,
            next_result,
            Message::text(MessageRole::User, "follow-up"),
            Message::text(MessageRole::Assistant, "done"),
            Message::text(MessageRole::User, "last"),
        ];
        let (system, messages) = build_messages(&input).unwrap();
        assert_eq!(
            system,
            vec![
                json!({"text":"A"}),
                json!({"text":"B"}),
                json!({"text":"C"})
            ]
        );
        let messages: Vec<Value> = messages.into_iter().map(WireMessage::into_json).collect();
        assert_eq!(
            messages,
            vec![
                json!({"role":"user","content":[{"text":"hello"},{"text":"world"}]}),
                json!({"role":"assistant","content":[
                    {"text":"calling"},
                    {"toolUse":{"toolUseId":"call-one","name":"inspect","input":{"path":"a"}}}
                ]}),
                json!({"role":"user","content":[
                    {"toolResult":{"toolUseId":"call-one","content":[{"text":"result-one"}]}},
                    {"toolResult":{"toolUseId":"call-two","content":[{"text":"result-two"}]}},
                    {"text":"follow-up"}
                ]}),
                json!({"role":"assistant","content":[{"text":"done"}]}),
                json!({"role":"user","content":[{"text":"last"}]}),
            ]
        );
        assert_eq!(build_messages(&[]).unwrap(), (vec![], vec![]));
    }

    /// Tool arguments reach Bedrock exactly: nested documents, unicode and
    /// integers beyond i64 keep their precision, and the request is SigV4
    /// signed with the session token.
    #[tokio::test]
    async fn tool_arguments_preserve_nested_documents_and_unsigned_integer_precision() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::builder().start().await;
        Mock::given(method("POST"))
            .and(path("/model/model/converse-stream"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "application/vnd.amazon.eventstream")
                    .set_body_bytes(vec![]),
            )
            .expect(1)
            .mount(&server)
            .await;
        let service = everruns_contracts::Provider::new("bedrock", BedrockChatDriver::new())
            .auth(auth(&server, Some("synthetic-session")));
        let arguments = json!({"values":[null,true,"hé🙂",42,-1,1.5,18446744073709551615_u64],"nested":{"id":9223372036854775809_u64}});
        let mut message = Message::text(MessageRole::Assistant, "");
        message.tool_calls = Some(vec![ToolCall {
            id: "exact-id".into(),
            name: "inspect".into(),
            arguments: arguments.clone(),
        }]);
        let mut config = LlmCallConfig::new("model");
        config.temperature = Some(0.25);
        config.max_tokens = Some(32);
        let response = service
            .chat_completion(vec![message], &config)
            .await
            .unwrap();
        assert!(response.text.is_empty());
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let header = |name: &str| {
            requests[0]
                .headers
                .get(name)
                .unwrap()
                .to_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(header("x-amz-security-token"), "synthetic-session");
        let authorization = header("authorization");
        assert!(
            authorization.starts_with("AWS4-HMAC-SHA256 Credential=synthetic-access/"),
            "{authorization}"
        );
        assert!(
            authorization.contains("/us-east-1/bedrock/aws4_request"),
            "{authorization}"
        );
        assert!(!header("x-amz-date").is_empty());
        assert_eq!(
            requests[0].body_json::<Value>().unwrap(),
            json!({"messages":[{"role":"assistant","content":[{"toolUse":{"toolUseId":"exact-id","name":"inspect","input":arguments}}]}],"inferenceConfig":{"temperature":0.25,"maxTokens":32}})
        );
    }

    #[tokio::test]
    async fn service_errors_carry_the_aws_exception_code_and_message() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::builder().start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(403)
                    .insert_header(
                        "x-amzn-errortype",
                        "AccessDeniedException:http://internal.amazon.com/coral/com.amazon.coral.service/",
                    )
                    .insert_header("content-type", "application/json")
                    .set_body_json(json!({
                        "message": "User is not authorized to perform: bedrock:InvokeModelWithResponseStream"
                    })),
            )
            .mount(&server)
            .await;
        let service = everruns_contracts::Provider::new("bedrock", BedrockChatDriver::new())
            .auth(auth(&server, None));
        let error = service
            .chat_completion(
                vec![Message::text(MessageRole::User, "hi")],
                &LlmCallConfig::new("model"),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(
                "AccessDeniedException: User is not authorized to perform: bedrock:InvokeModelWithResponseStream"
            ),
            "{error}"
        );
        assert!(!error.contains("internal.amazon.com"), "{error}");
    }

    #[test]
    fn file_pdf_builds_document_block() {
        let msg = Message::parts(
            MessageRole::User,
            vec![LlmContentPart::File {
                url: "data:application/pdf;base64,JVBERi0=".into(),
                filename: Some("report.pdf".into()),
            }],
        );
        let blocks = build_user_content(&msg).unwrap();
        assert_eq!(
            blocks,
            vec![
                json!({"document":{"format":"pdf","name":"report","source":{"bytes":"JVBERi0="}}})
            ]
        );
    }
}
