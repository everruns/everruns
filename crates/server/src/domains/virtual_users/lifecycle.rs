// Agent-identity lifecycle.
//
// Every agent has exactly one identity, created in the same statement as the
// agent (database trigger `agent_identity_create`), never shared with another
// agent (`agents_virtual_user_one_to_one`) and never rebound
// (`agent_identity_immutable`). Its status follows the agent's. What is left
// for the server is the identity's principal, which callers that start
// unattended work need as the session owner.

use crate::domains::users::PrincipalService;
use crate::kernel_imports::Caller;
use crate::storage::StorageBackend;
use crate::storage::{AgentRow, PrincipalRow};
use everruns_contracts::typed_id::VirtualUserId;
use std::sync::Arc;

/// Resolve the agent's identity and the principal that owns its unattended
/// work (trigger fires, channels, room wakes, service grants).
///
/// The identity always exists; the principal is ensured on first use and
/// parented to the org's system principal. Fails when the agent is archived,
/// because its identity then is too and must not own new work.
pub(crate) async fn ensure_identity_for_agent(
    db: &Arc<StorageBackend>,
    org_id: i64,
    agent: &AgentRow,
) -> anyhow::Result<(VirtualUserId, PrincipalRow)> {
    let identity_id = match agent.virtual_user_id {
        Some(id) => id,
        // A row read before the identity trigger existed; read it again.
        None => db
            .get_agent(org_id, agent.id)
            .await?
            .and_then(|a| a.virtual_user_id)
            .ok_or_else(|| anyhow::anyhow!("Agent {} has no identity", agent.public_id))?,
    };
    let identity = db
        .get_virtual_user(org_id, identity_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Virtual user not found"))?;
    if identity.status != "active" || identity.usage != "service" {
        anyhow::bail!(
            "Virtual user {} is not active and cannot own new agent work",
            identity_id
        );
    }
    let principal = PrincipalService::new(db.clone())
        .default_owner_principal(&Caller::internal(org_id), Some(identity_id))
        .await?;
    Ok((identity_id, principal))
}

#[cfg(test)]
mod tests {
    //! One agent, one identity: created with the agent, never shared, never
    //! rebound, archived and restored with it.

    use super::*;
    use crate::kernel_imports::DEFAULT_ORG_ID;
    use crate::storage::{CreateAgentRow, CreateHarnessRow};
    use everruns_contracts::typed_id::AgentId;

    /// An agent needs a harness, so seed both. Mirrors the trigger-side helper
    /// rather than inventing a second shape.
    async fn seed_agent(db: &Arc<StorageBackend>) -> AgentRow {
        seed_named_agent(db, "service-mcp-agent").await
    }

    async fn seed_named_agent(db: &Arc<StorageBackend>, name: &str) -> AgentRow {
        let harness = db
            .create_harness(
                DEFAULT_ORG_ID,
                CreateHarnessRow {
                    localizations: Default::default(),
                    name: format!("{name}-harness"),
                    display_name: Some("Identity Harness".to_string()),
                    icon: None,
                    description: None,
                    intro_markdown: None,
                    short_description: None,
                    starters: serde_json::json!([]),
                    system_prompt: Some(String::new()),
                    parent_harness_id: None,
                    default_model_id: None,
                    tags: vec![],
                    initial_files: serde_json::json!([]),
                    mcp_servers: serde_json::json!({}),
                    network_access: None,
                    embedder_metadata: serde_json::json!({}),
                    is_built_in: false,
                },
            )
            .await
            .expect("create harness");

        let public_id = AgentId::new().to_string();
        let created = db
            .create_agent(
                DEFAULT_ORG_ID,
                CreateAgentRow {
                    completion_check: Default::default(),
                    localizations: Default::default(),
                    public_id,
                    name: name.to_string(),
                    display_name: Some("Service MCP Agent".to_string()),
                    description: None,
                    intro_markdown: None,
                    short_description: None,
                    starters: serde_json::json!([]),
                    system_prompt: String::new(),
                    default_model_id: None,
                    harness_id: harness.id,
                    tags: vec![],
                    initial_files: serde_json::json!([]),
                    tools: serde_json::json!([]),
                    mcp_servers: serde_json::json!({}),
                    network_access: None,
                    max_iterations: None,
                    parallel_tool_calls: None,
                    max_output_tokens: None,
                    communication: Default::default(),
                    environments: None,
                    is_built_in: false,
                },
            )
            .await
            .expect("create agent");
        created
    }

    #[tokio::test]
    async fn an_agent_has_its_identity_from_creation() {
        let db = Arc::new(StorageBackend::test_database());
        let agent = seed_agent(&db).await;
        let identity_id = agent
            .virtual_user_id
            .expect("identity created with the agent");
        let identity = db
            .get_virtual_user(DEFAULT_ORG_ID, identity_id)
            .await
            .unwrap()
            .expect("identity row");
        assert_eq!(identity.usage, "service");
        assert_eq!(identity.status, "active");

        let (resolved, principal) = ensure_identity_for_agent(&db, DEFAULT_ORG_ID, &agent)
            .await
            .expect("resolve identity");
        assert_eq!(resolved, identity_id);
        let (again, again_principal) = ensure_identity_for_agent(&db, DEFAULT_ORG_ID, &agent)
            .await
            .expect("resolve identity again");
        assert_eq!(again, identity_id);
        assert_eq!(again_principal.id, principal.id);
    }

    #[tokio::test]
    async fn two_agents_never_share_an_identity() {
        let db = Arc::new(StorageBackend::test_database());
        let first = seed_agent(&db).await;
        let second = seed_named_agent(&db, "second-agent").await;
        assert_ne!(first.virtual_user_id, second.virtual_user_id);

        let shared = sqlx::query("UPDATE agents SET virtual_user_id=$1 WHERE id=$2")
            .bind(first.virtual_user_id)
            .bind(second.id.uuid())
            .execute(db.database().pool())
            .await;
        assert!(
            shared.is_err(),
            "pointing a second agent at the first's identity must fail"
        );
    }

    #[tokio::test]
    async fn an_agent_identity_cannot_be_rebound() {
        let db = Arc::new(StorageBackend::test_database());
        let agent = seed_agent(&db).await;
        let other = VirtualUserId::new();
        db.create_virtual_user(crate::storage::CreateVirtualUserRow {
            usage: "service".to_string(),
            org_id: DEFAULT_ORG_ID,
            id: other,
            name: "spare".to_string(),
            description: None,
            avatar_url: None,
            locale: None,
            timezone: None,
        })
        .await
        .unwrap();
        // Used identities (here: its principal exists) are fixed.
        ensure_identity_for_agent(&db, DEFAULT_ORG_ID, &agent)
            .await
            .expect("principal ensured");
        assert!(
            db.set_virtual_user_id(DEFAULT_ORG_ID, agent.id, other)
                .await
                .is_err()
        );
        let rebound = sqlx::query("UPDATE agents SET virtual_user_id=$1 WHERE id=$2")
            .bind(other)
            .bind(agent.id.uuid())
            .execute(db.database().pool())
            .await;
        assert!(rebound.is_err(), "an agent's identity is fixed");
    }

    #[tokio::test]
    async fn an_unused_identity_can_be_swapped_for_an_existing_account() {
        let db = Arc::new(StorageBackend::test_database());
        let agent = seed_agent(&db).await;
        let created = agent.virtual_user_id.unwrap();
        let adopted = VirtualUserId::new();
        db.create_virtual_user(crate::storage::CreateVirtualUserRow {
            usage: "service".to_string(),
            org_id: DEFAULT_ORG_ID,
            id: adopted,
            name: "ops-bot".to_string(),
            description: None,
            avatar_url: None,
            locale: None,
            timezone: None,
        })
        .await
        .unwrap();
        assert!(
            db.set_virtual_user_id(DEFAULT_ORG_ID, agent.id, adopted)
                .await
                .unwrap()
        );
        let replaced = db
            .get_virtual_user(DEFAULT_ORG_ID, created)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            replaced.status, "deleted",
            "the unused identity is soft-deleted"
        );
        let agent = db
            .get_agent(DEFAULT_ORG_ID, agent.id)
            .await
            .unwrap()
            .unwrap();
        let (resolved, _) = ensure_identity_for_agent(&db, DEFAULT_ORG_ID, &agent)
            .await
            .expect("resolve adopted identity");
        assert_eq!(resolved, adopted);
    }

    #[tokio::test]
    async fn the_identity_follows_the_agent_through_archive_and_restore() {
        let db = Arc::new(StorageBackend::test_database());
        let agent = seed_agent(&db).await;
        let identity_id = agent.virtual_user_id.unwrap();
        ensure_identity_for_agent(&db, DEFAULT_ORG_ID, &agent)
            .await
            .expect("principal ensured while active");

        assert!(db.delete_agent(DEFAULT_ORG_ID, agent.id).await.unwrap());
        let identity = db
            .get_virtual_user(DEFAULT_ORG_ID, identity_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(identity.status, "archived");
        assert!(
            ensure_identity_for_agent(&db, DEFAULT_ORG_ID, &agent)
                .await
                .is_err(),
            "an archived agent's identity must not own new work"
        );

        sqlx::query("UPDATE agents SET status='active', archived_at=NULL WHERE id=$1")
            .bind(agent.id.uuid())
            .execute(db.database().pool())
            .await
            .unwrap();
        let identity = db
            .get_virtual_user(DEFAULT_ORG_ID, identity_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(identity.status, "active");
        ensure_identity_for_agent(&db, DEFAULT_ORG_ID, &agent)
            .await
            .expect("restored agent's identity owns work again");
    }
}
