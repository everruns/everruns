//! What people allowed for this chat, in a session that has no control plane.
//!
//! Decision: one key per grant. A list under one key would let a turn that
//! adds a grant write back one a person took away a moment earlier.

use everruns_contracts::permissions::PermissionGrant;
use everruns_contracts::runtime::session_services::SessionStorageStore;
use everruns_contracts::tool_approval_types::SESSION_GRANT_PREFIX;
use everruns_contracts::typed_id::SessionId;

/// Most a session keeps. Past it a longer yes is refused, never dropped.
const MAX_SESSION_GRANTS: usize = 100;

/// The session's own grants, oldest first. An unreadable one is an error:
/// ignoring it would hide something a person allowed from the person.
pub async fn session_grants(
    store: &dyn SessionStorageStore,
    session: SessionId,
) -> Result<Vec<PermissionGrant>, String> {
    let keys = store.list_keys(session).await.map_err(|e| e.to_string())?;
    let mut grants: Vec<PermissionGrant> = Vec::new();
    for key in keys
        .iter()
        .filter(|key| key.key.starts_with(SESSION_GRANT_PREFIX))
    {
        let Some(raw) = store
            .get_value(session, &key.key)
            .await
            .map_err(|e| e.to_string())?
        else {
            continue;
        };
        let value: serde_json::Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        // `SessionCommand::RevokeGrant` leaves this in the grant's place.
        if value.get("revoked_at").is_some() {
            continue;
        }
        grants.push(serde_json::from_value(value).map_err(|e| e.to_string())?);
    }
    grants.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
    Ok(grants)
}

pub(super) async fn add_session_grant(
    store: &dyn SessionStorageStore,
    session: SessionId,
    grant: PermissionGrant,
) -> Result<(), String> {
    if session_grants(store, session).await?.len() >= MAX_SESSION_GRANTS {
        return Err("this chat has too many permissions already; take some back".into());
    }
    let raw = serde_json::to_string(&grant).map_err(|e| e.to_string())?;
    store
        .set_value(
            session,
            &format!("{SESSION_GRANT_PREFIX}{}", grant.id),
            &raw,
        )
        .await
        .map_err(|e| e.to_string())
}
