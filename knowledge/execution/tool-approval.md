---
type: Specification
title: "Tool Approval"
description: "The hard, per-call approval gate, and how hosted sessions park a turn on it durably until a person answers."
tags:
  - everruns
  - execution
  - capabilities
  - safety
---

# Tool Approval

## Purpose

`tool_approval` is the hard gate: a risky tool call does not run until a person
says yes. It is the enforced counterpart of [soft approval](soft-approval.md),
which only asks the model to pause. Which calls count as risky comes from the
tool's own `ToolHints` and the configured mode (see
[capabilities](capabilities.md#toolapproval)).

A tool that declares a [permission](permissions.md) is decided there instead:
by the action's name rather than by risk, with an answer that says how long it
lasts. Both kinds of request use the parked call, card and endpoint described
here.

This spec owns how a *hosted* session services the gate (EVE-1140): where the
request is parked, what survives a restart, what a person can answer, and what
happens when nobody does. The in-process contract (a host-supplied approver that
blocks until it answers) is unchanged and lives with the capability.

## Sources of truth

- [`crates/core/src/builtins/tool_approval.rs`](../../crates/core/src/builtins/tool_approval.rs)
  owns classification, the decision vocabulary, the hook, the durable approver,
  the stored record, the fingerprint, and the config schema.
- [`crates/contracts/src/tool_approval_types.rs`](../../crates/contracts/src/tool_approval_types.rs)
  owns the parked-call payload and the synthetic request call the engine emits.
- [`crates/core/src/engine/execution/act_hooks.rs`](../../crates/core/src/engine/execution/act_hooks.rs)
  (`add_approvals`) and `plan_after_act` in
  [`crates/core/src/engine/turn.rs`](../../crates/core/src/engine/turn.rs) own the pause.
- [`crates/server/src/api/tool_approvals.rs`](../../crates/server/src/api/tool_approvals.rs)
  owns the answer endpoint and the shared resolution; the deadline pass lives in
  [`crates/server/src/background/tool_result_timeout.rs`](../../crates/server/src/background/tool_result_timeout.rs).
- [`crates/core/src/session_commands/approval.rs`](../../crates/core/src/session_commands/approval.rs)
  owns Engine approval commands over the same durable gate; native serve and
  AgentCore use them as well as external hosting profiles.
- [`crates/core/src/builtins/tool_review.rs`](../../crates/core/src/builtins/tool_review.rs)
  owns the auto reviewer: what it may read, its rules and both passes.
- [`crates/contracts/src/tool_approval_policy.rs`](../../crates/contracts/src/tool_approval_policy.rs)
  owns rules, the organization policy, personal settings and the block streak.
- [`docs/api/openapi.json`](../../docs/api/openapi.json) is the wire contract.
- [`crates/server/tests/contracts/tool_approvals_test.rs`](../../crates/server/tests/contracts/tool_approvals_test.rs)
  covers the acceptance paths end to end.

## Why a hosted gate cannot block

A callback-based in-process host can block the turn on a channel until its
client replies. Engine session hosting, including native serve and AgentCore,
uses the durable gate: the process that asked may be gone by the time a person
answers. Platform workers have the same requirement, and a worker slot held
open for minutes is capacity nobody gets back. The durable approver answers
from what has already been decided, otherwise reports `Deferred`, and the turn
parks the same way a client-side tool or an MCP elicitation parks it.

## Lifecycle

1. The gate classifies the call as it will execute: it is a policy gate, so it
   runs after every `pre_tool_use` hook that may rewrite the arguments
   (EVE-1184), and the preview and fingerprint describe the rewritten call. If
   it is gated, the durable approver looks for
   a decision in session storage: an "always" rule for the tool, then a one-off
   answer for this exact call.
2. With no decision, the call does not run. It completes with a structured
   `tool_approval_required` failure the model reads, carrying everything a
   person needs: tool, a bounded preview of the arguments, the reason it was
   gated, and the deadline.
3. The engine's pause hook turns each such result into a synthetic
   `approve_tool_call` call in the act's single `tool.call_requested` batch. Its
   id is derived from the gated call's id, so a replayed act re-derives the same
   request rather than raising a second one.
4. The planner parks the turn. Unlike every other pause, this one does not
   depend on a client hint: the gated call already failed closed, and an API
   caller can answer without drawing anything.
5. A person answers through `POST /v1/platform/sessions/{id}/tool-approvals`. The
   decision is recorded in session storage, the synthetic calls are completed
   (closing the cards), the decision goes in as a user turn (the synthetic call
   is engine-authored, so nothing in the transcript claims its result), and the
   turn resumes.
6. The model calls the tool again. The gate, on whichever worker runs it, finds
   the recorded decision and lets that call through or blocks it.

A decision may arrive while the asking worker is still finishing its pause.
The actor must retain that unread wakeup when it releases ownership; recording
an answer cannot leave the open turn stranded until unrelated input arrives.
The [actor inbox](../../crates/core/src/host/session_actor/inbox.rs) keeps this
boundary without changing who may approve or what the decision authorizes.

The retry is deliberate. The gated call already has a result in the transcript,
and resuming a turn into a tool execution the model did not just request is not
something the durable turn loop does; the same retry shape already carries URL
and form elicitation answers. The binding below is what keeps the retry safe.
Engine approval commands use this same retry contract. Restart fixtures must
have the model request the approved call again rather than report success
without executing it.

## Decisions

The vocabulary is the capability's `ApprovalDecision`. A person answers one
of the four allow/reject decisions; the host alone produces the others. A
one-off answer is recorded against the exact call; an "always" answer is a rule
for every call of that tool in the session. A rejection blocks the identical
retry rather than asking again. Cancellation, an unreachable store and "no
decision yet" record nothing: the first two block, the last parks the turn.

A one-off answer is bound to a fingerprint over the tool name and the exact
arguments — nothing ignored, nothing whitespace-normalized, only key order
canonicalized — so approving one call never approves a different one. It is
taken with a destructive read, so concurrent retries cannot spend one approval
twice, and it lapses unused after an hour so a stale yes cannot surface much
later in the session.
Engine one-off approvals also bind the logical turn, so the same arguments in
a later turn cannot consume an earlier turn's unused grant.

The turn resumes once per batch, so every request in it is settled by one
submission. A request left out of the submission is *not approved*, and
nothing is recorded for it: silence never approves, and a retry simply asks
again.

## Approval display

The UI renders bidi controls and non-layout control characters as visible,
labelled Unicode escapes in hosted tool approvals, credential consent summaries,
and OpenAI remote MCP approval cards, including their tool/server names and
completed receipts. The [shared display renderer](../../apps/ui/src/components/chat/approval-display-text.tsx)
runs after argument formatting, so nested JSON keys and values receive the same
protection as raw strings. Highlighting distinguishes actual controls from literal
escape text, and assistive technology receives the code point label.

This is a presentation boundary only: original arguments, fingerprints, stored
requests and decision payloads stay unchanged. Ordinary RTL letters, Persian
joiners, emoji variation selectors, tabs and newlines retain their normal display.
It does not attempt general Unicode normalization or confusable detection.

## Timeout

Each request carries a deadline, configurable per agent (`timeout_seconds`,
default 15 minutes, bounded to one minute through one day). When it passes, the
tool-result sweep resolves the batch as not approved through the same
resolution the API uses, so a person answering at the same instant and the
sweep race on one claim and the first writer wins. Nothing is recorded, and a
late answer is refused. A session parked on a request with a deadline is never
resolved by the generic client-tool timeout.

## Security invariants

- The approval is only as strong as who can write it. Decisions live under the
  `tool_approval/` session-storage prefix, which is reserved from the
  model-facing `kv_store` tool and the storage listing, and only the answer API
  writes it. THREAT[TM-TOOL-008].
- What was approved is read from the engine-emitted request, never from the
  submission. Only engine-authored requests count (name, id prefix and payload
  discriminator all match), so a model-authored client tool named
  `approve_tool_call` cannot be answered as an approval.
- Answering takes session-manage authority and the Platform Chat owner check
  every other parked-turn answer takes.
- Fail closed everywhere: no storage, a storage error, a cancelled call, an
  expired deadline or an omitted request all leave the call blocked.
- The gate's in-memory "always" cache is skipped for the durable approver, so a
  long-lived worker serving many sessions does not grow it without bound.

## Capability-owned gates

A capability can contribute this same gate with a policy of its own, so a call
it considers risky is held whether or not the agent enables `tool_approval`.
Computer use does (per action, see [computer use](computer-use.md#safety)).
When two durable gates hold one call, one one-off answer carries it through
both: the approver remembers, briefly and in process, the one-off answer it
just consumed for that call id, so the second gate does not ask again. A
different call, or the model's next identical call (a new id), still needs its
own answer.

## User MCP management

The [User MCP Servers](../integrations/user-mcp-servers.md) capability exposes
management tools only with `manage` enabled. Add and enable declare approval
required and pass through this shared gate in normal and protective modes.
They do not install a capability-owned gate: hard approval absent or off
allows them to run. This choice does not authorize a different person, bypass
catalog/URL restrictions, or replace OAuth consent.

## MCP tool labels

A remote MCP tool's hints come from the server describing itself, and default to
`open_world`, which classifies as destructive. A person's saved label replaces
them: `read_only` never asks in the normal mode, `changes` always asks. A rating
from the decisions service only suggests a label; it never changes approval until
a person confirms it. See
[MCP servers](../integrations/mcp-servers.md#tool-risk-labels).

## Auto mode

`auto` sits between `off` and `normal`: the gate asks about the same calls
`protective` would, but a reviewer model answers first and a person is asked
only when the reviewer will not decide. It exists so long unattended work does
not stall on routine approvals, without dropping the gate. The modes order
`off < auto < normal < protective`.

**What the reviewer reads.** The people's messages in the session (last 12),
the agent's tool calls since the last person message, the call under review
with its arguments and declared risk, and the trust notes from the organization
and the agent. It never reads assistant prose, tool output or tool
descriptions: those can carry injected instructions, and an MCP server writes
its own descriptions. The reviewer judges intent ("did a person ask for
this?"), not text the agent was shown. Rules live in `AUTO_REVIEW_RULES`.

**Two passes.** A fast pass asks the decision service for a calibrated
probability that the call is routine; only a calibrated yes at p ≥ 0.9 allows.
Otherwise the careful pass asks the utility model for a JSON verdict: allow,
block (naming the rule) or ask a person. No verdict (no service, a timeout, a
malformed answer) asks a person: the reviewer fails closed, never open.

**Blocks talk back.** A block is a tool error telling the agent which rule and
why, and that a person can still say yes. The agent asks in chat
(`request_approval` in [soft approval](soft-approval.md)); on the retry the
reviewer sees that yes in the person's messages. After 3 blocks in a row or 20
in the session, auto review pauses and every further call goes to a person; a
person's allow resets the streak. The streak lives under `tool_approval/`.

**Person only.** A tool whose policy requires approval, a host policy, or an
`ask` rule skips the reviewer: those calls always reach a person.

**Rules.** An agent (`rules` in the capability config), its organization and
the session owner can name tools (`*` glob) as `allow`, `ask` or `never`. The
strictest matching rule wins (`never > ask > allow`), in every mode, before
the reviewer runs. Personal rules may only `ask` or `never`.

**Who picks the mode.** In order: a person's switch for the session
(`PUT /v1/platform/sessions/{id}/approval-mode`), the owner's personal default (user
preference `tool_approval`), then the agent's config. A person cannot switch
the gate fully off when the agent's mode is not `off`: `off` then runs as
`auto`. Last, the organization's `allowed_modes` raise a disallowed mode to
the next more careful allowed one. The worker fetches the organization policy
and the owner's settings through `worker_get_tool_approval_policy` and caches
them for a minute per session.

**Record.** Every verdict emits `tool.reviewed` (verdict, stage, rule, reason)
into the session log, and `ApprovalAuditListener` writes it to the org audit
log as `agent.approval.auto_reviewed`. Unattended runs park and time out as in
`normal` when the reviewer hands a call to a person.

## Not covered yet

- The UI has no approval mode controls yet; the API, CLI and capability config
  carry the whole feature.

- MCP Apps, Slack and A2A surfaces do not render approval cards; those sessions
  can still be answered through the API.
