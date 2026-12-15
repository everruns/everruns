//! The org's console Chat and its agent catalog on the data plane.

use super::*;

/// The org's console Chat, as `platform_chat_agent::initialize` makes it:
/// its public id carries its own id, and it has the platform and the
/// person's own MCP servers.
pub(super) async fn console_chat(cp: &ControlPlane) -> crate::storage::AgentRow {
    let harness = harness(&cp.db, ORG).await;
    let id = everruns_contracts::typed_id::AgentId::new();
    let chat = cp
        .db
        .create_agent_with_id(ORG, id, crate::platform_chat_agent::definition(harness, id))
        .await
        .unwrap()
        .expect("a new id");
    cp.db
        .set_agent_capabilities(
            id.uuid(),
            vec![
                ("platform".into(), 0, json!({ "surface": "native" })),
                ("user_mcp".into(), 1, json!({ "manage": true })),
            ],
        )
        .await
        .unwrap();
    chat
}

/// The console's own Chat runs on the data plane in a v2 org (parity,
/// Phase B): its declaration carries the page tools as tools the browser
/// runs, with the platform tools, and it is in the org's catalog like any
/// agent, for its coordination to hand work to.
#[tokio::test]
async fn the_consoles_chat_runs_on_the_data_plane_with_its_page_tools() {
    use everruns_contracts::tool_types::ToolDefinition;
    let (cp, _, _) = control_plane().await;
    let chat = console_chat(&cp).await;
    let layers =
        crate::domains::agent_definitions::resolve(&cp.db, ORG, chat.harness_id, Some(chat.id))
            .await
            .unwrap();
    let package = crate::domains::agent_definitions::compile(&layers)
        .unwrap()
        .package()
        .unwrap();
    let manifest = package.manifest();
    let client: Vec<&str> = manifest
        .tools
        .iter()
        .filter(|tool| matches!(tool, ToolDefinition::ClientSide(_)))
        .map(|tool| tool.name())
        .collect();
    assert!(client.contains(&"read_page_draft"), "{client:?}");
    assert!(client.contains(&"patch_page_draft"), "{client:?}");
    assert!(
        manifest.capabilities.iter().any(|c| c.id() == "platform"),
        "{:?}",
        manifest.capabilities
    );

    let (key, _) =
        crate::domains::agent_definitions::key_for(&cp.db, ORG, chat.harness_id, Some(chat.id))
            .await
            .unwrap();
    let card = catalog::card(&cp, ORG, &key).await.unwrap();
    assert_eq!(
        card.map(|card| card.agent_id),
        Some(chat.id.to_string()),
        "the Chat is in the catalog"
    );
}

/// Every agent of a v2 org is in its data plane's catalog: its own key
/// carries a card with the platform's ids, so a tool that names the agent
/// finds it. A deleted agent leaves the catalog.
#[tokio::test]
async fn an_orgs_agents_are_in_its_data_planes_catalog() {
    let (cp, _, _) = control_plane().await;
    let harness = harness(&cp.db, ORG).await;
    // A real agent's public id carries its own id.
    let id = everruns_contracts::typed_id::AgentId::new();
    let mut helper = crate::platform_chat_agent::definition(harness, id);
    helper.name = format!("helper-{}", uuid::Uuid::new_v4().simple());
    helper.is_built_in = false;
    let helper = cp
        .db
        .create_agent_with_id(ORG, id, helper)
        .await
        .unwrap()
        .expect("a new id");

    catalog::agent_edited(&cp, ORG, helper.id).await.unwrap();
    let (key, _) =
        crate::domains::agent_definitions::key_for(&cp.db, ORG, harness, Some(helper.id))
            .await
            .unwrap();
    let item = cp.db.dp_item(ORG, "agent", &key).await.unwrap().unwrap();
    let body = item.body.unwrap();
    assert_eq!(body["card"]["agent_id"], helper.id.to_string());
    assert_eq!(body["card"]["harness_id"], harness.to_string());
    assert_eq!(body["card"]["agent"]["name"], helper.name.as_str());

    // Already carded: a second edit writes nothing.
    catalog::agent_edited(&cp, ORG, helper.id).await.unwrap();
    let again = cp.db.dp_item(ORG, "agent", &key).await.unwrap().unwrap();
    assert_eq!(again.version, item.version);

    // Deleted as the console does: archived, then deleted.
    assert!(cp.db.delete_agent(ORG, helper.id).await.unwrap());
    assert!(cp.db.destroy_agent(ORG, helper.id).await.unwrap());
    catalog::agent_edited(&cp, ORG, helper.id).await.unwrap();
    let live = cp.db.dp_items_live(ORG).await.unwrap();
    assert!(live.iter().all(|item| item.item_id != key), "{live:?}");
}
