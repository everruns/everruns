//! Durable thread delivery and recovery in the existing SQLite authority.
use super::*;
use everruns_contracts::error_causes::WithCauses as _;

impl SqliteHosting {
    /// Runs only while preparing this session's claimed epoch. Cleanup and the
    /// note must never run on a frontend's stale observation of another epoch.
    pub(super) async fn recover_thread_turn(
        &self,
        engine: &crate::Engine,
        session: SessionId,
        backends: &HostBackends,
    ) -> Result<()> {
        let binding = self.status(session).await?.binding;
        let Some(parent) = binding
            .metadata
            .get("parent_session_id")
            .and_then(|v| v.as_str())
            .and_then(|v| v.parse::<SessionId>().ok())
        else {
            return Ok(());
        };
        let owner = self.for_session(parent)?;
        if !owner.services.thread_work.owned(session, parent)? {
            return Ok(());
        }
        let assignments = owner
            .services
            .registry
            .list(
                parent,
                Some(&SessionTaskFilter {
                    kind: Some(TASK_KIND_ASSIGNMENT.into()),
                    state: None,
                }),
            )
            .await?;
        if let Some(task) = assignments
            .into_iter()
            .filter(|task| task.links.child_session_id == Some(session))
            .max_by_key(|task| task.created_at)
        {
            if task.state.is_terminal()
                || task.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL)
            {
                HostedSessionRunner {
                    engine: engine.downgrade(),
                    hosting: self.clone(),
                    registry: self.task_registry(),
                }
                .cancel_pending_inputs(
                    parent,
                    session,
                    task.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL),
                    Some(&task.id),
                )
                .await?;
            } else {
                let causes = everruns_core::causal::task_causal_context(&task);
                for relay in owner
                    .services
                    .registry
                    .list_messages(parent, &task.id, None, None)
                    .await?
                {
                    if relay.direction != everruns_core::session_task::TaskMessageDirection::Inbound
                    {
                        continue;
                    }
                    let content = everruns_capabilities::capabilities::threads::frame_relay(
                        &everruns_core::session_task::task_message_text(&relay.content),
                    );
                    owner
                        .services
                        .thread_work
                        .enqueue(&crate::threads::work::Delivery {
                            id: relay.id.clone(),
                            task: task.id.clone(),
                            thread: session,
                            parent,
                            content: content.clone(),
                            causes: causes.clone(),
                            interrupted: false,
                        })?;
                    let mut message = everruns_core::RuntimeMessage::user(content);
                    message.id = MessageId::from_uuid(uuid::Uuid::new_v5(
                        &uuid::Uuid::NAMESPACE_OID,
                        relay.id.as_bytes(),
                    ));
                    causes.write_metadata(&mut message.metadata);
                    if self.receipt(session, message.id).await?.is_none() {
                        let id = message.id;
                        if let Err(error) = self.admit(session, message, false).await
                            && self.receipt(session, id).await?.is_none()
                        {
                            return Err(error);
                        }
                    }
                }
            }
        }
        // The canonical open input, not worker-claim timing or acknowledgement,
        // owns recovery. One indexed lookup also avoids scanning old deliveries.
        let open = self.transaction(session, |_, state| Ok(state.open.map(|(_, input)| input)))?;
        let Some(message) = open else {
            return Ok(());
        };
        let Some((id, assignment)) = owner
            .services
            .thread_work
            .input_for_message(session, message)?
        else {
            return Ok(());
        };
        {
            let (_, started, terminal) =
                crate::threads::delivery_state(backends.event_log.clone(), session, message)
                    .await?;
            if !started {
                return Ok(());
            }
            let ended = owner
                .services
                .registry
                .get(parent, &assignment)
                .await?
                .is_some_and(|task| task.state.is_terminal());
            if terminal.is_some() && !ended {
                return Ok(());
            }
            HostedSessionRunner {
                engine: engine.downgrade(),
                hosting: self.clone(),
                registry: self.task_registry(),
            }
            .stop_thread_commands(session)
            .await?;
            if ended {
                // A newer assignment may have appeared since the outer scan.
                // Cancel only the old canonical input before this epoch runs
                // tools, even when its delivery acknowledgement already exists.
                self.cancel(
                    session,
                    uuid::Uuid::new_v5(
                        &WAKE_NAMESPACE,
                        format!("recover-terminal:{session}:{id}").as_bytes(),
                    ),
                    message,
                )
                .await?;
                owner.services.thread_work.finish(&id)?;
                return Ok(());
            }
            let note_id = MessageId::from_uuid(uuid::Uuid::new_v5(
                &uuid::Uuid::NAMESPACE_OID,
                format!("recovery:{id}").as_bytes(),
            ));
            if !crate::threads::delivery_state(backends.event_log.clone(), session, note_id)
                .await?
                .0
            {
                let mut note = everruns_core::RuntimeMessage::user(crate::threads::RECOVERY_NOTE);
                note.id = note_id;
                backends
                    .event_log
                    .append(EventRequest::new(
                        session,
                        EventContext::empty(),
                        everruns_core::events::InputMessageData::new(note),
                    ))
                    .await
                    .map_err(error)?;
            }
        }
        Ok(())
    }

    pub(in crate::hosting::sqlite) async fn recover_threads(
        &self,
        engine: &crate::Engine,
    ) -> Result<()> {
        let snapshots = self.services.db.with_conn(|conn| {
            let mut query =
                conn.prepare("SELECT snapshot FROM local_tasks WHERE kind='assignment'")?;
            query
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()
        })?;
        let registry = self.task_registry();
        let runner = HostedSessionRunner {
            engine: engine.downgrade(),
            hosting: self.clone(),
            registry: registry.clone(),
        };
        let mut latest = std::collections::HashMap::new();
        for snapshot in snapshots {
            let task: SessionTask = serde_json::from_str(&snapshot).map_err(error)?;
            let Some(thread) = task.links.child_session_id else {
                continue;
            };
            let old: Option<&SessionTask> = latest.get(&thread);
            if old.is_none_or(|old| old.created_at < task.created_at) {
                latest.insert(thread, task);
            }
        }
        for (thread, task) in latest {
            if !self.services.thread_work.owned(thread, task.session_id)?
                || runner.parent(thread).await? != Some(task.session_id)
            {
                continue;
            }
            if task.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL) {
                runner.close_thread(task.session_id, thread).await?;
                continue;
            }
            if task.state.is_terminal() {
                continue;
            }
            if task.state == SessionTaskState::AwaitingInput
                && !self.services.thread_work.pending_task(&task.id)?
            {
                let mut undelivered = false;
                for message in registry
                    .list_messages(task.session_id, &task.id, None, None)
                    .await?
                {
                    if message.direction
                        == everruns_core::session_task::TaskMessageDirection::Inbound
                        && !self.services.thread_work.has_input(&message.id)?
                    {
                        undelivered = true;
                        break;
                    }
                }
                if !undelivered {
                    continue;
                }
            }
            let causes = everruns_core::causal::task_causal_context(&task);
            let content = everruns_capabilities::capabilities::threads::frame_brief(
                &task.display_name,
                task.spec
                    .get("brief")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
            );
            runner
                .queue_input(
                    thread,
                    &task.id,
                    &format!("brief:{}", task.id),
                    &content,
                    &causes,
                )
                .await?;
            for message in registry
                .list_messages(task.session_id, &task.id, None, None)
                .await?
            {
                if message.direction != everruns_core::session_task::TaskMessageDirection::Inbound {
                    continue;
                }
                let content = everruns_capabilities::capabilities::threads::frame_relay(
                    &everruns_core::session_task::task_message_text(&message.content),
                );
                runner
                    .queue_input(thread, &task.id, &message.id, &content, &causes)
                    .await?;
            }
        }
        Ok(())
    }
}

impl HostedSessionRunner {
    pub(super) async fn thread_closed(&self, thread: SessionId) -> Result<bool> {
        let Some(parent) = self.parent(thread).await? else {
            return Ok(false);
        };
        let tasks = self
            .registry
            .list(
                parent,
                Some(&SessionTaskFilter {
                    kind: Some(TASK_KIND_ASSIGNMENT.into()),
                    state: None,
                }),
            )
            .await?;
        Ok(tasks
            .into_iter()
            .filter(|t| t.links.child_session_id == Some(thread))
            .max_by_key(|t| t.created_at)
            .is_some_and(|t| t.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL)))
    }
    pub(super) async fn close_thread(&self, parent: SessionId, thread: SessionId) -> Result<()> {
        self.cancel_pending_inputs(parent, thread, true, None).await
    }
    async fn cancel_pending_inputs(
        &self,
        parent: SessionId,
        thread: SessionId,
        closed: bool,
        expected_assignment: Option<&str>,
    ) -> Result<()> {
        let work = self
            .hosting
            .for_session(parent)?
            .services
            .thread_work
            .clone();
        let _guard = work.lifecycle(thread).await?;
        let Some(latest) =
            crate::threads::lifecycle::latest_assignment(self.registry.as_ref(), parent, thread)
                .await?
        else {
            return Ok(());
        };
        if expected_assignment.is_some_and(|id| id != latest.id)
            || !latest.state.is_terminal()
            || (closed && latest.state_detail.as_deref() != Some(THREAD_RESOLVED_DETAIL))
        {
            return Ok(());
        }
        #[cfg(feature = "host-shell")]
        if closed {
            everruns_core::host::capabilities::shell::close_session_commands(thread)
                .map_err(error)?;
        }
        #[cfg(not(feature = "host-shell"))]
        let _ = closed;

        for id in work.pending_assignment_ids(thread, &latest.id)? {
            let message = MessageId::from_uuid(uuid::Uuid::new_v5(
                &uuid::Uuid::NAMESPACE_OID,
                id.as_bytes(),
            ));
            if self.hosting.receipt(thread, message).await?.is_some() {
                self.hosting
                    .cancel(
                        thread,
                        uuid::Uuid::new_v5(
                            &WAKE_NAMESPACE,
                            format!("close:{thread}:{id}").as_bytes(),
                        ),
                        message,
                    )
                    .await?;
            }
            work.finish(&id)?;
        }
        self.stop_thread_commands(thread).await
    }

    pub(super) async fn queue_input(
        &self,
        thread: SessionId,
        assignment: &str,
        id: &str,
        content: &str,
        causes: &crate::CausalContext,
    ) -> Result<()> {
        let parent = self
            .parent(thread)
            .await?
            .ok_or_else(|| error("thread has no parent"))?;
        let task = self
            .registry
            .get(parent, assignment)
            .await?
            .ok_or_else(|| error("unknown assignment"))?;
        if task.links.child_session_id != Some(thread) {
            return Err(error("assignment belongs to another thread"));
        }
        let work = self
            .hosting
            .for_session(parent)?
            .services
            .thread_work
            .clone();
        if !work.owned(thread, parent)? {
            return Err(error("thread is not owned by this host"));
        }
        work.enqueue(&crate::threads::work::Delivery {
            id: id.into(),
            task: assignment.into(),
            thread,
            parent,
            content: content.into(),
            causes: causes.clone(),
            interrupted: false,
        })?;
        // Commit admission while the current turn can still consume steering.
        // Waiting for the earlier delivery's outcome would hide a correction
        // until after the worker could finish its assignment.
        if !task.state.is_terminal() && task.state_detail.as_deref() != Some(THREAD_RESOLVED_DETAIL)
        {
            let mut message = everruns_core::RuntimeMessage::user(content);
            message.id = MessageId::from_uuid(uuid::Uuid::new_v5(
                &uuid::Uuid::NAMESPACE_OID,
                id.as_bytes(),
            ));
            causes.write_metadata(&mut message.metadata);
            if self.hosting.receipt(thread, message.id).await?.is_none() {
                let id = message.id;
                if let Err(error) = self.hosting.admit(thread, message, false).await
                    && self.hosting.receipt(thread, id).await?.is_none()
                {
                    return Err(error);
                }
            }
        }
        let runner = self.clone();
        tokio::spawn(async move {
            if let Err(error) = runner.drain_thread(parent, thread).await {
                tracing::warn!(%thread,error = %error.with_causes(),"hosted thread input remains pending");
            }
        });
        Ok(())
    }

    async fn drain_thread(&self, parent: SessionId, thread: SessionId) -> Result<()> {
        let work = self
            .hosting
            .for_session(parent)?
            .services
            .thread_work
            .clone();
        while let Some(delivery) = work.claim(thread)? {
            let result = self.deliver_thread(&delivery).await;
            if result.is_err() {
                work.release(&delivery.id)?;
                return result;
            }
            work.finish(&delivery.id)?;
        }
        Ok(())
    }

    async fn deliver_thread(&self, d: &crate::threads::work::Delivery) -> Result<()> {
        let task = self.registry.get(d.parent, &d.task).await?;
        if task.is_none_or(|task| {
            task.state.is_terminal() || task.state_detail.as_deref() == Some(THREAD_RESOLVED_DETAIL)
        }) {
            return Ok(());
        }
        let engine = self.engine()?;
        let session = engine
            .resume(d.thread)
            .await
            .map_err(|e| error(e.to_string()))?;
        settle_thread_assignment(
            self.registry.as_ref(),
            d.parent,
            d.thread,
            &d.task,
            ThreadTurn::Started,
        )
        .await?;
        let id = MessageId::from_uuid(uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_OID,
            d.id.as_bytes(),
        ));
        // Receipt dedupe covers a crash after admission or after outcome, before
        // this delivery obligation was acknowledged. Epoch fencing owns replay.
        let result = session
            .send_with_id(
                id,
                crate::InputMessage::user(&d.content).with_causal_context(&d.causes),
            )
            .await
            .map_err(|e| error(e.to_string()))?
            .wait()
            .await;
        let turn = match &result {
            Ok(turn) if turn.success => ThreadTurn::Completed,
            Ok(turn) if turn.stop_reason == TurnStopReason::Cancelled => ThreadTurn::Cancelled,
            _ => ThreadTurn::Failed,
        };
        if self
            .registry
            .get(d.parent, &d.task)
            .await?
            .is_some_and(|task| !task.state.is_terminal())
        {
            settle_thread_assignment(self.registry.as_ref(), d.parent, d.thread, &d.task, turn)
                .await?;
        }
        Ok(())
    }

    async fn stop_thread_commands(&self, thread: SessionId) -> Result<()> {
        #[cfg(feature = "host-shell")]
        everruns_core::host::capabilities::shell::stop_session_commands(thread).map_err(error)?;
        let registry = self.hosting.for_session(thread)?.services.registry.clone();
        for task in registry.list(thread, None).await? {
            if task.kind == everruns_core::session_task::TASK_KIND_BACKGROUND_TOOL
                && !task.state.is_terminal()
            {
                registry.request_cancel(thread, &task.id).await?;
            }
        }
        Ok(())
    }
}
