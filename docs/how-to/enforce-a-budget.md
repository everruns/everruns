---
title: Enforce a budget
description: Cap LLM spend per session or agent with USD, token, or credit-denominated budgets, soft pause thresholds, and stacked limits.
appliesTo: [platform]
---

Budgets cap how much a session can spend on LLM calls. After every generation, Everruns debits the cost from any active budgets; when the balance reaches zero, the session stops. This guide creates and applies a budget.

For the design and enforcement semantics, see [Budgets](/advanced/budgets/).

## Create a USD budget for a session

```bash
curl -X POST http://localhost:9300/api/v1/platform/budgets \
  -H "Content-Type: application/json" \
  -d '{
    "scope": "session",
    "scope_id": "session_...",
    "currency": "usd",
    "limit": 10.00,
    "soft_limit": 8.00
  }'
```

When session spend exceeds `soft_limit`, the session pauses (status becomes `paused`) so a human can decide to top up or stop. When it hits `limit`, the session terminates.

## Token-denominated budget

```bash
curl -X POST http://localhost:9300/api/v1/platform/budgets \
  -H "Content-Type: application/json" \
  -d '{
    "scope": "agent",
    "scope_id": "agent_...",
    "currency": "tokens",
    "limit": 2000000
  }'
```

Token budgets are model-agnostic, they cap raw token usage regardless of which provider the session uses.

## Currencies at a glance

| Currency | Unit | Cost basis |
|---|---|---|
| `usd` | US dollars | Per-model pricing (input/output cost per million tokens) |
| `tokens` | Raw tokens | Direct count of input + output tokens |
| `credits` | 1 credit = 1,000 tokens | Token count ÷ 1,000 |
| Custom | Any string | Falls back to raw token count |

USD budgets reflect real costs, so the same amount lasts longer on a cheaper model than on a more expensive one.

## Stack budgets for layered limits

You can apply multiple budgets to a session at once. The **most restrictive** wins. A common pattern:

- `$10 USD` session budget, caps dollar cost.
- `2,000,000 tokens` agent budget, caps total tokens regardless of pricing.

Both apply; whichever runs out first stops the session.

## Watch how fast it spends

A budget can also look at spend over a short window. In the console, open
a usage policy under **Settings → Costs** and add a rule in its **Spending
speed** section. Over the API, rate rules sit in the budget's `policy`, next
to its steps:

```bash
curl -X PATCH http://localhost:9300/api/v1/platform/budgets/$BUDGET_ID \
  -H "Content-Type: application/json" \
  -d '{
    "policy": {
      "rate_rules": [
        { "window_minutes": 60, "at_amount": 1.00 },
        { "window_minutes": 15, "at_percent": 40, "action": "ask" }
      ]
    }
  }'
```

Each rule compares the spend of the last `window_minutes` (1 to 1440) with
`at_amount`, in the budget's currency, or `at_percent` of its limit. Set
exactly one. A budget holds up to 4 rules.

| `action` | What happens |
|---|---|
| `steer` (default) | The agent's next model call carries a short note on how fast it is spending and asks it to stop retrying work that keeps failing. Once per rule window and session; the turn keeps going. The note is recorded as `budget.warning`. |
| `ask` | The turn pauses like a soft limit. Resuming the session approves it until the rule's window rolls over. |
| `stop` | The turn stops until spend over the window falls back under the threshold. The budget itself stays active. |

Steering never stops anything, so it is a safe first rule: an agent stuck
retrying a service that is down hears about it before the budget runs out.

## Listen for budget events

Budget thresholds emit events you can subscribe to:

```python
async for event in client.events.stream(session.id):
    if event.type == "budget.warning":
        print(f"Budget warning: {event.data}")
    elif event.type == "budget.paused":
        print(f"Session paused at soft limit")
    elif event.type == "budget.exhausted":
        print(f"Session stopped — budget exhausted")
```

A warning fires at 20% remaining; pause fires when crossing the soft limit; exhaustion fires at zero balance.

## Resume a paused session

After a `budget.paused` event, you can:

- Increase `limit` to give the session more headroom:

  ```bash
  curl -X PATCH http://localhost:9300/api/v1/platform/budgets/$BUDGET_ID \
    -H "Content-Type: application/json" \
    -d '{ "limit": 20.00, "soft_limit": 16.00 }'
  ```

- Or call the resume endpoint to continue against the existing limit (the next LLM call may push the budget over).

## A note on enforcement

Budget checks run **after** each LLM call, not before, to avoid latency on the hot path. The last generation can slightly overshoot the limit, this is expected and by design. Treat budgets as cost caps, not hard cutoffs measured in single tokens.

## See also

- [Budgets](/advanced/budgets/), full design, ledger semantics, custom currencies.
- [Self-Budget capability](/capabilities/self-budget/), let agents inspect their own budget at runtime.
