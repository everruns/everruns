---
title: "Gemini Decision 2 is the Google provider default"
description: "Google Gemini now uses Decision 2 for typed questions by default. OpenRouter also offers it, and you can pin Decision 1 while reviewing thresholds."
date: 2026-12-15
kind: improvement
significance: notable
products: [platform, cloud, framework]
surfaces: [ui, api, code, operations]
links:
  docs: [/integrations/typesafe/]
---

**In the UI**, enable `gemini-decision-2` under Google Gemini or `google/gemini-decision-2`
under OpenRouter in **Models**. Select it in [Jev Decisions](/integrations/typesafe/) or
as your organization's decision default. The direct Gemini provider also accepts images,
audio, video and PDFs. Google presets now pick Decision 2 for the Decision job.

![A custom preset using Gemini Decision 2 for quick gate checks and a separate chat model](./preset@2x.png)

**In code**, enable the `gemini` feature and pass the model ID to `Decisions::new`.

```rust
use everruns::{Decisions, Gemini, Provider};

async fn urgent(message: &str) -> Result<f64, Box<dyn std::error::Error>> {
    let provider: Provider = Gemini::from_env()?.into();
    let decisions = Decisions::new("gemini-decision-2", provider);
    Ok(decisions.probability("Does this need action today?", message).await?)
}
```

Google Gemini now defaults to Decision 2 for unpinned requests, including guardrail checks.
Set `UTILITY_DECISION_MODEL=gemini-decision-1` to keep the previous model.
[Review thresholds](https://aistudio.google.com/docs/decisions-api#calibration-migration)
before switching. Decision 2 can return probabilities of exactly 0 or 1 and measures rubric
confidence by how closely the ratings cluster.
