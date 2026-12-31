---
type: Specification
title: "Error Handling"
description: "What an error owes the person reading the logs and the caller who hit it: full causes in logs, a request ID and nothing internal in the answer."
tags:
  - everruns
  - foundations
---
# Error Handling

An error has two readers. The operator needs to know what broke. The caller needs
to know whether they can fix it, and how. One text cannot serve both, so the two
are kept apart, and an ID ties them together.

## Three outcomes

The [tool error contract](../execution/tool-execution.md#tool-error-contract)
sorts what a tool can answer into refusals, actionable errors and faults. The
same split holds for the API, the CLI and MCP:

| Outcome | Whose problem | What the caller gets | What the log gets |
|---|---|---|---|
| Refusal | The caller may not do this | The reason | Nothing above `info` |
| Actionable error | The caller can fix it | What was wrong and what to do | Nothing above `info` |
| Fault | Ours | A fixed message and the request ID | The error with all its causes |

## Faults in the log

- **The whole chain.** A log line prints the error through
  [`with_causes()`](../../crates/contracts/src/error_causes.rs). `Display` on an
  error with context gives only the outermost message, which names what we were
  doing and not what broke.
- **In a field, under a static message.** A log pipeline groups on the message;
  an error written into it makes one bug look like many.
- **No credentials.** The rendering strips them, because a cause is worded by
  whichever library failed, and HTTP clients quote the URL they called.
- **Nothing discarded.** Code that answers with a fixed message logs the cause
  first, with `log_fault()` or by building a `CommandError::internal` from it.

[`check-log-error-field.py`](../../scripts/lib/check-log-error-field.py) enforces
the first two in CI. It has no allowlist.

Decision (2026-12-31): keep `anyhow` and typed errors. The `rootcause` crate was
evaluated as a replacement. It prints causes and code locations, but it recovers
no discarded cause and adds no code or next step for a caller, and it would touch
about 890 files and the public `AgentLoopError`.

## Actionable errors

- **A code from one list.** Every refusal and actionable error has a code from
  [`error_codes.rs`](../../crates/contracts/src/error_codes.rs), which gives the
  code its meaning and its next step. Code names an entry of the list, never a
  string, so a code cannot exist without advice. The public
  [error reference](../../docs/reference/errors.md) is generated from the list, and a
  test fails when the two differ.
- **One meaning per code.** Callers branch on codes, so a code is never reused
  for another condition. A general code (`bad_request`, `not_found`, ...) only
  repeats the HTTP status; give a condition its own code when the caller can do
  something about it that the message alone does not make possible.
- **Typed where it is raised.** `classify_anyhow` goes by the type of an error
  and never by its words. A caller mistake that comes out as "Internal server
  error" is fixed at the place that raised it, with `CommandError` or a typed
  error from [`errors.rs`](../../crates/server/src/errors.rs). The list of text
  fragments it used to match is gone: it turned a reworded message into a 500.
- **The same everywhere.** The API answers a problem document. MCP tools and
  scripts get `<kind>: <message>` on the first line, then `code:`, `next:` and
  `retry_after_seconds:` lines. The CLI prints the message, the code and the
  next step. agentd answers the same document as the API, and a refusal by a
  shard keeps its code on the way through the control plane.
- **Next to the message, not in it.** The message says what was wrong with this
  request. The next step is the code's, or an `allowed_actions` hint where the
  handler knows a better one.

## Faults in the answer

A caller sees a fixed message, never the cause (TM-API-005), plus the
[request ID](../operations/correlation-ids.md) that finds the log line. A handler
that fails with a bare status gets a problem document from the error middleware,
so no API fault arrives with an empty body. What session viewers see of a failed
turn has its own rules: [Error Disclosure](../execution/error-disclosure.md).
