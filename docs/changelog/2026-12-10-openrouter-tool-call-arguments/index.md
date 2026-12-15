---
title: OpenRouter agents get their tool call arguments back
description: Everruns stops sending OpenRouter a session id, which since December 8 made agents call tools with empty arguments and lose parallel calls.
date: 2026-12-10
kind: fix
significance: notable
products: [platform, framework, cloud]
surfaces: [agent]
links:
  docs: [/providers/openrouter/]
release: "0.55.0"
---

Since December 8, OpenRouter has answered requests that carry a `session_id`
through its own hidden tool search. Agents on OpenRouter got one tool call per
step instead of several, often with no arguments: `read_file` arrived as
`read_file {}`, failed on the missing path, and scheduled runs ended without
their work. Muse Spark and DeepSeek both showed it.

Everruns no longer forwards the session id to OpenRouter, so every parallel
call comes back with its arguments. Non-streaming replies that list later calls
without a status now run those calls too. OpenRouter's dashboard no longer
groups generations by Everruns session; see [OpenRouter](/providers/openrouter/).
