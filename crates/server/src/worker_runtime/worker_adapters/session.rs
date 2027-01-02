//! Session-scoped store and event adapters.
use super::*;

// --- Session-scoped trait impls ---

#[async_trait]
impl<A: WorkerAdapters> crate::worker_runtime::core::MessageRetriever for SessionAdapter<A> {
    async fn get(
        &self,
        session_id: SessionId,
        message_id: MessageId,
    ) -> Result<Option<RuntimeMessage>> {
        self.adapters
            .get_message(session_id.uuid(), message_id.uuid())
            .await
    }

    async fn load(&self, session_id: SessionId) -> Result<Vec<RuntimeMessage>> {
        self.adapters.load_messages(session_id.uuid()).await
    }

    async fn load_filtered(
        &self,
        query: crate::worker_runtime::core::MessageQuery,
    ) -> Result<Vec<RuntimeMessage>> {
        Ok(self.adapters.load_message_history(query).await?.messages)
    }

    async fn load_filtered_history(
        &self,
        query: crate::worker_runtime::core::MessageQuery,
    ) -> Result<crate::worker_runtime::core::MessageHistory> {
        self.adapters.load_message_history(query).await
    }
}

#[async_trait]
impl<A: WorkerAdapters> crate::worker_runtime::core::event_emitter::EventEmitter
    for SessionAdapter<A>
{
    fn turn_causal_context(
        &self,
        context: &crate::worker_runtime::core::events::EventContext,
    ) -> crate::worker_runtime::core::causal::CausalContext {
        self.causal_trace
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .filter(|(turn, _)| Some(*turn) == context.turn_id)
            .map(|(_, metadata)| {
                crate::worker_runtime::core::causal::CausalContext::from_turn_metadata(Some(
                    metadata,
                ))
            })
            .unwrap_or_default()
    }
    fn restore_turn_context(
        &self,
        context: &crate::worker_runtime::core::events::EventContext,
        metadata: Option<&serde_json::Value>,
    ) {
        if let (Some(turn), Some(value)) = (
            context.turn_id,
            metadata.and_then(|m| m.get(crate::worker_runtime::core::causal::TURN_TRACEPARENT_KEY)),
        ) && !crate::worker_runtime::core::causal::CausalContext::from_turn_metadata(metadata)
            .is_empty()
        {
            *self
                .causal_trace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((
                turn,
                serde_json::json!({crate::worker_runtime::core::causal::TURN_TRACEPARENT_KEY:value}),
            ));
        }
    }

    async fn emit(&self, mut request: EventRequest) -> Result<Event> {
        if let Some(extra) = &self.event_metadata {
            let mut metadata = request
                .metadata
                .take()
                .and_then(|value| value.as_object().cloned())
                .unwrap_or_default();
            for (key, value) in extra {
                metadata.entry(key.clone()).or_insert_with(|| value.clone());
            }
            request.metadata = Some(serde_json::Value::Object(metadata));
        }
        if let Some((turn, metadata)) = self
            .causal_trace
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            && Some(*turn) == request.context.turn_id
        {
            let object = request
                .metadata
                .get_or_insert_with(|| serde_json::json!({}));
            if let Some(object) = object.as_object_mut() {
                object.insert(
                    crate::worker_runtime::core::causal::TURN_TRACEPARENT_KEY.into(),
                    metadata[crate::worker_runtime::core::causal::TURN_TRACEPARENT_KEY].clone(),
                );
            }
        }
        let event = if let Some(fence) = &self.fence {
            let provisional = Event {
                id: everruns_contracts::typed_id::EventId::new(),
                event_type: request.event_type.clone(),
                ts: request.ts,
                session_id: request.session_id,
                context: request.context.clone(),
                data: request.data.clone(),
                metadata: request.metadata.clone(),
                tags: request.tags.clone(),
                sequence: None,
            };
            let stored = self.adapters.emit_events_fenced(vec![request], fence).await;
            fence.observe(&stored);
            stored?.unwrap_or(provisional)
        } else {
            self.adapters.emit_event(request).await?
        };
        if event.event_type == crate::worker_runtime::core::events::TURN_STARTED {
            self.restore_turn_context(&event.context, event.metadata.as_ref());
        }
        Ok(event)
    }
}

#[async_trait]
impl<A: WorkerAdapters> crate::worker_runtime::core::session_files::SessionFileSystem
    for SessionAdapter<A>
{
    fn session_scoped_path(&self, path: &str) -> bool {
        everruns_contracts::knowledge::is_mount(path)
    }

    async fn read_file(&self, session_id: SessionId, path: &str) -> Result<Option<SessionFile>> {
        let org_id = self.require_org("read_file")?;
        self.adapters
            .read_file(org_id, session_id.uuid(), path)
            .await
    }

    async fn write_file(
        &self,
        session_id: SessionId,
        path: &str,
        content: &str,
        encoding: &str,
    ) -> Result<SessionFile> {
        let org_id = self.require_org("write_file")?;
        self.adapters
            .write_file(org_id, session_id.uuid(), path, content, encoding)
            .await
    }

    async fn create_file_if_absent(
        &self,
        session: SessionId,
        path: &str,
        content: &str,
    ) -> Result<bool> {
        self.adapters
            .create_memory_artifact(
                self.require_org("create_memory_artifact")?,
                session.uuid(),
                path,
                content,
            )
            .await
    }
    async fn dreaming_scope(
        &self,
        session_id: SessionId,
        mount: &str,
    ) -> Result<Option<crate::worker_runtime::core::dreaming::DreamMemoryScope>> {
        self.adapters
            .dreaming_scope(
                self.require_org("dreaming_scope")?,
                session_id.uuid(),
                mount,
            )
            .await
    }
    async fn write_file_if_content_matches(
        &self,
        session_id: SessionId,
        path: &str,
        expected_content: &str,
        expected_encoding: &str,
        content: &str,
        encoding: &str,
    ) -> Result<Option<SessionFile>> {
        let org_id = self.require_org("write_file_if_content_matches")?;
        self.adapters
            .write_file_if_content_matches(
                org_id,
                session_id.uuid(),
                path,
                expected_content,
                expected_encoding,
                content,
                encoding,
            )
            .await
    }

    async fn delete_file(
        &self,
        session_id: SessionId,
        path: &str,
        recursive: bool,
    ) -> Result<bool> {
        let org_id = self.require_org("delete_file")?;
        self.adapters
            .delete_file(org_id, session_id.uuid(), path, recursive)
            .await
    }

    async fn list_directory(&self, session_id: SessionId, path: &str) -> Result<Vec<FileInfo>> {
        let org_id = self.require_org("list_directory")?;
        self.adapters
            .list_directory(org_id, session_id.uuid(), path)
            .await
    }

    async fn list_tree(&self, session_id: SessionId, path: &str) -> Result<Option<Vec<FileInfo>>> {
        let org_id = self.require_org("list_tree")?;
        self.adapters
            .list_tree(org_id, session_id.uuid(), path)
            .await
    }

    async fn stat_file(&self, session_id: SessionId, path: &str) -> Result<Option<FileStat>> {
        let org_id = self.require_org("stat_file")?;
        self.adapters
            .stat_file(org_id, session_id.uuid(), path)
            .await
    }

    async fn grep_files(
        &self,
        session_id: SessionId,
        pattern: &str,
        path_pattern: Option<&str>,
    ) -> Result<Vec<GrepMatch>> {
        let org_id = self.require_org("grep_files")?;
        self.adapters
            .grep_files(org_id, session_id.uuid(), pattern, path_pattern)
            .await
    }

    async fn grep_files_with_options(
        &self,
        session_id: SessionId,
        pattern: &str,
        options: &GrepOptions,
    ) -> Result<GrepSearchResult> {
        let org_id = self.require_org("grep_files_with_options")?;
        self.adapters
            .grep_files_with_options(org_id, session_id.uuid(), pattern, options)
            .await
    }

    async fn create_directory(&self, session_id: SessionId, path: &str) -> Result<FileInfo> {
        let org_id = self.require_org("create_directory")?;
        self.adapters
            .create_directory(org_id, session_id.uuid(), path)
            .await
    }

    fn is_mount_resolver(&self) -> bool {
        false
    }
}
