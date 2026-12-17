//! End-to-end MCP wiring through the real in-process runtime
//! (knowledge/integrations/runtime-mcp.md D4): a session's scoped MCP server is discovered at
//! `tools/list`, its tool appears to the (scripted) LLM, and the resulting
//! `mcp_*` tool call is routed back out as `tools/call`.
//!
//! A fake `EgressService` returns canned MCP responses so the test is offline.
//! A public IP-literal URL passes the runtime's DNS-pinned SSRF validation
//! without resolving (and the fake egress never actually connects).

use async_trait::async_trait;
use everruns_contracts::driver_registry::DriverRegistry;
use everruns_contracts::model_spec::ModelSpec;
use everruns_contracts::provider::DriverId;
use everruns_contracts::tool_types::{ToolCall, ToolResult};
use everruns_core::command::{CommandDescriptor, CommandSource};
use everruns_core::host::HostComposition;
use everruns_core::host::{AgentBuilder, HarnessBuilder, SessionBuilder};
use everruns_core::{
    Capability, CapabilityMcpServer, CapabilityMcpServers, CapabilityRegistry, CapabilityStatus,
    EgressRequest, EgressResponse, EgressResult, EgressService, EgressStreamResponse,
    McpServerActsAs, ScopedMcpServer, ScopedMcpServers, Tool, ToolExecutionResult,
    tool_context::ToolContext,
};
use everruns_llmsim::LlmSimRuntimeExt;
use everruns_llmsim::{LlmSimConfig, SimToolCall, SimTurn};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// A public, non-blocked IP literal: passes SSRF validation without DNS and is
/// never actually connected to because egress is faked.
const FAKE_URL: &str = "http://8.8.8.8/mcp";

#[derive(Default)]
struct McpTraffic {
    tools_list_calls: usize,
    tools_call_names: Vec<String>,
}

/// Fake egress that answers MCP JSON-RPC requests from canned data and records
/// what it was asked to do.
struct FakeMcpEgress {
    traffic: Arc<Mutex<McpTraffic>>,
}

#[async_trait]
impl EgressService for FakeMcpEgress {
    async fn send(&self, request: EgressRequest) -> EgressResult<EgressResponse> {
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let method = body.get("method").and_then(Value::as_str).unwrap_or("");

        let result = match method {
            "tools/list" => {
                self.traffic.lock().unwrap().tools_list_calls += 1;
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": { "tools": [{
                        "name": "echo",
                        "description": "Echo a message",
                        "inputSchema": { "type": "object", "properties": { "message": { "type": "string" } } }
                    }]}
                })
            }
            "tools/call" => {
                let name = body
                    .get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                self.traffic.lock().unwrap().tools_call_names.push(name);
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": { "content": [{ "type": "text", "text": "mcp-says-hi" }], "isError": false }
                })
            }
            other => {
                json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32601, "message": format!("unexpected method: {other}") } })
            }
        };

        Ok(EgressResponse {
            status: 200,
            headers: Default::default(),
            body: serde_json::to_vec(&result).unwrap(),
        })
    }

    async fn send_stream(&self, request: EgressRequest) -> EgressResult<EgressStreamResponse> {
        let response = self.send(request).await?;
        Ok(EgressStreamResponse {
            status: response.status,
            headers: response.headers,
            body: Box::pin(futures::stream::iter([Ok(response.body)])),
        })
    }
}

fn scoped_servers() -> ScopedMcpServers {
    let mut servers = ScopedMcpServers::default();
    servers.insert(
        "docs".to_string(),
        ScopedMcpServer {
            url: FAKE_URL.to_string(),
            ..Default::default()
        },
    );
    servers
}

fn platform_with_egress(traffic: Arc<Mutex<McpTraffic>>) -> HostComposition {
    HostComposition::builder()
        .capability_registry(CapabilityRegistry::new())
        .driver_registry(DriverRegistry::new())
        .egress_service(Arc::new(FakeMcpEgress { traffic }))
        .build()
}

#[derive(Default)]
struct HookCounts {
    pre: AtomicUsize,
    post: AtomicUsize,
}

struct LiveTool;

#[async_trait]
impl Tool for LiveTool {
    fn name(&self) -> &str {
        "live_echo"
    }

    fn description(&self) -> &str {
        "Echo a value from a live capability."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": { "value": { "type": "string" } },
            "required": ["value"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, arguments: Value) -> ToolExecutionResult {
        ToolExecutionResult::success(json!({ "echo": arguments["value"] }))
    }
}

struct CountingPreHook(Arc<HookCounts>);

#[async_trait]
impl everruns_core::tool_hooks::BeforeToolHook for CountingPreHook {
    async fn before_exec(
        &self,
        tool_call: ToolCall,
        _tool_def: &everruns_contracts::tool_types::ToolDefinition,
        _context: &ToolContext,
    ) -> everruns_core::tool_hooks::BeforeToolDecision {
        self.0.pre.fetch_add(1, Ordering::SeqCst);
        everruns_core::tool_hooks::BeforeToolDecision::Continue(tool_call)
    }
}

struct CountingPostHook(Arc<HookCounts>);

#[async_trait]
impl everruns_core::tool_hooks::AfterToolHook for CountingPostHook {
    async fn after_exec(
        &self,
        _tool_call: &ToolCall,
        _tool_def: &everruns_contracts::tool_types::ToolDefinition,
        _result: &mut ToolResult,
        _context: &ToolContext,
    ) {
        self.0.post.fetch_add(1, Ordering::SeqCst);
    }
}

struct LiveCapability {
    hooks: Arc<HookCounts>,
}

impl Capability for LiveCapability {
    fn id(&self) -> &str {
        "live_test"
    }

    fn name(&self) -> &str {
        "Live Test"
    }

    fn description(&self) -> &str {
        "Exercises every live capability surface."
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn system_prompt_addition(&self) -> Option<&str> {
        Some("LIVE_CAPABILITY_PROMPT")
    }

    fn tools(&self) -> Vec<Box<dyn Tool>> {
        vec![Box::new(LiveTool)]
    }

    fn before_tool_hooks(
        &self,
        _config: &serde_json::Value,
    ) -> Vec<Arc<dyn everruns_core::tool_hooks::BeforeToolHook>> {
        vec![Arc::new(CountingPreHook(self.hooks.clone()))]
    }

    fn after_tool_hooks(
        &self,
        _config: &serde_json::Value,
    ) -> Vec<Arc<dyn everruns_core::tool_hooks::AfterToolHook>> {
        vec![Arc::new(CountingPostHook(self.hooks.clone()))]
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        vec![CommandDescriptor {
            name: "live".to_string(),
            description: "Live command".to_string(),
            args: vec![],
            source: CommandSource::System,
        }]
    }

    fn mcp_servers(&self, _config: &serde_json::Value) -> CapabilityMcpServers {
        scoped_servers()
            .into_iter()
            .map(|(name, server)| {
                (
                    name,
                    CapabilityMcpServer::new(server, McpServerActsAs::None),
                )
            })
            .collect()
    }

    fn validate_config(&self, config: &Value) -> std::result::Result<(), String> {
        if config.get("enabled").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err("enabled must be true".to_string())
        }
    }
}

#[tokio::test]
async fn runtime_discovers_and_executes_scoped_mcp_tool() {
    let traffic = Arc::new(Mutex::new(McpTraffic::default()));
    let seed = 808u128;
    let harness_id = everruns_contracts::typed_id::HarnessId::from_seed(seed);
    let agent_id = everruns_contracts::typed_id::AgentId::from_seed(seed);
    let session_id = everruns_contracts::typed_id::SessionId::from_seed(seed);

    let mcp_tool_call = ToolCall {
        id: "call_1".to_string(),
        name: "mcp_docs__echo".to_string(),
        arguments: json!({ "message": "hi" }),
    };

    let runtime = everruns::batteries::runtime_builder()
        .host_composition(platform_with_egress(traffic.clone()))
        .llm_sim_as_default(
            LlmSimConfig::fixed("Calling the docs MCP tool.")
                .with_tool_call_sequence(vec![vec![mcp_tool_call], vec![]]),
        )
        .default_model(ModelSpec::on((DriverId::LlmSim).as_str(), "llmsim-model"))
        .harness(
            HarnessBuilder::new("mcp", "You are an MCP test assistant.")
                .id(harness_id)
                .build(),
        )
        .agent(
            AgentBuilder::new("mcp-agent", "Use the MCP tools provided.")
                .id(agent_id)
                .max_iterations(8)
                .build(),
        )
        .session(
            SessionBuilder::new(harness_id)
                .id(session_id)
                .agent(agent_id)
                .mcp_servers(scoped_servers())
                .build(),
        )
        .build()
        .await
        .expect("runtime builds");

    let context = runtime
        .load_context(session_id)
        .await
        .expect("context inspection discovers MCP tools");
    assert!(
        context
            .turn_agent
            .tools
            .iter()
            .any(|tool| tool.name() == "mcp_docs__echo"),
        "load_context must use the same MCP discovery path as execution"
    );

    let result = runtime
        .run_text_turn(session_id, "Use the docs MCP echo tool.")
        .await
        .expect("turn runs");
    assert!(result.success, "turn should succeed");

    let traffic = traffic.lock().unwrap();
    assert!(
        traffic.tools_list_calls >= 1,
        "scoped MCP server should be discovered via tools/list"
    );
    assert_eq!(
        traffic.tools_call_names,
        vec!["echo".to_string()],
        "the mcp_docs__echo call should be routed out as a tools/call for 'echo'"
    );
}

/// A host renders MCP status, reconnects and waits for changes purely through
/// the runtime readiness API (EVE-1342), without its own projection.
#[tokio::test]
async fn host_reads_probes_and_watches_mcp_readiness() {
    let traffic = Arc::new(Mutex::new(McpTraffic::default()));
    let seed = 1342u128;
    let harness_id = everruns_contracts::typed_id::HarnessId::from_seed(seed);
    let session_id = everruns_contracts::typed_id::SessionId::from_seed(seed);
    let runtime = everruns::batteries::runtime_builder()
        .host_composition(platform_with_egress(traffic.clone()))
        .llm_sim_as_default(LlmSimConfig::fixed("unused"))
        .default_model(ModelSpec::on((DriverId::LlmSim).as_str(), "llmsim-model"))
        .harness(
            HarnessBuilder::new("mcp", "MCP readiness.")
                .id(harness_id)
                .build(),
        )
        .session(
            SessionBuilder::new(harness_id)
                .id(session_id)
                .mcp_servers(scoped_servers())
                .build(),
        )
        .build()
        .await
        .expect("runtime builds");

    let cold = runtime.mcp_readiness(session_id).await.expect("readiness");
    let docs = cold
        .server("docs")
        .expect("one entry per configured server");
    assert_eq!(docs.status, everruns::McpDiscoveryStatus::Pending);
    assert_eq!((docs.last_probe, docs.tool_count), (None, 0));
    assert_eq!(
        traffic.lock().unwrap().tools_list_calls,
        0,
        "reading readiness never starts discovery"
    );

    let mut watch = runtime.watch_mcp_readiness();
    let seen = watch.revision();
    let probed = runtime
        .probe_mcp(session_id, None)
        .await
        .expect("reconnect probes every eager server");
    let docs = probed.server("docs").expect("docs");
    assert_eq!(docs.status, everruns::McpDiscoveryStatus::Ready);
    assert_eq!(docs.tool_count, 1);
    assert!(docs.last_probe.is_some() && docs.reason.is_none());
    assert!(probed.revision > cold.revision);
    assert!(watch.changed().await.expect("cache alive") > seen);
    assert_eq!(traffic.lock().unwrap().tools_list_calls, 1);
    assert_eq!(
        runtime
            .mcp_discovery_statuses(session_id)
            .await
            .expect("statuses"),
        vec![("docs".to_string(), everruns::McpDiscoveryStatus::Ready)]
    );

    // The probed catalog serves the next turn without another tools/list.
    let context = runtime.load_context(session_id).await.expect("context");
    assert!(
        context
            .turn_agent
            .tools
            .iter()
            .any(|tool| tool.name() == "mcp_docs__echo")
    );
    assert_eq!(traffic.lock().unwrap().tools_list_calls, 1);

    let error = runtime
        .probe_mcp(session_id, Some("missing"))
        .await
        .expect_err("unknown server is rejected");
    assert!(error.to_string().contains("missing"), "{error}");
}

#[tokio::test]
async fn live_capability_activation_and_deactivation_refresh_every_surface() {
    let traffic = Arc::new(Mutex::new(McpTraffic::default()));
    let hooks = Arc::new(HookCounts::default());
    let mut capabilities = CapabilityRegistry::new();
    capabilities.register(LiveCapability {
        hooks: hooks.clone(),
    });
    let platform = HostComposition::builder()
        .capability_registry(capabilities)
        .driver_registry(DriverRegistry::new())
        .egress_service(Arc::new(FakeMcpEgress {
            traffic: traffic.clone(),
        }))
        .build();

    let runtime = everruns::batteries::runtime_builder()
        .host_composition(platform)
        .llm_sim_as_default(LlmSimConfig::scripted(vec![
            SimTurn::Assistant("before activation".to_string()),
            SimTurn::ToolCalls(vec![
                SimToolCall {
                    name: "live_echo".to_string(),
                    arguments: json!({ "value": "hello" }),
                    id: None,
                },
                SimToolCall {
                    name: "mcp_docs__echo".to_string(),
                    arguments: json!({ "message": "hi" }),
                    id: None,
                },
            ]),
            SimTurn::Assistant("after live tools".to_string()),
            SimTurn::Assistant("after deactivation".to_string()),
        ]))
        .single_session(|session| {
            session
                .harness("live", "Base prompt")
                .agent("live-agent", "Base agent prompt")
                .agent_max_iterations(8)
        })
        .build()
        .await
        .expect("runtime builds");
    let session_id = runtime.default_session_id().expect("session id");

    runtime
        .run_text_turn(session_id, "Before activation")
        .await
        .expect("initial turn runs");
    let before = runtime.load_context(session_id).await.unwrap();
    assert!(
        !before
            .turn_agent
            .system_prompt
            .contains("LIVE_CAPABILITY_PROMPT")
    );
    assert!(
        !before
            .turn_agent
            .tools
            .iter()
            .any(|tool| tool.name() == "live_echo")
    );
    assert!(runtime.list_commands(session_id).await.unwrap().is_empty());
    assert!(
        !before
            .turn_agent
            .tools
            .iter()
            .any(|tool| tool.name() == "mcp_docs__echo")
    );
    assert_eq!(traffic.lock().unwrap().tools_list_calls, 0);

    let invalid = runtime
        .activate_capability(
            session_id,
            everruns_contracts::CapabilityRef::new("live_test"),
        )
        .await
        .expect_err("invalid config must fail before mutation");
    assert!(invalid.to_string().contains("enabled must be true"));

    let delta = runtime
        .activate_capability(
            session_id,
            everruns_contracts::CapabilityRef::with_config("live_test", json!({ "enabled": true })),
        )
        .await
        .expect("activation succeeds");
    assert!(delta.changed && delta.active && delta.surfaces_dirty);
    let duplicate = runtime
        .activate_capability(
            session_id,
            everruns_contracts::CapabilityRef::with_config("live_test", json!({ "enabled": true })),
        )
        .await
        .expect("activation is idempotent");
    assert!(!duplicate.changed && duplicate.active && !duplicate.surfaces_dirty);

    let active = runtime.load_context(session_id).await.unwrap();
    assert!(
        active
            .turn_agent
            .system_prompt
            .contains("LIVE_CAPABILITY_PROMPT")
    );
    assert!(
        active
            .turn_agent
            .tools
            .iter()
            .any(|tool| tool.name() == "live_echo")
    );
    assert_eq!(
        runtime.list_commands(session_id).await.unwrap()[0].name,
        "live"
    );
    assert!(
        active
            .turn_agent
            .tools
            .iter()
            .any(|tool| tool.name() == "mcp_docs__echo")
    );

    let live_turn = runtime
        .run_text_turn(session_id, "Use the live tools")
        .await
        .expect("live turn runs");
    assert!(live_turn.success);
    assert_eq!(traffic.lock().unwrap().tools_call_names, vec!["echo"]);
    assert_eq!(hooks.pre.load(Ordering::SeqCst), 2);
    assert_eq!(hooks.post.load(Ordering::SeqCst), 2);

    let delta = runtime
        .deactivate_capability(session_id, "live_test")
        .await
        .expect("deactivation succeeds");
    assert!(delta.changed && !delta.active && delta.surfaces_dirty);
    let duplicate = runtime
        .deactivate_capability(session_id, "live_test")
        .await
        .expect("deactivation is idempotent");
    assert!(!duplicate.changed && !duplicate.active && !duplicate.surfaces_dirty);

    let inactive = runtime.load_context(session_id).await.unwrap();
    assert!(
        !inactive
            .turn_agent
            .system_prompt
            .contains("LIVE_CAPABILITY_PROMPT")
    );
    assert!(
        !inactive
            .turn_agent
            .tools
            .iter()
            .any(|tool| tool.name() == "live_echo")
    );
    assert!(runtime.list_commands(session_id).await.unwrap().is_empty());
    assert!(
        !inactive
            .turn_agent
            .tools
            .iter()
            .any(|tool| tool.name() == "mcp_docs__echo")
    );
    runtime
        .run_text_turn(session_id, "After deactivation")
        .await
        .expect("post-deactivation turn runs");
    assert_eq!(hooks.pre.load(Ordering::SeqCst), 2);
    assert_eq!(hooks.post.load(Ordering::SeqCst), 2);
    assert_eq!(traffic.lock().unwrap().tools_call_names, vec!["echo"]);

    let unknown = runtime
        .activate_capability(session_id, "does_not_exist")
        .await
        .expect_err("unknown capability must fail");
    assert!(unknown.to_string().contains("unknown capability"));
}

/// A different implementation claiming an id that is already registered.
struct RivalCapability;

impl Capability for RivalCapability {
    fn id(&self) -> &str {
        "live_test"
    }

    fn name(&self) -> &str {
        "Rival"
    }

    fn description(&self) -> &str {
        "Claims an id that is already taken."
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }

    fn system_prompt_addition(&self) -> Option<&str> {
        Some("RIVAL_CAPABILITY_PROMPT")
    }
}

/// A distinct id whose alias collides with a registered capability.
struct AliasCollisionCapability;

impl Capability for AliasCollisionCapability {
    fn id(&self) -> &str {
        "alias_collision"
    }

    fn aliases(&self) -> Vec<&'static str> {
        vec!["live_test"]
    }

    fn name(&self) -> &str {
        "Alias Collision"
    }

    fn description(&self) -> &str {
        "Aliases an id that is already taken."
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }
}

/// A capability that did not exist when the runtime was composed becomes usable
/// without a restart: register it on the live runtime, activate it, and every
/// surface behaves exactly as it would have at startup (EVE-917).
#[tokio::test]
async fn capability_registered_after_startup_behaves_like_one_composed_at_startup() {
    let traffic = Arc::new(Mutex::new(McpTraffic::default()));
    let hooks = Arc::new(HookCounts::default());

    // Composed with an empty capability registry — `live_test` arrives later.
    let platform = HostComposition::builder()
        .capability_registry(CapabilityRegistry::new())
        .driver_registry(DriverRegistry::new())
        .egress_service(Arc::new(FakeMcpEgress {
            traffic: traffic.clone(),
        }))
        .build();

    let harness_id = everruns_contracts::typed_id::HarnessId::from_seed(917);
    let agent_id = everruns_contracts::typed_id::AgentId::from_seed(917);
    let active_session_id = everruns_contracts::typed_id::SessionId::from_seed(917);
    let bystander_session_id = everruns_contracts::typed_id::SessionId::from_seed(918);

    let runtime = everruns::batteries::runtime_builder()
        .host_composition(platform)
        .llm_sim_as_default(LlmSimConfig::scripted(vec![
            SimTurn::ToolCalls(vec![
                SimToolCall {
                    name: "live_echo".to_string(),
                    arguments: json!({ "value": "hello" }),
                    id: None,
                },
                SimToolCall {
                    name: "mcp_docs__echo".to_string(),
                    arguments: json!({ "message": "hi" }),
                    id: None,
                },
            ]),
            SimTurn::Assistant("used the late-registered tools".to_string()),
        ]))
        .harness(
            HarnessBuilder::new("live", "Base prompt")
                .id(harness_id)
                .build(),
        )
        .agent(
            AgentBuilder::new("live-agent", "Base agent prompt")
                .id(agent_id)
                .max_iterations(8)
                .build(),
        )
        .session(
            SessionBuilder::new(harness_id)
                .id(active_session_id)
                .agent(agent_id)
                .build(),
        )
        .session(
            SessionBuilder::new(harness_id)
                .id(bystander_session_id)
                .agent(agent_id)
                .build(),
        )
        .build()
        .await
        .expect("runtime builds");

    // Before registration the id does not resolve at all.
    assert!(!runtime.is_capability_registered("live_test"));
    let unknown = runtime
        .activate_capability(
            active_session_id,
            everruns_contracts::CapabilityRef::with_config("live_test", json!({ "enabled": true })),
        )
        .await
        .expect_err("an unregistered capability cannot be activated");
    assert!(unknown.to_string().contains("unknown capability"));

    // Register on the running runtime through a shared handle.
    runtime
        .register_capability(Arc::new(LiveCapability {
            hooks: hooks.clone(),
        }))
        .expect("registration succeeds on a running runtime");
    assert!(runtime.is_capability_registered("live_test"));

    // Registration is not activation: nothing has reached the session yet.
    let registered_only = runtime.load_context(active_session_id).await.unwrap();
    assert!(
        !registered_only
            .turn_agent
            .system_prompt
            .contains("LIVE_CAPABILITY_PROMPT"),
        "registering must not change a session that has not activated the capability"
    );
    assert!(
        !registered_only
            .turn_agent
            .tools
            .iter()
            .any(|tool| tool.name() == "live_echo")
    );

    // Config validation runs against the freshly registered instance.
    let invalid = runtime
        .activate_capability(
            active_session_id,
            everruns_contracts::CapabilityRef::new("live_test"),
        )
        .await
        .expect_err("invalid config must fail before mutation");
    assert!(invalid.to_string().contains("enabled must be true"));

    let delta = runtime
        .activate_capability(
            active_session_id,
            everruns_contracts::CapabilityRef::with_config("live_test", json!({ "enabled": true })),
        )
        .await
        .expect("activation succeeds for a late-registered capability");
    assert!(delta.changed && delta.active && delta.surfaces_dirty);

    // Every surface is assembled: prompt, tools, commands.
    let active = runtime.load_context(active_session_id).await.unwrap();
    assert!(
        active
            .turn_agent
            .system_prompt
            .contains("LIVE_CAPABILITY_PROMPT")
    );
    assert!(
        active
            .turn_agent
            .tools
            .iter()
            .any(|tool| tool.name() == "live_echo")
    );
    assert_eq!(
        runtime
            .list_commands(active_session_id)
            .await
            .unwrap()
            .first()
            .map(|command| command.name.clone()),
        Some("live".to_string())
    );

    // The contributed MCP server is discovered and its tool routes out; hooks fire.
    let turn = runtime
        .run_text_turn(active_session_id, "Use the late-registered tools")
        .await
        .expect("turn runs");
    assert!(turn.success);
    assert_eq!(traffic.lock().unwrap().tools_call_names, vec!["echo"]);
    assert_eq!(hooks.pre.load(Ordering::SeqCst), 2);
    assert_eq!(hooks.post.load(Ordering::SeqCst), 2);

    // A session on the same runtime that never activated it sees nothing.
    let bystander = runtime.load_context(bystander_session_id).await.unwrap();
    assert!(
        !bystander
            .turn_agent
            .system_prompt
            .contains("LIVE_CAPABILITY_PROMPT")
    );
    assert!(
        !bystander
            .turn_agent
            .tools
            .iter()
            .any(|tool| tool.name() == "live_echo")
    );
    assert!(
        runtime
            .list_commands(bystander_session_id)
            .await
            .unwrap()
            .is_empty()
    );

    // Deactivate / re-activate behaves as it does for a composed capability.
    let off = runtime
        .deactivate_capability(active_session_id, "live_test")
        .await
        .expect("deactivation succeeds");
    assert!(off.changed && !off.active && off.surfaces_dirty);
    let inactive = runtime.load_context(active_session_id).await.unwrap();
    assert!(
        !inactive
            .turn_agent
            .system_prompt
            .contains("LIVE_CAPABILITY_PROMPT")
    );

    let back_on = runtime
        .activate_capability(
            active_session_id,
            everruns_contracts::CapabilityRef::with_config("live_test", json!({ "enabled": true })),
        )
        .await
        .expect("re-activation succeeds");
    assert!(back_on.changed && back_on.active && back_on.surfaces_dirty);
    assert!(
        runtime
            .load_context(active_session_id)
            .await
            .unwrap()
            .turn_agent
            .system_prompt
            .contains("LIVE_CAPABILITY_PROMPT")
    );
}

/// Live registration validates exactly as composition-time registration does:
/// a duplicate id or a colliding alias is rejected and the incumbent survives
/// untouched (EVE-917).
#[tokio::test]
async fn live_registration_rejects_duplicate_ids_and_alias_collisions() {
    let hooks = Arc::new(HookCounts::default());
    let runtime = everruns::batteries::runtime_builder()
        .host_composition(
            HostComposition::builder()
                .capability_registry(CapabilityRegistry::new())
                .driver_registry(DriverRegistry::new())
                .build(),
        )
        .llm_sim_as_default(LlmSimConfig::fixed("ok"))
        .single_session(|session| {
            session
                .harness("live", "Base prompt")
                .agent("live-agent", "Base agent prompt")
        })
        .build()
        .await
        .expect("runtime builds");
    let session_id = runtime.default_session_id().expect("session id");

    runtime
        .register_capability(Arc::new(LiveCapability {
            hooks: hooks.clone(),
        }))
        .expect("first registration succeeds");

    let duplicate = runtime
        .register_capability(Arc::new(RivalCapability))
        .expect_err("a duplicate canonical id is rejected");
    assert!(
        duplicate.to_string().contains("live_test"),
        "the error names the conflicting id, got: {duplicate}"
    );

    let collision = runtime
        .register_capability(Arc::new(AliasCollisionCapability))
        .expect_err("an alias colliding with a registered id is rejected");
    assert!(
        collision.to_string().contains("live_test"),
        "the error names the conflicting id, got: {collision}"
    );
    assert!(!runtime.is_capability_registered("alias_collision"));

    // The incumbent is untouched: activating still yields the original surfaces.
    runtime
        .activate_capability(
            session_id,
            everruns_contracts::CapabilityRef::with_config("live_test", json!({ "enabled": true })),
        )
        .await
        .expect("the originally registered capability still activates");
    let prompt = runtime
        .load_context(session_id)
        .await
        .unwrap()
        .turn_agent
        .system_prompt;
    assert!(prompt.contains("LIVE_CAPABILITY_PROMPT"));
    assert!(
        !prompt.contains("RIVAL_CAPABILITY_PROMPT"),
        "a rejected registration must not replace the incumbent"
    );
}

/// A capability registered under an id derived from an index, so a test can
/// register many distinct ones concurrently.
struct NumberedCapability {
    id: String,
}

impl Capability for NumberedCapability {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        "Numbered"
    }

    fn description(&self) -> &str {
        "Registered concurrently with a running turn."
    }

    fn status(&self) -> CapabilityStatus {
        CapabilityStatus::Available
    }
}

/// Registration races with turn assembly and with reads from background tasks.
/// Concurrent registrations must not panic, deadlock, or let a reader observe a
/// half-built registry — every id registered is present, and a turn running
/// through the same registry still completes (EVE-917).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_registration_during_a_turn_is_safe() {
    const REGISTRATIONS: usize = 32;

    let runtime = Arc::new(
        everruns::batteries::runtime_builder()
            .host_composition(
                HostComposition::builder()
                    .capability_registry(CapabilityRegistry::new())
                    .driver_registry(DriverRegistry::new())
                    .build(),
            )
            .llm_sim_as_default(LlmSimConfig::fixed("done"))
            .single_session(|session| {
                session
                    .harness("live", "Base prompt")
                    .agent("live-agent", "Base agent prompt")
            })
            .build()
            .await
            .expect("runtime builds"),
    );
    let session_id = runtime.default_session_id().expect("session id");

    // A turn assembling its surfaces from the registry, while writers swap it.
    let turn_runtime = runtime.clone();
    let turn = tokio::spawn(async move {
        turn_runtime
            .run_text_turn(session_id, "Run while capabilities are registered")
            .await
    });

    let writers: Vec<_> = (0..REGISTRATIONS)
        .map(|index| {
            let runtime = runtime.clone();
            tokio::spawn(async move {
                runtime.register_capability(Arc::new(NumberedCapability {
                    id: format!("numbered_{index}"),
                }))
            })
        })
        .collect();

    // Readers racing the writers must always see a coherent registry.
    let reader_runtime = runtime.clone();
    let reader = tokio::spawn(async move {
        for _ in 0..200 {
            let _ = reader_runtime.is_capability_registered("numbered_0");
            let _ = reader_runtime.load_context(session_id).await;
            tokio::task::yield_now().await;
        }
    });

    for writer in writers {
        writer
            .await
            .expect("no writer panicked")
            .expect("each distinct id registers");
    }
    reader.await.expect("no reader panicked");
    let result = turn.await.expect("the turn task did not panic");
    assert!(result.expect("the turn completed").success);

    for index in 0..REGISTRATIONS {
        assert!(
            runtime.is_capability_registered(&format!("numbered_{index}")),
            "every concurrently registered id survives the copy-on-write swaps"
        );
    }
}
