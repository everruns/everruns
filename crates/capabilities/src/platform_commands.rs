//! The authority-bearing service behind Platform tools, independent of session
//! delegation or a worker's transport. Implementations remain in the host.
use async_trait::async_trait;
use everruns_contracts::error::Result;
use serde_json::Value;
use std::sync::Arc;

/// One closed command-surface operation. No worker-link operation names cross
/// this boundary, and a tool cannot select an organization or principal.
pub enum PlatformCommand {
    Discover(Value),
    Query(Value),
    Execute(Value),
    Run { command: String, params: Value },
}
#[async_trait]
pub trait PlatformCommandService: Send + Sync {
    async fn invoke(&self, command: PlatformCommand) -> Result<String>;
}
#[derive(Clone)]
pub struct PlatformCommandServiceExt(pub Arc<dyn PlatformCommandService>);
