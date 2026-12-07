---
title: Run Everruns agents with Amazon Ergo 1.0
description: Use Amazon Ergo through Bedrock or OpenRouter with reasoning controls, tool calls, model pricing, and Bedrock prompt caching.
date: 2026-12-01
kind: feature
significance: notable
products: [platform, framework, cloud]
release: "0.54.0"
surfaces: [ui, api, code]
cloud: 2026-12-02
links:
  docs: [/providers/bedrock/]
---

Everruns supports Amazon Ergo 1.0 through Bedrock and OpenRouter. The model
catalog includes its text-only capabilities, reasoning levels, context limits,
and prices. Bedrock offers global and US inference profiles with their
respective rates.

Everruns Cloud also offers Amazon Ergo 1.0 through its managed provider.
Review and enable the new model in Models to make it selectable for your
organization.

Enable the `bedrock` Cargo feature and select the global profile:

```rust
use everruns::{Model, providers::bedrock::Bedrock};

let model = Model::new(
    "global.amazon.ergo-1.0",
    Bedrock::default_chain().region("us-east-1"),
);
```

Ergo always reasons. Both Bedrock completion paths preserve encrypted reasoning
across tool turns and support caching system instructions.
OpenRouter uses `amazon/ergo-1.0`. See [AWS Bedrock](/providers/bedrock/) for
configuration, permissions, and output-limit guidance.

![Amazon Ergo in the self-hosted model catalog, shown with fixture data](./model-catalog@2x.png)
