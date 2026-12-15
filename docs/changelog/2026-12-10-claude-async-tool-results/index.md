---
title: Claude tools can keep running between replies
description: Selected Claude tools can run while the agent answers new messages, with original-call results, progress updates and fenced execution state.
date: 2026-12-10
kind: feature
significance: notable
products: [framework, platform]
surfaces: [agent, api]
links:
  docs: [/capabilities/native-async-tools/]
release: "0.55.0"
---

Agents using supported Claude models can keep selected tools running while
calling independent tools or answering a new user message. Running, progress and
final results refer to the original call. A reply does not end the work while
results remain pending.

Enable [Native Async Tools](/capabilities/native-async-tools/) alongside the tools
to run. In Rust, with the `anthropic` and `web-fetch` Cargo features:

```rust
use everruns::{Agent, Anthropic, Engine};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let agent = Agent::builder()
        .provider(Anthropic::from_env()?)
        .model("claude-sonnet-5-5")
        .instructions("Fetch the requested source, then summarize the Framework in at most 15 words.")
        .capability("web_fetch")
        .capability("native_async_tools")
        .build()?;
    let turn = Engine::new().create(agent)
        .run("Read https://everruns.com/docs/ and summarize the Framework.")
        .await?;
    println!("{}", turn.response);
    Ok(())
}
```

Output from a real Claude run:

```text
The Framework is a Rust crate (`cargo add everruns`) for running agents in-process, with nothing else to deploy.
```

The capability selects `web_fetch` by default. Native hosts keep protocol state
under their ownership fence; memory hosting remains volatile. Incompatible tool
and history configurations fail explicitly.
