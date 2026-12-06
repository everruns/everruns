// AWS Bedrock Runtime Chat Driver
//
// Implements ChatDriver using the AWS Bedrock Runtime ConverseStream API.
// Uses the aws-sdk-bedrockruntime crate for typed event stream handling,
// which handles SigV4 signing and binary event stream framing internally.
//
// Credential shape: typed credential fields (see credential.rs).
// base_url is unused.

use async_trait::async_trait;
use aws_sdk_bedrockruntime::Client;
use aws_sdk_bedrockruntime::config::{
    BehaviorVersion, Builder as BedrockConfigBuilder, Credentials, Region,
};
use aws_sdk_bedrockruntime::types::{
    CachePointBlock, CacheTtl, ContentBlock, ContentBlockDelta, ContentBlockStart,
    ConversationRole, ConverseStreamOutput, DocumentBlock, DocumentFormat, DocumentSource,
    ImageBlock, ImageFormat, ImageSource, Message as BedrockMessage, SystemContentBlock, Tool,
    ToolConfiguration, ToolInputSchema, ToolResultBlock, ToolResultContentBlock, ToolSpecification,
    ToolUseBlock,
};
use aws_smithy_types::Document;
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
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use tokio_stream::wrappers::ReceiverStream;
use tracing::warn;

mod non_streaming;
use non_streaming::native_converse_events;

const BEDROCK_STREAM_BUFFER_SIZE: usize = 64;

use crate::bedrock::cache::CachePlan;
use crate::bedrock::credential::BedrockCredential;

/// Provider-owned Bedrock authentication and signing stack.
///
/// The AWS SDK resolves credentials and signs every ConverseStream request;
/// keeping its client here preserves SigV4/event-stream behavior while the
/// protocol driver itself remains credential-free.
#[derive(Clone)]
pub struct BedrockAuth {
    client: Client,
}

impl BedrockAuth {
    pub fn new(credential: BedrockCredential) -> Self {
        Self {
            client: build_client(&credential),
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
        Self {
            client: crate::bedrock::default_chain::build_client(region),
        }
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

/// Build the AWS Bedrock runtime client from typed credentials. Called once per
/// driver construction, not per request.
fn build_client(credential: &BedrockCredential) -> Client {
    let creds = Credentials::new(
        credential.access_key_id.clone(),
        credential.secret_access_key.clone(),
        credential.session_token.clone(),
        None,
        "everruns-bedrock",
    );
    let config = BedrockConfigBuilder::new()
        .behavior_version(BehaviorVersion::latest())
        .credentials_provider(creds)
        .region(Region::new(credential.region.clone()))
        .build();
    Client::from_conf(config)
}

/// Render an AWS SDK error with its cause. `SdkError`'s own Display is only
/// "service error" / "dispatch failure"; the operator and the error-kind
/// classifier need the AWS exception code and message (AccessDeniedException
/// for a role without `bedrock:InvokeModelWithResponseStream`,
/// ValidationException for a bad model id) or, for non-service failures such as
/// missing credentials, the source chain. The raw HTTP response is left out.
fn describe_sdk_error<E, R>(error: &aws_sdk_bedrockruntime::error::SdkError<E, R>) -> String
where
    E: std::error::Error + aws_sdk_bedrockruntime::error::ProvideErrorMetadata + 'static,
    R: std::fmt::Debug,
{
    use aws_sdk_bedrockruntime::error::ProvideErrorMetadata;
    match (error.code(), error.message()) {
        (Some(code), Some(message)) => format!("{code}: {message}"),
        (Some(code), None) => code.to_string(),
        _ => aws_smithy_types::error::display::DisplayErrorContext(error).to_string(),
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
            "claude-opus-5-5",
            "claude-sonnet-5-5",
            "claude-fable-5-2",
            "claude-haiku-5-5",
        ],
        coding_model: "claude-opus-5-5",
        research_model: "claude-fable-5-2",
        chat_model: "claude-sonnet-5-5",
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
        let client = endpoint
            .auth::<BedrockAuth>()
            .ok_or_else(|| AgentLoopError::config("Bedrock provider requires BedrockAuth"))?
            .client
            .clone();
        let model_id = config.model.clone();

        let (mut system_blocks, mut bedrock_messages) = build_messages(&messages)?;
        let cache_plan = CachePlan::for_call(config);
        if let Some(plan) = &cache_plan {
            if !system_blocks.is_empty()
                && let Some(point) = plan.point()
            {
                system_blocks.push(SystemContentBlock::CachePoint(point));
            }
            plan.mark_messages(&mut bedrock_messages);
        }

        let tool_cfg = if !config.tools.is_empty() {
            let tool_point = cache_plan
                .as_ref()
                .filter(|plan| plan.tools)
                .and_then(CachePlan::point);
            Some(build_tool_config(&config.tools, tool_point)?)
        } else {
            None
        };

        let (inference_cfg, output_cfg) = super::ergo::inference(config)?;

        if config.prefer_non_streaming && !config.limits.needs_incremental_events() {
            let response = client
                .converse()
                .model_id(&model_id)
                .set_messages(Some(bedrock_messages))
                .set_system((!system_blocks.is_empty()).then_some(system_blocks))
                .set_tool_config(tool_cfg)
                .inference_config(inference_cfg)
                .set_output_config(output_cfg)
                .send()
                .await
                .map_err(|error| {
                    let msg = describe_sdk_error(&error);
                    if is_too_large(&msg) {
                        AgentLoopError::request_too_large(msg)
                    } else {
                        AgentLoopError::llm_kind(
                            LlmErrorKind::from_error_text(&msg),
                            format!("Bedrock Converse failed: {msg}"),
                        )
                    }
                })?;
            return native_converse_events(response, &model_id);
        }

        let mut req = client.converse_stream().model_id(&model_id);

        for msg in bedrock_messages {
            req = req.messages(msg);
        }

        if !system_blocks.is_empty() {
            req = req.set_system(Some(system_blocks));
        }

        if let Some(tc) = tool_cfg {
            req = req.tool_config(tc);
        }

        req = req
            .inference_config(inference_cfg)
            .set_output_config(output_cfg);

        let response = req.send().await.map_err(|e| {
            let msg = describe_sdk_error(&e);
            if is_too_large(&msg) {
                AgentLoopError::request_too_large(msg)
            } else {
                // No HTTP status at this boundary; classify the semantic
                // kind from AWS SDK exception names in the message text.
                AgentLoopError::llm_kind(
                    LlmErrorKind::from_error_text(&msg),
                    format!("Bedrock ConverseStream failed: {msg}"),
                )
            }
        })?;

        let mut event_stream = response.stream;
        let (tx, rx) =
            tokio::sync::mpsc::channel::<Result<LlmStreamEvent>>(BEDROCK_STREAM_BUFFER_SIZE);

        tokio::spawn(async move {
            let mut pending: HashMap<usize, PartialToolCall> = HashMap::new();
            // Content blocks Bedrock closed with `contentBlockStop`: a tool
            // block that never closed was cut off mid-input.
            let mut stopped: HashSet<usize> = HashSet::new();
            let mut reasoning: HashMap<usize, super::reasoning::PendingReasoning> = HashMap::new();
            let mut meta = LlmCompletionMetadata::default();

            loop {
                match event_stream.recv().await {
                    Ok(Some(event)) => match event {
                        ConverseStreamOutput::ContentBlockDelta(e) => {
                            let idx = e.content_block_index() as usize;
                            match e.delta() {
                                Some(ContentBlockDelta::Text(t)) => {
                                    if tx
                                        .send(Ok(LlmStreamEvent::TextDelta(t.clone())))
                                        .await
                                        .is_err()
                                    {
                                        return;
                                    }
                                }
                                Some(ContentBlockDelta::ToolUse(t)) => {
                                    if let Some(tc) = pending.get_mut(&idx) {
                                        tc.input_json.push_str(t.input());
                                    }
                                }
                                Some(ContentBlockDelta::ReasoningContent(delta)) => {
                                    reasoning.entry(idx).or_default().push(delta);
                                    if let aws_sdk_bedrockruntime::types::ReasoningContentBlockDelta::Text(text) = delta
                                        && tx.send(Ok(LlmStreamEvent::ReasoningDelta {
                                            delta: text.clone(), summary: false,
                                        })).await.is_err() { return; }
                                }
                                _ => {}
                            }
                        }
                        ConverseStreamOutput::ContentBlockStart(e) => {
                            let idx = e.content_block_index() as usize;
                            if let Some(ContentBlockStart::ToolUse(tu)) = e.start() {
                                pending.insert(
                                    idx,
                                    PartialToolCall {
                                        id: tu.tool_use_id().to_string(),
                                        name: tu.name().to_string(),
                                        input_json: String::new(),
                                    },
                                );
                            }
                        }
                        ConverseStreamOutput::ContentBlockStop(e) => {
                            stopped.insert(e.content_block_index() as usize);
                            if let Some(part) =
                                reasoning.remove(&(e.content_block_index() as usize))
                                && tx
                                    .send(Ok(LlmStreamEvent::ReasoningItem(part.finish())))
                                    .await
                                    .is_err()
                            {
                                return;
                            }
                        }
                        ConverseStreamOutput::MessageStop(e) => {
                            let raw = e.stop_reason().as_str();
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
                            // Emit settled tool calls now; Done is emitted on stream end.
                            if !settled.calls.is_empty()
                                && tx
                                    .send(Ok(LlmStreamEvent::ToolCalls(settled.calls)))
                                    .await
                                    .is_err()
                            {
                                return;
                            }
                        }
                        ConverseStreamOutput::Metadata(e) => {
                            // Metadata arrives after MessageStop and carries token usage.
                            if let Some(usage) = e.usage() {
                                // Converse buckets are disjoint: `inputTokens`
                                // excludes cache reads and writes.
                                let prompt = usage.input_tokens() as u32;
                                let completion = usage.output_tokens() as u32;
                                let read = usage.cache_read_input_tokens().map(|t| t as u32);
                                let write = usage.cache_write_input_tokens().map(|t| t as u32);
                                meta.prompt_tokens = Some(prompt);
                                meta.completion_tokens = Some(completion);
                                meta.cache_read_tokens = read;
                                meta.cache_creation_tokens = write;
                                meta.cache_creation_1h_tokens = usage
                                    .cache_details()
                                    .iter()
                                    .find(|detail| detail.ttl() == &CacheTtl::OneHour)
                                    .map(|detail| detail.input_tokens() as u32);
                                meta.total_tokens = Some(
                                    prompt + completion + read.unwrap_or(0) + write.unwrap_or(0),
                                );
                            }
                        }
                        _ => {} // MessageStart, Unknown: no action needed
                    },
                    Ok(None) => {
                        // Stream ended — emit Done with accumulated metadata.
                        let _ = tx.send(Ok(LlmStreamEvent::Done(Box::new(meta)))).await;
                        return;
                    }
                    Err(e) => {
                        let msg = format!("{e}");
                        let err = if is_too_large(&msg) {
                            AgentLoopError::request_too_large(msg)
                        } else {
                            AgentLoopError::llm_kind(
                                LlmErrorKind::from_error_text(&msg),
                                format!("Bedrock stream error: {e}"),
                            )
                        };
                        let _ = tx.send(Err(err)).await;
                        return;
                    }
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

// ============================================================================
// Message conversion
// ============================================================================

struct PartialToolCall {
    id: String,
    name: String,
    input_json: String,
}

fn build_messages(messages: &[Message]) -> Result<(Vec<SystemContentBlock>, Vec<BedrockMessage>)> {
    let mut system_blocks: Vec<SystemContentBlock> = Vec::new();
    let mut bedrock_messages: Vec<BedrockMessage> = Vec::new();

    let mut i = 0;
    while i < messages.len() {
        let msg = &messages[i];
        match msg.role {
            MessageRole::System => {
                match &msg.content {
                    MessageContent::Text(text) if !text.is_empty() => {
                        system_blocks.push(SystemContentBlock::Text(text.clone()));
                    }
                    MessageContent::Parts(parts) => {
                        for part in parts {
                            if let LlmContentPart::Text { text } = part
                                && !text.is_empty()
                            {
                                system_blocks.push(SystemContentBlock::Text(text.clone()));
                            }
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            MessageRole::Tool => {
                // Collect consecutive Tool messages into one User message.
                let mut tool_blocks: Vec<ContentBlock> = Vec::new();
                while i < messages.len() && messages[i].role == MessageRole::Tool {
                    let tm = &messages[i];
                    if let Some(block) = build_tool_result_block(tm) {
                        tool_blocks.push(block);
                    }
                    i += 1;
                }
                if !tool_blocks.is_empty() {
                    let m = BedrockMessage::builder()
                        .role(ConversationRole::User)
                        .set_content(Some(tool_blocks))
                        .build()
                        .map_err(|e| {
                            AgentLoopError::llm(format!("Failed to build Bedrock message: {e}"))
                        })?;
                    bedrock_messages.push(m);
                }
            }
            MessageRole::User => {
                let blocks = build_user_content(msg)?;
                if !blocks.is_empty() {
                    let m = BedrockMessage::builder()
                        .role(ConversationRole::User)
                        .set_content(Some(blocks))
                        .build()
                        .map_err(|e| {
                            AgentLoopError::llm(format!("Failed to build Bedrock message: {e}"))
                        })?;
                    bedrock_messages.push(m);
                }
                i += 1;
            }
            MessageRole::Assistant => {
                let blocks = build_assistant_content(msg);
                if !blocks.is_empty() {
                    let m = BedrockMessage::builder()
                        .role(ConversationRole::Assistant)
                        .set_content(Some(blocks))
                        .build()
                        .map_err(|e| {
                            AgentLoopError::llm(format!("Failed to build Bedrock message: {e}"))
                        })?;
                    bedrock_messages.push(m);
                }
                i += 1;
            }
        }
    }

    let bedrock_messages = merge_consecutive_same_role(bedrock_messages);
    Ok((system_blocks, bedrock_messages))
}

fn build_user_content(msg: &Message) -> Result<Vec<ContentBlock>> {
    let mut blocks = Vec::new();
    match &msg.content {
        MessageContent::Text(text) => {
            if !text.is_empty() {
                blocks.push(ContentBlock::Text(text.clone()));
            }
        }
        MessageContent::Parts(parts) => {
            for part in parts {
                match part {
                    LlmContentPart::Text { text } => {
                        if !text.is_empty() {
                            blocks.push(ContentBlock::Text(text.clone()));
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
                    // `LlmContentPart` is `#[non_exhaustive]`: a part this build
                    // does not know is skipped rather than failing the request.
                    _ => {}
                }
            }
        }
    }
    Ok(blocks)
}

fn build_assistant_content(msg: &Message) -> Vec<ContentBlock> {
    let mut blocks: Vec<_> = msg
        .reasoning
        .iter()
        .filter_map(super::reasoning::replay)
        .collect();

    match &msg.content {
        MessageContent::Text(text) if !text.is_empty() => {
            blocks.push(ContentBlock::Text(text.clone()));
        }
        MessageContent::Parts(parts) => {
            for part in parts {
                if let LlmContentPart::Text { text } = part
                    && !text.is_empty()
                {
                    blocks.push(ContentBlock::Text(text.clone()));
                }
            }
        }
        _ => {}
    }

    if let Some(calls) = &msg.tool_calls {
        for call in calls {
            let input_doc = json_to_document(call.arguments.clone());
            match ToolUseBlock::builder()
                .tool_use_id(&call.id)
                .name(&call.name)
                .input(input_doc)
                .build()
            {
                Ok(tu) => blocks.push(ContentBlock::ToolUse(tu)),
                Err(e) => warn!("Failed to build tool use block: {e}"),
            }
        }
    }

    blocks
}

fn build_tool_result_block(msg: &Message) -> Option<ContentBlock> {
    let tool_call_id = msg.tool_call_id.as_deref().unwrap_or("");
    if tool_call_id.is_empty() {
        warn!("Tool message is missing tool_call_id; skipping tool result block");
        return None;
    }
    let text = msg.content.to_text();

    let mut builder = ToolResultBlock::builder()
        .tool_use_id(tool_call_id)
        .content(ToolResultContentBlock::Text(text));
    // Images and PDFs a tool returned (a screenshot, an attachment
    // `read_file` reopened) go in as native blocks, not dropped.
    if let MessageContent::Parts(parts) = &msg.content {
        for part in parts {
            let block = match part {
                LlmContentPart::Image { url } => parse_image_url(url),
                LlmContentPart::File { url, filename } => parse_file_url(url, filename.as_deref()),
                _ => None,
            };
            match block {
                Some(ContentBlock::Image(image)) => {
                    builder = builder.content(ToolResultContentBlock::Image(image));
                }
                Some(ContentBlock::Document(document)) => {
                    builder = builder.content(ToolResultContentBlock::Document(document));
                }
                _ => {}
            }
        }
    }
    match builder.build() {
        Ok(tr) => Some(ContentBlock::ToolResult(tr)),
        Err(e) => {
            warn!("Failed to build tool result block: {e}");
            None
        }
    }
}

/// Merge consecutive messages with the same role.
/// Bedrock requires strictly alternating User/Assistant messages.
fn merge_consecutive_same_role(messages: Vec<BedrockMessage>) -> Vec<BedrockMessage> {
    let mut result: Vec<BedrockMessage> = Vec::new();
    for msg in messages {
        if let Some(last) = result.last()
            && last.role == msg.role
        {
            let last_idx = result.len() - 1;
            let prev = result.swap_remove(last_idx);
            let mut combined_content = prev.content.clone();
            combined_content.extend(msg.content.clone());
            match BedrockMessage::builder()
                .role(prev.role.clone())
                .set_content(Some(combined_content))
                .build()
            {
                Ok(merged) => {
                    result.push(merged);
                    continue;
                }
                Err(_) => {
                    // Fall through: re-insert both
                    result.push(prev);
                }
            }
        }
        result.push(msg);
    }
    result
}

// ============================================================================
// Tool configuration
// ============================================================================

fn build_tool_config(
    tools: &[ToolDefinition],
    cache_point: Option<CachePointBlock>,
) -> Result<ToolConfiguration> {
    let mut tool_list = Vec::new();
    for tool in tools {
        let schema_doc = json_to_document(tool.parameters_for_model());
        let spec = ToolSpecification::builder()
            .name(tool.name())
            .description(tool.description())
            .input_schema(ToolInputSchema::Json(schema_doc))
            .build()
            .map_err(|e| AgentLoopError::llm(format!("Failed to build tool spec: {e}")))?;
        tool_list.push(Tool::ToolSpec(spec));
    }
    tool_list.extend(cache_point.map(Tool::CachePoint));
    ToolConfiguration::builder()
        .set_tools(Some(tool_list))
        .build()
        .map_err(|e| AgentLoopError::llm(format!("Failed to build tool config: {e}")))
}

// ============================================================================
// Image parsing
// ============================================================================

fn parse_image_url(url: &str) -> Option<ContentBlock> {
    if !url.starts_with("data:") {
        warn!("HTTP image URLs are not supported by Bedrock ConverseStream (use base64 data URLs)");
        return None;
    }

    let rest = url.strip_prefix("data:")?;
    let (mime_b64, data) = rest.split_once(',')?;
    let mime = mime_b64.split(';').next()?;

    let bytes = BASE64_STANDARD.decode(data).ok()?;
    let format = match mime {
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/png" => ImageFormat::Png,
        "image/gif" => ImageFormat::Gif,
        "image/webp" => ImageFormat::Webp,
        other => {
            warn!("Unsupported image MIME type for Bedrock: {other}; skipping");
            return None;
        }
    };

    let source = ImageSource::Bytes(aws_sdk_bedrockruntime::primitives::Blob::new(bytes));
    let image_block = ImageBlock::builder()
        .format(format)
        .source(source)
        .build()
        .ok()?;

    Some(ContentBlock::Image(image_block))
}

fn parse_file_url(url: &str, filename: Option<&str>) -> Option<ContentBlock> {
    if !url.starts_with("data:") {
        warn!("HTTP file URLs are not supported by Bedrock ConverseStream (use base64 data URLs)");
        return None;
    }

    let rest = url.strip_prefix("data:")?;
    let (mime_b64, data) = rest.split_once(',')?;
    let mime = mime_b64.split(';').next()?;

    // Bedrock Converse documents only supports PDF for the document block.
    if mime != "application/pdf" {
        warn!("Unsupported file MIME type for Bedrock document: {mime}; skipping");
        return None;
    }

    let bytes = BASE64_STANDARD.decode(data).ok()?;
    let name = sanitize_document_name(filename);

    let source = DocumentSource::Bytes(aws_sdk_bedrockruntime::primitives::Blob::new(bytes));
    let document_block = DocumentBlock::builder()
        .format(DocumentFormat::Pdf)
        .name(name)
        .source(source)
        .build()
        .ok()?;

    Some(ContentBlock::Document(document_block))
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
// JSON → aws_smithy_types::Document conversion
// ============================================================================

fn json_to_document(value: Value) -> Document {
    match value {
        Value::Null => Document::Null,
        Value::Bool(b) => Document::Bool(b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if i >= 0 {
                    Document::Number(aws_smithy_types::Number::PosInt(i as u64))
                } else {
                    Document::Number(aws_smithy_types::Number::NegInt(i))
                }
            } else if let Some(u) = n.as_u64() {
                // THREAT[TM-TOOL-039]: identifiers above i64::MAX must not round through f64.
                Document::Number(aws_smithy_types::Number::PosInt(u))
            } else if let Some(f) = n.as_f64() {
                Document::Number(aws_smithy_types::Number::Float(f))
            } else {
                Document::Null
            }
        }
        Value::String(s) => Document::String(s),
        Value::Array(arr) => Document::Array(arr.into_iter().map(json_to_document).collect()),
        Value::Object(obj) => Document::Object(
            obj.into_iter()
                .map(|(k, v)| (k, json_to_document(v)))
                .collect(),
        ),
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

fn is_too_large(msg: &str) -> bool {
    let lower = msg.to_lowercase();
    lower.contains("too long")
        || lower.contains("too large")
        || lower.contains("context length")
        || lower.contains("maximum tokens")
        || lower.contains("input is too long")
        || lower.contains("prompt is too long")
}

// ============================================================================
// Tests
// ============================================================================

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
    #[test]
    fn tool_result_carries_images_and_pdfs() {
        let mut msg = super::Message::text(super::MessageRole::Tool, "");
        msg.tool_call_id = Some("call".into());
        msg.content = super::MessageContent::Parts(vec![
            super::LlmContentPart::text("read report.pdf"),
            super::LlmContentPart::file("data:application/pdf;base64,JVBERi0=", None),
            super::LlmContentPart::Image {
                url: "data:image/png;base64,iVBORw0KGgo=".into(),
            },
        ]);

        let Some(super::ContentBlock::ToolResult(result)) = super::build_tool_result_block(&msg)
        else {
            panic!("expected a tool result block");
        };

        let content = result.content();
        assert_eq!(content.len(), 3);
        assert!(content[0].is_text());
        assert!(content[1].is_document());
        assert!(content[2].is_image());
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

        // A `tool_use` stop: every call parses except the cut body.
        let settled = super::settle_tool_calls(pending(), &stopped, "tool_use");
        let ids: Vec<_> = settled.calls.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["closed", "no_args", "open_parses"]);
        assert_eq!(settled.calls[1].arguments, serde_json::json!({}));
        assert_eq!((settled.dropped, settled.truncated_executed), (1, 0));

        // `max_tokens`: only closed blocks run; open ones are dropped even
        // when their partial input happens to parse.
        let settled = super::settle_tool_calls(pending(), &stopped, "max_tokens");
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

    use super::*;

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
        // Never the raw `max_tokens`: usage tracking and OTel key on `length`.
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
            arguments: serde_json::json!({"path":"a"}),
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
                SystemContentBlock::Text("A".into()),
                SystemContentBlock::Text("B".into()),
                SystemContentBlock::Text("C".into())
            ]
        );
        let message = |role, content| {
            BedrockMessage::builder()
                .role(role)
                .set_content(Some(content))
                .build()
                .unwrap()
        };
        assert_eq!(
            messages,
            vec![
                message(
                    ConversationRole::User,
                    vec![
                        ContentBlock::Text("hello".into()),
                        ContentBlock::Text("world".into())
                    ]
                ),
                message(
                    ConversationRole::Assistant,
                    vec![
                        ContentBlock::Text("calling".into()),
                        ContentBlock::ToolUse(
                            ToolUseBlock::builder()
                                .tool_use_id("call-one")
                                .name("inspect")
                                .input(Document::Object(HashMap::from([(
                                    "path".into(),
                                    Document::String("a".into())
                                )])))
                                .build()
                                .unwrap()
                        )
                    ]
                ),
                message(
                    ConversationRole::User,
                    vec![
                        ContentBlock::ToolResult(
                            ToolResultBlock::builder()
                                .tool_use_id("call-one")
                                .content(ToolResultContentBlock::Text("result-one".into()))
                                .build()
                                .unwrap()
                        ),
                        ContentBlock::ToolResult(
                            ToolResultBlock::builder()
                                .tool_use_id("call-two")
                                .content(ToolResultContentBlock::Text("result-two".into()))
                                .build()
                                .unwrap()
                        ),
                        ContentBlock::Text("follow-up".into())
                    ]
                ),
                message(
                    ConversationRole::Assistant,
                    vec![ContentBlock::Text("done".into())]
                ),
                message(
                    ConversationRole::User,
                    vec![ContentBlock::Text("last".into())]
                ),
            ]
        );
        assert_eq!(build_messages(&[]).unwrap(), (vec![], vec![]));
    }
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
        let client = Client::from_conf(
            BedrockConfigBuilder::new()
                .behavior_version(BehaviorVersion::latest())
                .region(Region::new("us-east-1"))
                .credentials_provider(Credentials::new(
                    "synthetic-access",
                    "synthetic-secret",
                    Some("synthetic-session".into()),
                    None,
                    "test",
                ))
                .endpoint_url(server.uri())
                .build(),
        );
        let service = everruns_contracts::Provider::new("bedrock", BedrockChatDriver::new())
            .auth(BedrockAuth { client });
        let arguments = serde_json::json!({"values":[null,true,"hé🙂",42,-1,1.5,18446744073709551615_u64],"nested":{"id":9223372036854775809_u64}});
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
        assert_eq!(
            requests[0]
                .headers
                .get("x-amz-security-token")
                .unwrap()
                .to_str()
                .unwrap(),
            "synthetic-session"
        );
        assert!(
            requests[0]
                .headers
                .get("authorization")
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("AWS4-HMAC-SHA256 Credential=synthetic-access/")
        );
        assert_eq!(
            requests[0].body_json::<Value>().unwrap(),
            serde_json::json!({"messages":[{"role":"assistant","content":[{"toolUse":{"toolUseId":"exact-id","name":"inspect","input":arguments}}]}],"inferenceConfig":{"temperature":0.25,"maxTokens":32}})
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
                    .insert_header("x-amzn-errortype", "AccessDeniedException")
                    .insert_header("content-type", "application/json")
                    .set_body_json(serde_json::json!({
                        "message": "User is not authorized to perform: bedrock:InvokeModelWithResponseStream"
                    })),
            )
            .mount(&server)
            .await;
        let client = Client::from_conf(
            BedrockConfigBuilder::new()
                .behavior_version(BehaviorVersion::latest())
                .region(Region::new("us-east-1"))
                .credentials_provider(Credentials::new("a", "s", None, None, "test"))
                .endpoint_url(server.uri())
                .build(),
        );
        let service = everruns_contracts::Provider::new("bedrock", BedrockChatDriver::new())
            .auth(BedrockAuth { client });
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
        assert!(!error.contains("raw:"), "raw HTTP response leaked: {error}");
    }

    #[test]
    fn file_pdf_builds_document_block() {
        use aws_sdk_bedrockruntime::types::{ContentBlock, DocumentFormat};
        let msg = Message::parts(
            MessageRole::User,
            vec![LlmContentPart::File {
                url: "data:application/pdf;base64,JVBERi0=".into(),
                filename: Some("report.pdf".into()),
            }],
        );
        let blocks = build_user_content(&msg).unwrap();
        assert_eq!(blocks.len(), 1);
        match &blocks[0] {
            ContentBlock::Document(doc) => {
                assert_eq!(doc.format, DocumentFormat::Pdf);
                assert_eq!(doc.name, "report");
            }
            other => panic!("expected document block, got {:?}", other),
        }
    }
}
