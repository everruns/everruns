// Role set API routes, served by the generic `#[command(http = ..)]` handler.
// See knowledge/runtime-resources/roles.md.

use crate::api::command_http::CommandRouterExt;
use crate::api::state::ApiState;
use crate::domains::roles::{
    AssignRole, CreateRoleSet, DeleteRoleSet, GetRoleSet, ListHolderRoles, ListRoleHolders,
    ListRoleSets,
    RemoveRole, UpdateRoleSet,
};
use axum::Router;

pub fn routes(state: ApiState) -> Router {
    Router::new()
        .command::<ListRoleSets>()
        .command::<CreateRoleSet>()
        .command::<GetRoleSet>()
        .command::<ListRoleHolders>()
        .command::<UpdateRoleSet>()
        .command::<DeleteRoleSet>()
        .command::<AssignRole>()
        .command::<RemoveRole>()
        .command::<ListHolderRoles>()
        .with_state(state)
}
