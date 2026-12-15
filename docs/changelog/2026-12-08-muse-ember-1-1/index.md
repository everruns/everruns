---
title: Muse Ember 1.1 is the Meta small-model recommendation
description: Run repeated agent tasks with Muse Ember 1.1, lower input and output prices, a 1M-token context window, and no long-context premium.
date: 2026-12-08
kind: improvement
significance: minor
products: [platform, cloud, framework]
surfaces: [api, code]
links:
  docs: [/providers/meta/]
release: "0.55.0"
---

Everruns supports **Muse Ember 1.1** (`muse-ember-1.1`) and recommends it for the
Meta provider's small-model role. Sync the provider's models, then select it
for repeated agent tasks, routing, and tool calls.

With the `everruns` Cargo feature `meta`:

```rust
use everruns::{Model, providers::meta::Meta};

let model = Model::new("muse-ember-1.1", Meta::from_env()?);
```

The profile includes a 1,048,576-token context window, up to 524,288 output
tokens, and reasoning from Minimal to Max. List prices per million tokens are
$0.07 input, $0.002 cached input, and $0.35 output, with no long-context premium.
Meta offers free access through December 15, 2026; cost estimates use list
prices. Existing 1.0 selections keep their pricing and limits.

See [Meta](/providers/meta/) for setup and version details.
