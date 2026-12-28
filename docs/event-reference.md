---
title: Event Reference
description: "All Everruns event types, with schemas and SSE examples for the common ones: input, output, tool, lifecycle, and error events."
---

This page lists every event type in the Everruns event protocol and documents the schema of the most common ones. Types without a section below are listed in the table with a short description.

## All event types

| Event type | Description |
|---|---|
| [`input.message`](#inputmessage) | User message submitted to the session. |
| [`output.message.started`](#outputmessagestarted) | Assistant message started. |
| [`output.message.delta`](#outputmessagedelta) | Streaming chunk of assistant text. |
| [`output.message.completed`](#outputmessagecompleted) | Assistant message finished and persisted. |
| [`conversation.message`](#conversationmessage) | An agent that uses explicit communication sent a message with `send_message`. |
| `output.message.replaced` | Clients discard streamed text for the turn and show a replacement; the next `output.message.completed` carries it. |
| [`turn.started`](#turnstarted) | Turn began. |
| [`turn.completed`](#turncompleted) | Turn finished successfully. |
| [`turn.failed`](#turnfailed) | Turn failed with an error. |
| [`turn.completion_checked`](#turncompletion_checked) | A finishing turn was reviewed; says whether it finished or continued automatically. |
| [`wake.checked`](#wakechecked) | The check of a trigger's or a schedule's message ran before the agent's model; says whether the agent was woken. |
| [`turn.credit_shortfall`](#turncredit_shortfall) | The provider refused a request for lack of credits; says whether the turn retried smaller, waits for credits, resumed, or gave up. |
| [`agent.problem_reported`](#agentproblem_reported) | The agent reported a problem with its task or environment (`report_problem`); opens a Health issue. |
| `turn.sealed` | Turn stopped without success or error (for example repeated crash-reclaims or exhausted work budget); carries a `reason`. |
| [`turn.cancelled`](#turncancelled) | Turn cancelled by the user. |
| [`reason.started`](#reasonstarted) | LLM inference step began. |
| [`reason.completed`](#reasoncompleted) | LLM inference step finished. |
| `reason.recovered` | A reason step was recovered after a failure. |
| [`reason.thinking.started`](#reasonthinkingstarted) | Model thinking started. |
| [`reason.thinking.delta`](#reasonthinkingdelta) | Streaming chunk of model thinking. |
| [`reason.thinking.completed`](#reasonthinkingcompleted) | Model thinking finished. |
| [`reason.item`](#reasonitem) | Provider reasoning item identity and safe summary text; opaque replay payloads are excluded. |
| [`act.started`](#actstarted) | Tool execution phase began. |
| [`act.completed`](#actcompleted) | Tool execution phase finished. |
| [`tool.started`](#toolstarted) | A tool call began. |
| [`tool.completed`](#toolcompleted) | A tool call finished. |
| `tool.progress` | Progress update from a running tool. |
| `tool.output.delta` | Streaming chunk of tool output. |
| `tool.call_requested` | A client-side tool call is waiting for a result from the client. |
| `tool.reviewed` | The [auto approval](/capabilities/tool-approval/#auto-mode) reviewer allowed, blocked or handed a tool call to a person. Carries `verdict`, `stage`, `rule` and `reason`. |
| `tool.call_repaired` | A malformed tool call was repaired, or repair was attempted, by the `tool_call_repair` capability. |
| `tool.hosted_call` | A provider-executed (hosted) tool call changed state. |
| `tool.nested_call` | A tool a shell script called through `tools` ([Shell Code Mode](/capabilities/shell-code-mode/)) finished, was refused, or stopped the script for approval. Carries the parent `bash` call id. |
| `transcript.repaired` | The conversation transcript was repaired before a provider request. |
| `capability.usage` | Usage of a capability by the agent. |
| [`llm.generation`](#llmgeneration) | One LLM call: model, usage, and timing. |
| [`session.started`](#sessionstarted) | Session created. |
| [`session.activated`](#sessionactivated) | Session started working on a turn. |
| [`session.idled`](#sessionidled) | Session returned to idle. |
| `session.title.updated` | Session title changed. |
| `session.model.changed` | Model override differs from the previous turn's. |
| [`sandbox.instance_lost`](#sandboxinstance_lost) | Managed Sandbox compute disappeared and will be replaced. |
| [`sandbox.recovered`](#sandboxrecovered) | Managed Sandbox compute was replaced and its durable workspace restored. |
| [`environment.instance_lost`](#sandboxinstance_lost) | Legacy compatibility name for `sandbox.instance_lost`. |
| [`environment.recovered`](#sandboxrecovered) | Legacy compatibility name for `sandbox.recovered`. |
| `timer.set` | The session set a timer, such as a schedule. |
| `timer.fired` | A timer's occurrence was delivered to the session. |
| `timer.cancelled` | A timer will not fire again. |
| `task.created` | Session task created. |
| `task.updated` | Session task changed. |
| `task.message.sent` | Message sent to a session task. |
| `task.message.received` | Message received from a session task. |
| `context.compacting` | Context compaction started. |
| `context.compacted` | Context compaction installed a summary. |
| `context.compaction.skipped` | A compaction evaluation ran but installed nothing. |
| `context.compaction.failed` | A compaction attempt errored before installing. |
| `dreaming.activity` | Background Memory consolidation status, note count, model, usage, and cost; excludes evidence and generated notes. See [Dreaming](/features/dreaming/). |
| `file.written` | A session file was written. |
| `budget.warning` | Budget crossed its warning threshold. |
| `budget.paused` | Budget paused the session. |
| `budget.exhausted` | Budget has no room left. |
| `budget.resumed` | Budget resumed. |
| `voice.session.started` | Voice session started. |
| `voice.input_transcript.delta` | Streaming chunk of the user's speech transcript. |
| `voice.input_transcript.completed` | User's speech transcript finished. |
| `voice.output_transcript.delta` | Streaming chunk of the assistant's speech transcript. |
| `voice.output_transcript.completed` | Assistant's speech transcript finished. |
| `voice.session.ended` | Voice session ended. |
| `voice.session.failed` | Voice session failed. |
| `voice.output.interrupted` | The caller talked over a spoken answer; carries what was heard and what was dropped. |

## Input Events

### input.message

Emitted when a user message is submitted to the session.

| Field | Type | Description |
|-------|------|-------------|
| `message` | Message | The user message object |

```json
{
  "type": "input.message",
  "data": {
    "message": {
      "id": "message_...",
      "role": "user",
      "content": [{"type": "text", "text": "Hello!"}],
      "created_at": "2024-01-15T10:30:00.000Z"
    }
  }
}
```

## Output Events

### output.message.started

Emitted when the LLM starts generating a response. This marks the start of
generation, not model reasoning: reasoning has its own events (see [Reasoning
Events](#reasoning-events)) and its own channel.

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn ID this output belongs to |
| `model` | string? | Optional model name being used |
| `phase` | string? | Best-effort phase hint: `commentary` or `final_answer`. Absent means unclassified, never "reasoning". |

```json
{
  "type": "output.message.started",
  "data": {
    "turn_id": "turn_...",
    "model": "gpt-6.2-sol"
  }
}
```

### output.message.delta

Incremental text update during LLM generation. Events are batched (~100ms).

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn ID this delta belongs to |
| `delta` | string | New text since last delta |
| `accumulated` | string | Total text so far |

```json
{
  "type": "output.message.delta",
  "data": {
    "turn_id": "turn_...",
    "delta": "Hello",
    "accumulated": "Hello"
  }
}
```

### output.message.completed

Emitted when the agent response is complete.

| Field | Type | Description |
|-------|------|-------------|
| `message` | Message | The complete agent message |
| `metadata` | ModelMetadata? | Model information |
| `usage` | TokenUsage? | Token usage statistics |

`message.phase` is authoritative for whether this message is intermediate
`commentary` or the turn's `final_answer`, and `message.phase_source` says
whether the provider reported that phase (`provider`) or the runtime inferred it
from tool-call presence (`derived`). Reasoning artifacts appear as `reasoning`
content parts inside `message.content`, in the order the provider emitted them.

```json
{
  "type": "output.message.completed",
  "data": {
    "message": {
      "id": "message_...",
      "role": "assistant",
      "content": [{"type": "text", "text": "Hello! How can I help?"}]
    },
    "usage": {
      "input_tokens": 50,
      "output_tokens": 25
    }
  }
}
```

### conversation.message

Emitted when an agent that uses
[explicit communication](/features/explicit-communication/) sends a message
with the `send_message` tool. For these agents this event, not
`output.message.completed`, carries what the agent said: their assistant text
is recorded as `output.message.completed` with `message.phase: "commentary"`
and is working notes, not a reply.

| Field | Type | Description |
|-------|------|-------------|
| `message_id` | string | Identifier of the sent message |
| `text` | string | The message as the agent wrote it, in Markdown |
| `tool_call_id` | string | The `send_message` call that sent it |
| `delivery` | object? | Present only when an external platform accepted the message (for example a Slack thread) |
| `delivery.platform` | string | Destination platform, such as `slack` |
| `delivery.channel` | string | Platform channel or conversation identifier |
| `delivery.message_ref` | string | Platform message identifier |

When the conversation is the session itself (web chat, API, A2A, AG-UI, MCP,
FCP), `delivery` is absent and this event is the delivery.

```json
{
  "type": "conversation.message",
  "data": {
    "message_id": "message_...",
    "text": "The report is ready. Revenue grew 12% quarter over quarter.",
    "tool_call_id": "call_abc123",
    "delivery": {
      "platform": "slack",
      "channel": "C0123456789",
      "message_ref": "1712345678.000200"
    }
  }
}
```

## Turn Lifecycle Events

### turn.started

Emitted when a turn begins execution.

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn identifier |
| `input_message_id` | string | Message that triggered this turn |
| `input_content` | string? | Optional input content preview |

```json
{
  "type": "turn.started",
  "data": {
    "turn_id": "turn_...",
    "input_message_id": "message_...",
    "input_content": "Hello!"
  }
}
```

### turn.completed

Emitted when a turn completes successfully.

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn identifier |
| `iterations` | integer | Number of reason-act iterations |
| `duration_ms` | integer? | Duration in milliseconds |
| `usage` | TokenUsage? | Aggregated token usage |
| `input_content` | string? | Optional input content |
| `final_message_id` | string? | Canonical final assistant message ID |
| `final_answer_preview` | string? | Bounded final answer preview |
| `time_to_first_token_ms` | integer? | First-token latency |
| `tool_call_count` | integer? | Completed tool-call count |
| `llm_call_count` | integer? | LLM generation count |
| `issue_count` | integer? | Failed tool calls the turn recovered from. The turn still succeeded; see [Issues and errors](#issues-and-errors) |
| `status` | string? | Optional completion status |
| `stop_reason` | string? | How the final model call ended (`stop`, `length`, `content_filter`, ...) |

```json
{
  "type": "turn.completed",
  "data": {
    "turn_id": "turn_...",
    "iterations": 3,
    "duration_ms": 1500,
    "usage": {
      "input_tokens": 500,
      "output_tokens": 200
    },
    "final_message_id": "message_...",
    "final_answer_preview": "Done.",
    "time_to_first_token_ms": 120,
    "tool_call_count": 2,
    "llm_call_count": 3,
    "issue_count": 0,
    "status": "completed",
    "stop_reason": "stop"
  }
}
```

### turn.completion_checked

Emitted when a turn that was about to finish is reviewed by the agent's `completion_check` setting. When `action` is `continued`, an `input.message` with metadata `everruns_origin: "turn_continuation"` follows in the same turn, and the turn keeps going.

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn identifier |
| `verdict` | string? | `achieved`, `in_progress` or `blocked`; absent when the review failed |
| `reason` | string | The review's short reason, or the failure |
| `action` | string | `finished`, `continued`, `budget_exhausted` or `review_failed` |
| `continuations_used` | integer | Automatic continuations this turn has used, including this one |
| `max_continuations` | integer | Continuations the turn may use |
| `tokens_used` | integer | Tokens the turn's continuations have used |
| `elapsed_ms` | integer | Time since the first continuation |
| `continuation_message_id` | string? | The continuation input, when `action` is `continued` |

```json
{
  "type": "turn.completion_checked",
  "data": {
    "turn_id": "turn_...",
    "verdict": "in_progress",
    "reason": "The review was announced but never submitted.",
    "action": "continued",
    "continuations_used": 1,
    "max_continuations": 6,
    "tokens_used": 0,
    "elapsed_ms": 0,
    "continuation_message_id": "message_..."
  }
}
```

### wake.checked

Emitted when a message with a [wake check](/features/agent-triggers/#wake-the-agent-only-when-it-matters) was checked. After `skipped` the turn completes without calling the agent's model.

| Field | Type | Description |
|-------|------|-------------|
| `outcome` | string | `skipped`, `woke`, or `failed` when the check broke, which wakes the agent |
| `reason` | string | Why, in one line |
| `question` | string? | The `wake_if` question, when the check got to it |
| `score` | number? | The probability of yes the decision model returned |
| `threshold` | number? | The probability needed to wake the agent |
| `model` | string? | The decision model that answered |
| `output` | string? | What the script printed, only when the message is passed on to a channel conversation |

```json
{
  "type": "wake.checked",
  "data": {
    "outcome": "skipped",
    "reason": "the answer scored 0.12, under 0.50",
    "question": "Does this comment ask the maintainers to do something?",
    "score": 0.12,
    "threshold": 0.5,
    "model": "jev-1.16"
  }
}
```

### turn.credit_shortfall

Emitted when the provider refuses a request because the account cannot pay for it (`provider_quota_exhausted`), once per decision the runtime makes about it. When the balance still covers at least 4,096 output tokens, the same request is retried once with max output tokens lowered to what it covers (`shrunk`). Otherwise the turn fails and a check for credits runs 1, 3, 8, 18, 38 and 78 minutes after the refusal and then hourly for 12 hours, as a scheduled run of the session that reads the provider balance without a model call (`wait_started`, then `still_waiting` per check). When credits are back the work continues (`resumed`); when the hour runs out the turn fails with `provider_quota_exhausted` (`gave_up`).

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn identifier |
| `action` | string | `shrunk`, `wait_started`, `still_waiting`, `resumed` or `gave_up` |
| `requested_max_tokens` | integer? | Max output tokens the refused request asked for, when the provider said |
| `affordable_tokens` | integer? | Output tokens the balance covered, when the provider said |
| `max_tokens` | integer? | Max output tokens of the smaller retry (`shrunk`) |
| `wait_until` | string? | When the wait ends at the latest (RFC 3339) |
| `next_check_at` | string? | When the next check runs, when one was scheduled |
| `balance_checked` | boolean? | `true` when a check read the provider balance (OpenRouter); `false` when the provider has no balance API and the request itself was the check |

```json
{
  "type": "turn.credit_shortfall",
  "data": {
    "turn_id": "turn_...",
    "action": "wait_started",
    "requested_max_tokens": 65536,
    "affordable_tokens": 283,
    "wait_until": "2026-11-03T15:04:05Z",
    "next_check_at": "2026-11-03T14:05:05Z"
  }
}
```

### agent.problem_reported

Emitted when an agent calls `report_problem` (Task Management capability) because something it cannot fix itself is broken: a credential that is missing or refused, a missing resource, a tool that errors or fails silently, a broken environment, or instructions that cannot be followed. The control plane opens a `session.agent_reported_problem` Health issue for the session, on either data plane; it stays open until someone resolves or dismisses it.

| Field | Type | Description |
|-------|------|-------------|
| `kind` | string | `credential`, `missing_resource`, `tool_failure`, `environment`, `instructions` or `other` |
| `summary` | string | The agent's description of what failed and what it needs (at most 400 characters). Written by the agent, so treat it as untrusted text |
| `tool` | string? | The tool the problem concerns, when there is one |

```json
{
  "type": "agent.problem_reported",
  "data": {
    "kind": "credential",
    "summary": "GitHub token returns 401 on every read of acme/api; the connection needs to be re-authorized",
    "tool": "github_get_file"
  }
}
```

### turn.failed

Emitted when a turn fails with an error. A failed turn is always an error: the work stopped.

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn identifier |
| `error` | string | Error message |
| `error_code` | string? | Optional error code |

```json
{
  "type": "turn.failed",
  "data": {
    "turn_id": "turn_...",
    "error": "The model provider is rate limiting requests. Please try again shortly.",
    "error_code": "provider_rate_limited"
  }
}
```

### turn.cancelled

Emitted when a turn is cancelled by the user.

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn identifier |
| `reason` | string? | Cancellation reason |
| `usage` | TokenUsage? | Usage before cancellation |

```json
{
  "type": "turn.cancelled",
  "data": {
    "turn_id": "turn_...",
    "reason": "User requested",
    "usage": {
      "input_tokens": 100,
      "output_tokens": 50
    }
  }
}
```

## Reasoning Events

Model reasoning, as distinct from the `reason.started` / `reason.completed`
lifecycle events further down, which mark an LLM *inference step* in the
reason/act loop and are unrelated to whether the model reasoned.

These events are emitted by models that expose reasoning (Anthropic Claude with
thinking enabled, OpenAI GPT-5.x and o-series with reasoning effort configured,
Gemini with a thinking budget, and Chat Completions models that return
`reasoning_content`). Everything here belongs to the reasoning channel and must
never be rendered as assistant text.

### reason.thinking.started

Emitted when extended thinking begins.

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn ID |
| `model` | string? | Model name |

```json
{
  "type": "reason.thinking.started",
  "data": {
    "turn_id": "turn_...",
    "model": "claude-4-opus"
  }
}
```

### reason.thinking.delta

Streams incremental thinking content.

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn ID |
| `delta` | string | New thinking text |
| `accumulated` | string | Total thinking so far |

```json
{
  "type": "reason.thinking.delta",
  "data": {
    "turn_id": "turn_...",
    "delta": "Let me think about this...",
    "accumulated": "Let me think about this..."
  }
}
```

### reason.thinking.completed

Emitted when extended thinking completes.

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn ID |
| `thinking` | string | Complete thinking content |

```json
{
  "type": "reason.thinking.completed",
  "data": {
    "turn_id": "turn_...",
    "thinking": "I need to consider the user's request carefully..."
  }
}
```

### reason.item

Emitted when one reasoning artifact completes. One event per provider reasoning
block, in emission order.

Carries identity and safe summary text only. The opaque payloads that make the
artifact replayable — provider signatures and encrypted reasoning context — are
deliberately excluded: they are replay state, not content, and never appear in
events or on any API surface.

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn ID this artifact belongs to |
| `provider` | string | Provider that produced it (`anthropic`, `openai`, `google`) |
| `model` | string? | Model reported by the provider |
| `item_id` | string | Provider-assigned identifier, when the provider issues one |
| `summary` | string[] | Provider-curated summary segments. Never raw chain-of-thought. |
| `token_count` | integer? | Reasoning tokens attributed to this artifact |

```json
{
  "type": "reason.item",
  "data": {
    "turn_id": "turn_...",
    "provider": "openai",
    "model": "gpt-6.2-sol",
    "item_id": "rs_68a1f...",
    "summary": ["Checking the build logs before answering."],
    "token_count": 412
  }
}
```

## Atom Lifecycle Events

These events mark steps of the reason/act execution loop. `reason.*` here means
"the LLM inference step", not model reasoning — for that see [Reasoning
Events](#reasoning-events).

### reason.started

Emitted when LLM inference begins.

| Field | Type | Description |
|-------|------|-------------|
| `agent_id` | string | Agent ID |
| `metadata` | ModelMetadata? | Model information |

```json
{
  "type": "reason.started",
  "data": {
    "agent_id": "agent_...",
    "metadata": {
      "model": "gpt-6.2-sol"
    }
  }
}
```

### reason.completed

Emitted when LLM inference completes.

| Field | Type | Description |
|-------|------|-------------|
| `success` | boolean | Whether the call succeeded |
| `text_preview` | string? | First 200 chars of response |
| `has_tool_calls` | boolean | Whether tools were requested |
| `tool_call_count` | integer | Number of tool calls |
| `error` | string? | Error if failed |
| `duration_ms` | integer? | Duration |
| `usage` | TokenUsage? | Token usage |

```json
{
  "type": "reason.completed",
  "data": {
    "success": true,
    "text_preview": "Hello! I can help you with...",
    "has_tool_calls": false,
    "tool_call_count": 0,
    "duration_ms": 1200,
    "usage": {
      "input_tokens": 100,
      "output_tokens": 50
    }
  }
}
```

### act.started

Emitted when tool execution batch begins.

| Field | Type | Description |
|-------|------|-------------|
| `tool_calls` | ToolCallSummary[] | Tools to be executed |

```json
{
  "type": "act.started",
  "data": {
    "tool_calls": [
      {"id": "tc_1", "name": "get_weather"},
      {"id": "tc_2", "name": "search_web"}
    ]
  }
}
```

### act.completed

Emitted when tool execution batch completes.

| Field | Type | Description |
|-------|------|-------------|
| `completed` | boolean | All tools completed |
| `success_count` | integer | Successful tool calls |
| `error_count` | integer | Failed tool calls. Each is an issue the turn carries on from, not a turn error |
| `duration_ms` | integer? | Total duration |

```json
{
  "type": "act.completed",
  "data": {
    "completed": true,
    "success_count": 2,
    "error_count": 0,
    "duration_ms": 500
  }
}
```

### tool.started

Emitted when individual tool execution begins.

| Field | Type | Description |
|-------|------|-------------|
| `tool_call` | ToolCall | Full tool call with arguments |

```json
{
  "type": "tool.started",
  "data": {
    "tool_call": {
      "id": "tc_1",
      "name": "get_weather",
      "arguments": {"city": "London"}
    }
  }
}
```

### tool.completed

Emitted when individual tool execution completes.

| Field | Type | Description |
|-------|------|-------------|
| `tool_call_id` | string | Tool call ID |
| `tool_name` | string | Tool name |
| `success` | boolean | Whether it succeeded |
| `status` | string | "success", "error", "timeout", "cancelled" |
| `result` | ContentPart[]? | Result content |
| `error` | string? | Error message |
| `severity` | string? | `issue` when the call failed; absent on success. See [Issues and errors](#issues-and-errors) |
| `duration_ms` | integer? | Wall-clock duration |
| `worker_thread_cpu_ns` | integer? | Observed worker-thread CPU during executor-future polls; absent means unknown |
| `executed_arguments` | JSON? | Arguments the tool actually ran with. Present only when a `pre_tool_use` hook rewrote the arguments the model sent (those stay on `tool.started`). Values under credential-named keys such as `password`, `access_token`, or `Authorization` read `[REDACTED]`, and credential-looking text inside other values (bearer tokens, common provider API keys, URL user info) is replaced with `[REDACTED]`. Larger than 8 KiB serialized, it is a truncated JSON string. |
| `executed_arguments_truncated` | boolean? | `true` when `executed_arguments` is truncated |

```json
{
  "type": "tool.completed",
  "data": {
    "tool_call_id": "tc_1",
    "tool_name": "get_weather",
    "success": true,
    "status": "success",
    "result": [{"type": "text", "text": "Sunny, 22°C"}],
    "duration_ms": 250
  }
}
```

Native Linux/macOS hosts measure CPU only while polling the invoked tool executor
future, including clock-bracketing overhead. Async waits, hooks, child processes,
separately spawned/blocking work and remote compute are outside this scope.
Unsupported or failed observations are absent, not zero. This is not total tool
CPU, and `duration_ms` remains elapsed wall time.

### Issues and errors

A failure is either an **issue** or an **error**, and the event says which:

- **Issue**: the work recovered. A failed tool call goes back to the model as a result and the turn carries on. Failed `tool.completed` events carry `"severity": "issue"`, and `turn.completed` counts them in `issue_count`. Show issues as warnings.
- **Error**: the work stopped. `turn.failed` and a session task in the `failed` state are errors. Reserve error styling for these.

Do not infer severity from `success: false` alone. Failed `tool.completed` events recorded before `severity` existed omit it; read them as issues.

## LLM Events

### llm.generation

Full visibility into LLM API calls. Emitted after each call.

Background [dreaming](/features/dreaming/) calls emit usage and timing with
`metadata.dreaming_operation_id` on the event envelope. Their messages, tools,
output, and captured request are empty to keep private consolidation content
out of the session log.

| Field | Type | Description |
|-------|------|-------------|
| `request` | LlmRequestRef | The prompt's stored parts: one digest per message (with role and source message id), the tool list, and the provider request body |
| `messages` | Message[] | Messages sent to LLM; empty when `request` is set |
| `tools` | ToolDefinitionSummary[] | Available tools; empty when `request` is set |
| `output` | LlmGenerationOutput | LLM response |
| `metadata` | LlmGenerationMetadata | Call metadata |

The prompt is stored once per part per session, not copied into every event.
Read the whole prompt of one call with
`GET /v1/platform/sessions/{session_id}/trace/generations/{sequence}/request`
(`everruns sessions trace generations request get`). Events written before
prompts were stored apart carry `messages` and `tools` inline.

`metadata.finish_reasons` holds the normalized reason (`stop`, `tool_calls`,
`length`, `content_filter`). When the call was cut off, `metadata` also carries
`provider_finish_reason` (the provider's own value, such as `max_tokens`) and,
when non-zero, `tool_calls_dropped` (tool calls discarded because the response
ended mid-call or their arguments were not valid JSON; they never run) and
`tool_calls_truncated_executed` (complete calls run from a response that was
cut off after them). `truncation_gate` is `retried` or `failed` when the
[output truncation](/capabilities/output-truncation/) policy acted on the
dropped calls.

```json
{
  "type": "llm.generation",
  "data": {
    "messages": [...],
    "tools": [{"name": "get_weather", "description": "..."}],
    "output": {
      "text": "Hello!",
      "tool_calls": []
    },
    "metadata": {
      "model": "gpt-6.2-sol",
      "provider": "openai",
      "usage": {"input_tokens": 100, "output_tokens": 50},
      "duration_ms": 1200,
      "time_to_first_token_ms": 150,
      "success": true,
      "finish_reasons": ["stop"]
    }
  }
}
```

## Session Events

### session.started

Emitted when a session begins.

| Field | Type | Description |
|-------|------|-------------|
| `agent_id` | string | Agent ID |
| `model_id` | string? | Model ID if specified |

```json
{
  "type": "session.started",
  "data": {
    "agent_id": "agent_..."
  }
}
```

### session.activated

Emitted when a session becomes active (turn started).

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Turn that activated session |
| `input_message_id` | string | Triggering message |

```json
{
  "type": "session.activated",
  "data": {
    "turn_id": "turn_...",
    "input_message_id": "message_..."
  }
}
```

### session.idled

Emitted when a session becomes idle (turn completed).

| Field | Type | Description |
|-------|------|-------------|
| `turn_id` | string | Completed turn |
| `iterations` | integer? | Iterations in turn |
| `usage` | TokenUsage? | Cumulative session usage |

```json
{
  "type": "session.idled",
  "data": {
    "turn_id": "turn_...",
    "iterations": 3,
    "usage": {
      "input_tokens": 1500,
      "output_tokens": 800
    }
  }
}
```

## Sandbox Events

Managed Sandboxes keep a durable logical workspace while their physical
compute instance may be replaced. These events make that replacement visible
on the session event stream. Provider process state is not restored.

### sandbox.instance_lost

Emitted after Everruns observes that a managed Sandbox's physical compute
instance is gone and before it creates a replacement.

### sandbox.recovered

Emitted after Everruns creates the replacement instance, restores the durable
workspace, and persists the new generation.

Both events use the same payload:

| Field | Type | Description |
|-------|------|-------------|
| `sandbox_id` | string? | Durable logical Sandbox ID when hosted persistence is available. |
| `provider` | string | Compute provider selected by the Sandbox Template. |
| `previous_instance_id` | string | Physical provider resource that disappeared. |
| `current_instance_id` | string? | Replacement resource; present only for `sandbox.recovered`. |
| `generation` | integer? | Current incarnation fence when hosted persistence is available. |
| `process_state_lost` | boolean | Always `true`; processes and memory do not survive replacement. |

```json
{
  "type": "sandbox.recovered",
  "data": {
    "sandbox_id": "sandbox_...",
    "provider": "daytona",
    "previous_instance_id": "old-provider-instance",
    "current_instance_id": "new-provider-instance",
    "generation": 2,
    "process_state_lost": true
  }
}
```

## Subagent Events (retired)

The `subagent.spawned`, `subagent.completed`, `subagent.failed`, and
`subagent.cancelled` events have been **retired**. The subagent flow is now
modeled as Session Tasks, which emit `task.*` lifecycle events
(`task.created`, `task.updated`, `task.message.sent`, `task.message.received`)
on the parent session instead. New sessions never emit `subagent.*`.

These event types are no longer produced or part of the supported contract.
Historical `subagent.*` events recorded in older session logs remain in storage,
but are filtered out of the events and SSE APIs like any unsupported type, they
are not returned to consumers (aggregate counters such as `error_count` still
include them). Consumers should read `task.*` events going forward.

## Supporting Types

### TokenUsage

Token consumption statistics.

| Field | Type | Description |
|-------|------|-------------|
| `input_tokens` | integer | Input/prompt tokens |
| `output_tokens` | integer | Output/completion tokens |
| `cache_read_tokens` | integer? | Tokens read from cache |
| `cache_creation_tokens` | integer? | Tokens written to cache (Anthropic) |

### ModelMetadata

Information about the model used.

| Field | Type | Description |
|-------|------|-------------|
| `model` | string | Model name (e.g., "gpt-6.2-sol") |
| `model_id` | string? | Internal model ID |
| `provider_id` | string? | Internal provider ID |

### ToolCallSummary

Compact tool call representation.

| Field | Type | Description |
|-------|------|-------------|
| `id` | string | Tool call ID |
| `name` | string | Tool name |

### ToolCall

Full tool call with arguments.

| Field | Type | Description |
|-------|------|-------------|
| `id` | string | Tool call ID |
| `name` | string | Tool name |
| `arguments` | object | Tool arguments (JSON) |
