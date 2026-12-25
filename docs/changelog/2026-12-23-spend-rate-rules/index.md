---
title: "Usage policies can watch how fast an agent spends"
description: "Rate rules compare spend over a short window with a threshold, and by default tell the agent in its next model call instead of stopping it."
date: 2026-12-23
kind: feature
significance: notable
products: [platform]
surfaces: [api, agent, ui]
links:
  docs: [/how-to/enforce-a-budget/]
---

A daily limit notices a runaway agent only when the day's money is gone.
Rate rules look at the last few minutes or hours instead: spend over a
window, against an amount or a percent of the limit.

The default action, `steer`, stops nothing. The agent's next model call
carries a short note saying how fast it is spending, once per window, and
asking it to stop retrying work that keeps failing. `ask` and `stop` are
there for owners who want a hard line. See [rate
rules](/how-to/enforce-a-budget/#watch-how-fast-it-spends).

In the console, open a usage policy under **Settings → Costs** and add a
rule in its **Spending speed** section: "Over $1.00 within 1 hour, steer
the agent" is one click. The policy list shows each rule as "Steer above
$1.00 / hour".

```json
{
  "policy": {
    "rate_rules": [
      {
        "window_minutes": 60,
        "at_amount": 1.5
      }
    ]
  }
}
```
