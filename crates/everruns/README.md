# everruns

> Build durable, tool-using AI agents in Rust.

[![Crates.io](https://img.shields.io/crates/v/everruns.svg)](https://crates.io/crates/everruns)
[![Documentation](https://docs.rs/everruns/badge.svg)](https://docs.rs/everruns)
[![License](https://img.shields.io/crates/l/everruns.svg)](https://github.com/everruns/everruns/blob/main/LICENSE)

The [Everruns Framework](https://everruns.com) gives you the building blocks
for agents that do real work: model providers, typed tools, multi-turn
sessions, live events, cancellation, background work, files, workspaces,
lifecycle hooks, MCP, and durable local state. It runs inside your Rust
process, so you can start with one agent and grow into a custom runtime without
replacing the core programming model.

```text
Agent + Provider + Tools  ->  Engine  ->  Session  ->  Turns and Events
```

## Quick start

Create a project and add Everruns with the OpenAI provider:

```bash
cargo add everruns --features openai
cargo add tokio --features macros,rt-multi-thread
export OPENAI_API_KEY=sk-...
```

Define a typed tool, give it to an agent powered by GPT-6.2 Sol, and run a
turn:

```rust
use std::time::{SystemTime, UNIX_EPOCH};

use everruns::{Agent, Engine, OpenAI};

/// Return the current Unix time in seconds.
#[everruns::tool]
async fn unix_time() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|error| error.to_string())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let agent = Agent::builder()
        .name("assistant")
        .instructions("Use unix_time when asked about time. Be concise.")
        .provider(OpenAI::from_env()?)
        .model("gpt-6.2-sol")
        .tool(unix_time())
        .build()?;

    let session = Engine::new().create(agent);
    let turn = session.send_and_wait("What time is it?").await?;

    println!("{}", turn.response);
    Ok(())
}
```

`#[everruns::tool]` derives the tool's JSON schema and adapter from the Rust
function. The model can call it during the turn, and the result is returned to
the model before the final response is produced.

## The programming model

Everruns keeps the core pieces explicit:

- **`Agent`** describes behavior: instructions, model, provider, tools,
  capabilities, files, and lifecycle hooks.
- **`Engine`** owns runtime resources and the session catalog. Keep it around
  when you want to resume sessions.
- **`Session`** is an isolated, multi-turn conversation. It exposes sending,
  steering, events, cancellation, history, and context inspection.
- **`Turn`** contains the response, status, iteration count, and tool-call
  count for one run.

Agents are immutable values. An engine snapshots an agent when it creates a
session, which makes ownership and isolation predictable even when many
sessions run concurrently.

Not every call needs all of that. When the work is one prompt and one answer,
call the model directly — same provider, same credentials, no agent loop:

```rust
use everruns::{Model, OpenAI};

let model = Model::new("gpt-6.2-sol", OpenAI::from_env()?);
let answer = model.complete("Name the three primary colors.").await?;
```

See [Direct model calls](https://everruns.com/docs/framework/direct-model-calls/).

Picking that model id is the same provider, asked a different question:

```rust
use everruns::{OpenAI, models};

for model in models::list(OpenAI::from_env()?).await? {
    println!("{} — {}", model.id(), model.display_name().unwrap_or("?"));
}
```

See [Model catalogs](https://everruns.com/docs/framework/models-and-providers/).

And when the answer is a number rather than prose — *does this hold, how severe
is it, which of these* — ask for a judgment instead of parsing one out of text:

```rust
use everruns::{Decisions, TypeSafeAI};

let judge = Decisions::new("jev-latest", TypeSafeAI::from_env()?);
let spam = judge.probability("Is this message spam?", text).await?;
```

The threshold stays in your code, so there is no written verdict to misparse.
See [Direct decision](https://everruns.com/docs/framework/direct-model-calls/).

## Credentials come from your vendor's own variables

Every driver declares the environment variables its vendor's SDK reads, so a
shell that already works with that vendor already configures the driver:

```rust
use everruns::{Anthropic, Bedrock, OpenAI};

// OPENAI_API_KEY, and OPENAI_BASE_URL when set.
let openai = OpenAI::from_env()?;

// ANTHROPIC_API_KEY.
let anthropic = Anthropic::from_env()?;

// AWS default credential chain: environment, profile, SSO or IAM role.
let bedrock = Bedrock::default_chain();
```

There is no Everruns naming scheme: the names belong to the drivers. A driver
that declares nothing is never configured from the environment.

This is for standalone, CLI, and development use. Server deployments resolve
credentials from encrypted storage and read no environment variables — drivers
only declare names, they never read them. See
[Credentials](https://everruns.com/docs/framework/models-and-providers/).

## Give agents tools and capabilities

For a single operation, annotate an async Rust function with
`#[everruns::tool]` and add it with `.tool(...)`. Inputs are deserialized into
typed parameters, results are serialized for the model, and errors stay
explicit.

Capabilities are the next step when a feature needs several tools, shared
state, metadata, progress events, or call-scoped cancellation. Built-in and
custom capabilities share one builder API:

```rust
use everruns::{Agent, CompactionConfig, ToolSearch};

let agent = Agent::builder()
    .instructions("Find the right tool and keep long sessions focused.")
    .provider(everruns::OpenAI::from_env()?)
    .model("gpt-6.2-sol")
    .capability(ToolSearch::automatic())
    .capability(CompactionConfig::new().budget_percent(0.85))
    .build()?;
```

You can also define reusable capability packages in Rust or load open,
configuration-driven capability references. See [Tools and
macros](https://everruns.com/docs/framework/agents/), [capability
integrations](https://everruns.com/docs/framework/capability-integrations/),
and [authoring advanced
capabilities](https://everruns.com/docs/framework/advanced-capabilities/).

## Choose a reusable harness foundation

`Harness::base()`, `Harness::conversation()`, `Harness::worker()` and
`Harness::coding()` share the hosted platform's presets, and
`Harness::by_name("worker")` resolves one by its stored name. Base carries
context management and tool-call robustness; Conversation adds structured
questions and memory; Worker adds files, memory, project instructions, skills,
tasks, the web and the Bashkit shell; Coding adds repositories, GitHub and code
navigation and requires an Environment that runs native processes. Enable
optional host integrations for the tools your application uses. Presets retain
the read-only workspace default; file writes require an explicit
`Agent::builder().workspace_policy(WorkspacePolicy::read_write())`.

Bind and start one with
`engine.create(agent).harness(Harness::conversation()).start().await?`.
Sessions without a bound harness retain their existing empty foundation.

## Sessions that go beyond request/response

Use `send_and_wait` for a simple turn. Use `send` when you want to subscribe to
events, steer a running agent, cancel work, or wait separately:

```rust
use everruns::{CancellationToken, RunOptions};

let mut events = session.events();
let pending = session.send("Research three options.").await?;

while let Some(event) = events.recv().await? {
    println!("{}", event.event_type());
    if event.kind.is_terminal() {
        break;
    }
}

let turn = pending.wait().await?;
println!("{}", turn.response);

let cancel = CancellationToken::new();
let options = RunOptions::new().cancel_token(cancel.clone());
cancel.cancel();
let stopped = session.run_with("Start another task.", options).await?;
assert!(!stopped.success);
```

The `local` feature adds a durable event log, session resume, scheduled work,
and Git-backed workspace heads. Sessions can bind to isolated mutable project
views and reopen the exact same workspace after a restart.

## Features

The default feature set includes typed tools, capabilities, built-ins, and the
session filesystem. Network providers and heavier runtime integrations are
opt-in.

| Feature | Adds |
| --- | --- |
| `openai` | `OpenAI` (Responses or Chat Completions via `.api(OpenAIApi::...)`) and `AzureOpenAI` |
| `mistral` | `Mistral` (Chat Completions or Responses via `.api(MistralApi::...)`) |
| `groq`, `fireworks` | `Groq` and `Fireworks` provider configuration |
| `meta`, `vercel`, `cloudflare`, `mai` | `Meta`, `Vercel`, `Cloudflare` and `Mai` provider configuration |
| `anthropic`, `gemini`, `openrouter` | `Anthropic`, `Gemini` and `OpenRouter` provider configuration |
| `chatgpt` | `ChatGpt` with host-owned authentication; OAuth helpers through `everruns::drivers::chatgpt` |
| `codex` | `Codex` with host-owned authentication; legacy driver through `everruns::drivers::codex` |
| `bedrock` | AWS Bedrock provider configuration: static keys, or the AWS default credential chain for IAM roles |
| `github` | [GitHub tools](https://everruns.com/docs/framework/github/), application-owned credentials and opt-in writes |
| `typesafe` | TypeSafe decisions provider and the `jev` capability |
| `bashkit` | Sandboxed shell execution |
| `web-fetch` | HTTP content fetching |
| `duckduckgo` | DuckDuckGo search |
| `mcp` | Remote HTTP MCP servers |
| `mcp-stdio` | Local-process MCP servers, plus HTTP MCP |
| `local` | Durable local sessions, work, schedules, and Git workspace heads |
| `a2a` | Outbound Agent2Agent delegation; includes `local` |
| `acp` | Serve an agent to Zed and other [Agent Client Protocol](https://everruns.com/docs/framework/acp/) clients with `acp::AcpServer` |
| `acp-v2` | `acp` plus the draft protocol version 2 for clients that ask for it |
| `ag-ui` | Serve a session to AG-UI 1.0 clients (CopilotKit, `@ag-ui/client`) with `Session::ag_ui` |
| `ag-ui-axum` | `ag-ui` plus `AgUiHandler`, a ready-made axum route with an authorizer, thread resolution and SSE framing |
| `control` | `everruns::control` (Unix): a private local socket so a second process of the same user can list, attach to, send to and cancel a host's sessions |
| `channel-auth` | `channel_auth`: the everruns server's credential verifier for agent endpoints (OIDC/JWKS, OAuth 2.0 introspection, claim requirements) |

Combine features as needed:

```bash
cargo add everruns --features openai,bashkit,web-fetch,mcp
```

## Examples

Every example imports only `everruns`. The [example catalog](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/README.md)
includes the exact command for each one.

### Start here

- [`hello`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/hello.rs) — a small GPT-6.2 Sol agent with a typed tool
  and live events.
- [`production_agent`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/production_agent.rs) — defensive tool
  boundaries and a multi-turn support agent.
- [`engine_sessions`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/engine_sessions.rs) — engine ownership,
  isolated sessions, and resume.
- [`live_session`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/live_session.rs) — non-blocking sends, steering,
  and waiting.
- [`direct_llm`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/direct_llm.rs) — one-shot, builder, and streamed
  model calls with no agent.

### Tools, capabilities, and orchestration

- [`capability_configuration`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/capability_configuration.rs) — typed,
  code-defined, and dynamic capabilities through one API.
- [`advanced_capability`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/advanced_capability.rs) — reusable tools,
  metadata, progress, typed results, and structured errors.
- [`subagents`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/subagents.rs) — concurrent child agents coordinated by
  a parent agent.
- [`github_monitor`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/github_monitor.rs) — background work that wakes
  an agent when a pull request check completes.
- [`session_work`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/session_work.rs) — session-owned tasks, delivery,
  and completion wakes.

### Control, state, and observability

- [`observe_and_cancel`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/observe_and_cancel.rs) — event streaming and
  cooperative cancellation.
- [`canonical_events`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/canonical_events.rs) — bounded canonical event recording
  and typed rendering.
- [`lifecycle_hooks`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/lifecycle_hooks.rs) — awaited agent, turn, tool,
  and completion handlers.
- [`session_history`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/session_history.rs) — durable resume and bounded
  history pages.
- [`workspace_policy`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/workspace_policy.rs) — portable read/write
  scopes and trusted starter files.
- [`workspace_heads`](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/workspace_heads.rs) — isolated Git heads,
  environments, and durable workspace binding.

## Documentation

- [Framework guide](https://everruns.com/docs/framework/)
- [Agents](https://everruns.com/docs/framework/agents/)
- [Models and providers](https://everruns.com/docs/framework/models-and-providers/)
- [Direct model calls](https://everruns.com/docs/framework/direct-model-calls/)
- [Model catalogs](https://everruns.com/docs/framework/models-and-providers/)
- [Direct decision](https://everruns.com/docs/framework/direct-model-calls/)
- [Credentials](https://everruns.com/docs/framework/models-and-providers/)
- [Sessions](https://everruns.com/docs/framework/sessions/)
- [Events and cancellation](https://everruns.com/docs/framework/events-and-cancellation/)
- [Persistence](https://everruns.com/docs/framework/sessions/)
- [Workspaces and environments](https://everruns.com/docs/framework/workspaces-and-environments/)
- [Custom providers](https://everruns.com/docs/framework/models-and-providers/)
- [Custom backends](https://everruns.com/docs/framework/custom-backends/)
- [API reference](https://docs.rs/everruns)

## License

Licensed under the [MIT License](https://github.com/everruns/everruns/blob/main/LICENSE).

### Provider-native batch requests (alpha)

`everruns::batch::Batch` submits independent completions through Anthropic Message Batches, returns a serializable credential-free ticket, and lets another process poll, collect or cancel. Enable `anthropic`; application code owns persistence and scheduling. See [Batch Model Requests](https://everruns.com/docs/framework/batch-model-requests/) and the runnable `batch_classification` and `batch_eval` examples.

Application-owned GitHub/MCP credentials, Slack actions and advanced channels, Browserless/E2B, persistent SQL, knowledge retrieval, triggers, traces and evaluations are described in [Application services](https://everruns.com/docs/framework/service-integrations/). Each integration is an explicit Cargo opt-in.
