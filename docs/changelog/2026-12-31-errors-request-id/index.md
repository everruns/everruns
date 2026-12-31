---
title: "Every API error carries the ID that finds it in the logs"
description: "Error responses, CLI messages and MCP results now include the request ID, and server logs show the full cause of a failure next to it."
date: 2026-12-31
kind: improvement
significance: minor
products: [platform, cli]
surfaces: [api, cli, operations]
links:
  docs: [/features/agent-api/]
---

An error response now includes `request_id`, the value of its `x-request-id`
header. That covers the [Agent API](/features/agent-api/) too, and failures that
used to come back with an empty body:

```json
{
  "title": "Internal Server Error",
  "status": 500,
  "detail": "Internal server error",
  "code": "internal_error",
  "request_id": "0b7e0f0c-6c1f-4e0a-9d8e-2f1f5a3c7b10"
}
```

The CLI prints the message, the code and any advice from the server instead of
raw JSON, with the request ID below a server fault. MCP tools quote the ID in
the same case.

If you run Everruns yourself, search the server logs for that ID. The line now
shows the error with everything that caused it, down to the refused connection
or missing file. Before, it often held only the outermost message. Credentials
in causes are removed before they are logged.
