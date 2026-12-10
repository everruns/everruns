---
type: Investigation
title: Claude asynchronous tools implementation plan
description: Source-grounded analysis and proposed implementation sequence for Claude running results, late results, waiting, and responsive durable turns.
tags:
  - execution
  - tools
  - anthropic
  - durability
---

# Claude asynchronous tools implementation plan

Status: implemented and qualified for native direct functions. Investigated on 2026-12-09 against freshly
fetched `origin/main`, commit `7224f6deda7598dced9bf1b9db7c61ecc8710d17`.
Scope: the public Everruns repository, including its Framework and platform
execution hosts. No private cloud deployment changes were investigated.

## Recommendation

Extend the opt-in `native_async_tools` capability with Claude Messages support.
Share execution policy, scheduling, cancellation and durable ownership with the
existing runtime; give Claude its own conversation protocol adapter. Integrate
Claude continuations with the shared turn loop so incoming user messages reach
each model request and wake a held wait. Do not route Claude through the current
OpenAI response-ID continuation contract.

Ship read-only direct custom tools first, then qualify effectful coding tools.
The latter are necessary for the motivating build/test use case: a test command
can write files, caches and databases, and cannot simply be marked read-only.
Keep ordinary synchronous execution and existing background tools available.

## What Anthropic provides

The [overview](https://platform.claude.com/docs/en/agents-and-tools/tool-use/async-tools)
describes a conversation protocol, not hosted job execution. The application
owns execution, pending-call state, timeouts, cancellation and resumption.

- A custom call becomes async when its **first result** has `status: running`.
  Nothing in the tool definition makes it async. A completed first result keeps
  the call synchronous, even if its text says the work continues.
- Later results use the original `tool_use_id`. They can report progress while
  still running, or settle the call as completed or failed. Nothing may follow
  its terminal result. `status` and `is_error` cannot coexist, even when false.
- Every call in a response needs its first result immediately after that
  response, before ordinary text. A fast sibling can finish while a slow sibling
  gets a running result; the batch need not wait for the slow sibling's output.
- Declare the provider's built-in `wait_20261101` tool, named `wait`, from the
  first request. A custom function with that name is not equivalent. Keep the
  declaration while async history remains, even after all jobs finish.
- Wait is synchronous. Hold it only when a call remains running and there are
  no sibling calls requiring their first result. Wake on output, user input or
  the bounded wait deadline. No running calls means an immediate answer.
- Two results for the same call need a retained assistant response between
  them. Consecutive user messages are merged by the API. Coalesce progress and
  completion into one result per call at a request boundary.
- `end_turn` does not finish the application work while calls remain running.
  Deliver ready results and allow further responses. A structured JSON answer
  is also insufficient evidence that all work finished.
- Only direct custom calls qualify. Provider-hosted tools, Anthropic-schema
  bash/computer/editor tools, wait itself, programmatic calls and results
  containing tool references cannot become async. An Everruns tool exposed as
  a custom JSON-schema function is a different case from Anthropic's bash tool.

These rules come from [making calls async](https://platform.claude.com/docs/en/agents-and-tools/tool-use/make-tool-calls-async),
[managing calls](https://platform.claude.com/docs/en/agents-and-tools/tool-use/manage-async-tool-calls)
and [protocol errors](https://platform.claude.com/docs/en/agents-and-tools/tool-use/async-tool-errors).
The documentation currently describes this as stable on selected models; use
model capability metadata rather than assuming every Claude model supports it.

## Investigation baseline and identified gaps

| Surface | Verified behavior | Required change |
| --- | --- | --- |
| [Capability](../../crates/core/src/builtins/native_async_tools.rs) | Explicit selection of tool names; optional OpenAI custom formats; default selection is `web_fetch`. | Reuse opt-in; validate provider-specific configuration and eligibility. Claude does not accept OpenAI raw custom-tool formats. |
| [Anthropic driver](../../crates/drivers/drivers/src/anthropic/driver.rs) | Ordinary tool results become user-role blocks without a typed running status; tools are normally custom functions. | Encode lifecycle status, declare built-in wait and validate result ordering. |
| [Driver dispatch](../../crates/drivers/drivers/src/anthropic/driver/chat_driver.rs) | No Claude native async driver override; current capability selection falls back to ordinary execution. Model discovery does not deserialize async-tool support. | Add capability negotiation and Claude protocol support to both request paths. |
| [Pending-call contracts](../../crates/contracts/src/native_async.rs) | One ready output and one delivery per call; continuations require a previous response ID and construct Responses output items. | Distinguish execution lifetime from multiple result deliveries; use protocol-specific continuation state. |
| [Coordinator](../../crates/core/src/engine/native_async.rs) | Fenced journal, concurrency cap, owned tasks, replay policy, delivery receipts and completion gate already exist. Dispatch can begin during an OpenAI stream. | Reuse invariants and primitives; Claude should initially dispatch only after a complete accepted response, with no dependency on OpenAI stream metadata. |
| [Host integration](../../crates/core/src/host/native_async.rs) | Internal requests stay within one Reason activity using an assembled context; waits observe jobs rather than the turn inbox. Executor returns a JSON string wrapping the result. | Expose real reason boundaries and typed results, preserving errors and media. Do not assume cached context incorporates newly admitted input. |
| [Shared turn loop](../../crates/core/src/host/turn_loop.rs) | Takes steering before Reason; decides whether to close the inbox after Reason. | Pending async work must prevent turn closure; held waits must wake for admitted input and execute prompt hooks. |
| [Messages](../../crates/contracts/src/runtime/message.rs) | Stored tool-result content represents success/error; no explicit running-result lifecycle. | Preserve the ordered provider-visible exchanges independently of the one terminal tool execution result. |
| [History integrity](../../crates/core/src/tool_call_integrity.rs) | Retains exchanges by matching IDs; it does not validate multiple result lifecycles or adjacency. | Pin complete async dependencies and validate running/progress/final transitions and request boundaries. |
| [Reason](../../crates/core/src/engine/execution/reason.rs) | Ordinary dangling-call repair is bypassed only when a native coordinator is installed; phase fallback uses current-response tool presence. | Avoid synthetic interrupted results for live jobs; a no-call response while jobs remain must not be advertised as completed work. |
| [Scheduling](../../crates/core/src/engine/execution/tool_scheduler.rs) | Per-Act scheduling supplies concurrency classes, admission caps and sequential mode. | Async and newly issued ordinary calls must share limits and conflict locks across responses, not acquire independent per-batch locks. |
| [Recovery](../../crates/core/src/host/turn_resume.rs) | A terminal tool event settles execution; unfinished tools use side-effect replay rules. | A running acknowledgement must never settle execution or make the fold finish a turn. |
| Hosting | PostgreSQL native journal is wired through workers and the Engine worker lane. Framework memory/SQLite and agentd do not install that native store by default. | Supply authority-backed state for supported hosts; existing worker support does not establish support on the default v2 shard path. |

Hosting sources: [PostgreSQL native journal](../../crates/server/src/storage/runtime/native_async.rs),
[worker Engine wiring](../../crates/worker/src/engine_host/extensions.rs),
[Framework backends](../../crates/core/src/host/backends.rs),
[SQLite ports](../../crates/everruns/src/hosting/sqlite/ports.rs) and
[agentd hosting](../../crates/agentd/src/hosting.rs).

### Existing mechanisms solve different problems

[Background execution](background-execution.md) exposes `spawn_background`, run
handles and task notifications. It can continue work, but does not retain the
original Claude call as a running exchange. Replacing async results with a
synthetic user notification would change the requested protocol.

[Detached calls](detached-tool-calls.md) save worker memory while a tool runs.
Their existing actor gate prevents another reason until those calls settle, so
they do not provide conversation responsiveness. Reusing that gate unchanged
would recreate the original problem.

[OpenAI native async](native-async-tools.md) already provides useful durability
work. Its model-selected early dispatch, one-output protocol and response-ID
receipts must remain valid; Claude's application-selected running acknowledgement
must not be shoehorned into those assumptions.

## Proposed runtime design

### One session authority and one model request at a time

Keep the original logical turn open until its jobs have terminal results that
the model has consumed, or an explicit cancel/failure has settled the turn.
An intermediate reply to a new user message does not close that turn. Admit the
message through the ordinary inbox, retain its author and execution context,
run its prompt hooks, and include it at the next safe request boundary.

Coordinate pending jobs at the shared turn-loop boundary. Do not make a second
private input queue inside the Claude driver or extend the current hidden
Reason loop with ad hoc polling. A loop wake must observe both admitted input
and job results without closing the inbox or losing its consumed cursor.

Separate a portable lifecycle reducer from native task execution. The reducer
decides when to request a response, wait, deliver results or finish; the host
supplies job execution and authority commits. Keep provider wire construction in
the driver. Preserve the OpenAI adapter during this work; any subsequent shared
coordinator refactor needs its existing regression suite.

### Execution is distinct from model delivery

Track durable job ownership and terminal execution separately from the ordered
running/progress/final exchanges sent to Claude. Persist an exchange's delivery
intent and transcript position before its provider request. Retain the accepted
response boundary before releasing calls from that response for execution.
Use the existing authority's epoch/fence and receipts rather than introducing an
unfenced journal beside session state.

A running acknowledgement is a conversation record, never `tool.completed`.
Execution still emits one authoritative terminal tool event. Record which
progress was selected for model delivery so recovery cannot emit it twice in
the same request or lose the terminal transition. Existing best-effort
`tool.progress` and output deltas may feed coalescing; they do not become an
exactly-once output log by themselves.

Use typed results through execution and provider conversion. Retain image/PDF
content on successful final results. Failed results require nonempty text;
serialize either status or legacy error metadata, never both. Generate the first
running acknowledgement from trusted runtime state, without third-party output.

### Request-boundary algorithm

1. Accept and persist a complete successful assistant response. Do not launch
   calls from partial JSON or a truncated response in the initial Claude path.
2. Authorize every call through the ordinary Act pipeline. Start eligible
   server calls under the shared scheduler. Complete ordinary calls normally;
   for selected calls still running at the acknowledgement boundary, stage a
   running result. A short grace period can avoid an extra round trip for fast
   calls; it must be bounded independently of a slow sibling.
3. Assemble the next message with first results for all new calls, any legal
   late results from older calls, and user text last. Emit at most one result
   per call. A final result supersedes queued progress. Complete required
   synchronous siblings before submitting this message. For Haiku 5.5, follow
   Anthropic's guidance to send ready late results in their own request before
   user text; retain the admitted user input until the following boundary.
4. Handle wait in the coordinator, outside scarce tool execution permits. Do
   not hold it if there are sibling calls or nothing is running. Otherwise
   wait for progress/completion, user input or the deadline; answer it with an
   ordinary final result and include ready late results in the same message.
   The wait deadline is not the job deadline.
5. After `end_turn`, wait locally for input or output when jobs remain. Do not
   poll the model with empty messages. After the final delivery, allow Claude
   to explain its results before completing the runtime turn.
6. If an assistant response is empty and omitted from the provider view, apply
   Anthropic's replacement/coalescing rules to that view. Do not append two
   results separated only by consecutive user messages, invent an assistant
   separator, or edit the immutable canonical event log.

Invalid arguments, unknown tools and tool-start failures produce per-call
failed results. They must not discard an otherwise accepted assistant response
or its siblings' results and leave calls falsely running. Configuration errors
that invalidate the whole mode should be found before submitting the request.

When a user message wakes a held wait, use the provider's recommended wait
answer guidance to encourage a direct reply. Keep visible commentary distinct
from application completion. Some models hide prose before tool calls in
thinking; assess Everruns' existing explicit communication path before adding a
send-to-user tool. Never expose hidden reasoning as a substitute.

### Policy, scheduling and recovery

- Start with explicitly selected, automatic, independently safe read-only
  custom tools. Read-only hints are eligibility signals, not authorization.
  Keep pre/post execution hooks, argument validation, resource scoping, egress,
  output limits, budget checks and audit events on the normal execution path.
- Unselected tools remain synchronous. Approval/client/ask-user siblings must
  retain their real wait semantics; they must neither execute automatically nor
  cause the whole response to fail merely because the async executor cannot
  run them. The first rollout may reject these mixed configurations before any
  provider request until that composition is implemented and tested.
- Share concurrency limits, per-response admission caps and conflict classes
  across pending jobs and later ordinary calls. Preserve sequential mode.
  Bound pending jobs across responses; per-response limits alone are insufficient.
  A dependency such as deploy-after-tests needs a trusted runtime/domain check;
  concurrency classes alone do not prove that a test passed.
- Reuse side-effect classification for crash recovery. Reauthorize replay-safe
  work; never automatically replay an uncertain effectful command. Call-ID
  deduplication does not prevent the model repeating the same action under a
  new ID; effectful integrations need domain idempotency or job attachment.
- On cancellation, stop owned jobs and persist terminal failed results for the
  next conversation request. A failed protocol result alone does not terminate
  a process or revoke a remote side effect. Late output cannot overwrite the
  terminal outcome. Retain unknown outcome wording where stopping is unverified.
- Start with stateless Messages requests and a durable local transcript. A lost
  stateless HTTP response can be regenerated from the committed request prefix
  without re-executing committed jobs; it may incur another model charge.
  Do not transfer OpenAI's response-retrieval uncertainty rule blindly to this
  path. Reconcile canonical response commits and request intents before retry.
- Meter every continuation, enforce total response/token/spend/job limits and
  bound progress-triggered requests. On exhausted budgets, settle or explicitly
  suspend pending work with a recovery contract; never report success while
  outputs are undelivered or silently strand jobs.
- Retain live state across host handoff; fence stale owners. Include tenant
  isolation, deletion, fork, export/import and shard move/restore semantics.
  Forks must not duplicate live external work or leave phantom running calls.

The [security guidance](https://platform.claude.com/docs/en/agents-and-tools/tool-use/handle-async-tool-output-safely)
also requires treating late output as tool output. It must never become plain
user approval, a system instruction or an execution grant. Preserve source and
author attribution when real user input shares a wire message with results.

## Compatibility boundaries

- Discover `capabilities.async_tools.supported` and map it into model profiles;
  provide a conservative documented fallback for offline/static models. An
  unknown model is not automatically supported. Qualify each actual driver and
  transport rather than inferring support from the provider's marketing name.
- Fresh unsupported sessions retain synchronous behavior. Once async history
  exists, an unsupported model cannot receive it unchanged, even when jobs have
  ended. Pin compatible mode/history or require an explicit fresh-context
  transition. Do not silently strip results or signed thinking.
- Declare wait at the initial enabled session request, reject name collisions,
  and keep its declaration and historical custom-tool definitions while needed.
  Withdrawal is distinct from deleting a definition. Enabling async in an
  existing preserved-thinking/cache epoch needs an explicit tested transition;
  do not enable it halfway through history by default.
- Initially gate message threads, programmatic calling, deferred tool search,
  provider-hosted tools and compaction when combined with async mode. This is
  an Everruns rollout boundary, not a claim that Anthropic forbids every mix.
- Anthropic supports threshold compaction under special retention rules, but
  rejects on-demand compaction with async history. Before enabling compaction,
  pin calls and results across reduction and preserve thinking prefixes.
- Message threads need replay recovery for expiry and late-result 404s, and
  can outlive their usefulness during long jobs. Stateless first avoids coupling
  this feature to short-lived remote thread state.
- Batch requests do not support async tools. Reject that combination before
  submission. A model's structured output or forced tool selection must not
  bypass wait handling or the pending-work completion gate.
- Initial qualification targets native Framework/worker/v2 executor hosts.
  Wasm/DO task execution needs its own qualification; a portable reducer does
  not prove those hosts can run the same futures or persist their ownership.

See Anthropic's [feature compatibility rules](https://platform.claude.com/docs/en/agents-and-tools/tool-use/async-tools-with-other-features)
for the distinctions between provider support and initial Everruns scope.

## Implementation sequence and acceptance gates

Each row is a separately reviewable change. Capability exposure stays disabled
until the runtime and hosting gates for that deployment pass.

| Step | Work and owning surfaces | Acceptance gate |
| --- | --- | --- |
| 1. Protocol contracts and driver | Model discovery/profiles; typed result lifecycle; Claude wait declaration and wire validation; provider-neutral protocol selection alongside the existing OpenAI adapter. | Wire fixtures cover running/progress/final, error/media, mixed results, ordering, unsupported models, wait collision and batch rejection; ordinary Claude and OpenAI requests remain unchanged when disabled. |
| 2. Durable reducer and transcript | Separate execution and delivery lifetime; pin async exchanges in the model view; version durable state; integrate canonical tool results and request receipts. | Reducer/replay fixtures cover duplicate IDs, terminal races, omitted responses, coalescing, commit crash windows and unsupported history changes without mutating stored history. |
| 3. Responsive shared turn loop | Wire pending-work decisions into TurnInbox/turn strategy; run tools under ordinary Act authorization; wake held wait on input/output/deadline; count all requests. | A slow tool remains active while a later request runs an independent tool and answers a user question; `end_turn` cannot finish work early; no lost steering, duplicate prompt hooks or concurrent model calls. |
| 4. Host qualification | Authority-backed state for Framework memory/SQLite, PostgreSQL worker lanes and agentd's shard epoch; recover jobs and pending deliveries across restart/handoff. | Reusable host conformance suite passes; stale owners cannot commit; tenant/delete/fork and shard move/restore behavior is explicit; v2 has actual restart evidence. Volatile memory remains explicitly volatile. |
| 5. Safe read-only release | Expose Claude through the existing opt-in capability; compatibility errors, trace/chat states, usage and documentation. | Funded live Claude session proves original-ID late delivery, wait wake on real user input, result-based final answer and correct usage. Tests identify model, transport and revision; fixtures alone do not establish provider acceptance. |
| 6. Coding-tool release | Opt in selected build/test integrations with shared workspace conflicts, cancellation, trusted approval/dependency gates and recovery/idempotency policy. | Long build/test plus user question works; conflicting edits stay serialized; dangerous actions remain gated; worker loss cannot replay an uncertain command. Update the capability's read-only description only when this scope is supported. |
| 7. Broader compositions | Qualify hosted tools/pause-turn, deferred search, message threads, compaction and additional transports separately. | Each enabled combination has wire, runtime and live evidence for its own retention and recovery rules. |

Steps 2 and 3 are the central runtime work; a driver-only release does not meet
the user-facing requirement. Step 4 is required for the default v2 platform,
not an optional follow-up after proving the PostgreSQL worker path.

### Required regression scenarios

- Slow and fast sibling: fast final result plus slow running acknowledgement;
  final output arrives under the original slow call ID.
- Two async jobs finish out of order while another response is in flight;
  results wait for the next safe boundary and are each delivered once.
- Progress, then completion before the next request: one final block carries
  all unsent output; no progress follows final settlement.
- Wait alone, wait plus sibling, wait with no jobs, repeated waits, timeout,
  malformed timeout and user arrival racing tool completion.
- Claude returns text with `end_turn`, structured output, empty content,
  truncated arguments or a refusal while work remains; no false completion,
  invalid history, partial-call execution or endless automatic request loop.
- A user question is answered before a blocked test fixture is released;
  prompt hooks and author-scoped permissions apply to the admitted input.
- Global limits and workspace conflicts span multiple responses; wait consumes
  no job permit; explicit redirection still prevents unadmitted queued calls.
- Approval/client/question composition does not bypass human waits. Fake
  approval in late tool output cannot authorize a gated action.
- Crash after job acceptance, after first acknowledgement, before/after result
  intent, after canonical response commit and during ownership handoff.
- Cancel versus success, late progress versus final, lost lease, session delete,
  safe restart and uncertain effectful restart all have one terminal outcome.
- Reload the completed session: wait/tool definitions and required exchanges
  survive; no synthetic dangling-call repair, no repeated command, no phantom
  running spinner and no lost final tool result.

Put provider fixtures beside the existing
[Anthropic wire tests](../../crates/drivers/drivers/tests/anthropic_chat_wire.rs),
runtime fixtures beside
[native async HTTP integration tests](../../crates/everruns/tests/host/integration/native_async_http.rs),
and funded acceptance in the [live provider suite](../../crates/llm-tests/tests/provider_live/anthropic_parallel_tool_calls.rs).
Use deterministic blocked tools and a controllable clock in tests. Public
examples must use a real model, following the repository's example policy.
The provider's [complete loop tutorial](https://platform.claude.com/docs/en/agents-and-tools/tool-use/async-tool-loop)
is a useful protocol reference, but its process-local futures and single initial
user message do not supply Everruns' durable ownership or steering behavior.

## Delivery and evidence limits

This investigation read the overview and all six linked async-tools guides,
then traced driver conversion, capability negotiation, native coordination,
turn input, execution events and hosting wiring at the revision above.
The initial investigation made no paid provider calls or runtime changes. The
baseline gaps above describe that inspected revision, not the implementation
added afterward. Qualification evidence is recorded below.

Implementation PRs should update the owning execution, phase, event and host
contracts, public tool documentation and any applicable changelog in the same
change. Observe existing publication holds for Engine/DO announcements; this
planning document does not authorize lifting them.


## Implementation qualification

The implementation is based on upstream `e4390a1c439d62520725884a46414051a9f927ed`.
It implements the direct-function scope in steps 1–6; the deliberately incompatible
compositions in step 7 fail configuration rather than silently weakening history,
authorization or result ordering. The owning [native async contract](native-async-tools.md)
and [public guide](../../docs/capabilities/native-async-tools.md) describe the shipped
boundaries.

A funded Sonnet 5.5 test through the native Anthropic client proves a blocked
single tool invocation, progress delivery, an injected user question answered
before release, and a final answer derived from the original-ID result. It uses
four model requests, including two waits. The reproducible test lives in the
[nightly provider suite](../../crates/llm-tests/tests/provider_live/anthropic_native_async.rs).

Deterministic HTTP/runtime coverage includes cross-response conflict ordering,
replacement of safe jobs in original admission order, uncertain-effect recovery
without replay, graceful handoff from a held wait, checkpoint-save failure after
canonical completion, unavailable-tool failure, queued-call redirection and
budget exhaustion before new side effects. Authority conformance covers memory
and SQLite, wrong tenant/session, competing owners and stale epochs. These
checks do not claim exactly-once external effects or qualify excluded
compositions.


Funded smoke checks on the canonical self-hosted stack verified its default v2
placement: the agent answered the injected question before a foreground Bash
command finished, then consumed its one original-ID result. Killing and replacing
the shard executor instead produced one failed original-ID result and an explicit
unknown-outcome answer, without retry. Each workspace retained exactly one
invocation marker. This qualifies the native epoch-backed path; memory hosting
remains volatile, and excluded compositions are not enabled by this evidence.
