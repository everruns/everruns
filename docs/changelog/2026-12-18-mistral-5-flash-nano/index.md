---
title: "Mistral 5 Flash and Nano with 1M-token context"
description: "Mistral's new open-weight Flash and Nano models have built-in profiles: 1M-token context, vision, tool calling and Low/High/Max reasoning, on La Plateforme or OpenRouter."
date: 2026-12-18
kind: improvement
significance: minor
products: [platform, cloud, framework]
surfaces: [ui, api, code]
links:
  docs: [/providers/mistral/]
---

Mistral released two open-weight preview models on December 17, and the
[Mistral AI](/providers/mistral/) provider now knows them. **Mistral 5 Flash**
(422B parameters, 24B active) lists at $0.21 / $0.60 per million input / output
tokens. **Mistral 5 Nano** (95B, about 7B active) lists at half that,
$0.105 / $0.30. Both read a 1,048,576-token context window, take images,
call tools and write up to 262,144 tokens in one response.

They always think before they answer, so the reasoning picker offers **Low**,
**High** (default) and **Max**, with no Off. A grade they do not take, such as
Medium, now moves up to the nearest one they do instead of jumping to the top.

Cost estimates use list price. Mistral and OpenRouter bill half that during
the launch, so the real bill comes in lower for now.

**In code:** use the model id with the `mistral` provider, or
`mistralai/mistral-5-flash` with OpenRouter:

```rust
use everruns_contracts::{LlmCallConfig, ReasoningEffort};

let mut config = LlmCallConfig::new("mistral-5-flash");
config.reasoning_effort = Some(ReasoningEffort::Max);
```
