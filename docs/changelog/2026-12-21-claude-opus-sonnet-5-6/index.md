---
title: "Claude Opus 5.6 and Sonnet 5.6 on Anthropic and Bedrock"
description: "claude-opus-5-6 becomes the recommended Claude coding model and claude-sonnet-5-6 the chat model, at Opus 5.5 and Sonnet 5.5 prices, with 1M-token twins."
date: 2026-12-21
kind: feature
significance: minor
products: [platform, framework]
surfaces: [ui, api, code]
links:
  docs: [/providers/anthropic/]
---

Anthropic released Claude Opus 5.6 and Claude Sonnet 5.6 today, and the
[Anthropic](/providers/anthropic/) provider now knows both. They cost the same
as the 5.5 models: $4 / $20 per million input / output tokens for Opus,
$2 / $10 for Sonnet. Each also has a `[1m]` id for the 1M-token context window.

Opus 5.6 is now the recommended coding model and Sonnet 5.6 the chat model, on
Anthropic and Bedrock. Agents that name a 5.5 model keep it. If Anthropic was
already connected, enable the 5.6 models first; until then its preset stays on 5.5.

Anthropic keeps Opus 5.6 requests for 30 days, so organizations on zero data
retention get a 400 error unless Anthropic approved them. Opus 5.6 has no Fast
speed on the Claude API yet.

**In code** (with the `anthropic` feature):

```rust
use everruns::{Agent, providers::anthropic::Anthropic};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _agent = Agent::builder()
        .provider(Anthropic::from_env()?)
        .model("claude-opus-5-6")
        .build()?;
    Ok(())
}
```

Cost estimates for Sonnet 5.5 cache reads also drop to Anthropic's current
$0.10 per million tokens, from $0.20.
