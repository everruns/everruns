// Actor domain — commands, queries, types.
//
// See knowledge/foundations/domains.md for the pattern.

use everruns_core::{Permission, Policy, Rule};

pub mod commands;
pub mod lifecycle;
pub mod queries;
pub mod record;
pub mod self_profile;
pub mod types;

pub use commands::*;

pub const ACTOR_VIEW: Policy = Policy {
    id: "actor.view",
    rules: &[Rule::UserHasPermission(Permission::OrgActorsView)],
};

pub const ACTOR_MANAGE: Policy = Policy {
    id: "actor.manage",
    rules: &[Rule::UserHasPermission(Permission::OrgActorsManage)],
};

// Destructive actor operations retain their explicit Owner-only gate.
pub const ACTOR_DANGEROUS: Policy = Policy {
    id: "actor.dangerous",
    rules: &[
        Rule::UserHasPermission(Permission::OrgActorsManage),
        Rule::UserHasPermission(Permission::OrgActorsDangerous),
    ],
};

/// Private end-user grants require the proved console self binding. Service
/// grants require management policy. Profile administration grants neither.
pub async fn connection_target(
    db: &crate::storage::StorageBackend,
    resolver: &dyn everruns_core::PermissionResolver,
    caller: &everruns_core::Caller,
    raw: &str,
) -> Result<everruns_contracts::typed_id::ActorId, crate::domains::common::CommandError> {
    use crate::domains::common::CommandError;
    let id = if raw == "me" {
        let uid = caller
            .user_id
            .ok_or_else(|| CommandError::forbidden("Authentication required"))?;
        db.default_actor(caller.org_id, uid).await?.id
    } else {
        raw.parse()
            .map_err(|_| CommandError::bad_request("Invalid actor ID"))?
    };
    let v = db
        .get_actor(caller.org_id, id)
        .await?
        .ok_or_else(|| CommandError::not_found("Actor"))?;
    if v.status != "active" {
        return Err(CommandError::forbidden("Runtime account is not active"));
    }
    if v.usage == "end_user" {
        let bindings = db.list_actor_bindings(caller.org_id, id).await?;
        if caller.user_id.is_none()
            || !bindings
                .iter()
                .any(|b| b.management_user_id == caller.user_id)
        {
            return Err(CommandError::forbidden("Private end-user connection"));
        }
    } else {
        ACTOR_MANAGE
            .evaluate_with(resolver, caller)
            .map_err(|_| CommandError::forbidden("Permission denied"))?;
    }
    Ok(id)
}
