---
title: Conversations survive expired reasoning on OpenRouter and OpenAI
description: When a provider refuses replayed reasoning it can no longer decrypt, Everruns retries the turn once without it instead of failing with HTTP 400.
date: 2026-12-16
kind: fix
significance: minor
products: [platform, framework, cloud]
surfaces: [agent]
links:
  docs: [/providers/openrouter/]
---

Reasoning models hand back their chain of thought as encrypted state that
Everruns replays on the next turn. That state does not last forever. After a
pause, OpenRouter answered `reasoning encrypted_content has expired` and OpenAI
`invalid_encrypted_content`, and every later turn in the conversation failed
with the same HTTP 400.

Now the Responses driver retries such a turn once with the expired reasoning
left out. The conversation, tool calls and results are all kept; the model only
loses its earlier private reasoning. See [OpenRouter](/providers/openrouter/).
