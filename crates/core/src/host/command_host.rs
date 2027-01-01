//! Store-backed command context and completion implementation.

use everruns_contracts::error_causes::WithCauses as _;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;

use crate::command_completion_usage::CompletionUsage;
use crate::{event_emitter::EventEmitter, events::EventContext};

use crate::capabilities::CapabilityRegistry;
use crate::command_host::{
    CommandHost, CommandTurnContext, SessionCompletion, SessionCompletionError,
    SessionCompletionRequest, SessionCompletionStream,
};
use crate::execution_loading::{AgentStore, HarnessStore, SessionStore};
use crate::file_services::{FileResolver, ResolvedFile};
use crate::image_services::{ImageResolver, ResolvedImage};
use crate::message::{Controls, RuntimeMessage, RuntimeMessageRole, patch_dangling_tool_calls};
use crate::message_retriever::MessageRetriever;
use crate::provider_resolution::ProviderStore;
use crate::runtime_context::{AssembledTurnContext, ResolvedModelExecution};
use crate::session_files::SessionFileSystem;
use everruns_contracts::driver_registry::{
    ChatDriver, DriverRegistry, LlmCallConfig, Message, MessageRole, ToolSearchConfig,
};
use everruns_contracts::error::{AgentLoopError, LlmErrorKind, Result};
use everruns_contracts::runtime_provider::ProviderEndpoint;
use everruns_contracts::typed_id::SessionId;
use everruns_contracts::user_facing_error::UserFacingErrorContext;

use crate::host::runtime_context::{inspect_turn_context_for_session, resolve_model_execution};

/// Store-backed [`CommandHost`] shared by embedded and durable hosts.
///
/// One instance is built per command dispatch. Its assembled context is
/// memoized so `turn_context()` and completion share one store resolution.
pub struct StoreCommandHost {
    dreaming: Option<Arc<dyn super::dreaming::DreamingCommand>>,
    session_id: SessionId,
    harness_store: Arc<dyn HarnessStore>,
    agent_store: Arc<dyn AgentStore>,
    session_store: Arc<dyn SessionStore>,
    message_retriever: Arc<dyn MessageRetriever>,
    provider_store: Arc<dyn ProviderStore>,
    capability_registry: CapabilityRegistry,
    driver_registry: DriverRegistry,
    image_resolver: Option<Arc<dyn ImageResolver>>,
    file_resolver: Option<Arc<dyn FileResolver>>,
    file_store: Option<Arc<dyn SessionFileSystem>>,
    assembled: tokio::sync::OnceCell<AssembledTurnContext>,
    usage_emitter: Option<Arc<dyn EventEmitter>>,
    usage_context: EventContext,
}

impl StoreCommandHost {
    /// Construct a command host from org-scoped runtime stores and registries.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session_id: SessionId,
        harness_store: Arc<dyn HarnessStore>,
        agent_store: Arc<dyn AgentStore>,
        session_store: Arc<dyn SessionStore>,
        message_retriever: Arc<dyn MessageRetriever>,
        provider_store: Arc<dyn ProviderStore>,
        capability_registry: CapabilityRegistry,
        driver_registry: DriverRegistry,
    ) -> Self {
        Self {
            dreaming: None,
            session_id,
            harness_store,
            agent_store,
            session_store,
            message_retriever,
            provider_store,
            capability_registry,
            driver_registry,
            image_resolver: None,
            file_resolver: None,
            file_store: None,
            assembled: tokio::sync::OnceCell::new(),
            usage_emitter: None,
            usage_context: EventContext::empty(),
        }
    }

    pub fn with_dreaming(mut self, command: Arc<dyn super::dreaming::DreamingCommand>) -> Self {
        self.dreaming = Some(command);
        self
    }

    /// Resolve `image_file` references for provider conversion.
    pub fn with_image_resolver(mut self, image_resolver: Arc<dyn ImageResolver>) -> Self {
        self.image_resolver = Some(image_resolver);
        self
    }

    pub fn with_file_resolver(mut self, file_resolver: Arc<dyn FileResolver>) -> Self {
        self.file_resolver = Some(file_resolver);
        self
    }

    /// Supply the session filesystem used by dynamic prompt capabilities.
    pub fn with_file_store(mut self, file_store: Arc<dyn SessionFileSystem>) -> Self {
        self.file_store = Some(file_store);
        self
    }

    /// Seed a context already assembled by the dispatching host.
    pub fn with_assembled_context(mut self, assembled: AssembledTurnContext) -> Self {
        self.assembled = tokio::sync::OnceCell::new_with(Some(assembled));
        self
    }

    /// Meter completions through the host's canonical usage event path.
    /// The context comes from the executing host, never caller metadata.
    /// Engine and server hosts install this sink; separately constructed hosts
    /// must opt in to retain completion usage.
    pub fn with_usage_emitter(
        mut self,
        emitter: Arc<dyn EventEmitter>,
        context: EventContext,
    ) -> Self {
        self.usage_emitter = Some(emitter);
        self.usage_context = context;
        self
    }

    fn usage_recorder(&self, prepared: &PreparedCompletion) -> Option<CompletionUsage> {
        Some(CompletionUsage {
            emitter: self.usage_emitter.clone()?,
            session: self.session_id,
            context: self.usage_context.clone(),
            model: prepared.llm_config.model.clone(),
            provider: prepared.provider_type.clone(),
            provider_id: prepared.provider_id.clone(),
            purpose: prepared
                .llm_config
                .metadata
                .get("purpose")
                .cloned()
                .unwrap_or_else(|| "session_completion".into()),
            started: everruns_contracts::rt::Instant::now(),
            operation: Uuid::now_v7(),
        })
    }

    async fn assembled(&self) -> Result<&AssembledTurnContext> {
        self.assembled
            .get_or_try_init(|| async {
                inspect_turn_context_for_session(
                    self.harness_store.as_ref(),
                    self.agent_store.as_ref(),
                    self.session_store.as_ref(),
                    self.message_retriever.as_ref(),
                    self.provider_store.as_ref(),
                    &self.capability_registry,
                    &self.driver_registry,
                    self.session_id,
                    &[],
                    self.file_store.clone(),
                    // Introspection path; see the note in runtime.rs.
                    None,
                )
                .await
            })
            .await
    }

    async fn resolve_images(&self, messages: &[RuntimeMessage]) -> HashMap<Uuid, ResolvedImage> {
        let Some(resolver) = &self.image_resolver else {
            return HashMap::new();
        };
        let image_ids: HashSet<Uuid> = messages
            .iter()
            .flat_map(crate::llm_conversions::extract_image_file_ids)
            .collect();
        let mut resolved = HashMap::new();
        for image_id in image_ids {
            if let Ok(Some(image)) = resolver.resolve_image(image_id).await {
                resolved.insert(image_id, image);
            }
        }
        resolved
    }

    async fn resolve_files(&self, messages: &[RuntimeMessage]) -> HashMap<Uuid, ResolvedFile> {
        let Some(resolver) = &self.file_resolver else {
            return HashMap::new();
        };
        let file_ids: HashSet<Uuid> = messages
            .iter()
            .flat_map(crate::llm_conversions::extract_file_ids)
            .collect();
        match resolver
            .resolve_files(&file_ids.into_iter().collect::<Vec<_>>())
            .await
        {
            Ok(map) => map,
            Err(e) => {
                tracing::warn!(error = %e.with_causes(), "Failed to resolve file attachments");
                HashMap::new()
            }
        }
    }

    async fn resolve_completion_model(
        &self,
        controls: Option<&Controls>,
        assembled: &AssembledTurnContext,
    ) -> std::result::Result<ResolvedModelExecution, SessionCompletionError> {
        let requested = controls.and_then(|controls| controls.model_id);
        if requested.is_none() || requested == assembled.resolved_model_id {
            return Ok(assembled.model.clone());
        }
        let model_id = requested.expect("checked above");
        let spec = self
            .provider_store
            .get_model_spec(model_id)
            .await
            .map_err(SessionCompletionError::InvalidRequest)?
            .ok_or_else(|| {
                SessionCompletionError::InvalidRequest(AgentLoopError::config(format!(
                    "Model not found: {model_id}"
                )))
            })?;
        let error_context = UserFacingErrorContext::default()
            .with_provider(spec.provider.to_string())
            .with_model_id(spec.model.clone());
        resolve_model_execution(self.provider_store.as_ref(), &self.driver_registry, spec)
            .await
            .map_err(|error| SessionCompletionError::Completion {
                error,
                context: Box::new(error_context),
            })
    }

    async fn prepare_completion(
        &self,
        request: SessionCompletionRequest,
    ) -> std::result::Result<PreparedCompletion, SessionCompletionError> {
        // THREAT[TM-LLM-053]: caller metadata is bounded and can never
        // stand in for the authority-owned correlation keys.
        request
            .validate_metadata()
            .map_err(SessionCompletionError::InvalidRequest)?;
        let assembled = self
            .assembled()
            .await
            .map_err(SessionCompletionError::InvalidRequest)?;
        let model = self
            .resolve_completion_model(request.controls.as_ref(), assembled)
            .await?;
        let context = UserFacingErrorContext::default()
            .with_provider(model.provider_type.to_string())
            .with_model_id(model.model.clone());
        let messages = patch_dangling_tool_calls(&request.messages);
        let resolved_images = self.resolve_images(&messages).await;
        let resolved_files = self.resolve_files(&messages).await;
        let mut llm_messages: Vec<Message> = request
            .system_prompts
            .iter()
            .filter(|prompt| !prompt.is_empty())
            .map(|prompt| Message::text(MessageRole::System, prompt.clone()))
            .collect();
        for message in &messages {
            let mut llm_message = crate::llm_conversions::llm_message_from_message_with_attachments(
                message,
                &resolved_images,
                &resolved_files,
            );
            if message.role == RuntimeMessageRole::User
                && let Some(actor) = &message.external_actor
            {
                llm_message.prepend_text_prefix(&format!("[{}] ", actor.speaker_label()));
            }
            llm_messages.push(llm_message);
        }
        let mut builder =
            crate::llm_conversions::llm_call_config_builder_from_agent(&assembled.turn_agent)
                .model(&model.model)
                .tools(vec![])
                .tool_search(ToolSearchConfig {
                    enabled: false,
                    threshold: usize::MAX,
                })
                .previous_response_id(None)
                .metadata(crate::command_host::completion_metadata(
                    &assembled.embedder_metadata,
                    &request.metadata,
                    self.session_id,
                ));
        if let Some(effort) = request
            .controls
            .as_ref()
            .and_then(|controls| controls.reasoning.as_ref())
            .and_then(|reasoning| reasoning.effort)
        {
            builder = builder.reasoning_effort(effort);
        }
        Ok(PreparedCompletion {
            llm_messages,
            llm_config: builder.build(),
            driver: model.driver,
            context,
            provider_type: model.provider_type,
            provider_id: model.provider.to_string(),
        })
    }
}

struct PreparedCompletion {
    llm_messages: Vec<Message>,
    llm_config: LlmCallConfig,
    driver: Arc<dyn ChatDriver>,
    context: UserFacingErrorContext,
    provider_type: everruns_contracts::DriverId,
    provider_id: String,
}

#[async_trait]
impl CommandHost for StoreCommandHost {
    async fn dreaming_proposals(&self, accept: bool, discard: bool) -> Result<String> {
        self.dreaming
            .as_ref()
            .ok_or_else(|| AgentLoopError::config("dreaming review unavailable"))?
            .proposals(accept, discard)
            .await
    }

    async fn dream(&self) -> Result<bool> {
        match &self.dreaming {
            Some(c) => c.enqueue().await,
            None => Err(AgentLoopError::config(
                "dreaming is unavailable on this host",
            )),
        }
    }

    async fn turn_context(&self) -> Result<CommandTurnContext> {
        let assembled = self.assembled().await?;
        Ok(CommandTurnContext {
            session_id: assembled.snapshot.session_id,
            messages: assembled.messages.clone(),
            system_prompt: assembled.turn_agent.system_prompt.clone(),
            model: assembled.model.model.clone(),
            provider_type: assembled.model.provider_type.to_string(),
            resolved_locale: assembled.resolved_locale.clone(),
        })
    }

    async fn completion(
        &self,
        request: SessionCompletionRequest,
    ) -> std::result::Result<SessionCompletion, SessionCompletionError> {
        let prepared = self.prepare_completion(request).await?;
        let usage = self.usage_recorder(&prepared);
        let completion_error = |error: AgentLoopError| SessionCompletionError::Completion {
            error,
            context: Box::new(prepared.context.clone()),
        };
        let response = prepared
            .driver
            .chat_completion(
                &ProviderEndpoint::default(),
                prepared.llm_messages,
                &prepared.llm_config,
            )
            .await;
        if let Some(usage) = usage {
            usage
                .record(
                    response.as_ref().ok().map(|response| &response.metadata),
                    false,
                )
                .await
                .map_err(SessionCompletionError::InvalidRequest)?;
        }
        let response = response.map_err(&completion_error)?;
        let text = response.text.trim().to_string();
        if text.is_empty() {
            return Err(completion_error(AgentLoopError::llm_kind(
                LlmErrorKind::MalformedResponse,
                "session completion returned an empty response",
            )));
        }
        Ok(SessionCompletion { text })
    }

    async fn completion_stream(
        &self,
        request: SessionCompletionRequest,
    ) -> std::result::Result<SessionCompletionStream, SessionCompletionError> {
        let prepared = self.prepare_completion(request).await?;
        let usage = self.usage_recorder(&prepared);
        let events = prepared
            .driver
            .chat_completion_stream(
                &ProviderEndpoint::default(),
                prepared.llm_messages,
                &prepared.llm_config,
            )
            .await;
        if events.is_err()
            && let Some(usage) = &usage
        {
            usage
                .record(None, true)
                .await
                .map_err(SessionCompletionError::InvalidRequest)?;
        }
        let events = events.map_err(|error| SessionCompletionError::Completion {
            error,
            context: Box::new(prepared.context.clone()),
        })?;
        let events = match usage {
            Some(usage) => usage.stream(events),
            None => events,
        };
        Ok(SessionCompletionStream {
            events,
            context: prepared.context,
        })
    }
}
