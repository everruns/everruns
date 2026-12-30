use super::*;
use async_trait::async_trait;
use everruns_contracts::tool_types::{ConnectionRequiredSubject, ToolPolicy};
use everruns_contracts::typed_id::SessionId;
use everruns_core::mcp::{
    McpLogin, McpLoginPrompter, UserMcpLoginStatus, UserMcpServerEntry, UserMcpServerSummary,
    UserMcpStore, UserMcpStoreError, UserMcpStoreResult,
};
use everruns_core::tool_context::ToolContext;
use everruns_core::tools::ToolExecutionResult;
use std::sync::{Arc, Mutex};

/// An in-memory list for one person.
#[derive(Default)]
struct MemoryStore {
    entries: Mutex<Vec<(String, UserMcpServerEntry)>>,
    /// Servers added for this chat only.
    chat: Mutex<Vec<(String, everruns_core::ScopedMcpServer)>>,
    /// Names the agent already has; reported as skipped.
    agent_servers: Vec<String>,
    unavailable: bool,
}

impl MemoryStore {
    fn summary(&self, name: &str, entry: &UserMcpServerEntry) -> UserMcpServerSummary {
        UserMcpServerSummary {
            name: name.to_string(),
            enabled: entry.enabled,
            catalog: entry
                .server
                .preset
                .as_ref()
                .map(|preset| preset.catalog_name().to_string()),
            url: entry.server.url.clone(),
            login: UserMcpLoginStatus::NotConnected,
            skipped: self
                .agent_servers
                .iter()
                .any(|agent| agent == name)
                .then(|| format!("name clash with agent server '{name}'")),
            chat_only: false,
        }
    }

    fn check(&self) -> UserMcpStoreResult<()> {
        if self.unavailable {
            Err(UserMcpStoreError::Unavailable(
                "No person is chatting in this turn".into(),
            ))
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl UserMcpStore for MemoryStore {
    async fn list(&self) -> UserMcpStoreResult<Vec<UserMcpServerSummary>> {
        self.check()?;
        let entries = self.entries.lock().unwrap();
        Ok(entries
            .iter()
            .map(|(name, entry)| self.summary(name, entry))
            .collect())
    }

    async fn upsert(
        &self,
        name: &str,
        entry: UserMcpServerEntry,
    ) -> UserMcpStoreResult<UserMcpServerSummary> {
        self.check()?;
        let summary = self.summary(name, &entry);
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|(existing, _)| existing != name);
        entries.push((name.to_string(), entry));
        Ok(summary)
    }

    async fn remove(&self, name: &str) -> UserMcpStoreResult<bool> {
        self.check()?;
        let mut entries = self.entries.lock().unwrap();
        let before = entries.len();
        entries.retain(|(existing, _)| existing != name);
        Ok(entries.len() != before)
    }

    async fn add_to_chat(
        &self,
        name: &str,
        server: everruns_core::ScopedMcpServer,
    ) -> UserMcpStoreResult<UserMcpServerSummary> {
        self.check()?;
        let mut summary = self.summary(name, &UserMcpServerEntry::enabled(server.clone()));
        summary.chat_only = true;
        self.chat.lock().unwrap().push((name.to_string(), server));
        Ok(summary)
    }

    async fn set_enabled(
        &self,
        name: &str,
        enabled: bool,
    ) -> UserMcpStoreResult<UserMcpServerSummary> {
        self.check()?;
        let mut entries = self.entries.lock().unwrap();
        let (_, entry) = entries
            .iter_mut()
            .find(|(existing, _)| existing == name)
            .ok_or_else(|| UserMcpStoreError::NotFound(name.to_string()))?;
        entry.enabled = enabled;
        Ok(self.summary(name, entry))
    }
}

struct PendingPrompter;

#[async_trait]
impl McpLoginPrompter for PendingPrompter {
    async fn start_login(&self, name: &str) -> UserMcpStoreResult<McpLogin> {
        if name == "public" {
            return Ok(McpLogin::NotNeeded);
        }
        if name == "agent-github" {
            return Ok(McpLogin::Pending {
                provider: "mcp_oauth_456".into(),
                setup_url: "/agents/agent_1?tab=mcp".into(),
                for_agent: true,
                connect_in_chat: Default::default(),
            });
        }
        // Attachments that say `connectInChat: never`.
        if name == "quiet-github" {
            return Ok(McpLogin::Pending {
                provider: "mcp_oauth_789".into(),
                setup_url: "/settings/connections".into(),
                for_agent: false,
                connect_in_chat: everruns_core::McpConnectInChat::Never,
            });
        }
        if name == "quiet-agent-github" {
            return Ok(McpLogin::Pending {
                provider: "mcp_oauth_790".into(),
                setup_url: "/agents/agent_1?tab=mcp".into(),
                for_agent: true,
                connect_in_chat: everruns_core::McpConnectInChat::Never,
            });
        }
        Ok(McpLogin::Pending {
            provider: "mcp_oauth_123".into(),
            setup_url: "/settings/connections".into(),
            for_agent: false,
            connect_in_chat: Default::default(),
        })
    }
}

fn context(store: Arc<MemoryStore>) -> ToolContext {
    ToolContext::new(SessionId::new())
        .with_extension(Arc::new(UserMcpStoreExt(store)))
        .with_extension(Arc::new(McpLoginPrompterExt(Arc::new(PendingPrompter))))
}

fn tool(config: Value, name: &str) -> Box<dyn Tool> {
    UserMcpCapability
        .tools_with_config(&config)
        .into_iter()
        .find(|tool| tool.name() == name)
        .unwrap_or_else(|| panic!("{name} not offered for {config}"))
}

fn error_text(result: &ToolExecutionResult) -> String {
    match result {
        ToolExecutionResult::ToolError(message) => message.clone(),
        other => panic!("expected a tool error, got {other:?}"),
    }
}

#[test]
fn settings_default_and_validate() {
    assert!(user_mcp_use_enabled(&json!({})));
    assert!(user_mcp_use_enabled(&Value::Null));
    assert!(!user_mcp_use_enabled(&json!({"use": false})));
    // Left out, the agent may manage them but asks first.
    assert_eq!(user_mcp_manage_mode(&json!({})), Some(PermissionMode::Ask));
    assert_eq!(
        user_mcp_manage_mode(&json!({"manage": true})),
        Some(PermissionMode::Allow)
    );
    assert!(!user_mcp_manage_enabled(&json!({"manage": false})));
    assert!(user_mcp_manage_enabled(&json!({"manage": true})));
    // Custom URLs mean nothing with manage off.
    assert!(!user_mcp_custom_urls_allowed(
        &json!({"manage": false, "allow_custom_urls": true})
    ));
    assert!(user_mcp_custom_urls_allowed(
        &json!({"manage": true, "allow_custom_urls": true})
    ));
    for ok in [
        json!({"use": true}),
        json!({"manage": true, "allow_custom_urls": false}),
        json!({"use": false, "connect": true}),
    ] {
        assert!(UserMcpCapability.validate_config(&ok).is_ok(), "{ok}");
    }
    for bad in [
        json!({"use": "yes"}),
        json!({"manage": 1}),
        json!({"in_shared_sessions": true}),
        json!({"connect": "yes"}),
    ] {
        assert!(UserMcpCapability.validate_config(&bad).is_err(), "{bad}");
    }
}

#[test]
fn manage_tools_only_with_manage_and_add_enable_need_approval() {
    assert!(
        UserMcpCapability
            .tools_with_config(&json!({"manage": false}))
            .is_empty()
    );
    let tools = UserMcpCapability.tools_with_config(&json!({"manage": true}));
    let mut names: Vec<_> = tools.iter().map(|tool| tool.name().to_string()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "add_user_mcp_server",
            "connect_mcp_server",
            "disable_user_mcp_server",
            "enable_user_mcp_server",
            "list_mcp_catalog",
            "list_user_mcp_servers",
            "remove_user_mcp_server",
        ]
    );
    for tool in &tools {
        let gated = matches!(tool.policy(), ToolPolicy::RequiresApproval);
        assert_eq!(
            gated,
            USER_MCP_APPROVAL_TOOLS.contains(&tool.name()),
            "{}",
            tool.name()
        );
        // Nothing the agent may run unasked is flagged as destructive or
        // outward, so the generic `tool_approval` gate agrees.
        if !gated {
            assert_ne!(tool.hints().destructive, Some(true), "{}", tool.name());
            assert_ne!(tool.hints().open_world, Some(true), "{}", tool.name());
        }
    }
}

/// What each setting means to the permission check.
#[test]
fn changing_servers_is_declared_as_the_persons_permission() {
    use everruns_contracts::permissions::{PermissionAccount, PermissionScope};
    let declared = |config: Value, name: &str| {
        tool(config, name)
            .hints()
            .permission
            .unwrap_or_else(|| panic!("{name} declares no permission"))
    };
    let catalog = json!({"catalog": "linear"});
    let custom = json!({"name": "x", "url": "https://x.example/mcp"});

    let add = declared(json!({}), "add_user_mcp_server");
    let listed = add.for_call(&catalog);
    assert_eq!(listed.name, ADD_PERMISSION);
    assert_eq!(listed.default, PermissionMode::Ask);
    assert_eq!(listed.acts_as, PermissionAccount::Person);
    assert_eq!(listed.target_of(&catalog).unwrap().id, "linear");
    assert_eq!(listed.groups[0].name, MANAGE_GROUP);
    let by_url = add.for_call(&custom);
    assert_eq!(by_url.name, ADD_CUSTOM_PERMISSION);
    assert_eq!(by_url.default, PermissionMode::Never);
    assert!(by_url.groups.is_empty(), "no group covers an address");
    assert!(!listed.groups[0].includes.contains(&by_url.name));

    let open = declared(json!({"allow_custom_urls": true}), "add_user_mcp_server");
    let by_url = open.for_call(&custom);
    assert_eq!(by_url.default, PermissionMode::Ask);
    assert_eq!(by_url.longest, PermissionScope::Chat);

    for (name, asks) in [
        ("enable_user_mcp_server", PermissionMode::Ask),
        ("disable_user_mcp_server", PermissionMode::Allow),
        ("remove_user_mcp_server", PermissionMode::Allow),
    ] {
        assert_eq!(declared(json!({}), name).default, asks, "{name}");
        let allowed = declared(json!({"manage": true}), name);
        assert_eq!(allowed.default, PermissionMode::Allow, "{name}");
    }
    for name in [
        "list_user_mcp_servers",
        "list_mcp_catalog",
        "connect_mcp_server",
    ] {
        assert!(tool(json!({}), name).hints().permission.is_none(), "{name}");
    }
}

#[test]
fn model_definitions_follow_management_and_url_configuration() {
    for config in [
        json!({}),
        json!({"manage": false}),
        json!({"manage": false, "connect": true}),
        json!({"manage": true}),
        json!({"manage": true, "allow_custom_urls": true}),
    ] {
        let expected: Vec<_> = UserMcpCapability
            .tools_with_config(&config)
            .iter()
            .map(|tool| tool.to_definition())
            .collect();
        let definitions = UserMcpCapability.tool_definitions_with_config(&config);
        assert_eq!(
            serde_json::to_value(definitions).unwrap(),
            serde_json::to_value(expected).unwrap(),
            "model-facing and executable tools disagree for {config}",
        );
    }
}

#[tokio::test]
async fn custom_url_is_refused_unless_allowed() {
    let add = tool(json!({"manage": true}), "add_user_mcp_server");
    assert!(add.parameters_schema()["properties"].get("url").is_none());
    let store = Arc::new(MemoryStore::default());
    let result = add
        .execute_with_context(
            json!({"name": "notes", "url": "https://mcp.example.com/mcp"}),
            &context(store.clone()),
        )
        .await;
    assert!(error_text(&result).contains("catalog"));
    assert!(store.entries.lock().unwrap().is_empty());

    let add = tool(
        json!({"manage": true, "allow_custom_urls": true}),
        "add_user_mcp_server",
    );
    assert!(add.parameters_schema()["properties"].get("url").is_some());
    let result = add
        .execute_with_context(
            json!({"name": "notes", "url": "https://mcp.example.com/mcp"}),
            &context(store.clone()),
        )
        .await;
    assert!(result.is_success(), "{result:?}");
    assert_eq!(
        store.entries.lock().unwrap()[0].1.server.url,
        "https://mcp.example.com/mcp"
    );
}

#[tokio::test]
async fn chat_scope_adds_to_this_chat_only() {
    let store = Arc::new(MemoryStore::default());
    let add = tool(json!({"manage": true}), "add_user_mcp_server");
    assert_eq!(
        add.parameters_schema()["properties"]["scope"]["enum"],
        json!(["list", "chat"])
    );
    let ToolExecutionResult::Success(added) = add
        .execute_with_context(
            json!({"catalog": "linear", "scope": "chat"}),
            &context(store.clone()),
        )
        .await
    else {
        panic!("chat add failed");
    };
    assert_eq!(added["added"]["chat_only"], true);
    assert!(
        store.entries.lock().unwrap().is_empty(),
        "the list is untouched"
    );
    let chat = store.chat.lock().unwrap().clone();
    assert_eq!(chat.len(), 1);
    assert_eq!(chat[0].0, "linear");
    assert_eq!(
        chat[0].1.preset.as_ref().map(|p| p.catalog_name()),
        Some("linear")
    );

    // The custom-URL rule holds for this chat too, and an unknown scope fails.
    let result = add
        .execute_with_context(
            json!({"name": "notes", "url": "https://mcp.example.com/mcp", "scope": "chat"}),
            &context(store.clone()),
        )
        .await;
    assert!(error_text(&result).contains("catalog"));
    let result = add
        .execute_with_context(
            json!({"catalog": "linear", "scope": "forever"}),
            &context(store.clone()),
        )
        .await;
    assert!(error_text(&result).contains("Unknown scope"));
    assert_eq!(store.chat.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn chat_scope_is_refused_by_a_store_without_conversations() {
    // A store that keeps only the list (a terminal host) refuses it.
    struct ListOnly;
    #[async_trait]
    impl UserMcpStore for ListOnly {
        async fn list(&self) -> UserMcpStoreResult<Vec<UserMcpServerSummary>> {
            Ok(Vec::new())
        }
        async fn upsert(
            &self,
            _: &str,
            _: UserMcpServerEntry,
        ) -> UserMcpStoreResult<UserMcpServerSummary> {
            unreachable!("chat scope never touches the list")
        }
        async fn remove(&self, _: &str) -> UserMcpStoreResult<bool> {
            Ok(false)
        }
        async fn set_enabled(&self, _: &str, _: bool) -> UserMcpStoreResult<UserMcpServerSummary> {
            unreachable!()
        }
    }
    let context = ToolContext::new(SessionId::new())
        .with_extension(Arc::new(UserMcpStoreExt(Arc::new(ListOnly))));
    let result = tool(json!({"manage": true}), "add_user_mcp_server")
        .execute_with_context(json!({"catalog": "linear", "scope": "chat"}), &context)
        .await;
    assert!(error_text(&result).contains("this conversation only"));
}

#[tokio::test]
async fn add_from_catalog_then_list_reports_clashes() {
    let store = Arc::new(MemoryStore {
        agent_servers: vec!["github".into()],
        ..Default::default()
    });
    let config = json!({"manage": true});
    for catalog in ["linear", "github"] {
        let result = tool(config.clone(), "add_user_mcp_server")
            .execute_with_context(json!({"catalog": catalog}), &context(store.clone()))
            .await;
        assert!(result.is_success(), "{result:?}");
    }
    let ToolExecutionResult::Success(listed) = tool(config, "list_user_mcp_servers")
        .execute_with_context(json!({}), &context(store))
        .await
    else {
        panic!("list failed");
    };
    let servers = listed["servers"].as_array().unwrap();
    assert_eq!(servers[0]["catalog"], "linear");
    assert!(servers[0].get("skipped").is_none());
    assert_eq!(servers[1]["name"], "github");
    assert!(
        servers[1]["skipped"]
            .as_str()
            .unwrap()
            .contains("name clash")
    );
}

#[tokio::test]
async fn tools_fail_clearly_without_a_person_or_a_store() {
    let config = json!({"manage": true});
    let store = Arc::new(MemoryStore {
        unavailable: true,
        ..Default::default()
    });
    let result = tool(config.clone(), "list_user_mcp_servers")
        .execute_with_context(json!({}), &context(store))
        .await;
    assert!(error_text(&result).contains("No person"));

    let bare = ToolContext::new(SessionId::new());
    let result = tool(config, "remove_user_mcp_server")
        .execute_with_context(json!({"name": "linear"}), &bare)
        .await;
    assert!(error_text(&result).contains("not available"));
}

#[tokio::test]
async fn catalog_discovery_is_readonly_and_hosts_without_catalogs_refuse_explicitly() {
    let catalog = tool(json!({"manage": true}), "list_mcp_catalog");
    assert_eq!(catalog.hints().readonly, Some(true));
    assert!(!matches!(catalog.policy(), ToolPolicy::RequiresApproval));
    let call = everruns_contracts::tool_types::ToolCall {
        id: "catalog-narration".into(),
        name: catalog.name().into(),
        arguments: json!({}),
    };
    use everruns_core::tool_narration::{ToolNarrationContext, ToolNarrationPhase};
    for phase in [
        ToolNarrationPhase::Started,
        ToolNarrationPhase::Waiting,
        ToolNarrationPhase::Completed,
        ToolNarrationPhase::Failed,
    ] {
        assert!(
            catalog
                .narrate(&call, phase, None, ToolNarrationContext::default())
                .unwrap()
                .contains("approved MCP servers")
        );
    }
    let bare = ToolContext::new(SessionId::new());
    assert!(error_text(&catalog.execute_with_context(json!({}), &bare).await).contains("no store"));
    let context = context(Arc::new(MemoryStore::default()));
    let result = catalog.execute_with_context(json!({}), &context).await;
    assert!(error_text(&result).contains("catalog is not available"));
    let result = catalog
        .execute_with_context(json!({"cursor": 3}), &context)
        .await;
    assert!(error_text(&result).contains("cursor must be a string"));
}

#[tokio::test]
async fn remove_disable_and_missing_names() {
    let store = Arc::new(MemoryStore::default());
    let config = json!({"manage": true});
    tool(config.clone(), "add_user_mcp_server")
        .execute_with_context(json!({"catalog": "linear"}), &context(store.clone()))
        .await;
    let result = tool(config.clone(), "disable_user_mcp_server")
        .execute_with_context(json!({"name": "linear"}), &context(store.clone()))
        .await;
    assert!(result.is_success());
    assert!(!store.entries.lock().unwrap()[0].1.enabled);
    let result = tool(config.clone(), "remove_user_mcp_server")
        .execute_with_context(json!({"name": "linear"}), &context(store.clone()))
        .await;
    assert!(result.is_success());
    let result = tool(config, "remove_user_mcp_server")
        .execute_with_context(json!({"name": "linear"}), &context(store))
        .await;
    assert!(error_text(&result).contains("No MCP server named 'linear'"));
}

#[test]
fn connect_setting_offers_only_the_connect_tool() {
    let config = json!({"use": false, "manage": false, "connect": true});
    assert!(user_mcp_connect_enabled(&config));
    assert!(!user_mcp_connect_enabled(&json!({"manage": false})));
    let names: Vec<_> = UserMcpCapability
        .tools_with_config(&config)
        .iter()
        .map(|tool| tool.name().to_string())
        .collect();
    assert_eq!(names, ["connect_mcp_server"]);
    assert!(UserMcpCapability.before_tool_hooks(&config).is_empty());
}

#[tokio::test]
async fn connect_for_an_agent_server_asks_for_the_agents_login() {
    let store = Arc::new(MemoryStore::default());
    let connect = tool(json!({"connect": true}), "connect_mcp_server");
    let result = connect
        .execute_with_context(json!({"name": "agent-github"}), &context(store))
        .await;
    let ToolExecutionResult::ConnectionRequired {
        provider,
        subject,
        setup_url,
    } = result
    else {
        panic!("expected a Connect card, got {result:?}");
    };
    assert_eq!(provider, "mcp_oauth_456");
    assert_eq!(subject, Some(ConnectionRequiredSubject::Agent));
    assert_eq!(setup_url.as_deref(), Some("/agents/agent_1?tab=mcp"));
}

#[tokio::test]
async fn connect_shows_the_connect_card_and_never_a_credential() {
    let store = Arc::new(MemoryStore::default());
    let connect = tool(json!({"manage": true}), "connect_mcp_server");
    let result = connect
        .execute_with_context(json!({"name": "linear"}), &context(store.clone()))
        .await;
    let ToolExecutionResult::ConnectionRequired {
        provider,
        subject,
        setup_url,
    } = result
    else {
        panic!("expected a Connect card, got {result:?}");
    };
    assert_eq!(provider, "mcp_oauth_123");
    assert_eq!(subject, Some(ConnectionRequiredSubject::User));
    assert_eq!(setup_url.as_deref(), Some("/settings/connections"));

    let result = connect
        .execute_with_context(json!({"name": "public"}), &context(store))
        .await;
    assert!(result.is_success());
}

#[tokio::test]
async fn connect_in_chat_never_returns_the_settings_link_instead_of_a_card() {
    let store = Arc::new(MemoryStore::default());
    let connect = tool(json!({"connect": true}), "connect_mcp_server");
    for (name, setup_url) in [
        ("quiet-github", "/settings/connections"),
        ("quiet-agent-github", "/agents/agent_1?tab=mcp"),
    ] {
        let result = connect
            .execute_with_context(json!({ "name": name }), &context(store.clone()))
            .await;
        assert!(
            !matches!(result, ToolExecutionResult::ConnectionRequired { .. }),
            "{name}: `never` must not show a card, got {result:?}"
        );
        let message = error_text(&result);
        assert!(message.contains(name), "{message}");
        assert!(message.contains(setup_url), "{message}");
    }
}

#[tokio::test]
async fn add_and_enable_follow_shared_approval_modes() {
    use everruns_contracts::tool_types::{ToolCall, ToolDefinition};
    use everruns_core::builtins::{ApprovalDecision, ToolApprovalCapability, ToolApprover};
    use everruns_core::tool_hooks::BeforeToolDecision;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Approver {
        decision: ApprovalDecision,
        asked: AtomicUsize,
    }

    #[async_trait]
    impl ToolApprover for Approver {
        async fn approve(
            &self,
            _: SessionId,
            _: &ToolCall,
            _: &ToolDefinition,
        ) -> ApprovalDecision {
            self.asked.fetch_add(1, Ordering::SeqCst);
            self.decision
        }
    }

    for mode in [None, Some("off"), Some("normal"), Some("protective")] {
        for answer in [
            ApprovalDecision::Allow,
            ApprovalDecision::Reject,
            ApprovalDecision::Deferred,
        ] {
            for name in ["add_user_mcp_server", "enable_user_mcp_server"] {
                let approver = Arc::new(Approver {
                    decision: answer,
                    asked: AtomicUsize::new(0),
                });
                let config = json!({"manage": true});
                let mut hooks = UserMcpCapability.before_tool_hooks(&config);
                if let Some(mode) = mode {
                    hooks.extend(
                        ToolApprovalCapability::new(approver.clone())
                            .before_tool_hooks(&json!({"mode": mode})),
                    );
                }
                let store = Arc::new(MemoryStore::default());
                // Enabling must change an existing, disabled entry.
                if name == "enable_user_mcp_server" {
                    tool(config.clone(), "add_user_mcp_server")
                        .execute_with_context(json!({"catalog": "linear"}), &context(store.clone()))
                        .await;
                    store.set_enabled("linear", false).await.unwrap();
                }
                let context = context(store.clone());
                let tool = tool(config, name);
                let mut call = ToolCall {
                    id: "call_mcp".into(),
                    name: name.into(),
                    arguments: if name == "add_user_mcp_server" {
                        json!({"catalog": "linear"})
                    } else {
                        json!({"name": "linear"})
                    },
                };
                let gated = matches!(mode, Some("normal" | "protective"));
                let should_run = !gated || answer == ApprovalDecision::Allow;
                let mut ran = true;
                for hook in hooks {
                    match hook
                        .before_exec(call.clone(), &tool.to_definition(), &context)
                        .await
                    {
                        BeforeToolDecision::Continue(next) => call = next,
                        decision => {
                            assert!(!should_run, "{name}: {mode:?}, {answer:?}: {decision:?}");
                            assert_eq!(
                                matches!(decision, BeforeToolDecision::Defer { .. }),
                                answer == ApprovalDecision::Deferred,
                            );
                            ran = false;
                            break;
                        }
                    }
                }
                assert_eq!(ran, should_run, "{name}: {mode:?}, {answer:?}");
                if ran {
                    let result = tool.execute_with_context(call.arguments, &context).await;
                    assert!(result.is_success(), "{name}: {result:?}");
                }
                assert_eq!(approver.asked.load(Ordering::SeqCst), usize::from(gated));
                let entries = store.entries.lock().unwrap();
                assert_eq!(
                    entries.len(),
                    if name == "enable_user_mcp_server" {
                        1
                    } else {
                        usize::from(should_run)
                    },
                    "{name}: {mode:?}, {answer:?}",
                );
                assert_eq!(
                    entries.iter().any(|(_, entry)| entry.enabled),
                    should_run,
                    "{name}: {mode:?}, {answer:?}",
                );
            }
        }
    }
}
