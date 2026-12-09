// The steer gate: who may give an agent work.
//
// Decision: checked where a person's message enters (the messages service for
// console and API people, the channel host for Slack, GitHub and the other
// channels), before either plane takes it, so v1 and v2 refuse alike. Only
// messages a person sends are gated; platform notices, schedules and an
// agent's own sessions are the agent's work, not someone steering it.

use everruns_contracts::typed_id::VirtualUserId;
use uuid::Uuid;

use super::store::{self, Holder};
use crate::storage::StorageBackend;

/// Policy id the refusal names.
pub const STEER_POLICY: &str = "role.steer";

/// Whether the agent uses a role set (one indexed read): callers skip
/// resolving the speaker when it does not.
pub async fn uses_roles(db: &StorageBackend, agent_id: Uuid) -> anyhow::Result<bool> {
    Ok(store::agent_role_set(db.pool(), agent_id).await?.is_some())
}

/// Why `speaker` may not give `agent_id` work, or `None` when they may (or
/// the agent uses no roles).
pub async fn refusal(
    db: &StorageBackend,
    org_id: i64,
    agent_id: Uuid,
    speaker: Option<VirtualUserId>,
) -> anyhow::Result<Option<String>> {
    let pool = db.pool();
    let Some(role_set) = store::agent_role_set(pool, agent_id).await? else {
        return Ok(None);
    };
    let authority = store::authority(pool, org_id, &role_set, speaker.map(Holder::Actor)).await?;
    if authority.can_steer {
        return Ok(None);
    }
    Ok(Some(format!(
        "This agent takes work only from people with a role that may steer it (role set \
         \"{role_set}\"). Ask someone who manages its roles."
    )))
}

/// [`refusal`] as an error the API answers with 403.
pub async fn check(
    db: &StorageBackend,
    org_id: i64,
    agent_id: Uuid,
    speaker: Option<VirtualUserId>,
) -> anyhow::Result<()> {
    match refusal(db, org_id, agent_id, speaker).await? {
        None => Ok(()),
        Some(message) => Err(everruns_core::PolicyError {
            policy_id: STEER_POLICY.to_string(),
            message,
        }
        .into()),
    }
}
