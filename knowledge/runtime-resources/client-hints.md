---
type: Specification
title: "Client Hints"
description: "Generic client hints mechanism."
tags:
  - everruns
  - runtime-resources
---
# Client Hints

## Summary

Generic mechanism for clients to declare capabilities and preferences to the server via arbitrary key-value pairs. Distinct from the agent-scoped `capabilities` system, hints are client-scoped signals that influence server behavior without a fixed schema.

## Design

### Storage

- **Session level:** `Session.hints: Option<HashMap<String, Value>>`, defaults for every turn.
- **Message level:** `Controls.hints: Option<HashMap<String, Value>>`, per-message overrides.

### Resolution

Effective hints are resolved per turn via shallow merge:

```
effective_hints = session.hints ∪ last_user_message.controls.hints
```

Per-message hints override session hints key-by-key. See `Controls::resolve_hints()` in `crates/contracts/src/runtime/message.rs`.

### API surface

- `POST /v1/platform/sessions`, `CreateSessionRequest.hints` sets session-level defaults.
- `POST /v1/platform/sessions/{id}/messages`, `CreateMessageRequest.controls.hints` sets per-message overrides.
- `GET /v1/platform/sessions/{id}`, `Session.hints` in response.

### No server-side validation

Any key-value pair is valid. Unknown keys are silently ignored. This ensures third-party clients and future UIs can declare arbitrary hints without requiring server schema changes.

## Known hint keys

| Key | Type | Meaning |
| --- | ---- | ------- |
| `setup_connection` | `bool` | Client can handle inline `setup_connection` tool calls |
| `url_elicitation` | `bool` | Client renders the consent card for a URL an MCP server asks the user to open |

These are conventions, not a fixed enum.

## `setup_connection` gating (EVE-162)

When a tool returns `ConnectionRequired`, the worker checks the session's `setup_connection` hint:

- **Hint `true`:** Worker emits synthetic `setup_connection` tool calls and sets session to `waiting_for_tool_results`. The UI renders an inline connection card.
- **Hint absent/`false`:** Worker skips synthetic tool calls and lets the workflow continue. The tool result already contains `{"connection_required": "<provider>", "error": "..."}` and sets `error`, so the call is a failed `tool.completed` and the LLM reads that the tool did not run and a connection is needed. It is never reported as a successful empty result.

The Chat UI auto-declares `setup_connection: true` in `useCreateSession()` so all UI-created sessions get the interactive flow. API-only clients that don't handle synthetic tool calls simply omit the hint and get the fallback behavior.

Without the hint the person is still offered the sign-in, outside the turn: an
MCP tool's `connection_required` result is structured (server, provider,
subject, route), and MCP callers, published chats and Slack read it from the
latest turn and show a link or button
([mcp-oauth-grant-health.md](../integrations/mcp-oauth-grant-health.md),
decision 9).

## `url_elicitation` gating

The same shape, for a different card. When an MCP tool call stops on a URL mode
elicitation (`knowledge/integrations/mcp-servers.md`), the act sets
`waiting_for_url_elicitation` and emits a synthetic `confirm_url_elicitation`
tool call:

- **Hint `true`:** the turn pauses and the client renders the consent card,
  which answers through `POST /v1/platform/sessions/{id}/mcp-elicitation-consent`.
- **Hint absent/`false`:** the turn continues. The tool result already carries
  `code: "url_elicitation_required"` with the URL and the server's reason, so
  the model can hand the user the link and they re-run the tool themselves.

It is deliberately separate from `setup_connection`: a client that renders
connection cards does not necessarily render this one, and pausing a turn on a
card nobody draws just burns the tool-result timeout.
