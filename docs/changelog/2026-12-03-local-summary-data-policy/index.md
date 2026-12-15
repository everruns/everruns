---
title: Local compaction summaries retain data-handling policy
description: Same-model local summaries retain Gemini storage opt-outs, cache retention and OpenRouter privacy and routing settings without copying tools or state.
date: 2026-12-03
kind: fix
significance: minor
products: [framework, platform, cloud]
release: "0.54.0"
surfaces: [code, operations]
links:
  docs: [/advanced/compaction/]
---

Local [context compaction](/advanced/compaction/) now preserves Gemini storage
opt-outs, explicit cache policy and OpenRouter privacy/routing restrictions
when the summary uses the same model and configured provider. Previously, those
settings reached normal requests but could disappear from the summary request.

Driver integrators can prepare a summary configuration without calling a model
(requires the `everruns` feature `gemini`):

```rust
use everruns::{ChatDriver, LlmCallConfig, ProviderEndpoint};
use everruns::providers::gemini::GeminiChatDriver;

let mut request = LlmCallConfig::new("gemini-4-hydrogen");
request.driver_options.insert(
    "gemini/interactions".into(),
    serde_json::json!({"store": false}),
);
let summary = GeminiChatDriver::new()
    .history_summary_config(&ProviderEndpoint::default(), &request, &request.model)
    .expect("valid policy");
assert!(summary.tools.is_empty());
assert_eq!(summary.driver_options["gemini/interactions"]["store"], false);
```

A different summary model keeps independent settings. Tools, plugins, per-call
headers and provider conversation state are excluded; native compaction is
unchanged. Offline captures verify request fields, not provider retention.
