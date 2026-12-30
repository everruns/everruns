// Permission grant API routes, served by the generic `#[command(http = ..)]`
// handler. See knowledge/execution/permissions.md.

use crate::api::command_http::CommandRouterExt;
use crate::api::state::ApiState;
use crate::domains::permissions::{ListPermissionGrants, RevokePermissionGrant};
use axum::Router;

pub fn routes(state: ApiState) -> Router {
    Router::new()
        .command::<ListPermissionGrants>()
        .command::<RevokePermissionGrant>()
        .with_state(state)
}
