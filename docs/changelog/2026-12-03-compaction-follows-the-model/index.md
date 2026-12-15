---
title: Long sessions compact when the model needs it, not at 64k
description: The default compaction budget now comes from the model, so a 1M-window agent keeps up to 256k tokens of history instead of summarizing every few turns.
date: 2026-12-03
kind: improvement
significance: notable
products: [platform, framework, cloud]
release: "0.54.0"
surfaces: [agent, ui]
links:
  docs: [/advanced/compaction/]
---

Every agent used to compact its history at 64,000 tokens, whatever model it
ran on. On a 1M-window model a long-running coordinator summarized every
couple of turns, and each summary threw away the prompt cache, so the session
paid more than it would have with a fuller window.

Now an unset `context_budget_tokens` follows the model: the lower of what the
model uses reliably in published 2026 long-context results and 85% of its
window. DeepSeek V4 gets 256,000 tokens; a model without results gets 85% of
its window. Agents that set a budget keep theirs. To pin one, set it on the capability:

```json
{
  "ref": "compaction",
  "config": {
    "context_budget_tokens": 64000
  }
}
```

**In the UI**, the Working history budget field shows *Automatic* until you set
a number, and the session's **Context** view shows the budget the model gets.
See [compaction](/advanced/compaction/).
