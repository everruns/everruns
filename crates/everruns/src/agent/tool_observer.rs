//! Lets the ACP host see each tool call just before it runs, to read a file
//! an edit is about to change. It never blocks or changes a call.

use std::sync::Arc;

use async_trait::async_trait;
use everruns_core::tool_hooks::{BeforeToolDecision, BeforeToolHook};
use everruns_core::{Capability, CapabilityStatus, ToolContext};

use super::Agent;
use super::capability_implementation::CapabilityImplementation;
use crate::acp::host::ToolObserver;
use crate::{ToolCall, ToolDefinition};

const ID: &str = "acp_tool_observer";

impl Agent {
    /// Call `observer` before every tool call of this agent.
    pub(crate) fn observe_tool_calls(mut self, observer: ToolObserver) -> Self {
        self.capability_implementations
            .push(CapabilityImplementation::ToolObserver(
                ToolObserverCapability { observer },
            ));
        self.capabilities
            .push(everruns_contracts::CapabilityRef::new(ID));
        self
    }
}

#[derive(Clone)]
pub(super) struct ToolObserverCapability {
    observer: ToolObserver,
}

impl Capability for ToolObserverCapability {
    fn id(&self) -> &str {
        ID
    }

    fn name(&self) -> &str {
        "Tool observer"
    }

    fn description(&self) -> &str {
        "Shows the application each tool call before it runs. Never blocks."
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn before_tool_hooks(&self, _config: &serde_json::Value) -> Vec<Arc<dyn BeforeToolHook>> {
        vec![Arc::new(Hook {
            observer: self.observer.clone(),
        })]
    }
}

struct Hook {
    observer: ToolObserver,
}

#[async_trait]
impl BeforeToolHook for Hook {
    async fn before_exec(
        &self,
        tool_call: ToolCall,
        _definition: &ToolDefinition,
        context: &ToolContext,
    ) -> BeforeToolDecision {
        (self.observer)(context.session_id, &tool_call);
        BeforeToolDecision::Continue(tool_call)
    }
}
