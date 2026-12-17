//! Private import namespace for the server's kernel-facing implementation.
//!
//! This is not a public compatibility surface. It keeps server modules focused
//! on control-plane behavior while preserving the actual ownership split:
//! execution contracts come from `everruns-core`, capability identity/config
//! and provider/model/ID types come from `everruns-contracts`.

pub use ::everruns_contracts::{
    CapabilityId, CapabilityRef as AgentCapabilityConfig, is_plugin_capability,
    parse_plugin_capability_id, plugin_capability_id,
};

#[cfg(any(test, feature = "test-support"))]
pub use ::everruns_contracts::compact::CompactOutputItem;
#[cfg(any(test, feature = "test-support"))]
pub use ::everruns_contracts::driver_registry::{
    LlmCompletionMetadata, LlmResponse, LlmResponseStream, ProviderOpaqueContext,
};
#[cfg(any(test, feature = "test-support"))]
pub use ::everruns_contracts::error::{AgentLoopError, Result};
#[cfg(any(test, feature = "test-support"))]
pub use ::everruns_contracts::provider::{DriverId, ProviderTraceConfig};
#[cfg(any(test, feature = "test-support"))]
pub use ::everruns_contracts::tool_types::ToolCall;
#[cfg(any(test, feature = "test-support"))]
pub use ::everruns_contracts::typed_id;
#[cfg(any(test, feature = "test-support"))]
pub use ::everruns_contracts::typed_id::{
    ActorId, HarnessId, MessageId, ModelId, PrincipalId, SessionId, TurnId,
};
pub use everruns_core::*;

pub mod contracts {
    // Persistence values are projected only at this private server boundary.
    pub mod model {
        pub use crate::domains::models::record::{Model, ModelSource, ModelWithProvider};
        pub use everruns_contracts::model::*;
    }
    pub mod provider {
        pub use crate::domains::providers::record::ProviderStatus;
        pub use everruns_contracts::provider::*;
    }

    pub use ::everruns_contracts::{
        driver_registry, error, model_profiles, model_spec, openresponses_types, tool_types,
        typed_id, url_validation, user_facing_error,
    };
}

pub use crate::domains::actors::record::{Actor, ActorStatus};
pub use crate::domains::mcp_servers::record::{McpServer, McpServerStatus};
pub use crate::domains::skills::record::{Skill, SkillSourceType, SkillStatus, SkillUsage};
