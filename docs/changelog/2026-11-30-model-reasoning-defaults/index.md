---
title: Save reasoning levels with your model defaults
description: Default, Small, Coding and Research models now keep independent reasoning levels, with the same typed defaults available to Framework applications.
date: 2026-11-30
cloud: 2026-11-30
kind: improvement
significance: minor
products: [platform, cloud, framework]
release: "0.54.0"
surfaces: [ui, api, code]
links:
  docs: [/framework/models-and-providers/]
---

**In the UI:** Choose a reasoning level under each model in **Models → Defaults**.
Default, Small, Coding and Research keep separate choices, even when they use
the same model. Only supported levels are offered. **Model default** leaves
the provider's setting intact; **Off** explicitly disables reasoning when supported.
Changing a model clears its previous reasoning choice.

![Model defaults with independent reasoning levels for each role](./model-defaults@2x.png)

**In code:** Set an agent's default with the Framework builder (requires the
`openai` Cargo feature):

```rust
use everruns::{Agent, OpenAI, ReasoningEffort};

let agent = Agent::builder()
    .instructions("Help with the current task.")
    .provider(OpenAI::from_env()?)
    .model("gpt-6.2-sol")
    .reasoning_effort(ReasoningEffort::Low)
    .build()?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

Explicit message and session controls take precedence. Packages retain the
model's defaults, and switching provider accounts clears inherited tuning.
See [Models and Providers](/framework/models-and-providers/).
