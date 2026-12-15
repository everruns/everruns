---
title: Model-call prompts are stored once, not in every event
description: Each llm.generation event now names the prompt parts it sent instead of copying the whole prompt, so long sessions store and stream far less.
date: 2026-12-02
kind: improvement
significance: notable
products: [platform, cloud]
release: "0.54.0"
surfaces: [api, operations]
cloud: 2026-12-02
links:
  docs: [/event-reference/]
---

A long agent turn used to copy its whole conversation into every model-call
event, so a 40-call turn stored the same history 40 times. Now each prompt
part (a message, the tool list, the provider request body) is stored once per
session, and the `llm.generation` event lists only the parts it used. Parts
live in object storage when one is configured, otherwise in PostgreSQL; on
data plane v2, in the cell's store.

**In the UI**, the Events view loads a call's prompt when you open it.

**In the API**, new events carry `request` instead of an inline prompt. Read
one call's full prompt with:

```bash
everruns sessions trace generations request get --session-id session_01h9 --sequence 42
```

Trace views and exporters see the full prompt as before, and older events
read the same way. See the [event reference](/event-reference/).
