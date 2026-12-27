// Connections a helper borrows from the agent that started it
// (knowledge/integrations/helper-connections.md): one lender walk for every
// kind, each kind with its own setting and default.

use super::github::helper_session;
use super::*;
use crate::domains::agents::helper_connections::{HelperConnectionKind, lenders};

async fn session_row(fixture: &McpFixture, session: SessionId) -> crate::storage::SessionRow {
    fixture
        .db
        .get_session_unscoped(session)
        .await
        .unwrap()
        .unwrap()
}

async fn set_mode(fixture: &McpFixture, session: SessionId, kind: &str, mode: &str) {
    let agent = session_row(fixture, session).await.agent_id.unwrap();
    fixture
        .db
        .set_agent_helper_connection_mode(DEFAULT_ORG_ID, agent.uuid(), kind, mode)
        .await
        .unwrap();
}

async fn lender_ids(
    fixture: &McpFixture,
    session: SessionId,
    kind: HelperConnectionKind,
) -> Vec<SessionId> {
    let row = session_row(fixture, session).await;
    lenders(&fixture.db, &row, kind)
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect()
}

/// GitHub and MCP inherit by default, Slack does not; each kind's setting
/// stops only its own walk, and the walk passes through a middle helper only
/// while that helper inherits too.
#[tokio::test]
async fn each_kind_walks_the_starters_by_its_own_setting() {
    let fixture = mcp_setup(ATTENDED, false, false).await;
    let middle = helper_session(&fixture, Some(fixture.session_id), ActorId::from_seed(8)).await;
    let leaf = helper_session(&fixture, Some(middle.0), ActorId::from_seed(9)).await;

    for kind in [HelperConnectionKind::Github, HelperConnectionKind::Mcp] {
        assert_eq!(
            lender_ids(&fixture, leaf.0, kind).await,
            vec![middle.0, fixture.session_id]
        );
    }
    assert!(
        lender_ids(&fixture, leaf.0, HelperConnectionKind::Slack)
            .await
            .is_empty()
    );

    set_mode(&fixture, leaf.0, "slack", "inherit").await;
    assert_eq!(
        lender_ids(&fixture, leaf.0, HelperConnectionKind::Slack).await,
        vec![middle.0],
        "the middle helper keeps Slack to itself by default"
    );

    set_mode(&fixture, middle.0, "mcp", "own").await;
    assert_eq!(
        lender_ids(&fixture, leaf.0, HelperConnectionKind::Mcp).await,
        vec![middle.0]
    );
    assert_eq!(
        lender_ids(&fixture, leaf.0, HelperConnectionKind::Github).await,
        vec![middle.0, fixture.session_id]
    );

    set_mode(&fixture, leaf.0, "github", "own").await;
    assert!(
        lender_ids(&fixture, leaf.0, HelperConnectionKind::Github)
            .await
            .is_empty()
    );
    // A session nobody started has nobody to borrow from.
    assert!(
        lender_ids(&fixture, fixture.session_id, HelperConnectionKind::Github)
            .await
            .is_empty()
    );
}

fn helper_resolver(fixture: &McpFixture, message: Uuid) -> DbConnectionResolver {
    DbConnectionResolver::with_oauth_refresh(
        fixture.db.clone(),
        fixture.encryption.clone(),
        None,
        Arc::new(FakeRefreshExchange {
            calls: AtomicUsize::new(0),
            delay: StdDuration::ZERO,
            result: FakeRefreshResult::Success,
        }),
    )
    .bound_to_input_message(message)
}

/// THREAT[TM-GITHUB-010]: a helper that never signed in to an MCP server
/// uses the sign-in its starting agent holds as itself, unless set to
/// `own`; a person's grant is never lent.
#[tokio::test]
async fn a_helper_uses_its_starters_agent_sign_in_to_an_mcp_server() {
    let fixture = mcp_setup(ATTENDED, false, true).await;
    let (helper, message) =
        helper_session(&fixture, Some(fixture.session_id), ActorId::from_seed(8)).await;
    let token = |fixture: &McpFixture| {
        let resolver = helper_resolver(fixture, message);
        let provider = fixture.provider.clone();
        async move {
            resolver
                .get_mcp_connection_token(helper, &provider, McpServerActsAs::Service)
                .await
                .unwrap()
        }
    };
    assert_eq!(token(&fixture).await.as_deref(), Some("identity-token"));

    set_mode(&fixture, helper, "mcp", "own").await;
    assert_eq!(token(&fixture).await, None);

    // The starter's person holds a grant but its agent does not: nothing.
    let people = mcp_setup(ATTENDED, true, false).await;
    let (helper, message) =
        helper_session(&people, Some(people.session_id), ActorId::from_seed(8)).await;
    assert_eq!(
        helper_resolver(&people, message)
            .get_mcp_connection_token(helper, &people.provider, McpServerActsAs::Service)
            .await
            .unwrap(),
        None
    );
}
