//! Canonical input handoff for the local thread runner.
use super::*;
use everruns_core::event_emitter::EventEmitter;

impl Session {
    #[cfg(feature = "local")]
    pub(crate) async fn send_stored_thread_input(
        &self,
        message_id: MessageId,
        input: InputMessage,
    ) -> Result<SentMessage, RunError> {
        let (response, result) = oneshot::channel();
        self.command_sender()
            .await?
            .send(Command::ThreadInput {
                message_id,
                input: Box::new(input),
                response,
            })
            .await
            .map_err(|_| RunError::SessionClosed)?;
        let ack = result.await.map_err(|_| RunError::SessionClosed)??;
        Ok(SentMessage::new(self.clone(), ack))
    }

    #[cfg(feature = "local")]
    pub(crate) async fn send_thread_relay(
        &self,
        message_id: MessageId,
        input: InputMessage,
    ) -> Result<SentMessage, RunError> {
        let (response, result) = oneshot::channel();
        self.command_sender()
            .await?
            .send(Command::ThreadRelay {
                message_id,
                input: Box::new(input),
                response,
            })
            .await
            .map_err(|_| RunError::SessionClosed)?;
        Ok(SentMessage::new(
            self.clone(),
            result.await.map_err(|_| RunError::SessionClosed)??,
        ))
    }

    #[cfg(feature = "local")]
    pub(crate) async fn record_thread_input(
        &self,
        message: everruns_core::RuntimeMessage,
    ) -> Result<(), RunError> {
        let (response, result) = oneshot::channel();
        self.command_sender()
            .await?
            .send(Command::Runtime { response })
            .await
            .map_err(|_| RunError::SessionClosed)?;
        let runtime = result.await.map_err(|_| RunError::SessionClosed)??;
        runtime
            .host_event_emitter()
            .emit(everruns_core::events::EventRequest::new(
                self.session_id(),
                everruns_core::events::EventContext::empty(),
                everruns_core::events::InputMessageData::new(message),
            ))
            .await?;
        Ok(())
    }
}
