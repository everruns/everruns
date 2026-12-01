//! Portable packages and adoption share the fully wired command context.
//!
//! Package application may create triggers, so REST must carry the same durable
//! services as CLI/MCP instead of the legacy agent CRUD context.

use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post},
};

use super::{agents, command_http::CommandRouterExt, state::ApiState};
use crate::domains::agents::package_setup::{GetAgentSetup, SaveAgentSetup, StartAgentSetup};

pub fn routes(state: ApiState) -> Router {
    let limit = everruns_core::agent_package::MAX_PACKAGE_BYTES;
    Router::new()
        .route(
            "/v1/platform/agents/import",
            post(agents::import_agent).layer(DefaultBodyLimit::max(limit)),
        )
        .route(
            "/v1/platform/agents/validate",
            post(agents::validate_agent_package).layer(DefaultBodyLimit::max(limit)),
        )
        .route(
            "/v1/platform/agents/diff",
            post(agents::diff_agent_package).layer(DefaultBodyLimit::max(limit)),
        )
        .route(
            "/v1/platform/agents/{agent_id}/export",
            get(agents::export_agent),
        )
        .command::<GetAgentSetup>()
        .command::<SaveAgentSetup>()
        .command::<StartAgentSetup>()
        .with_state(state)
}
