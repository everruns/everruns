---
title: Custom Rust Binary
description: Embed agentd as a Rust library with StandardHost so custom model providers and native tools run inside your own daemon binary.
sidebar:
  label: Custom Rust Binary
---

Source: [`examples/agentd-assistant`](https://github.com/everruns/everruns/tree/main/examples/agentd-assistant)

This example compiles `agentd` directly into your own Rust binary using
`everruns_agentd::cli::run` and `StandardHost`. Your model provider credentials
and native Rust tools stay inside the binary, and every `agentd` subcommand
(`serve`, `node`, `executor`, `gateway`) runs with your custom host.

## What it does

1. Registers an OpenAI provider from `OPENAI_API_KEY` inside the binary.
2. Registers a native `utc_now` `FunctionTool` directly on `StandardHost`.
3. Hands CLI dispatch to `everruns_agentd::cli::run(...)`, exposing the full
   `agentd` HTTP API and cluster roles.

## The complete Rust program

```rust
use everruns::OpenAI;
use everruns::prelude::*;
use everruns_agentd::StandardHost;
use serde_json::{Value, json};

fn clock() -> FunctionTool {
    FunctionTool::new(
        "utc_now",
        "The current UTC time, RFC 3339.",
        json!({ "type": "object", "properties": {} }),
        |_args: Value| async move {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|error| error.to_string())?
                .as_secs();
            Ok::<_, String>(json!({ "unix_seconds": secs }))
        },
    )
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let openai = OpenAI::from_env().map_err(|error| anyhow::anyhow!("OPENAI_API_KEY: {error}"))?;
    everruns_agentd::cli::run(
        StandardHost::new()
            .provider("openai", move |model| {
                Some(Model::new(model, openai.clone()))
            })
            .tool(clock),
    )
    .await
}
```

## Run it

Start the custom daemon in development mode:

```bash
export OPENAI_API_KEY=...
cargo run -p everruns-agentd-example-assistant -- serve --dev --data ./assistant-data
```

In another terminal, push the assistant agent and ask a question that triggers
the built-in `utc_now` tool:

```bash
curl -fsS -X PUT http://localhost:7700/v1/agents/assistant \
  -H 'content-type: application/json' \
  -d @examples/agentd-assistant/agents/assistant.json

SESSION=$(curl -fsS -X POST http://localhost:7700/v1/sessions \
  -H 'content-type: application/json' \
  -d '{"agent_id": "assistant"}' | jq -r .id)

curl -fsS -X POST "http://localhost:7700/v1/sessions/$SESSION/messages?wait=true" \
  -H 'content-type: application/json' \
  -d '{"text": "What time is it in Kyiv?"}'
```

Inspect the binary's built-in tools at any time with `GET /v1/tools`.

## Scaling the custom binary

Because the binary calls `everruns_agentd::cli::run`, it supports every cluster
role (`node`, `executor`, `gateway`). You can run the exact same binary in
development (`serve --dev`) and in a multi-node Kubernetes deployment with no
code changes.

## Related guides

- [Quickstart](/agentd/quickstart/)
- [Production & HA](/agentd/production/)
- [Everruns Framework](/framework/) (when you want agents in-process without a daemon)
