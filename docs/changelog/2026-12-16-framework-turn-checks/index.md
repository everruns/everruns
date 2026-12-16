---
title: Check an agent’s answer before the turn ends
description: A Framework capability can ask the agent to revise a candidate answer before the turn ends, within the agent’s configured continuation budget.
date: 2026-12-16
kind: feature
significance: minor
products: [framework]
surfaces: [code]
links:
  docs: [/framework/host-services/#check-a-candidate-answer, /framework/custom-backends/]
---

A Framework capability can now ask an agent for another step when its answer misses a requirement. For example, a reporting agent can require a source link. With the default Cargo features and `serde_json`, register this check through [host services](/framework/host-services/#check-a-candidate-answer).

```rust
use everruns::hosting::services::{Capability, FinishAction, HostServices, TurnCompletionGate, TurnFinishingContext};

struct Source;

impl Capability for Source {
    fn id(&self) -> &str { "source_check" }
    fn name(&self) -> &str { "Source check" }
    fn description(&self) -> &str { "Ask for a link." }
    fn turn_completion_gate(&self) -> Option<&dyn TurnCompletionGate> { Some(self) }
}

impl TurnCompletionGate for Source {
    fn on_turn_finishing(&self, context: TurnFinishingContext<'_>, _: &serde_json::Value) -> FinishAction {
        if context.answer.contains("https://") {
            FinishAction::Complete
        } else {
            FinishAction::Continue("Include a source link.".into())
        }
    }
}

let services = HostServices::new().capability(Source);
```

The check receives the answer and current turn’s message history. For a callback after the outcome is recorded, a capability can also provide a [turn-end listener](/framework/host-services/#observe-a-finished-turn).

Pass `services` to `Agent::builder().host_services(services)`. The agent’s continuation limits still apply. If you maintain a [custom backend](/framework/custom-backends/), migrate from the experimental activity dispatcher to typed turn transitions.
