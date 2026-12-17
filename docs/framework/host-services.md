---
title: Host Services
description: Compose an embedding host's own capabilities, provider resolution, retry budgets, MCP credentials, request metadata and observers into Engine sessions.
---

An embedding host often owns more than an agent definition: a curated set of
capability implementations with guards and context controls, its own provider
and credential resolution, provider recovery budgets, refreshing MCP tokens,
request attribution and event observers. `everruns::hosting::services`
composes those into the
runtimes `Engine` builds, so the host keeps its behavior and still uses
Engine's sessions, durability and turn runner.

Stability: experimental, together with [session hosting](/framework/hosting/).

## What host services can and cannot change

`HostServices` is an immutable value attached to an Agent with
`AgentBuilder::host_services`. Engine applies it every time it constructs that
Agent's runtime: for new sessions, resumption, durable activations and context
inspection.

| Host services contribute | Engine keeps owning |
|---|---|
| Capabilities written against the Core `Capability` contract, with pre-tool hooks, model views, slash commands and instructions | Session identity, admission, leases and the turn runner |
| Provider resolution through a host `ProviderStore` and `DriverRegistry` | The Environment-selected session filesystem and its containment |
| Provider retry and stream-stall budgets | Canonical history: observers only observe |
| Call-time MCP credentials | Framework capability ids, aliases and tool names |
| The outbound boundary for runtime traffic (MCP servers, web tools) | The address checks the MCP transport makes before a request reaches that boundary |
| Credential-free provider-request metadata and OpenRouter attribution | Request correlation ids such as `session_id` and `turn_id` |

There is no callback that receives a runtime builder, and no runtime handle to
drive. A host capability whose id, alias or tool name collides with a Framework
capability or another input fails `AgentBuilder::build`, so a host cannot
replace, for example, the filesystem capability by registering the same id.
Capability tools reach files only through the session filesystem in their
`ToolContext`, which is the one the session's Environment selected.

## Add a host capability

Implement `Capability` for the host's policy. This one blocks one tool before it
runs and adds a reminder to every model call:

```rust
use std::sync::Arc;
use everruns::hosting::services::{
    Capability, HostServices, ModelInputContext, ModelInputTransform, PolicyGate,
    BeforeToolDecision, BeforeToolHook, RuntimeMessage, ToolCall, ToolContext,
    ToolDefinition, async_trait,
};
use everruns::{Agent, Engine, OpenAI};
use serde_json::Value;

struct NoForcePush;

#[async_trait]
impl BeforeToolHook for NoForcePush {
    async fn before_exec(
        &self,
        tool_call: ToolCall,
        _definition: &ToolDefinition,
        _context: &ToolContext,
    ) -> BeforeToolDecision {
        if tool_call.name == "git_push" && tool_call.arguments["force"] == true {
            return BeforeToolDecision::Block {
                tool_call,
                reason: "force pushes are disabled by policy".into(),
                user_message: None,
            };
        }
        BeforeToolDecision::Continue(tool_call)
    }
}

struct Reminder;

impl ModelInputTransform for Reminder {
    fn transform_model_input(
        &self,
        mut messages: Vec<RuntimeMessage>,
        _config: &Value,
        _context: &ModelInputContext<'_>,
    ) -> Vec<RuntimeMessage> {
        messages.push(RuntimeMessage::system("Keep changes reviewable."));
        messages
    }
}

struct RepoPolicy;

impl Capability for RepoPolicy {
    fn id(&self) -> &str { "repo_policy" }
    fn name(&self) -> &str { "Repository policy" }
    fn description(&self) -> &str { "Guards repository operations." }
    fn system_prompt_addition(&self) -> Option<&str> {
        Some("Never rewrite published history.")
    }
    fn before_tool_hooks(&self, _config: &serde_json::Value) -> Vec<Arc<dyn BeforeToolHook>> {
        vec![Arc::new(PolicyGate(NoForcePush))]
    }
    fn model_input_transform(&self) -> Option<Arc<dyn ModelInputTransform>> {
        Some(Arc::new(Reminder))
    }
}

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
let agent = Agent::builder()
    .instructions("You maintain this repository.")
    .provider(OpenAI::from_env()?)
    .model("gpt-6.2-sol")
    .host_services(HostServices::new().capability(RepoPolicy))
    .build()?;
let session = Engine::new().create(agent);
let context = session.inspect().await?;
assert!(context.instructions.contains("Never rewrite published history."));
# Ok(())
# }
```

`PolicyGate` marks the hook as a policy decision, so it runs after any hook that
rewrites arguments and decides on the call that will execute. A gate that attempts to rewrite the call is blocked immediately. A blocked call
never reaches its tool; the model receives the reason as the call's result.
Commands a capability contributes appear in `SessionContext::commands`.

`HostServices::capability` registers and activates. `HostServices::register`
only registers, and the Agent activates it with an ordinary
`.capability("repo_policy")` reference or through its Harness.

Use `ToolNarrationHook` to describe a tool call for display. A
`BeforeToolHook` can change execution arguments before policy gates run.
An `AfterToolHook` can inspect or transform the result.

## Check a candidate answer

Return `Some(self)` from `Capability::turn_completion_gate()` and implement
`TurnCompletionGate` to check the answer before the turn closes. Return `FinishAction::Continue` with guidance to request another step.
The runtime records the continuation and enforces the agent’s continuation
limits. Return `FinishAction::Complete` to accept the candidate subject to any
other configured checks. Keep checks local and free of side effects because a
worker can resume the turn.

`on_turn_finishing` now takes a `TurnFinishingContext` in place of the answer
string. Use `context.answer` for the candidate. To verify tool evidence,
inspect `context.messages`, starting with `context.input_message_id`.
If the input is missing, the slice is empty. Earlier turns cannot satisfy
the check through this slice.

## Check model input and output

Use `ModelInputTransform` to adjust the messages sent to the model.
Register a `StreamGuardrail` through `stream_guardrails()` to stop generation
as tokens arrive. Register an `OutputGuardrail` through
`output_guardrails_with_config()` to withhold deltas until the final answer,
including citations, passes inspection.

## Observe a finished turn

Implement `TurnEndListener` and return `Some(self)` from your capability’s
`turn_end_listener()`. The runtime calls `on_turn_end` after the terminal
events and user hooks. Use `TurnEndContext.success` to distinguish success
from failure and `turn_id` to deduplicate work after recovery. A listener
error is logged and leaves the outcome intact. Use a `TurnCompletionGate` for any
requirement that should keep the turn open.

## Resolve providers through the host

With `HostProviders`, the host's `ProviderStore` owns endpoints and credentials
and the Agent names its model with `Model::on(provider_key, model_id)`. The
store is asked under the calling session's identity on every provider call, so
rotated credentials and provider metadata reach the next call without
rebuilding anything.

```rust
use everruns::hosting::services::{HostProviders, HostServices, ProviderStore};
use everruns::{Agent, DriverRegistry, Model};

# fn build(store: impl ProviderStore + 'static) -> Result<(), everruns::BuildError> {
let mut drivers = DriverRegistry::new();
everruns::drivers::openai::register_driver(&mut drivers);
let agent = Agent::builder()
    .instructions("You are concise.")
    .model(Model::on("team-openai", "gpt-6.2-sol"))
    .host_services(HostServices::new().providers(HostProviders::new(store, drivers)))
    .build()?;
# let _ = agent;
# Ok(())
# }
```

Selection is never implicit. Building fails with `ConflictingProviders` when a
host-resolved model also carries an Agent provider, or when `Model::on` names a
different provider than `.provider(..)`. A provider key the host cannot serve
fails runtime construction before any model call, rather than falling back to
another driver.

## Attribute provider requests

`RequestMetadata` is a small set of credential-free strings that every provider
request of the Agent's sessions carries: turn model calls, out-of-band
completions, and sessions Engine rebuilds or resumes, on both the in-process
and the hosted lanes. `openrouter_attribution` sets the entries the OpenRouter
driver sends as its `HTTP-Referer` and `X-Title` headers; other providers
receive them as ordinary request metadata.

```rust
use everruns::hosting::services::{HostServices, RequestMetadata};
use everruns::{Agent, Engine, OpenAI};

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
let metadata = RequestMetadata::new()
    .entry("app", "my-app")
    .entry("my_app_version", env!("CARGO_PKG_VERSION"))
    .openrouter_attribution("https://my-app.example", "My App");
let agent = Agent::builder()
    .instructions("You are concise.")
    .provider(OpenAI::from_env()?)
    .model("gpt-6.2-sol")
    .host_services(HostServices::new().request_metadata(metadata))
    .build()?;
let session = Engine::new().create(agent);
let context = session.inspect().await?;
assert_eq!(context.request_metadata["app"], "my-app");
# Ok(())
# }
```

`SessionContext::request_metadata` shows the entries as assembled for the next
request. The runtime adds its own correlation ids to each request after them.
Building fails with `InvalidRequestMetadata` when an entry claims one of those
ids (`RequestMetadata::RESERVED_KEYS`: `session_id`, `harness_id`, `turn_id`,
`exec_id`, `org_id`, `agent_id`, `model_id`), when a key is not 1 to 64 ASCII
letters, digits, `_`, `.`, `-` or `:`, when a value is longer than 512 bytes or
holds control characters, or when there are more than nine entries. Providers
and request capture see these values, so never put a secret in them.

## MCP readiness

Cold MCP discovery waits for complete tool catalogs by default. Interactive
hosts can opt into a short readiness budget with the `mcp` feature enabled:

```rust
use std::time::Duration;
use everruns::hosting::services::HostServices;

let services = HostServices::new()
    .mcp_readiness_budget(Duration::from_millis(250));
# let _ = services;
```

The budget applies once to the whole eager discovery pass, not separately to
every server. Expiry does not turn a pending connection into an error or expose
partial catalogs. Discovery continues with bounded concurrency, queue size,
response size and its existing hard deadline. Completed tools are available
on subsequent turns, including when an Engine rebuilds its runtime between
turns. Unrevealed deferred servers still connect only when revealed.

With this option enabled, `session.mcp_discovery_statuses().await` reports
`Pending`, `Ready`, `AuthenticationRequired`, or `Failed` for eager and revealed
servers. It does not initiate discovery. `Pending` also covers servers whose
discovery has not started. Authentication failures retain their reconnect hold;
transient failures retain the existing retry cooldown. The shared cache remains
scoped by session and attachment configuration. Reuse the same `HostServices`
value for runtimes that should share completion state.

### MCP status, reconnect and doctor

A host can drive an MCP status display, a reconnect action and doctor output
from the session alone:

```rust
use everruns::{McpDiscoveryStatus, Session, SessionControlError};

async fn render(session: &Session) -> Result<(), SessionControlError> {
    let readiness = session.mcp_readiness().await?;
    for server in &readiness.servers {
        let state = match server.status {
            McpDiscoveryStatus::Ready => format!("ready, {} tools", server.tool_count),
            McpDiscoveryStatus::Pending if server.deferred => "deferred".into(),
            McpDiscoveryStatus::Pending => "connecting".into(),
            McpDiscoveryStatus::AuthenticationRequired => "sign-in required".into(),
            McpDiscoveryStatus::Failed => "failed".into(),
        };
        println!("{}: {state} {}", server.name, server.reason.as_deref().unwrap_or(""));
    }
    Ok(())
}

async fn reconnect(session: &Session, name: &str) -> Result<(), SessionControlError> {
    let after = session.probe_mcp(Some(name)).await?;
    if let Some(server) = after.server(name) {
        println!("{name}: {:?} at {:?}", server.status, server.last_probe);
    }
    Ok(())
}

async fn follow(session: &Session) -> Result<(), SessionControlError> {
    let mut changes = session.watch_mcp_readiness().await?;
    while changes.changed().await.is_some() {
        render(session).await?;
    }
    Ok(())
}
```

- `mcp_readiness` reads, and never starts discovery. It returns one entry per
  configured server that discovers tools, including unrevealed deferred ones.
  Each entry carries the status, `deferred`, `probing` (an attempt is running),
  `tool_count`, a bounded failure or authentication `reason` and `last_probe`
  (when the last attempt completed). A server the runtime cannot serve, for
  example a stdio server in a build without `mcp-stdio`, reports `Failed` with a
  reason.
- `probe_mcp(Some(name))` reconnects one server now, and `probe_mcp(None)`
  reconnects every eager and revealed server. The probe asks your
  `McpAuthProvider` again and skips the authentication hold and the retry
  cooldown. It waits up to the discovery deadline and returns the updated
  readiness. If an attempt is already in flight, the probe returns that
  attempt's result. A transient failure keeps the previous tools for turns.
  Unknown names, and servers that do not discover tools, are rejected.
- `watch_mcp_readiness` wakes when readiness may have changed. Every snapshot
  also carries a `revision` that you can poll and compare instead. Revisions are
  shared by sessions that use the same `HostServices`, so re-read readiness
  after each change. For hosted sessions, set `mcp_readiness_budget` so that
  readiness survives runtime rebuilds.

For doctor output, print the full snapshot: `McpReadiness` and its entries
implement `Debug`. `mcp_discovery_statuses` remains as the short status list for
eager and revealed servers.

## Budgets, MCP credentials and observers

```rust
use std::time::Duration;
use everruns::hosting::services::{
    HostEvent, HostEventListener, HostServices, LlmRetryConfig, McpAuthProvider,
    McpAuthRequest, McpAuthResult, McpCredential, async_trait,
};
use everruns::Engine;

struct Vault;

#[async_trait]
impl McpAuthProvider for Vault {
    async fn authorization(
        &self,
        request: &McpAuthRequest<'_>,
    ) -> McpAuthResult<Option<McpCredential>> {
        // Called before every discovery and tool call: return the current token.
        Ok(Some(McpCredential::bearer(format!("token-for-{}", request.server_name))))
    }
}

struct Audit;

#[async_trait]
impl HostEventListener for Audit {
    async fn on_event(&self, event: &HostEvent) {
        println!("{} {:?}", event.event_type, event.sequence);
    }
}

let services = HostServices::new()
    .provider_retry(LlmRetryConfig { max_retries: 4, ..LlmRetryConfig::default() })
    .provider_stall_timeout(Duration::from_secs(45))
    .mcp_auth(Vault);
let engine = Engine::builder().host_listener(Audit).build();
# let _ = (services, engine);
```

Host listeners receive the same committed canonical envelopes as
`EngineBuilder::listener`, in Core event form, on their own bounded queue. A
slow, full or failing listener cannot fail a turn or delay other listeners, and
nothing a listener does is written to session history. Drops are counted in
`Engine::observer_stats`. `McpAuthProvider` requires the `mcp` feature.

`HostServices::egress` replaces the Framework's direct, policy-aware transport
for the Agent's runtime traffic with the host's own `EgressService`: a proxy
the host already routes through, or a test host that answers a stub server in
process. The MCP transport still validates and pins a server's address before
its request reaches the egress, so an address that is private or does not
resolve is refused either way.

For outbound MCP OAuth login, `everruns_core::mcp::oauth::prepare_login_with_options`
accepts `LoginOptions` with an optional `client_metadata_url`. Publish your
public-client metadata at that HTTPS URL first, including the exact URL as
`client_id`, `client_name`, your `redirect_uris`, and
`token_endpoint_auth_method: "none"`. The host owns document hosting and must
ensure its callback is covered by the document.

The helper prefers a supplied configured or saved client, then the metadata URL
when the authorization server advertises `client_id_metadata_document_supported`,
then dynamic registration. Keep saved registrations scoped to their issuing
authorization server. The client does not fetch the document; the authorization
server does. The existing `prepare_login` API retains its configured-client/DCR
behavior. Both APIs use the same PKCE, callback validation and token exchange.

## Related

- [Advanced capabilities](/framework/advanced-capabilities/) for typed capability packages that need no Core contract.
- [Session controls](/framework/session-controls/) to hot-install, activate and deactivate capabilities and run their commands on a live session.
- [Session hosting](/framework/hosting/) for durable session authority under Engine.
- [Custom backends](/framework/custom-backends/) when the host itself replaces execution components.
