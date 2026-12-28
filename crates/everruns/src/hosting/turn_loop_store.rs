//! A custom turn loop's state lives in the session authority and inherits its
//! epoch: a holder that lost the session cannot overwrite its successor's.
use super::*;
use everruns_contracts::error::AgentLoopError;
use everruns_core::host::TurnLoopStore;

pub(super) struct EpochTurnLoopStore {
    pub(super) epoch: Arc<dyn SessionEpoch>,
    pub(super) session: SessionId,
}

impl EpochTurnLoopStore {
    /// The prefix keeps a loop's keys apart from the Engine's own receipts.
    fn key(&self, session: SessionId, key: &str) -> Result<String> {
        if session != self.session {
            return Err(AgentLoopError::config(
                "turn loop state belongs to another session",
            ));
        }
        Ok(format!("turn_loop/{key}"))
    }
}

#[async_trait]
impl TurnLoopStore for EpochTurnLoopStore {
    async fn load(&self, session: SessionId, key: &str) -> Result<Option<Value>> {
        self.epoch.record(&self.key(session, key)?).await
    }

    async fn save(&self, session: SessionId, key: &str, value: Value) -> Result<()> {
        self.epoch
            .commit(&self.key(session, key)?, value, false)
            .await
            .map(|_| ())
    }
}
