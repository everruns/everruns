//! Sign-ins a session's latest turn stopped on, for surfaces without a card.
//!
//! The console pauses a turn on a Connect card (`setup_connection` hint).
//! An MCP client, a published Work Chat and a channel cannot pause on one, so
//! the turn ends with the agent saying what is missing. Each of them reads
//! the turn's tool events here instead and offers the person an
//! absolute link (or, in Work Chat, a Connect button) next to the reply.
//!
//! Decision: read from the latest turn only. A turn after the person signed
//! in no longer reports it, so a stale prompt clears itself without a state of
//! its own.

use std::sync::Arc;

use everruns_contracts::runtime::events::{TOOL_CALL_REQUESTED, TOOL_COMPLETED, TURN_STARTED};
use everruns_core::channel::ConnectionPromptSubject;
use serde::Serialize;
use utoipa::ToSchema;

use crate::storage::{SessionRow, StorageBackend};

/// Events read back from the end of the session to find its latest turn.
const LOOKBACK: i32 = 200;

/// A sign-in the latest turn needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SignInNeededView {
    /// The MCP server or service, as people know it.
    pub server: String,
    /// `agent`: someone who manages the agent signs its own login in again.
    /// `user`: the person in the conversation connects their own account.
    #[schema(example = "user")]
    pub subject: String,
    /// The connection provider the sign-in is for.
    pub provider: String,
    /// Absolute console page where the sign-in is done. Left out for a
    /// published chat's consumer, who has no console account.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// The sign-ins `session`'s latest turn stopped on, de-duplicated by server.
/// With `frontend_url`, each carries an absolute console link.
pub async fn latest_turn_sign_ins(
    db: &Arc<StorageBackend>,
    session: &SessionRow,
    frontend_url: Option<&str>,
) -> anyhow::Result<Vec<SignInNeededView>> {
    let events = crate::domains::sessions::events::list(
        db,
        session.id,
        None,
        None,
        &[TURN_STARTED, TOOL_COMPLETED, TOOL_CALL_REQUESTED].map(String::from),
        &[],
        None,
        Some(LOOKBACK),
    )
    .await?;
    let turn = events
        .iter()
        .rposition(|event| event.event_type == TURN_STARTED)
        .map_or(0, |index| index + 1);
    let mut needed: Vec<SignInNeededView> = Vec::new();
    for event in &events[turn..] {
        let Some(prompt) = everruns_core::channel_runtime::connection_prompt(&event.data) else {
            continue;
        };
        let server = server_name(db, session.org_id, &prompt.provider)
            .await
            .unwrap_or(prompt.server);
        if needed
            .iter()
            .any(|seen| seen.server == server || seen.provider == prompt.provider)
        {
            continue;
        }
        let route = sign_in_route(prompt.subject, prompt.setup_url, session.agent_id);
        needed.push(SignInNeededView {
            server,
            subject: match prompt.subject {
                ConnectionPromptSubject::Agent => "agent",
                ConnectionPromptSubject::User => "user",
            }
            .to_string(),
            provider: prompt.provider,
            url: frontend_url.map(|base| absolute(base, &route)),
        });
    }
    Ok(needed)
}

/// Console route where a sign-in is done. The agent's own login is signed in
/// on its MCP tab (a data-plane host does not know the agent's id, so it
/// names no route); the person's own account is connected in Connections.
pub fn sign_in_route(
    subject: ConnectionPromptSubject,
    setup_url: Option<String>,
    agent_id: Option<everruns_contracts::typed_id::AgentId>,
) -> String {
    match (subject, setup_url, agent_id) {
        (ConnectionPromptSubject::Agent, Some(url), _) => url,
        (ConnectionPromptSubject::Agent, None, Some(agent)) => format!("/agents/{agent}?tab=mcp"),
        (ConnectionPromptSubject::Agent, None, None) => "/agents".to_string(),
        (ConnectionPromptSubject::User, _, _) => "/settings/connections".to_string(),
    }
}

/// `route` (console-relative) against the console's address. Anything that
/// is not a plain relative route is replaced by the Connections page rather
/// than passed on.
pub fn absolute(frontend_url: &str, route: &str) -> String {
    let route = if route.starts_with('/') && !route.starts_with("//") {
        route
    } else {
        "/settings/connections"
    };
    format!("{}{route}", frontend_url.trim_end_matches('/'))
}

/// An MCP sign-in's server name (`mcp_oauth_<server id>`), when it is one.
pub async fn server_name(db: &Arc<StorageBackend>, org_id: i64, provider: &str) -> Option<String> {
    let id = provider
        .strip_prefix("mcp_oauth_")
        .and_then(|id| uuid::Uuid::parse_str(id).ok())?;
    let row = db.get_mcp_server(org_id, id).await.ok().flatten()?;
    Some(row.name)
}

#[cfg(test)]
mod tests {
    use super::{absolute, sign_in_route};
    use everruns_core::channel::ConnectionPromptSubject;

    #[test]
    fn the_agent_login_goes_to_its_mcp_tab_and_the_person_to_connections() {
        let agent: everruns_contracts::typed_id::AgentId = uuid::Uuid::nil().into();
        assert_eq!(
            sign_in_route(ConnectionPromptSubject::Agent, None, Some(agent)),
            format!("/agents/{agent}?tab=mcp")
        );
        assert_eq!(
            sign_in_route(
                ConnectionPromptSubject::Agent,
                Some("/agents/x?tab=mcp".into()),
                Some(agent)
            ),
            "/agents/x?tab=mcp"
        );
        assert_eq!(
            sign_in_route(
                ConnectionPromptSubject::User,
                Some("/elsewhere".into()),
                Some(agent)
            ),
            "/settings/connections"
        );
    }

    #[test]
    fn routes_become_console_links_and_nothing_else_does() {
        assert_eq!(
            absolute("https://app.example/", "/agents/agent_1?tab=mcp"),
            "https://app.example/agents/agent_1?tab=mcp"
        );
        assert_eq!(
            absolute("https://app.example", "https://evil.example/x"),
            "https://app.example/settings/connections"
        );
        assert_eq!(
            absolute("https://app.example", "//evil.example/x"),
            "https://app.example/settings/connections"
        );
    }
}
