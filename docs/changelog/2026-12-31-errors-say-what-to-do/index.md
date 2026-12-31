---
title: "Errors say what to do next, with a code you can branch on"
description: "The API, CLI, MCP tools and agentd now answer a refused request with a stable code and the next step, and a new page lists every code."
date: 2026-12-31
kind: improvement
significance: notable
products: [platform, cli]
surfaces: [api, cli, agent]
links:
  docs: [/reference/errors/]
---

Every error now has a stable `code`, and most say what to do about it. The
[error codes](/reference/errors/) page lists them all, and `type` in an API
error links to the right entry:

```json
{
  "type": "https://everruns.com/docs/reference/errors/#resource_in_use",
  "status": 400,
  "detail": "Cannot archive or delete harness while child harnesses still inherit from it: support",
  "code": "resource_in_use",
  "allowed_actions": [
    {
      "rel": "help",
      "hint": "Remove or repoint what the message names, then retry."
    }
  ]
}
```

**CLI** prints the code and the next step below the message. **MCP tools** add
`code:`, `next:` and `retry_after_seconds:` lines, so an agent can correct
itself without guessing. **agentd** answers in the same format instead of plain
text.

Several mistakes that used to come back as "Internal server error" now name the
problem, such as storing a key on a server without `SECRETS_ENCRYPTION_KEY`, an
Azure OpenAI URL with the wrong host, or too many active schedules.

Two answers changed: writing to a read-only file is a 403 instead of a 400, and
a Slack refusal has the code `slack_rejected` or `slack_no_access`, with Slack's
own code in the message.
