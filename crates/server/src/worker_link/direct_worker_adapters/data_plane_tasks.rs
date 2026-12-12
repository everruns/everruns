//! The external maintenance host's generic task registry. The session's
//! canonical tasks stay on its shard; v1 uses the unchanged local registry.
use super::*;
use everruns_contracts::session_commands::{TASK_STATE, TaskStateRequest as Request};
use everruns_core::session_task::*;
pub(super) struct ExternalTasks {
    pub db: Arc<StorageBackend>,
    pub org: i64,
    pub local: Arc<dyn SessionTaskRegistry>,
}
impl ExternalTasks {
    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        session: SessionId,
        request: Request,
    ) -> Result<Option<T>> {
        let Some(plane) = crate::domains::data_plane::session_plane::SessionPlane::of(
            &self.db, self.org, session,
        )
        .await
        .map_err(|error| store_error(error.to_string()))?
        else {
            return Ok(None);
        };
        let value = plane
            .command(
                &TASK_STATE,
                &serde_json::to_value(request).map_err(|error| store_error(error.to_string()))?,
            )
            .await
            .map_err(|error| store_error(error.to_string()))?;
        serde_json::from_value(value)
            .map(Some)
            .map_err(|_| store_error("invalid external task registry answer"))
    }
}
#[async_trait]
impl SessionTaskRegistry for ExternalTasks {
    async fn create(&self, input: CreateSessionTask) -> Result<SessionTask> {
        if let Some(task) = self
            .call(
                input.session_id,
                Request::Create {
                    input: input.clone(),
                },
            )
            .await?
        {
            return Ok(task);
        }
        self.local.create(input).await
    }
    async fn update(
        &self,
        session: SessionId,
        id: &str,
        update: SessionTaskUpdate,
    ) -> Result<Option<SessionTask>> {
        if let Some(task) = self
            .call(
                session,
                Request::Update {
                    task_id: id.into(),
                    update: Box::new(update.clone()),
                },
            )
            .await?
        {
            return Ok(task);
        }
        self.local.update(session, id, update).await
    }
    async fn get(&self, session: SessionId, id: &str) -> Result<Option<SessionTask>> {
        if let Some(task) = self
            .call(session, Request::Get { task_id: id.into() })
            .await?
        {
            return Ok(task);
        }
        self.local.get(session, id).await
    }
    async fn list(
        &self,
        session: SessionId,
        filter: Option<&SessionTaskFilter>,
    ) -> Result<Vec<SessionTask>> {
        if let Some(tasks) = self
            .call(
                session,
                Request::List {
                    kind: filter.and_then(|filter| filter.kind.clone()),
                    state: filter.and_then(|filter| filter.state),
                },
            )
            .await?
        {
            return Ok(tasks);
        }
        self.local.list(session, filter).await
    }
    async fn request_cancel(&self, session: SessionId, id: &str) -> Result<Option<SessionTask>> {
        if let Some(task) = self
            .call(session, Request::Cancel { task_id: id.into() })
            .await?
        {
            return Ok(task);
        }
        self.local.request_cancel(session, id).await
    }
    async fn record_message(
        &self,
        session: SessionId,
        id: &str,
        message: NewTaskMessage,
    ) -> Result<TaskMessage> {
        if let Some(record) = self
            .call(
                session,
                Request::Message {
                    task_id: id.into(),
                    message: message.clone(),
                },
            )
            .await?
        {
            return Ok(record);
        }
        self.local.record_message(session, id, message).await
    }
    async fn list_messages(
        &self,
        session: SessionId,
        id: &str,
        limit: Option<u32>,
        after: Option<&str>,
    ) -> Result<Vec<TaskMessage>> {
        if let Some(records) = self
            .call(
                session,
                Request::Messages {
                    task_id: id.into(),
                    limit,
                    after_id: after.map(str::to_string),
                },
            )
            .await?
        {
            return Ok(records);
        }
        self.local.list_messages(session, id, limit, after).await
    }
}
