// Actor query helpers — shared by commands and other domains.
//
// No policy checks, no input validation. Pure data access + mapping.

use crate::domains::users::row_to_principal;
use crate::kernel_imports::{Actor, ActorStatus, contracts::typed_id::ActorId};
use crate::storage::StorageBackend;

use super::types::ActorRow;

// ============================================================================
// Row mapping
// ============================================================================

pub async fn row_to_identity(
    db: &StorageBackend,
    org_id: i64,
    row: ActorRow,
) -> anyhow::Result<Actor> {
    let principal = db
        .get_principal_by_subject(org_id, "actor", row.id.uuid())
        .await?
        .map(row_to_principal);
    let effective_owner = match principal.as_ref().and_then(|p| p.resolved_user_id) {
        Some(user_id) => db
            .get_principal_by_subject(org_id, "user", user_id)
            .await?
            .map(row_to_principal)
            .map(|principal| principal.summary()),
        None => None,
    };
    let created_by = match db.actor_created_by(org_id, row.id).await? {
        Some(user_id) => db
            .get_principal_by_subject(org_id, "user", user_id)
            .await?
            .map(row_to_principal)
            .map(|principal| principal.summary()),
        None => None,
    };
    Ok(Actor {
        id: row.id,
        organization_id: everruns_core::org_public_id_from_internal(org_id),
        usage: crate::domains::actors::record::ActorUsage::try_from(row.usage.as_str())
            .map_err(anyhow::Error::msg)?,
        name: row.name,
        description: row.description,
        principal: principal.as_ref().map(|principal| principal.summary()),
        effective_owner,
        created_by,
        avatar_url: row.avatar_url,
        locale: row.locale,
        timezone: row.timezone,
        status: ActorStatus::from(row.status.as_str()),
        created_at: row.created_at,
        updated_at: row.updated_at,
        archived_at: row.archived_at,
        deleted_at: row.deleted_at,
    })
}

// ============================================================================
// Data access helpers
// ============================================================================

/// Load actor by ID, excluding deleted.
pub async fn get_by_id(
    db: &StorageBackend,
    org_id: i64,
    id: ActorId,
) -> anyhow::Result<Option<Actor>> {
    match db.get_actor(org_id, id).await?.filter(|row| {
        row.status != "deleted" && row.usage != "organization" && row.usage != "application"
    }) {
        Some(row) => Ok(Some(row_to_identity(db, org_id, row).await?)),
        None => Ok(None),
    }
}

// ============================================================================
// Validation helpers
// ============================================================================

pub fn validate_locale(locale: &str) -> anyhow::Result<()> {
    if !everruns_core::localization::is_allowed_locale(locale) {
        return Err(
            crate::errors::BadRequestError::new(format!("Unsupported locale: {locale}")).into(),
        );
    }
    Ok(())
}

pub fn validate_timezone(tz: &str) -> anyhow::Result<()> {
    if !everruns_core::localization::is_allowed_timezone(tz) {
        return Err(
            crate::errors::BadRequestError::new(format!("Unsupported timezone: {tz}")).into(),
        );
    }
    Ok(())
}
