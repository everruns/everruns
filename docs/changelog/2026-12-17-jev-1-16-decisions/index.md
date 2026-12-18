---
title: "Jev 1.16 decisions, supported until at least December 2028"
description: "Pin Jev 1.16, TypeSafe's first long-term support decision model, through TypeSafe or OpenRouter and keep calibrated thresholds stable for two years."
date: 2026-12-17
kind: improvement
significance: minor
products: [platform, cloud, framework]
surfaces: [ui, api, code]
links:
  docs: [/integrations/typesafe/]
---

A confidence threshold you tuned against one Jev version is not evidence about the
next, so pinning a version used to mean planning for its retirement. Jev 1.16 is
TypeSafe's first long-term support model: it stays available through at least
December 16, 2028, with 12 months' notice before it goes. Pin it once and the
thresholds behind your guardrails and routing checks stay put.

**In the UI:** Sync a TypeSafe or OpenRouter provider and pick the **Jev 1.16**
decision profile. Direct TypeSafe uses `jev-1.16.0`; OpenRouter uses
`typesafe/jev-1.16`. Jev 1.14 and 1.13 stay available, and `jev-latest` now
answers with 1.16.

**In code:**

```rust
let decisions = Decisions::new("jev-1.16.0", TypeSafeAI::from_env()?);
```

The [TypeSafe integration](/integrations/typesafe/) covers setup. TypeSafe charges half price for Jev 1.16 input, $0.021 per million tokens, through
December 31, 2026; output is free. Re-check thresholds calibrated on 1.14 before
switching.
