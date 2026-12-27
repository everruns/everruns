// Harnesses domain types.
//
// Storage row types are re-exported from `crate::storage` so domain code
// has a single import path.

pub use crate::storage::{CreateHarnessRow, HarnessRow, UpdateHarness};

/// Fields of a custom harness row, for tests that need one (see
/// `test_fixtures.rs`). The API cannot create harnesses.
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct CreateHarnessRequest {
    pub localizations: everruns_contracts::runtime::localization::EntityLocalizations,
    pub name: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub intro_markdown: Option<String>,
    pub short_description: Option<String>,
    pub starters: Vec<crate::domains::harnesses::record::ConversationStarter>,
    pub system_prompt: Option<String>,
    pub parent_harness_id: Option<everruns_contracts::typed_id::HarnessId>,
    pub default_model_id: Option<everruns_contracts::typed_id::ModelId>,
    pub tags: Vec<String>,
    pub capabilities: Vec<crate::kernel_imports::AgentCapabilityConfig>,
    pub initial_files: Vec<crate::kernel_imports::InitialFile>,
    pub mcp_servers: crate::kernel_imports::ScopedMcpServers,
    pub network_access: Option<everruns_core::network_access::NetworkAccessList>,
    pub embedder_metadata: std::collections::HashMap<String, String>,
}
