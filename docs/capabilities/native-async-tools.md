---
title: Native Async Tools
description: Let Claude continue working and answer new messages while selected server tools run, then deliver results under their original call IDs.
---

`native_async_tools` lets supported models continue working while selected tools
run. Claude receives a running acknowledgement, can call independent tools or
answer a new user message, and receives the completed result under the original
tool-call ID.

## Enable for Claude

Select custom JSON-schema server tools by name. Values must be `null` for Claude:

```json
{
  "tools": {
    "web_fetch": null
  }
}
```

The named tools must already be available to the agent. With no configuration,
the capability selects `web_fetch`. Unselected tools return ordinary results.
Everruns supplies Claude's built-in wait tool; do not define your own `wait`.

With the Rust Framework, enable the `anthropic` and `web-fetch` Cargo features:

```rust
use everruns::{Agent, Anthropic, CapabilityRef, Engine};
use serde_json::json;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let agent = Agent::builder()
        .provider(Anthropic::from_env()?)
        .model("claude-sonnet-5-5")
        .instructions("Fetch the requested sources and answer questions while they load.")
        .capability("web_fetch")
        .capability(CapabilityRef::with_config(
            "native_async_tools",
            json!({"tools": {"web_fetch": null}}),
        ))
        .build()?;

    let turn = Engine::new()
        .create(agent)
        .run("Read https://everruns.com/docs/ and summarize the Framework.")
        .await?;
    println!("{}", turn.response);
    Ok(())
}
```

Use an async-capable Claude model through the Anthropic Messages driver. An unsupported model with fresh history keeps
ordinary synchronous behavior. Existing async history requires its original
provider and model.

Use a harness without deferred tool search, approval/client tools or other
history reducers. Claude can explicitly combine this mode with local compaction
using `auto` or `summarization`. Other async providers retain their existing
compaction restrictions.

## Execution and recovery

Tool execution still uses normal authorization, validation, hooks and resource
scoping. Shared concurrency limits and conflict classes cover tools across
successive model responses. Progress updates are coalesced, and a final result
supersedes unsent progress. Each continuation counts toward the turn's request
and spend limits.

An intermediate answer does not complete a turn while work or result delivery
remains pending. New input wakes a held wait. A wait timeout ends that wait, not
the tool. Tool execution has a separate bounded lifetime.

Native Engine hosts store delivery state in their session authority. Memory
hosting is volatile; SQLite retains state across process replacement. Platform
workers use their fenced journal, and Engine-backed platform executors use
their authority epoch. Recovery reuses recorded results, reauthorizes replay-safe
work and reports uncertain effectful calls as interrupted. A failed result does
not prove that a remote service stopped an already accepted action.

## Current boundaries

- Direct custom functions on native hosts are supported. Anthropic-schema
  computer/bash tools and provider-hosted tools are different protocols.
- Approval-gated and client-side tool configurations are rejected before the
  model runs. Do not remove an approval requirement to enable async execution.
- Deferred tool search, message threads, hosted toolsets, other history reducers
  and finalized-output hooks cannot currently be combined with this mode.
- Claude supports explicit local compaction with `auto` or `summarization`.
  Reduction runs before the next turn's first model request, after the preceding
  async results and final answer have been committed. Running jobs, held waits
  and staged answers keep their complete protocol history. Native/provider-managed
  compaction and observation-masking-only strategies remain unsupported.
- The Framework still omits implicit compaction when native async is selected.
  Add `compaction` explicitly to enable this between-turn behavior.
- Keep tool definitions stable and retain the capability while the conversation
  contains async exchanges. Editing or removing retained history, changing
  models or forking without matching protocol state requires fresh context.
- Batch processing and Wasm execution do not support this runtime mode.
- Pending calls and private transcript size are bounded. Start a fresh session
  when retained history reaches its limit.

OpenAI's existing native async mode remains available on its supported model and
retains its read-only execution restrictions. For explicit job handles and task
notifications, use [Framework background work](/framework/background-work/).

Low-level driver integrations that construct `everruns_contracts::Message` with
struct literals must initialize `tool_result_status`. Use `None` for ordinary
results; the message constructors initialize it automatically.
