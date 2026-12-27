// Connections a helper borrows from the agent that started it
// (knowledge/integrations/helper-connections.md): MCP sign-ins. GitHub lends
// in `github.rs`, Slack in the Slack action invoker.

use super::*;
use crate::domains::agents::helper_connections::{HelperConnectionKind, lenders};

impl DbConnectionResolver {
    /// An MCP sign-in a helper borrows from an agent that started it
    /// (`helper_connections`, kind `mcp`, default `inherit`): the nearest
    /// starter whose agent signed in to the same server as itself. Only an
    /// agent's own service grant is lent, never a person's, and only within
    /// the org; the helper still reaches only the servers attached to it.
    pub(super) async fn lent_mcp_connection(
        &self,
        session: &SessionRow,
        provider: &str,
    ) -> Result<Option<ActorConnectionRow>> {
        let store = |e: anyhow::Error| AgentLoopError::store(e.to_string());
        for lender in lenders(&self.db, session, HelperConnectionKind::Mcp)
            .await
            .map_err(store)?
        {
            let Some(agent) = lender.agent_id else {
                continue;
            };
            let Some(actor) = self.agent_service_actor(lender.org_id, agent).await? else {
                continue;
            };
            if let Some(row) = self
                .db
                .get_actor_connection(actor, provider)
                .await
                .map_err(store)?
            {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }
    /// The starter session whose agent lends `row` to the helper `session`.
    pub(super) async fn mcp_lender_of(
        &self,
        session: SessionId,
        row: &ActorConnectionRow,
    ) -> Result<Option<SessionId>> {
        let Some((helper, _, _)) = self.service_actor(session).await? else {
            return Ok(None);
        };
        for lender in lenders(&self.db, &helper, HelperConnectionKind::Mcp)
            .await
            .map_err(|e| AgentLoopError::store(e.to_string()))?
        {
            let Some(agent) = lender.agent_id else {
                continue;
            };
            if self.agent_service_actor(lender.org_id, agent).await? == Some(row.actor_id) {
                return Ok(Some(lender.id));
            }
        }
        Ok(None)
    }
}
