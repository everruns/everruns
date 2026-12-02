---
title: Model-call prompts are stored once, not in every event
description: Each llm.generation event now names the prompt parts it sent instead of copying the whole prompt, so long sessions store and stream far less.
date: 2026-12-02
kind: improvement
significance: notable
products: [platform, cloud]
surfaces: [api, operations]
---

A long agent turn used to copy its entire conversation into every model-call
event: a 40-call turn stored the same history 40 times, and every event stream
carried it. Now each part of a prompt (one message, the tool list, the
provider request body) is stored once per session, addressed by its content
hash, and the `llm.generation` event lists only the parts it used. The next
call in a turn adds just its new messages.

Parts live in object storage when one is configured, and inline in PostgreSQL
otherwise. On data plane v2 they live in the cell's own store.

**In the UI**, the Events view loads a model call's prompt when you open it,
so the event list stays light.

**In the API**, `llm.generation` events carry a `request` field with the part
references instead of `messages`, `tools` and `request_body`. Read the full
prompt of one call with
`GET /v1/platform/sessions/{session_id}/trace/generations/{sequence}/request`
(CLI: `everruns sessions trace generations request get`). Trace views, trace
exports and observability listeners get the full prompt as before. Events
written before this change keep their inline prompt and read the same way.
