//! Durable model-visible exchanges are distinct from terminal tool execution.
use async_trait::async_trait;
use everruns_contracts::{error::Result, runtime::message::RuntimeMessage, typed_id::MessageId};

#[async_trait]
pub(crate) trait AsyncToolResponseSink: Send + Sync {
    fn has_pending(&self) -> bool;
    async fn compaction_ready(&self) -> bool;
    /// Persist the reduced epoch before dispatching any response in this turn.
    async fn begin_response(
        &self,
        replacement: Option<(i64, Vec<RuntimeMessage>)>,
    ) -> Result<Vec<RuntimeMessage>>;
    /// Stable journal lineage; execution events still use the logical turn.
    fn journal_turn(&self) -> everruns_contracts::typed_id::TurnId;
    async fn stage(&self, message: &RuntimeMessage, result: &super::ReasonResult) -> Result<()>;
    async fn committed(&self, message_id: MessageId) -> Result<()>;
}
