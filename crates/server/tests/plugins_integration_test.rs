// Integration tests for the plugins subsystem.
//
// Tests the full lifecycle:
//   1. Register a local_path marketplace
//   2. Sync to load marketplace.json catalog
//   3. List catalog (microsoft-docs entry present)
//   4. Install plugin → compiled fields present
//   5. GET /v1/platform/capabilities contains the stable plugin installation ref
//   6. Disable / re-enable
//   7. Update (re-compile)
//   8. Uninstall
//
// These tests use in-memory storage and the everruns-core testdata/plugins fixture.
// They require `DEV_MODE=true` (or equivalent deployment grade) so `local_path`
// is accepted. We set `DEPLOYMENT_GRADE=dev` to gate the source-type check.

#[path = "support/test_harness.rs"]
mod test_harness;

use axum::http::StatusCode;
use serde_json::json;
use test_harness::TestServer;

/// Absolute path to the plugin fixtures owned by `everruns-core`.
fn testdata_plugins_path() -> String {
    concat!(env!("CARGO_MANIFEST_DIR"), "/../core/testdata/plugins").to_string()
}

/// Create a TestServer with DEV_MODE so local_path is accepted.
async fn dev_server() -> TestServer {
    // Set DEPLOYMENT_GRADE=dev so validate_source_type accepts local_path.
    unsafe { std::env::set_var("DEPLOYMENT_GRADE", "dev") };
    TestServer::in_memory().await
}

// ============================================================
// Marketplace CRUD
// ============================================================

#[tokio::test]
async fn test_create_marketplace() {
    let server = dev_server().await;
    let path = testdata_plugins_path();

    let resp = server
        .post(
            "/v1/platform/plugin_marketplaces",
            json!({
                "name": "test-fixtures",
                "source_type": "local_path",
                "source": path
            }),
        )
        .await;

    assert_eq!(resp.status(), StatusCode::CREATED, "{}", resp.text());
    let body = resp.json_value();
    assert_eq!(body["name"], "test-fixtures");
    assert_eq!(body["source_type"], "local_path");
    assert_eq!(body["status"], "active");
    assert!(body["id"].as_str().unwrap().starts_with("plgmkt_"));
}

#[tokio::test]
async fn test_update_marketplace_status() {
    let server = dev_server().await;
    let path = testdata_plugins_path();

    let id = server
        .post(
            "/v1/platform/plugin_marketplaces",
            json!({ "name": "update-status", "source_type": "local_path", "source": path }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let updated = server
        .patch(
            &format!("/v1/platform/plugin_marketplaces/{id}"),
            json!({ "status": "disabled" }),
        )
        .await
        .assert_success();

    assert_eq!(updated.json_value()["status"], "disabled");
}

#[tokio::test]
async fn test_delete_marketplace() {
    let server = dev_server().await;
    let path = testdata_plugins_path();

    let id = server
        .post(
            "/v1/platform/plugin_marketplaces",
            json!({ "name": "delete-me", "source_type": "local_path", "source": path }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let del_resp = server
        .delete(&format!("/v1/platform/plugin_marketplaces/{id}"))
        .await;
    assert_eq!(
        del_resp.status(),
        StatusCode::NO_CONTENT,
        "{}",
        del_resp.text()
    );

    // Now it should be gone.
    let get_resp = server
        .get(&format!("/v1/platform/plugin_marketplaces/{id}"))
        .await;
    assert_eq!(get_resp.status(), StatusCode::NOT_FOUND);
}

// ============================================================
// Sync + catalog
// ============================================================

#[tokio::test]
async fn test_sync_and_catalog() {
    let server = dev_server().await;
    let path = testdata_plugins_path();

    // Create marketplace.
    let id = server
        .post(
            "/v1/platform/plugin_marketplaces",
            json!({ "name": "sync-catalog-test", "source_type": "local_path", "source": path }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Sync.
    let sync_resp = server
        .post(
            &format!("/v1/platform/plugin_marketplaces/{id}/sync"),
            json!({}),
        )
        .await
        .assert_success();

    let sync_body = sync_resp.json_value();
    assert!(
        sync_body["last_synced_at"].is_string(),
        "last_synced_at should be set after sync"
    );

    // List catalog entries.
    let catalog_resp = server
        .get(&format!("/v1/platform/plugin_marketplaces/{id}/plugins"))
        .await
        .assert_success();

    let catalog = catalog_resp.json_value();
    let entries = catalog["data"].as_array().unwrap();
    assert!(
        !entries.is_empty(),
        "catalog should have at least one entry"
    );

    let names: Vec<&str> = entries.iter().filter_map(|e| e["name"].as_str()).collect();
    assert!(
        names.contains(&"microsoft-docs"),
        "microsoft-docs should be in catalog; got: {:?}",
        names
    );

    // Installed flag should be false before installation.
    let ms_docs = entries
        .iter()
        .find(|e| e["name"].as_str() == Some("microsoft-docs"))
        .unwrap();
    assert_eq!(ms_docs["installed"], false);
}

// ============================================================
// Install + capability integration
// ============================================================

#[tokio::test]
async fn test_install_plugin_and_capability_listing() {
    let server = dev_server().await;
    let path = testdata_plugins_path();

    // Register + sync marketplace.
    let marketplace_id = server
        .post(
            "/v1/platform/plugin_marketplaces",
            json!({ "name": "install-test-mkt", "source_type": "local_path", "source": path }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();

    server
        .post(
            &format!("/v1/platform/plugin_marketplaces/{marketplace_id}/sync"),
            json!({}),
        )
        .await
        .assert_success();

    // Install the plugin.
    let install_resp = server
        .post(
            "/v1/platform/plugins",
            json!({
                "marketplace_id": marketplace_id,
                "plugin_name": "microsoft-docs"
            }),
        )
        .await;

    assert_eq!(
        install_resp.status(),
        StatusCode::CREATED,
        "install failed: {}",
        install_resp.text()
    );

    let plugin = install_resp.json_value();
    assert_eq!(plugin["name"], "microsoft-docs");
    assert_eq!(plugin["status"], "active");
    assert!(plugin["id"].as_str().unwrap().starts_with("plugin_"));
    let capability_ref = format!("plugin:{}", plugin["id"].as_str().unwrap());
    assert_eq!(plugin["capability_ref"], capability_ref);
    assert_eq!(plugin["marketplace"], "install-test-mkt");

    // GET /v1/platform/capabilities exposes exactly the same stable ref.
    let caps = server.all_capabilities().await;
    let cap_ids: Vec<&str> = caps.iter().filter_map(|c| c["id"].as_str()).collect();
    assert!(
        cap_ids.contains(&capability_ref.as_str()),
        "capabilities should include {capability_ref}; got: {:?}",
        cap_ids
    );
    let plugin_capability = caps
        .iter()
        .find(|capability| capability["id"] == capability_ref)
        .unwrap();
    assert!(
        plugin_capability["icon"]
            .as_str()
            .unwrap()
            .starts_with("data:image/svg+xml;base64,")
    );

    // Assignment persists and reloads with the same stable identity.
    let agent = server
        .post(
            "/v1/platform/agents",
            json!({
                "name": "plugin-capability-agent",
                "display_name": "Plugin Capability Agent",
                "system_prompt": "Use the installed plugin.",
                "capabilities": [{"ref": capability_ref.clone(), "config": {}}]
            }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    let agent_id = agent["id"].as_str().unwrap();
    assert_eq!(agent["capabilities"][0]["ref"], capability_ref);

    let reloaded = server
        .get(&format!("/v1/platform/agents/{agent_id}"))
        .await
        .assert_success()
        .json_value();
    assert_eq!(reloaded["capabilities"][0]["ref"], capability_ref);
    assert!(reloaded["capabilities"][0]["config"]["mcp_servers"].is_object());
    assert!(reloaded["capabilities"][0]["config"]["skills"].is_array());

    // Session assembly hydrates the exact installed definition before runtime
    // contributions are collected. A contributed skill is therefore mounted
    // in a fresh session rather than being skipped as an empty agent config.
    let session = server
        .post(
            "/v1/platform/sessions",
            json!({
                "agent_id": agent_id,
                "title": "Plugin runtime hydration"
            }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    let session_id = session["id"].as_str().unwrap();
    let mounted_skill = server
        .get(&format!(
            "/v1/platform/sessions/{session_id}/fs/.agents/skills/microsoft-docs/SKILL.md"
        ))
        .await
        .assert_success()
        .json_value();
    assert!(
        mounted_skill["content"]
            .as_str()
            .unwrap()
            .contains("Microsoft Learn")
    );

    // Catalog installed flag should now be true.
    let catalog_resp = server
        .get(&format!(
            "/v1/platform/plugin_marketplaces/{marketplace_id}/plugins"
        ))
        .await
        .assert_success();
    let ms_docs = catalog_resp.json_value()["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"].as_str() == Some("microsoft-docs"))
        .unwrap()
        .clone();
    assert_eq!(ms_docs["installed"], true);
}

// ============================================================
// OAuth MCP plugin: anchor + provider wiring (knowledge/integrations/plugins.md)
// ============================================================

/// Collect the set of `mcp_oauth_*` provider ids from the connections API.
async fn mcp_oauth_providers(server: &TestServer) -> std::collections::BTreeSet<String> {
    server
        .get("/v1/platform/user/connections/providers")
        .await
        .assert_success()
        .json_value()
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["connection_type"].as_str() == Some("oauth"))
        .filter_map(|p| p["provider_id"].as_str())
        .filter(|id| id.starts_with("mcp_oauth_"))
        .map(|s| s.to_string())
        .collect()
}

/// Installing a plugin whose `.mcp.json` marks a server `auth: oauth` must
/// create a disabled anchor `mcp_servers` row that surfaces a new
/// `mcp_oauth_*` provider in the connections API, and remove it on uninstall.
#[tokio::test]
async fn test_install_oauth_plugin_creates_connection_provider() {
    let server = dev_server().await;
    let path = testdata_plugins_path();

    let marketplace_id = server
        .post(
            "/v1/platform/plugin_marketplaces",
            json!({ "name": "oauth-mkt", "source_type": "local_path", "source": path }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();

    server
        .post(
            &format!("/v1/platform/plugin_marketplaces/{marketplace_id}/sync"),
            json!({}),
        )
        .await
        .assert_success();

    let before = mcp_oauth_providers(&server).await;

    let install = server
        .post(
            "/v1/platform/plugins",
            json!({ "marketplace_id": marketplace_id, "plugin_name": "oauth-mail" }),
        )
        .await;
    assert_eq!(
        install.status(),
        StatusCode::CREATED,
        "install failed: {}",
        install.text()
    );
    let plugin_id = install.json_value()["id"].as_str().unwrap().to_string();
    let plugin_capability_ref = format!("plugin:{plugin_id}");

    // Exactly one new OAuth provider (the anchor) must appear.
    let after = mcp_oauth_providers(&server).await;
    let new_providers: Vec<&String> = after.difference(&before).collect();
    assert_eq!(
        new_providers.len(),
        1,
        "expected one new mcp_oauth provider; before={before:?} after={after:?}"
    );
    // The anchor's runtime MCP capability id is mcp:{uuid} for the same uuid.
    let anchor_uuid = new_providers[0]
        .strip_prefix("mcp_oauth_")
        .unwrap()
        .to_string();
    let anchor_cap_id = format!("mcp:{anchor_uuid}");

    // The disabled anchor must NOT surface as a runtime MCP capability, and
    // the plugin capability itself must be present.
    let caps = server.all_capabilities().await;
    let cap_ids: Vec<&str> = caps.iter().filter_map(|c| c["id"].as_str()).collect();
    assert!(
        !cap_ids.contains(&anchor_cap_id.as_str()),
        "disabled anchor {anchor_cap_id} must not be a runtime MCP capability; got {cap_ids:?}"
    );
    assert!(
        cap_ids.contains(&plugin_capability_ref.as_str()),
        "{plugin_capability_ref} capability should be listed; got {cap_ids:?}"
    );

    // Uninstall removes the anchor → provider set returns to baseline.
    server
        .delete(&format!("/v1/platform/plugins/{plugin_id}"))
        .await
        .assert_success();
    let after_uninstall = mcp_oauth_providers(&server).await;
    assert_eq!(
        after_uninstall, before,
        "OAuth provider must be gone after uninstall"
    );
}

// ============================================================
// Plugin lifecycle: disable / re-enable / uninstall
// ============================================================

#[tokio::test]
async fn test_plugin_disable_and_enable() {
    let server = dev_server().await;
    let path = testdata_plugins_path();

    let marketplace_id = server
        .post(
            "/v1/platform/plugin_marketplaces",
            json!({ "name": "lifecycle-mkt", "source_type": "local_path", "source": path }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();

    server
        .post(
            &format!("/v1/platform/plugin_marketplaces/{marketplace_id}/sync"),
            json!({}),
        )
        .await
        .assert_success();

    let plugin_id = server
        .post(
            "/v1/platform/plugins",
            json!({ "marketplace_id": marketplace_id, "plugin_name": "microsoft-docs" }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Disable.
    let disabled = server
        .patch(
            &format!("/v1/platform/plugins/{plugin_id}"),
            json!({ "status": "disabled" }),
        )
        .await
        .assert_success();
    assert_eq!(disabled.json_value()["status"], "disabled");
    let disabled_ref = format!("plugin:{plugin_id}");
    let rejected = server
        .post(
            "/v1/platform/agents",
            json!({
                "name": "disabled-plugin-agent",
                "system_prompt": "test",
                "capabilities": [{"ref": disabled_ref, "config": {}}]
            }),
        )
        .await;
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
    assert!(rejected.text().contains("unavailable"));

    // Re-enable.
    let enabled = server
        .patch(
            &format!("/v1/platform/plugins/{plugin_id}"),
            json!({ "status": "active" }),
        )
        .await
        .assert_success();
    assert_eq!(enabled.json_value()["status"], "active");
}

#[tokio::test]
async fn test_uninstall_plugin() {
    let server = dev_server().await;
    let path = testdata_plugins_path();

    let marketplace_id = server
        .post(
            "/v1/platform/plugin_marketplaces",
            json!({ "name": "uninstall-mkt", "source_type": "local_path", "source": path }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();

    server
        .post(
            &format!("/v1/platform/plugin_marketplaces/{marketplace_id}/sync"),
            json!({}),
        )
        .await
        .assert_success();

    let plugin_id = server
        .post(
            "/v1/platform/plugins",
            json!({ "marketplace_id": marketplace_id, "plugin_name": "microsoft-docs" }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let old_capability_ref = format!("plugin:{plugin_id}");

    let del = server
        .delete(&format!("/v1/platform/plugins/{plugin_id}"))
        .await;
    assert_eq!(del.status(), StatusCode::NO_CONTENT, "{}", del.text());

    // Should now be gone.
    let get = server
        .get(&format!("/v1/platform/plugins/{plugin_id}"))
        .await;
    assert_eq!(get.status(), StatusCode::NOT_FOUND);

    // Reinstalling the same manifest name gets a new identity. The old ref
    // remains stale and cannot silently bind to the replacement install.
    let replacement = server
        .post(
            "/v1/platform/plugins",
            json!({ "marketplace_id": marketplace_id, "plugin_name": "microsoft-docs" }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    assert_ne!(replacement["capability_ref"], old_capability_ref);
    let rejected = server
        .post(
            "/v1/platform/agents",
            json!({
                "name": "stale-plugin-agent",
                "system_prompt": "test",
                "capabilities": [{"ref": old_capability_ref, "config": {}}]
            }),
        )
        .await;
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
    assert!(rejected.text().contains("reinstall"));
}

// ============================================================
// Plugin update (re-compile)
// ============================================================

#[tokio::test]
async fn test_update_plugin() {
    let server = dev_server().await;
    let path = testdata_plugins_path();

    let marketplace_id = server
        .post(
            "/v1/platform/plugin_marketplaces",
            json!({ "name": "update-plugin-mkt", "source_type": "local_path", "source": path }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();

    server
        .post(
            &format!("/v1/platform/plugin_marketplaces/{marketplace_id}/sync"),
            json!({}),
        )
        .await
        .assert_success();

    let plugin_id = server
        .post(
            "/v1/platform/plugins",
            json!({ "marketplace_id": marketplace_id, "plugin_name": "microsoft-docs" }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let capability_ref = format!("plugin:{plugin_id}");

    // Update (re-compile from current catalog source).
    let updated = server
        .post(
            &format!("/v1/platform/plugins/{plugin_id}/update"),
            json!({}),
        )
        .await;

    assert_eq!(
        updated.status(),
        StatusCode::OK,
        "update failed: {}",
        updated.text()
    );
    assert_eq!(updated.json_value()["name"], "microsoft-docs");
    assert_eq!(updated.json_value()["capability_ref"], capability_ref);
}

// ============================================================
// Install-time MCP server validation (TM-PLUGIN-003)
// ============================================================

/// A plugin whose .mcp.json points at a private address must be rejected at
/// install time with a 400, mirroring declarative capability validation.
#[tokio::test]
async fn test_install_rejects_unsafe_mcp_server_url() {
    let server = dev_server().await;

    // Build a temp marketplace with one plugin declaring a localhost MCP URL.
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".claude-plugin")).unwrap();
    std::fs::write(
        root.join(".claude-plugin/marketplace.json"),
        serde_json::to_vec(&json!({
            "name": "unsafe-fixtures",
            "owner": {"name": "Test"},
            "plugins": [{"name": "unsafe-mcp", "source": "./unsafe-mcp",
                         "description": "plugin with private MCP url"}]
        }))
        .unwrap(),
    )
    .unwrap();
    let plugin_dir = root.join("unsafe-mcp");
    std::fs::create_dir_all(plugin_dir.join(".claude-plugin")).unwrap();
    std::fs::write(
        plugin_dir.join(".claude-plugin/plugin.json"),
        serde_json::to_vec(&json!({
            "name": "unsafe-mcp",
            "description": "plugin with private MCP url",
            "mcpServers": "./.mcp.json"
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        plugin_dir.join(".mcp.json"),
        serde_json::to_vec(&json!({
            "mcpServers": {"local-loop": {"type": "http", "url": "http://127.0.0.1:8080/mcp"}}
        }))
        .unwrap(),
    )
    .unwrap();

    let resp = server
        .post(
            "/v1/platform/plugin_marketplaces",
            json!({
                "name": "unsafe-fixtures",
                "source_type": "local_path",
                "source": root.to_string_lossy()
            }),
        )
        .await;
    assert_eq!(resp.status(), StatusCode::CREATED, "{}", resp.text());
    let mkt_id = resp.json_value()["id"].as_str().unwrap().to_string();

    let resp = server
        .post(
            &format!("/v1/platform/plugin_marketplaces/{mkt_id}/sync"),
            json!({}),
        )
        .await;
    assert_eq!(resp.status(), StatusCode::OK, "{}", resp.text());

    let resp = server
        .post(
            "/v1/platform/plugins",
            json!({"marketplace_id": mkt_id, "plugin_name": "unsafe-mcp"}),
        )
        .await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "install with private MCP url must be rejected: {}",
        resp.text()
    );
    assert!(
        resp.text().contains("MCP"),
        "error should mention MCP servers: {}",
        resp.text()
    );
}

// ============================================================
// Default marketplace seeding (knowledge/integrations/plugins.md)
// ============================================================

/// The default "everruns" marketplace is seeded at org creation (here: the
/// in-memory dev server's default org seed path). It must appear in the list
/// immediately after the server starts — no manual registration required.
#[tokio::test]
async fn test_default_marketplace_seeded_at_org_creation() {
    let server = dev_server().await;

    let resp = server
        .get("/v1/platform/plugin_marketplaces")
        .await
        .assert_success();
    let data = resp.json_value();
    let marketplaces = data["data"].as_array().unwrap();

    let everruns_mkt = marketplaces
        .iter()
        .find(|m| m["name"].as_str() == Some("everruns"));

    assert!(
        everruns_mkt.is_some(),
        "default 'everruns' marketplace must be seeded at org creation; got: {:?}",
        marketplaces
            .iter()
            .map(|m| m["name"].as_str())
            .collect::<Vec<_>>()
    );

    let mkt = everruns_mkt.unwrap();
    assert_eq!(
        mkt["source_type"].as_str(),
        Some("github"),
        "default marketplace must use source_type 'github'"
    );
    assert_eq!(
        mkt["source"]["repo"].as_str(),
        Some("everruns/plugin-directory"),
        "default marketplace must point at everruns/plugin-directory"
    );
    assert_eq!(
        mkt["status"].as_str(),
        Some("active"),
        "default marketplace must start active"
    );
    assert!(
        mkt["id"].as_str().unwrap().starts_with("plgmkt_"),
        "marketplace id must have plgmkt_ prefix"
    );
    // last_synced_at is NULL until the first explicit sync.
    assert!(
        mkt["last_synced_at"].is_null(),
        "default marketplace must be unsynced on creation, got: {}",
        mkt["last_synced_at"]
    );
}

/// Deleting the default "everruns" marketplace is permanent — it must not
/// reappear on subsequent list calls (no lazy re-seeding on read).
#[tokio::test]
async fn test_default_marketplace_deletion_is_permanent() {
    let server = dev_server().await;

    // Locate the seeded default marketplace.
    let list_resp = server
        .get("/v1/platform/plugin_marketplaces")
        .await
        .assert_success();
    let data = list_resp.json_value();
    let marketplaces = data["data"].as_array().unwrap();

    let everruns_mkt = marketplaces
        .iter()
        .find(|m| m["name"].as_str() == Some("everruns"))
        .expect("default 'everruns' marketplace must be seeded");

    let mkt_id = everruns_mkt["id"].as_str().unwrap().to_string();

    // Delete it.
    let del = server
        .delete(&format!("/v1/platform/plugin_marketplaces/{mkt_id}"))
        .await;
    assert_eq!(
        del.status(),
        StatusCode::NO_CONTENT,
        "delete must succeed: {}",
        del.text()
    );

    // List again — the marketplace must be gone and not have been re-seeded.
    let list2 = server
        .get("/v1/platform/plugin_marketplaces")
        .await
        .assert_success();
    let data2 = list2.json_value();
    let marketplaces2 = data2["data"].as_array().unwrap();

    assert!(
        !marketplaces2
            .iter()
            .any(|m| m["name"].as_str() == Some("everruns")),
        "deleted default marketplace must not reappear (no lazy re-seeding); got: {:?}",
        marketplaces2
            .iter()
            .map(|m| m["name"].as_str())
            .collect::<Vec<_>>()
    );

    // Direct GET must 404.
    let get = server
        .get(&format!("/v1/platform/plugin_marketplaces/{mkt_id}"))
        .await;
    assert_eq!(
        get.status(),
        StatusCode::NOT_FOUND,
        "deleted marketplace must return 404"
    );
}

// ============================================================
// Personal plugins (Settings > Personal > Plugins)
// ============================================================

#[tokio::test]
async fn test_personal_plugin_choices() {
    let server = dev_server().await;
    let path = testdata_plugins_path();
    let marketplace_id = server
        .post(
            "/v1/platform/plugin_marketplaces",
            json!({ "name": "personal-mkt", "source_type": "local_path", "source": path }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();
    server
        .post(
            &format!("/v1/platform/plugin_marketplaces/{marketplace_id}/sync"),
            json!({}),
        )
        .await
        .assert_success();
    let plugin_id = server
        .post(
            "/v1/platform/plugins",
            json!({ "marketplace_id": marketplace_id, "plugin_name": "microsoft-docs" }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let find = |list: &serde_json::Value| {
        list.as_array()
            .expect("a list of plugins")
            .iter()
            .find(|option| option["id"] == plugin_id.as_str())
            .cloned()
            .expect("the approved plugin is listed")
    };

    // Approved, not chosen: the person could add it.
    let listed = server
        .get("/v1/platform/users/me/plugins")
        .await
        .assert_success()
        .json_value();
    let option = find(&listed);
    assert_eq!(option["origin"], "available");
    assert_eq!(option["enabled"], false);

    // Added for themselves.
    let added = server
        .put(
            &format!("/v1/platform/users/me/plugins/{plugin_id}"),
            json!({ "enabled": true }),
        )
        .await
        .assert_success()
        .json_value();
    let option = find(&added);
    assert_eq!(option["origin"], "added");
    assert_eq!(option["enabled"], true);

    // Removed again.
    let removed = server
        .put(
            &format!("/v1/platform/users/me/plugins/{plugin_id}"),
            json!({ "enabled": false }),
        )
        .await
        .assert_success()
        .json_value();
    assert_eq!(find(&removed)["origin"], "available");

    // An unknown or disabled plugin cannot be chosen.
    server
        .put(
            "/v1/platform/users/me/plugins/plugin_00000000000000000000000000000000",
            json!({ "enabled": true }),
        )
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .patch(
            &format!("/v1/platform/plugins/{plugin_id}"),
            json!({ "status": "disabled" }),
        )
        .await
        .assert_success();
    server
        .put(
            &format!("/v1/platform/users/me/plugins/{plugin_id}"),
            json!({ "enabled": true }),
        )
        .await
        .assert_status(StatusCode::NOT_FOUND);
}
