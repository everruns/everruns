---
type: Specification
title: "Tool Execution Specification"
description: "Tool types and execution flow."
tags:
  - everruns
  - execution
---
# Tool Execution Specification

## Abstract

Everruns agents can invoke tools during execution. This specification defines tool types, execution policies, and the tool calling loop behavior.

## Requirements

### Tool Types

#### Built-in Tools
System-provided tools implemented via the `Tool` trait in `everruns-core`.

See `crates/contracts/src/runtime/tools/` for the `Tool` trait, `ToolExecutionResult`, and `ToolPolicy` types.

**Display Names:**
Tools should provide a human-readable `display_name` for UI rendering. Propagated through events; UI falls back to technical `name` if absent.

**Error Handling Contract:**
- `Success(Value)`, Result returned to LLM
- `SuccessWithImages { result, images }`, Result with native image content blocks
- `ToolError(String)`, User-visible error as `{"error": "..."}`
- `InternalError`, System error logged, generic message (security)

All error types continue the agent loop, packaged in `result` field, LLM decides how to proceed.

**Image Support in Tool Results:**

Tools can return images alongside JSON results via `ToolExecutionResult::success_with_images()`. Images are represented as `ToolResultImage { base64, media_type }` and flow through the system as native image content:

1. `ToolExecutionResult::SuccessWithImages` → `ToolResult` with `images: Option<Vec<ToolResultImage>>`
2. `ToolResult.images` → `ContentPart::Image` in tool result messages
3. `ContentPart::Image` → `LlmContentPart::Image` in LLM messages
4. Provider-specific formatting: Anthropic uses array content blocks in `tool_result`, OpenAI uses `image_url` content parts

Supported image formats: PNG, JPEG, GIF, WebP (matching LLM vision API support).

The Responses protocol (OpenAI, OpenRouter) sends tool-result images as `input_image` parts of `function_call_output`.

**Provided Tools:** See `crates/contracts/src/runtime/tools/` for the built-in tool implementations.

**Capability-Provided Tools:** Capabilities contribute tools to agents. See [capabilities.md](capabilities.md) and `crates/contracts/src/runtime/capabilities/` for per-capability tool definitions.

**ToolRegistry:** Manages multiple tools and implements `ToolExecutor` trait. See `crates/contracts/src/runtime/tools/` for `ToolRegistry` and its builder pattern.

### Worker CPU observations

Native hosts on Linux and macOS attach an optional actual current-thread CPU
observation to completed, invoked executor futures. The portable engine accepts
an injected clock and samples only around each future poll, on the thread doing
that poll. Summing within-poll deltas excludes async suspension and remains valid
when a task migrates between threads. CPU-bound tools are observed inside their
spawned task, not while the caller awaits its join. Wall duration is unchanged.

The observation covers executor-future polling plus clock-bracketing overhead.
It excludes hooks outside execution, separately spawned or blocking work, child
processes and remote/provider/sandbox CPU; it is not total tool CPU. A blocked,
replayed, client-side or abruptly cancelled invocation has no invented sample.
Unsupported clocks, failed reads, reversed counters or overflow produce unknown,
not zero or a partial sum. See the event contract and `execution/cpu_time.rs` for
the field and observation algorithm. This is generic telemetry, with no tariff or
billing policy in OSS.

### Tool Hints

`ToolHints` provides semantic metadata about a tool's behavioral properties. See `crates/contracts/src/tool_types.rs` for the struct definition. The behavioral hints are all `Option<bool>`, `None` means unspecified.

Alongside them, `metadata: Option<Value>` is an opaque hatch for annotations **core does not interpret**: risk tiers for an approval UI, presentation hints, an embedder's routing keys. The typed hints are the vocabulary core reasons about; the hatch is how a host carries its own without a core patch per field. No driver sends it to a provider, and it must never carry credentials or other sensitive payload, it is persisted and surfaced to clients like the rest of the definition. `Capability::metadata()` is the same hatch one level up.

Follows the [MCP tool annotations](https://spec.modelcontextprotocol.io) convention plus everruns-specific hints:

| Hint | Meaning | Conservative default (when `None`) |
|------|---------|-------------------------------------|
| `readonly` | Tool does not modify any state | Assume not readonly |
| `destructive` | Tool may irreversibly destroy data | Assume not destructive |
| `idempotent` | Same args → same effect; safe to retry | Assume not idempotent |
| `open_world` | Interacts with external entities (network, APIs) | Assume closed-world |
| `requires_secrets` | Needs API keys or credentials | Assume no secrets needed |
| `long_running` | May take significant time (> ~5s typical) | Assume fast |
| `persist_output` | Tool requests full output be persisted to VFS before truncation when supported | Assume no persistence |
| `supports_background` | Tool can be executed through `spawn_background` and stream status/output/progress updates | Assume foreground-only |
| `concurrency_class` | Scheduling conflict key; calls sharing a non-empty class serialize within an act batch (see [Tool Scheduling](#tool-scheduling)) | No class → no conflicts, always parallelizable |
| `cpu_bound` | Tool does significant non-yielding in-process work; the scheduler offloads it to its own task | Assume I/O-bound (cooperative) |
| `narration_noun` | Entity noun for operation-based narration (e.g. `"agent"`, `"harness"`) | Generic "Ran {display_name}" fallback |

### Narration Formatting

Every tool call displayed in the UI gets a human-readable narration line (e.g. "Created agent: Neon Cartographer"). Narration is **owned by the tool**, via `Tool::narrate`, and surfaced by its capability, there is no central name-keyed narrator. everruns authors narration in the backend so downstream clients can render with `data.narration.unwrap_or(display_name)` and need no per-tool narration code. See [`knowledge/execution/tool-narration.md`](tool-narration.md) for the contract, wiring, reusable phrasing helpers, and the truncation/redaction rules.

**Tool-owned narration:** A tool implements `Tool::narrate` (calling the reusable phrasing helpers in `crate::tool_narration`); `Capability::narrate` defaults to dispatching to the matching tool, so a capability narrates its tools for free. A capability overrides `narrate()` only when narration is config-driven, spans tools, or the tools are dynamic (e.g. proxied MCP tools). The framework routes every applied capability's `narrate()` through the act atom. Tools that contribute no narration fall through to the generic `narration_noun`/display-name path below.

**Operation-based narration via `narration_noun`:** Multi-operation tools (CRUD tools with an `operation`/`action` argument) should set `narration_noun` in their `ToolHints`. The generic fallback then:

1. Reads the `operation` (or `action`) argument value
2. Maps it to verb forms: create→Creating/Created, update→Updating/Updated, delete→Deleting/Deleted, copy→Copying/Copied, etc.
3. Reads a display name from `name`, `title`, or `new_name` arguments
4. Produces: `"{Verb} {noun}: {name}"` or `"{Verb} {noun}"` if no name

Example: `manage_agents` with `narration_noun: "agent"` and args `{operation: "create", name: "Neon Cartographer"}` → "Created agent: Neon Cartographer".

If `narration_noun` is set but no `operation` argument exists, falls back to generic narration. See `operation_narration()` and `operation_verbs()` in `tool_narration.rs`.

**Requirement:** All new tools with an `operation`/`action` parameter **must** set `narration_noun` in their hints. Tools without operation semantics get reasonable default narration from `display_name` and need no special configuration.

**Model-authored narration via `human_intent`:** The `human_intent` capability uses capability hooks to add an optional `human_intent` string argument to every active tool schema sent to the LLM. The model may fill this with concise user-facing narration of the intended action, such as `"Listing all harnesses"`. Narration reads the original call. A separate before-tool hook removes the UI-only argument from the execution copy before authorization. Removing this field alone does not count as a rewrite in the execution audit.

Capability hooks involved:
- `ToolDefinitionHook`: transforms the final merged tool definition list before provider serialization.
- `ToolNarrationHook` reads the model-produced call for display.
- `BeforeToolHook` transforms execution arguments before policy gates inspect them.

**Design rules:**
- Hints are informational, they do not enforce policy. Use `ToolPolicy` for execution gating.
- Tools should set hints via the `Tool::hints()` trait method or directly on `BuiltinTool.hints`.
- MCP server tools inherit hints from MCP `annotations` when available.
- External toolkit libraries expose hints via the `Tool::hints()` method in the toolkit library contract.
- `destructive` is a subset of non-readonly, a tool can write without being destructive.

### Reading-tool output contract

Every reading tool attaches a shared `truncation` envelope to its JSON response so LLM callers can detect partial output, understand why it was cut, and resume or fall back without regex-matching human markers. The envelope is additive, existing flat fields like `truncated`, `total_lines`, and `row_count` stay in place for back-compat. File-reading tools, including the managed-Environment `read_file`, accept `offset` and `limit` and return only that line window for text files. Non-image binary file reads return metadata by default instead of raw base64 or lossy UTF-8.

See [`crates/contracts/src/runtime/truncation_info.rs`](../../crates/contracts/src/runtime/truncation_info.rs) for the source of truth: `TruncationInfo`, `TruncationReason`, and the `assert_conforms` conformance helper.

**Scope, the reading-tool class:**

| Tool | Reason codes | Resume supported? |
|------|--------------|-------------------|
| `read_file` (session VFS + sandbox) | `line_cap` (with resume), `size_cap` (without resume) | Line cap only, `next_offset` = line number |
| `list_directory` (session VFS) | `item_cap` | Yes, `next_offset` = item offset |
| `grep_files` (session VFS) | `line_cap`, `size_cap` | Match-cap cuts resume at the next match offset; an oversized individual context block may require narrower context |
| `sql_query` | `row_cap` | No, narrow `WHERE`/`LIMIT` |
| `browserless_content` / interaction DOM content | `size_cap` | No, narrow via `browserless_scrape` selectors or shrink the source page |

`next_offset` units are tool-specific, `read_file` uses a line number, `list_directory` uses an item offset, and `grep_files` uses a match offset. Each tool documents its own unit via `resume_hint`.

`grep_files` accepts `before_context` and `after_context` from 0 through 20.
The default zero values retain flat matches. Non-zero values return numbered,
merged context blocks with `is_match` markers. Match pagination is applied
before context expansion, and the primary returned text remains under a 64 KiB
budget.

Platform-management `session_read_messages` is not a filesystem reader, but it follows the same token-economy principle: returned message count and per-message content are bounded by defaults, with explicit caps for larger reads.

Exec tools (`bash`, `*_exec`) keep their existing `truncated`/`total_lines`/`output_files` fields and the `exec_budget` reason is reserved for future migration; they are outside this envelope today because their truncation is priority-aware and persisted-output-backed.

**Envelope shape:**

```json
{
  "truncation": {
    "truncated": true,
    "bytes_returned": 49512,
    "bytes_total": 184221,
    "next_offset": 2000,
    "resume_hint": "call read_file with offset=2000 to resume from line 2001",
    "reason": "line_cap"
  }
}
```

| Field | Presence | Description |
|------|----------|-------------|
| `truncated` | required | `true` if the source exceeded a cap |
| `bytes_returned` | required | Bytes of the response's primary content (the field a caller consumes: `content`, `rows`, `entries`, `matches`), not the serialized wrapping object |
| `bytes_total` | optional | Total bytes of untruncated source when known |
| `next_offset` | optional | Offset to pass back to resume in-place |
| `resume_hint` | paired with `next_offset` | Human-readable resume instruction |
| `reason` | required | Stable enum: `size_cap`, `line_cap`, `row_cap`, `exec_budget`, `item_cap` |

**Conformance:** tests use `everruns_core::truncation_info::assert_conforms(tool_name, &response)` to validate the envelope. Every reading tool has per-tool unit tests under its own crate's `tests` module.

### Exec Tool Output Sanitization

Exec tools (bash, daytona_exec, e2b_exec, deno_exec, docker_exec) sanitize their output before returning results. Each tool calls `sanitize_exec_output()` from `crates/contracts/src/runtime/tool_output_sanitizer.rs`.

The pipeline:
1. **Strip ANSI**: remove SGR, CSI, OSC escape sequences
2. **Collapse CR lines**: `\r`-overwritten lines (progress bars) reduced to final content
3. **Truncate**: apply the budget determined by the `output` verbosity parameter. Failed commands prioritize diagnostic regions; successful commands preserve a predictable head/tail window so source or search output containing words such as `error` does not displace leading evidence.

### Output Verbosity (EVE-236, EVE-489)

All exec tools accept an `output` parameter controlling how much output is returned to the LLM:

| Mode | Budget | When to use |
|------|--------|-------------|
| `auto` | compact summary on success (~512 B total inline including the `[full output saved to ...]` pointer) / ~8 KiB on failure | Persistence-first, compact summary when the run succeeds and output is persisted, diagnostic window when it fails (**default**) |
| `silent` | ~200 B | Minimal truncated output, fire-and-forget commands |
| `concise` | ~2 KiB | Tail ~30 lines, builds, installs, known-good commands |
| `normal` | ~8 KiB | General use, debugging |
| `verbose` | ~16 KiB | Test failures, error investigation |
| `full` | unlimited | Raw output, no truncation, when the LLM needs every line |

Default is `auto`. In `auto` mode, the resolved budget depends on the process exit code: successful runs (`exit_code == 0`) collapse to `AUTO_SUCCESS_BUDGET`; non-zero exits resolve to `normal` (~8 KiB) so failures stay debuggable in-loop. When that budget omits content, `PersistOutputHook` adds a recovery pointer and keeps the inline `stdout` field around 512 bytes total. When all content fits inline, persistence remains internal and no recovery affordance is exposed. Model-visible pointers use the session filesystem's display identity. `raw_output` always carries the full cleaned output for persistence hooks, regardless of mode. The persistence hook reads the original tool-call argument and does not re-resolve explicit `silent`/`concise`/`normal`/`verbose`/`full` modes to `auto`; those modes retain their fixed inline window and ignore exit code.

Budgets apply to stdout; stderr is capped at `min(budget, 4096)` to keep error output proportional. Tools that set the `persist_output` hint persist non-empty full output to `/outputs/` via `tool_output_persistence`, stdout to `/outputs/{tool_call_id}.stdout`, stderr to `/outputs/{tool_call_id}.stderr`, and the files are readable with `read_file`. The persisted files are the source of truth for full logs; the inline payload is sized for next-step reasoning. See `crates/contracts/src/runtime/tool_output_sanitizer.rs` for budget constants, `output_verbosity_budget()`, and `resolve_auto_mode()`.

The shared prompt hints (`EXEC_OUTPUT_HINT`, `READ_ECONOMY_HINT` in `tool_output_sanitizer.rs`) also carry a single-read/contextual-search policy for persisted output (EVE-778): pre-filter in the originating command when the filter is known, read a small persisted log (≤200 lines or ≤64 KiB) once with an ample `limit`, search larger ones with one contextual `grep_files` call, never reconstruct a file through sequential or overlapping read windows, and stop once diagnostic evidence suffices. Both constants are appended by every harness surface that exposes output persistence and filesystem tools (bashkit, sandbox integrations, the FileSystem capability).

This is the tool's responsibility, each tool calls the helpers before constructing `ToolExecutionResult`. See `crates/contracts/src/runtime/tool_output_sanitizer.rs` for the primitives.

### Structured Exec Result Contract

Human-facing exec tools should return a structured result instead of a single combined `output` string. This keeps shell rendering, previews, persistence, and narration aligned across providers.

**Required fields:**

| Field | Type | Description |
|------|------|-------------|
| `stdout` | string | Sanitized stdout after verbosity truncation |
| `stderr` | string | Sanitized stderr after verbosity truncation |
| `exit_code` | integer | Process exit status |
| `success` | boolean | `true` when `exit_code == 0` |

**Recommended metadata:**

| Field | Type | Description |
|------|------|-------------|
| `cwd` | string | Effective working directory shown as secondary metadata |
| `hint` | string | Short diagnostic hint for signal exits or common recovery advice |
| `truncated` | boolean | Whether stdout or stderr was truncated for the inline result |
| `total_lines` | integer | Total stdout line count before truncation |
| `output_files` | string[] | Model-visible, file-tool-readable paths for persisted content absent inline |
| `full_output` | string | Model-visible, file-tool-readable stdout path when stdout is limited inline |

**Legacy compatibility:** Tools may continue to carry a combined pre-truncation string in `ToolResult.raw_output` for persistence hooks and logging, but the user-visible JSON contract should use `stdout`/`stderr`.

Implementation note: shared shaping helpers live in [`crates/contracts/src/runtime/exec_tool_result.rs`](../../crates/contracts/src/runtime/exec_tool_result.rs). New shell-like tools should use that helper or match its contract exactly.

### Exec Human Representation

Exec-tool narration and cards should read like command execution, not generic infrastructure activity.

Rules:
- Title line is command-first: ``$ cargo test``, not the sandbox id or provider name
- Infra metadata (`cwd`, sandbox label/id, container/session info) is secondary
- `stderr` is visually distinct from `stdout` in both streaming and completed states
- Exit status and duration are shown tersely beside the command
- Standalone shell-like tools should render as their own transcript rows rather than being folded into grouped platform activity

This applies to built-in `bash` and provider-backed exec tools such as `daytona_exec`, `sandbox_exec`, `e2b_exec`, `docker_exec`, and similar shell-like tools.

### Background Tool Execution

Background artifact paths use the visible `background/` root. Workspace policy
keeps these records model-readable and runtime-writable only. Retained task
records may still name the previous hidden root, which remains a policy alias;
physical relocation is the host's responsibility under exclusive ownership.

`spawn_background` is a built-in meta-tool that schedules another built-in tool to run asynchronously and returns immediately with a run handle. It is generic: the caller passes `tool` plus `args`; the target tool determines whether background execution is supported.

`spawn_background` is contributed by the `background_execution` capability, which auto-activates whenever the collected tool set contains a background-capable tool. See `knowledge/execution/background-execution.md` for the cross-cutting capability contract.

Background eligibility rules:
- The target tool must set `ToolHints.supports_background = Some(true)`.
- The target tool must implement `BackgroundExecutableTool`.
- `spawn_background` must run with a worker-side `ToolContext` that includes the current `ToolRegistry`.
- `spawn_background` must run with the act phase's `ToolContext::nested_tool_policy`; without it the tool refuses to dispatch.

Target-tool policy (EVE-1186):
- Hooks see the outer `spawn_background` call, so the target call is put through the same pre-tool chain as a direct call of the target, under the target's own definition, before anything is scheduled or started. A block is the outcome of the outer call; a deferral (a hosted approval request) parks the turn for the target call, and a retried `spawn_background` with the same arguments finds the recorded decision.
- The target call's final (possibly hook-rewritten) arguments are then checked against the target's schema. Only those authorized arguments reach the detached run, the task spec, and any schedule; a hook may not retarget the call to another tool.
- When the run finishes, the capability post-tool hooks run on its result, summary, and log before anything is persisted or signalled, so an output guardrail that withholds the result also withholds them. The final (context-window) hooks do not run; the run's artifacts are the output.
- Live progress (status, streamed output tail) is not filtered; the post-tool chain decides what is persisted and signalled.

Contract:
- Input: `{ "tool": "...", "args": { ... }, "title"?: "...", "signal_on_completion"?: true, "schedule"?: { "cron_expression"?: "...", "scheduled_at"?: "...", "timezone"?: "..." } }`
- Immediate result without `schedule`: `run_id`, `resource_id`, target `tool`, and artifact paths under `/background/{run_id}/`
- Immediate result with `schedule`: `schedule_id`, schedule cadence fields (`cron_expression` or `scheduled_at`, `timezone`, `next_trigger_at`), `enabled`, and `status = "scheduled"`
- Execution happens in a detached worker task
- Progress flows through `BackgroundEventSink`, which supports:
  - one-line status updates
  - streamed output deltas
  - optional structured progress (`current`, `total`, `unit`, `label`)

Artifacts and visibility:
- Each run is registered in the session resource registry as `kind = "background_run"`.
- Live metadata includes status text, output tail, and optional progress.
- Final artifacts are persisted to session VFS:
  - `/background/{run_id}/output.log`
  - `/background/{run_id}/result.json`
- On completion or failure, the worker may send a synthetic session message summarizing the result and artifact paths.
- That message is delivered through `PlatformStore::send_message`. **Without a platform store there is nowhere to deliver it**, and the run finishes invisibly, the agent that spawned it never learns it ended. The tool logs a warning rather than failing, since the run itself succeeded, but a host that wires `spawn_background` and no store has a hole.
- Embedded hosts wire delivery with `everruns::local::LocalPlatformStore`. A session with a live host loop (a terminal UI, an editor session) must not have a turn run underneath it, so `HostRoutedRunner` + `WakeRoutes` route the completion to the host's channel when one is registered and fall through to the inner runner's synchronous turn when nobody is watching, which is the child/subagent case. What the host does with a delivered wake (coalescing, enrichment, when to run it) stays with the host.

Scheduled monitors:
- When `schedule` is provided, `spawn_background` does not start the tool immediately.
- Instead it creates a session schedule using the existing session-scheduling infrastructure.
- When that schedule fires, the session receives a synthetic user message instructing the agent to start the requested background run with the original `tool`, `args`, `title`, and `signal_on_completion` values.

Session schedule limits (apply to both `spawn_background` with a `schedule` arg and the `create_schedule` tool, since each schedule fire dispatches a real worker turn):
- Per session: at most `MAX_ACTIVE_SCHEDULES_PER_SESSION` (5) active schedules.
- Per org: at most `RESOURCE_LIMIT_MAX_SESSION_SCHEDULES_PER_ORG` (default 100) active schedules across all of the org's sessions. Uses the `RESOURCE_LIMIT_*` env family so the SaaS wrapper sets it per plan; carried on `ResourceLimitsConfig.max_session_schedules_per_org` for discoverability. Enforced worker-side because session schedules are created on the worker, not via a server command.
- Minimum cron interval: recurring crons that fire more often than `SESSION_SCHEDULE_MIN_INTERVAL_SECONDS` (default 300s / 5 min) are rejected, the session-schedule sibling of the app channel's `SCHEDULE_CHANNEL_MIN_INTERVAL_SECONDS`. One-shot (`scheduled_at`) schedules are unaffected.
- All three are rejected at create time with a clear tool error.

V1 limitation:
- Background runs are best-effort and worker-local. They are started with `tokio::spawn` inside the worker process and are not yet durable across worker restarts.
- This is intentional for the first iteration; durable resumption can be layered later without changing the tool contract.

### Turn Completion Gate

A turn ending is not the same as the user's request being done, and a host that
auto-continues has to tell the difference: a tool-only turn stopped mid-task, a
turn that asked a question is waiting on the user, a turn whose detached
background run is still going is neither.

`crates/core/src/turn_completion.rs` holds the cheap half of that judgement, a
pure function over what the turn already reported (`success`, `stop_reason`,
response text, tool-call count, whether background work is live). It decides the
clear-cut cases and answers `Evaluate` on the one genuinely ambiguous case:
tool-using work that produced a candidate final answer, where only a semantic
check can tell. Hosts pay for that check on the small fraction of turns needing
it, not on every turn.

`ContinuationBudget` bounds what the host does next in turns, tokens, *and*
wall-clock. All three, because each alone leaks: a cheap loop exhausts turns, an
expensive one exhausts tokens, one stalled on slow calls exhausts neither.

Distinct from the `usage_limit_auto_continue` capability, which resumes after a
*provider* limit resets. This gate asks whether the work is finished.

The hosted runtime wires the gate into the turn loop behind the
`completion_check` agent setting; see
[Turn Completion Check](turn-completion-check.md).

### Tool-Call Cancellation

Dropping the act future is how a cancelled turn stops tool work, and for a tool
that only awaits inside its own future that is enough, a dropped future is
never polled again. It says nothing to work the tool *left running*: a child
process, a detached watcher task, a prompt waiting on an answer.

`ToolContext.cancellation` is the signal that reaches those. The act atom mints
a token per call and cancels it when the call ends by any means, turn
cancelled, act future dropped, or the tool simply returned, so the contract a
tool sees is "this call is over; stop what you started for it". Cloning the
token into detached work is what keeps it from outliving the call.

#### Cancelling one call

A host can also stop one running call and let its turn go on: an editor that
shows each call (ACP `tool_call/cancel`) cancels a long command without
cancelling the turn. The act registers each call it runs inline by
`(session, tool call id)` in a `ToolCallCancels` (`engine::tool_cancel`) and
races the call against it: the one a host put in the tool-context extensions,
else a process-wide shared one, so an in-process embedder cancels through
`everruns::Session::cancel_tool_call` with no wiring. A cancelled call's future
is dropped, its `ToolContext.cancellation` fires, and it completes with status
`cancelled` and an error the model reads, while the rest of the batch settles
as usual. A detached call belongs to its host once it detaches, so it is not
in the registry, and the registry is in-process: a host whose calls run on
another worker routes the cancel there.

### Tool-Side Service Stores

`ToolContext` may carry worker-backed service stores in addition to filesystem and session metadata handles. These stores let tools perform org-scoped operations without bypassing worker authorization boundaries.

Production hosts assemble these services into one runtime-owned snapshot and
derive every per-call `ToolContext` from it. A tool with a hard dependency uses
`Tool::required_context_services`; the runtime validates the active registry
before the tool is advertised. Optional services that only enrich behavior are
not hard requirements. This keeps service-free tools valid while preventing a
context-aware tool from being model-visible when its required backend was
accidentally omitted.

Current examples:

- `storage_store` for key/value and secret storage
- `image_store` for durable image artifact persistence and lookup by `image_id`
- `provider_credential_store` for default provider credentials used by tool-side API clients

This pattern is intended for tools that must call an external API directly while still relying on the control plane for secrets, org scoping, and durable storage.

### BeforeToolHook (per-tool hooks)

`BeforeToolHook` is an async hook that runs before an individual tool is executed. For sessions that load execution capabilities the same chain runs uniformly for every tool the agent calls (built-in, MCP, or client-side); blueprint sessions resolve their tools directly and do not run these hooks. Client-side calls go through that chain before Everruns emits a client execution request. A block or defer becomes an ordinary tool result and is left out of the request; an allowed call keeps the arguments the chain returned. A hook can mutate the `ToolCall` (returning `Continue`) or block it (returning `Block`, which skips execution and surfaces the hook's reason as the tool error, prefixed with `blocked by pre_tool_use hook:`). Hooks chain sequentially; the first `Block` wins.

Two sources feed the chain, in this order:
1. **Capability hooks**: from active capabilities via `Capability::before_tool_hooks()`. This is the boundary for in-process, cross-cutting policy such as approval gating (consult an approval gate, honoring each tool's `ToolHints`).
2. **User-hook specs**: `pre_tool_use` hooks dispatched per `knowledge/runtime-resources/user-hooks.md`.

Policy gates decide on the call that executes, not the call the model wrote (EVE-1184). A hook marked as a policy gate (`PolicyGate` in `crates/contracts/src/runtime/tool_hooks.rs`; tool approval and `tool_use` guardrails) runs after every transforming hook regardless of declaration order, so a later hook cannot rewrite an approved call into one nobody approved. Approval requests therefore show, and fingerprint, the rewritten arguments. A gate can allow, block or defer the final call. The engine rejects any gate that attempts to replace it. Earlier approvals never run twice. See `run_before_tool_hooks` in `crates/core/src/engine/execution/act_hooks.rs`.

The event log records what ran as well as what the model asked for (EVE-1209). `tool.started` carries the model-authored call. When pre-tool hooks rewrote the arguments of a call that then ran, `tool.completed` also carries the executed arguments, bounded by the same preview budget as the approval card (`preview_tool_arguments` in `crates/contracts/src/tool_approval_types.rs`), with credential-named fields withheld because a hook may inject a credential the model never saw. Calls nobody rewrote, and blocked or deferred calls, leave the event unchanged. See `ToolCompletedData` in `crates/contracts/src/runtime/events/tool_data.rs`.

Because this runs uniformly for all tools, it is the right place to gate tools the host does not implement itself (e.g. MCP tools executed by the runtime). See `Capability::before_tool_hooks` and `crates/core/src/host/host.rs` (`load_execution_capabilities`).

Hosts may explicitly register and activate the `tool_argument_validation` builtin
to reject schema-invalid arguments before invocation. This execution policy stays
outside default capability bundles and their hosted catalogs. It validates the
authoritative full schema, including deferred definitions, after argument
transforms. Registration alone does not enable it. Reserved narration and registered tools' existing
argument upgrades keep their execution semantics without rewriting the call
seen by approval. Existing registry validation remains in place. This capability
neither repairs JSON nor grants approval;
`tool_call_repair` and authorization gates keep their existing roles. Diagnostics
contain fixed guidance and a bounded schema path, never argument values or
input property names. Schemas must be self-contained: local references resolve,
external retrieval is disabled, and unusable schemas block the call as a host
configuration fault. The compiled-schema cache has a fixed entry limit. See
[`tool_argument_validation.rs`](../../crates/core/src/builtins/tool_argument_validation.rs)
and the [public session tests](../../crates/everruns/tests/facade/tool_argument_validation.rs).

The shell command's exit outcome is distinct from the tool invocation status. A
shell invocation that captures a nonzero exit still returns its output, and the
completion and Trace API report the exit separately. When a worker resumes a
started at-most-once call, the runtime can restore the result by turn and tool
call ID from the host's durable result store. A call without a settled result
remains interrupted with an unknown outcome and cannot run again.

### AfterToolHook (per-tool hooks)

`AfterToolHook` is an async contract in `everruns-core::tool_hooks` that runs
after each individual tool execution, before the engine Act phase emits events.
Capabilities contribute hooks via `Capability::after_tool_hooks()`; the
engine owns hook ordering and execution.

The act batch, nested calls and detached completions share one `ToolPipeline`.
Capability hooks process each result. For results entering model context,
runtime infrastructure hooks run next and `OutputHardLimitHook` always runs
last. Nested background calls keep their own artifacts outside model context.
One batch classifier prepares connections and URL consent, then adds forms
and hard approvals to the authorized client calls before emitting the batch.
Custom post-act hooks see that classified result.

Current hooks:
- **PersistOutputHook** (`tool_output_persistence` capability; also installed as an always-on final hook): When a tool declares `persist_output: true` in hints, writes stdout to `/outputs/{tool_call_id}.stdout` and stderr to `/outputs/{tool_call_id}.stderr` in session VFS. It injects `full_output`, `total_lines`, and `output_files` only for persisted content absent from the inline result, keeping complete-output retention internal. It skips cleanly if no session file store is present, and skips if another hook already injected `output_files`. See `crates/core/src/builtins/tool_output_persistence.rs`.
- **DistillOutputHook** (`tool_output_distillation` capability): For tools that do *not* declare `persist_output` (notably MCP and `web_fetch`), produces a content-aware compact inline view of large results (array sampling, string head+tail, unified-diff summary) while self-persisting the full original to `/outputs/{tool_call_id}.stdout` and injecting the same `output_files` pointer. Runs as a capability hook (before the final hooks); the `output_files` guard above prevents double-writes with PersistOutputHook. Restores the verbatim original if persistence fails. See `crates/core/src/builtins/tool_output_distillation.rs` and `knowledge/execution/tool-output-distillation.md`.

Current final hooks (always-on, cannot be removed):
- **PersistOutputHook**: Persists full output for any tool that declares `persist_output: true` before hard-limit truncation, independent of whether a harness explicitly enabled the persistence capability.
- **OutputHardLimitHook** (EVE-225): Enforces a 64 KiB hard ceiling on serialized tool result text. Head-truncation with UTF-8 safety; appends an LLM-actionable suffix. Native images have their own 5 MiB cumulative budget (they are priced by pixels, not bytes, and a text-sized cap dropped every ordinary screenshot); an image over it is dropped and the result says so. Logs `tracing::warn!` with tool_name, tool_call_id, result_bytes, limit when truncating. Fires regardless of which capabilities are active. See `crates/core/src/engine/execution/act_hooks.rs`.

### Loop Detection (EVE-227)

The `loop_detection` capability detects repeated tool loops and injects a system warning to break the loop. It uses `MessageFilterProvider::post_load` to scan loaded messages.

**Mechanism:** `ActAtom` emits stable fingerprints on tool events:

- `tool_call_fingerprint` on `tool.started` and `tool.completed`: `sha256:` over the tool name plus normalized arguments. UI-only fields such as `human_intent` and verbosity-only `output` are excluded.
- `tool_result_fingerprint` on `tool.completed`: `sha256:` over the tool name plus normalized result/error. Common volatile fields such as durations and timestamps are excluded.

After messages are loaded, the filter scans the recent available window in reverse. If `threshold` (default 3) consecutive tool results have identical call+result fingerprints, a system message is appended warning the model to change approach. It also detects repeated `read_file` ranges for the same path within the current read cluster, so alternating between the same saved-output ranges is treated as a loop while sequential paging is allowed. If result fingerprints are unavailable, it falls back to recent agent messages and detects consecutive identical tool-call batches by normalized name+arguments.

This is intentionally a rolling-window detector: hosts are not required to read all historical events. Durable hosts can rehydrate from the last relevant events; embedded hosts such as ercode can use their in-memory/logged message history. If the visible window is too short to prove a cycle, the detector continues without blocking.

**Configuration:** `{"threshold": 5}` to change the default repeat count for identical results, identical call batches, and repeated read ranges.

See `crates/core/src/builtins/loop_detection.rs`.

### Tool error contract

Every tool failure is one of three outcomes, and the outcome decides who sees
what. This holds for built-in tools, capability tools, platform commands
reached through `/mcp` and the Platform capability, and tools proxied from
attached MCP servers. It is part of the definition of done for any new or
changed tool ([Shipping](../project/shipping.md)).

| Outcome | Example | Agent sees | Implementation |
|---|---|---|---|
| Refusal | no permission, run has no person behind it, target outside the run | the reason, as a tool error | `AgentLoopError::Refused`; gRPC `PermissionDenied`; `CommandErrorKind::Forbidden` |
| Actionable error | bad argument, unknown worker name, missing connection | what failed **and** what to do next | `ToolExecutionResult::tool_error`, `connection_required`; MCP `hint` |
| Fault | database down, decode failure, bug | a generic "internal error"; details go to logs and traces only | `ToolExecutionResult::internal_error` |

Rules:

1. **A refusal is a result, not a fault.** The agent must be able to tell it
   was refused and change course (ask a person, pick another worker, stop).
   `ToolExecutionResult::internal_error` turns an `AgentLoopError::Refused`
   into a tool error itself, so a capability that forwards host errors
   cannot hide one ([`tools.rs`](../../crates/contracts/src/tools.rs)). Hosts
   keep refusals typed across the worker link: the gRPC worker maps
   `PermissionDenied` to `Refused`
   (`status_error.rs`),
   the in-process adapters map `Forbidden` the same way.
2. **Say what to do next.** An error the agent can act on names the next
   step in its own terms ("list_threads lists your team", "connect GitHub
   first"), not only what went wrong. MCP results put it in `hint`
   ([MCP error contract](../integrations/mcp.md#error-contract)).
3. **Refusals and actionable errors carry no internal detail.** Their text is
   written for a model in a multi-tenant system: no SQL, stack traces,
   internal ids of other tenants, hostnames or raw upstream bodies
   (TM-TRIGGER-006). A message built with `format!("...: {e}")` from an
   internal error is a fault, not an actionable error.
4. **Faults stay hidden.** Only a genuine fault becomes "internal error".
   Turning a fault into a tool error to be helpful leaks; turning a refusal
   into a fault to be safe blinds the agent. Both are bugs.
5. **Test each outcome a tool can produce**, including the refusal paths for
   every caller that may reach it: a person, a schedule or event (no person),
   a channel end user, a subagent or thread. The 2026-11 scheduled
   coordinator bug (everruns#5645) was a refusal reported as a fault, on a
   caller nobody tested.

### Tool Policies

- `auto`: Execute immediately without approval
- `requires_approval`: Pause and wait for user approval (HITL - future)

### Execution Flow

1. LLM returns tool calls in response
2. For each tool call:
   - Emit `ToolCallStart` event
   - Execute tool via `ToolRegistry`
   - Emit `ToolCallResult` event
3. Add tool results to message history
4. Call LLM again with results
5. Repeat until LLM returns final response (max 10 iterations)

### Tool Scheduling

Ordinary batches and native async jobs use `ToolScheduler`. A turn with
outstanding jobs passes their scheduler to subsequent batches. Reservations
are made in arrival order before spawning, and class waits precede permit
acquisition. Dropping a queued call preserves its predecessor's position.
A serial reservation waits for every earlier job, including unclassified
jobs. Later calls wait for it even if the parallelism setting changes.
An admitted single job enters Act without acquiring a second permit.
The native protocol retains independent renewal and delivery receipts even
when the host has no actor heartbeat.

`ActAtom` receives the whole batch of tool calls the model emitted in one turn and decides *how* to run them. The policy lives in `crates/core/src/engine/execution/tool_scheduler.rs`; it is driven entirely by per-tool `ToolHints`, not hardcoded per tool name.

- **Concurrent by default.** Calls with no `concurrency_class` run concurrently. Read-only tools and unannotated/MCP/dynamic tools therefore parallelize freely (permissive default).
- **Class serialization.** Calls that share a non-empty `concurrency_class` run sequentially in arrival order, so mutations to the same shared resource cannot interleave. Annotated classes today: `session_workspace` (bash, `write_file`/`edit_file`/`delete_file`), `session_sql` (`sql_execute`), `session_todos` (`write_todos`), `session_storage` (`kv_store`/`secret_store`). Different classes run in parallel with each other.
- **Concurrency cap.** Total simultaneously-executing calls are bounded by a semaphore. Default 32, override per-process with `EVERRUNS_ACT_MAX_TOOL_CONCURRENCY`.
- **Call cap.** At most 64 server tool calls run from one model response (override with `EVERRUNS_ACT_MAX_TOOL_CALLS`). Each call past the cap gets an error result telling the model to request it in a later turn, and emits no tool events (TM-AGENT-007).
- **CPU offload.** `cpu_bound` tools (e.g. the in-process `bash` interpreter) are executed on their own task (`tokio::spawn`) so a synchronous burst cannot starve the cooperative polling of I/O-bound tools sharing the batch. I/O-bound tools stay cooperative; no extra task is spawned for them.
- **Override.** `ActInput.parallel_tool_calls == Some(false)` forces a strictly sequential schedule (mirrors the request's `parallel_tool_calls`). Results are always returned in the model's original call order regardless of completion order.

This logic is shared by all execution paths, the in-process runtime/host loop and the durable worker both run the same `ActAtom`. The `parallel_tool_calls` field is additive and `skip_serializing_if = "Option::is_none"`, so serialized `ActInput`s from older durable runs deserialize unchanged.

### Request-level `parallel_tool_calls` (EVE-598)

`parallel_tool_calls: Option<bool>` is a config field on harness/agent/session that merges through `AgentConfigOverlay` (overlay wins) into `TurnAgent`, then threads through `ReasonResult` into `ActInput`, and is serialized onto the provider request:

- **Default `None`** preserves all current behavior: no field is sent to the provider, and the act scheduler uses its class-aware concurrent schedule.
- **`Some(true)`** explicitly signals the provider that parallel tool calls are wanted. This lets an embedder opt into batching independent reads/searches instead of relying on each provider's undocumented default.
- **`Some(false)`** asks the provider to emit at most one tool call per turn *and* forces the act scheduler to serialize the batch.

This field is a lower-level escape hatch. The user-facing surface is the [`parallel_tool_calls` capability](#parallel_tool_calls-capability) below; the explicit field takes precedence over the capability when both are set.

Provider wire mapping is gated by `ChatDriver::supports_parallel_tool_calls(model)` and only emitted when the resolved preference is `Some(_)`:

- **OpenAI** (Responses, and the Chat Completions `OpenAiRequest` shape used by the OpenAI Chat driver, MAI, and Fireworks): `parallel_tool_calls` top-level boolean. `supports_parallel_tool_calls` → `true`.
- **Anthropic** (Messages): `tool_choice` with `type: "auto"` and `disable_parallel_tool_use = !value`. Sent only when the request carries tools (Anthropic rejects `tool_choice` without tools). `supports_parallel_tool_calls` → `true`.
- **OpenRouter**: wraps the Open Responses driver, so the request body inherits the Responses serialization; the OpenRouter decoration layer does not strip it. `supports_parallel_tool_calls` → `true`.
- **Gemini** and **Bedrock**: their provider APIs have no request control for parallel tool calls. `supports_parallel_tool_calls` → `false`, so the field is omitted. The preference is still honored by the act scheduler (an `avoid`/`Some(false)` preference serializes execution on every provider).

`LlmCallConfig::resolved_parallel_tool_calls(supported)` performs the gating: it returns the preference when `supported` is `true`, else `None` (omit). Each driver calls it with `self.supports_parallel_tool_calls(&config.model)` while building the request.

Durable parity: the worker builds `TurnAgent` from gRPC-fetched schema objects, so the proto `Agent` and `Session` messages carry `parallel_tool_calls`. The server schema→proto and worker proto→schema adapters round-trip the value, preserving the operator setting through `TurnAgent` → `ReasonResult` → provider in durable mode.

### `parallel_tool_calls` capability

The `parallel_tool_calls` capability is the user-facing way to set the preference above. It carries a `mode`:

- **`prefer`** (default when the capability is enabled without explicit config) → `Some(true)`.
- **`avoid`** → `Some(false)`.
- **`none`** → `None` (provider default; neutralizes an inherited preference).

The capability resolves its `mode` to a preference during capability collection (`CollectedCapabilities.parallel_tool_calls`) and applies it to `TurnAgent.parallel_tool_calls`. An explicit `parallel_tool_calls` field on any layer wins over the capability. The **Generic** harness and the built-in **coding** harnesses enable the capability with `mode: "prefer"`.

Because harness/agent capability config is reconstructed from IDs over gRPC (durable worker), a non-default harness/agent `mode` falls back to the default (`prefer`) in durable mode; set the mode at the session level or use the explicit `parallel_tool_calls` field to override durably. This matches other config-bearing capabilities.

### Step-Based Execution (Durable Mode)

In durable mode, each LLM call and each tool call is a **separate durable activity (task)**:

```
┌─────────────┐
│ SetupStep   │ → Load agent config + messages
└─────────────┘
       ↓
┌─────────────────┐
│ ExecuteLlmStep  │ → Call LLM (iteration 1)
└─────────────────┘
       ↓ (if tool calls)
┌───────────────────────┐   ┌───────────────────────┐
│ ExecuteSingleTool #1  │ → │ ExecuteSingleTool #2  │ → ...
└───────────────────────┘   └───────────────────────┘
       ↓ (loop back)
┌─────────────────┐
│ ExecuteLlmStep  │ → Call LLM (iteration 2)
└─────────────────┘
       ↓ (no tools)
┌──────────────┐
│ FinalizeStep │ → Save final message, update status
└──────────────┘
```

Benefits:
- **Individual retries**: Failed tool can retry without re-running LLM
- **Maximum observability**: Each step visible in workflow event log
- **Better debugging**: Isolate failures to specific steps

### Security

1. **Tool Validation**: Only registered tools can be executed
2. **Policy Enforcement**: `requires_approval` tools pause for user confirmation (future)
3. **Rate Limiting**: Per-agent rate limits (future)

## Explicit mid-batch redirection

The Framework's targeted `Session::redirect_with_id` accepts a new user input
for an exact turn identity. Ordinary sends keep their existing next-reason FIFO
semantics; metadata on ordinary Framework sends cannot opt into redirection.
A stale target becomes ordinary input and cannot affect a different turn.

Admission is checked after the scheduler's class and concurrency waits, before
a fresh call starts. Already admitted calls settle normally. A queued call
that loses admission gets an error result paired with its original call ID and
`skipped` lifecycle status, never a fabricated successful result or a
`tool.started` event. Results retain model order. The redirect is consumed only
at the next reason boundary. Client/approval-held batches keep their existing
settlement behavior; redirection does not grant permission or answer a hold.

In-process turns read their steering queue. Session actors read the retained
journal beyond the cursor captured at the batch boundary without advancing it.
This works through the actor-store port rather than relying on a local signal
reaching another worker. A failed admission read fails closed after running
siblings settle. A skipped fresh durable claim is retained as a settled error
and reused on replay. An ambiguous pre-existing running claim is not redispatched after a
redirect, even when normally idempotent; it returns the existing interrupted,
uncertain outcome. This also covers a crash between claiming a queued call and
retaining its skip: redirection never claims an uncertain earlier execution
never happened. The admission check is not an
atomic transaction with a remote tool invocation: a call admitted just before
a redirect may still run. This is safe-boundary steering, not interruption.

The journal probe is a committed-ingress read, not a lifecycle flush. A
Framework hosting profile that can admit a redirect keeps this gate, including
remote Durable Object authorities. The platform execution-only worker does
not expose explicit redirect admission and makes no new reads for it. In
admitting profiles, each not-yet-redirected tool admission reads the authority
(up to additional pages if needed). A separate per-batch cursor avoids reading
old events again on later sequential admissions; concurrently admitted tools
can read overlapping pages. Once the matching redirect is observed, the
remaining calls skip without reads. This bounds redundant event payload, not
remote round trips; measure RTT where the authority is remote. Local hints
alone cannot provide the same cross-worker ordering.
