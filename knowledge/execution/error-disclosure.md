---
type: Specification
title: "Error Disclosure"
description: "Semantic driver error kinds and session error-disclosure modes."
tags:
  - everruns
  - execution
---
# Error Disclosure

How much detail about run-blocking errors (provider failures, quota
exhaustion, misconfiguration, …) session viewers see, and how driver errors
are classified semantically so that disclosure decisions act on meaning, not
on string parsing.

## Semantic driver errors

LLM drivers classify provider failures at the provider boundary, where the
HTTP status and response body are still available, into `LlmErrorKind`
(`crates/contracts/src/error.rs`): authentication, quota exhaustion, rate limit,
provider unavailable, invalid request, or other. All drivers (OpenAI chat,
OpenAI Responses, Anthropic, Gemini, Bedrock) attach a kind; `other` falls
back to the legacy string decisions (`classify_runtime_error_message`), so
untyped error paths keep working.

The kind travels as a value from the driver to the final event. Each place that
fails a turn calls `AgentLoopError::user_facing_error`, and a command's side
completion carries the error itself, so no step in between turns an error into
text and guesses its meaning back. Text is read only where text is all there is:
an error of kind `other`, a rejected request whose body names something more
exact, and what a custom loop passes to `fail`. A rejected request and an answer
that broke off have codes of their own (`provider_request_rejected`,
`provider_response_invalid`), as does storage that did not answer
(`storage_unavailable`).

What is left is `processing_error`, a fault. It says whether sending again can
help (`retryable: false` when it cannot) and carries the turn ID as `reference`,
which the server logged with the cause. The reference is added after disclosure
and so shows in every mode, `generic` included: it reveals nothing about the
failure, and a reader who sees no detail needs it most.

Explicit model refusals use the same non-transient classification in Responses
streaming, native JSON, and batch decoding. Streaming buffers a bounded reason
until a complete refusal arrives; terminal snapshots and interrupted fragments
retain the classification. Refusal text stays diagnostic content under the
existing disclosure policy, never ordinary assistant output. Standard disclosure
says the model declined; detailed disclosure can include the bounded provider
reason. A refusal after partial output still fails the turn, and neither text
suggesting a timeout nor partial output authorizes an automatic retry. The reason
phase and generation trace retain the refusal finish reason. See the
[wire regressions](../../crates/contracts/tests/consolidated/model_refusal_wire.rs) and
[runtime regressions](../../crates/test-support/tests/integration/model_refusal_test.rs).

Provider rejections that identify an invalid model-facing tool schema are
classified separately as `invalid_tool_schema`. Standard disclosure gives the
viewer an actionable integration/provider message and bounded schema path,
without copying the provider response body or pattern into the transcript.
Detailed disclosure retains the existing operator opt-in for raw driver text.

Rationale: string decision conflated distinct operator problems. The
motivating case: OpenAI `insufficient_quota` (out of credits, top up the
account) classified as `provider_misconfigured`, the same code shown for a
bad API key. Quota/billing exhaustion now has its own user-facing code,
`provider_quota_exhausted`, and is treated as non-transient (drivers fail
fast instead of retrying it as a 429).

Subscription/plan usage limits (e.g. the ChatGPT/Codex `429`
`usage_limit_reached` body) are a third distinct case with their own code,
`provider_usage_limit_reached`. Unlike an ordinary rate limit they do not
recover within the driver backoff window, they reset hours later, and unlike
quota exhaustion they need no operator action, recovering on their own at the
reported reset time. The string decisions detects the `usage_limit_reached`
wording provider-agnostically (so any driver surfacing it is covered), captures
the absolute `resets_at` unix timestamp as an `error_fields` value for clients
to localize, and `is_transient_error_message` treats it as non-transient so the
human-readable message surfaces immediately instead of after pointless retries.

OpenRouter's daily free-model cap is also a usage limit. Recognize its explicit
`openrouter_free_tier_daily` source and legacy `free-models-per-day` marker;
minute caps and upstream shared-pool throttles stay transient. Its embedded
`X-RateLimit-Reset` header is an absolute timestamp in milliseconds and becomes
the same reset field used by other usage limits. Chat, Responses, and compaction
requests stop short retries when the body reports an exhausted usage limit.

Provider account attestation gates are a fourth case, `provider_attestation_required`
(EVE-952). OpenRouter refuses some models with a `403` until the account completes a
confirmation such as 18+ age verification; by status alone that is indistinguishable
from a bad key, so it was shown as `provider_misconfigured` — "contact support",
addressed to the wrong person, with the page that actually clears it buried inside the
JSON body. Detection is body-driven like quota (a `missing_attestation_types` list, or
the provider's gate sentence), so a provider reporting the same gate under another
status is still recognized. The parsed confirmation URL and gate types travel as
`error_fields`, which is what lets a client render the URL as a link instead of leaving
it inside JSON punctuation. Non-transient: no operator retry clears it.
The user-facing copy reads "You're out of LLM usage limits. Your usage limit
resets at &lt;time&gt;." An `auto_continue` field, set by the emit site only when
an auto-continue capability is active, appends a promise that work resumes
automatically once the limit resets; absent it, the copy stays generic.

## Disclosure modes

The `error_disclosure` capability (`crates/core/src/builtins/error_disclosure.rs`)
selects how the classified error surfaces in the session transcript and
events:

| Mode | Behavior | Intended for |
|---|---|---|
| `generic` | Every blocking error collapses into `processing_error` with no field but the `reference`, one generic, localizable message | Public-facing agents whose viewers must not learn provider/billing state |
| `standard` | Stable `error_code` + structured `error_fields` (platform default, also applies when the capability is not enabled) | Regular operator-facing sessions |
| `detailed` | `standard` plus a `detail` field carrying the underlying driver error text (truncated) | Trusted surfaces such as coding-agent harnesses built on the runtime; enabled on the built-in `generic` harness |

Per-message override: `controls.error_disclosure` on the session input
message may request a mode, but it is clamped to at most the
capability-configured ceiling (capability absent => `standard`). A client can
narrow disclosure, never widen it (TM-LLM-024).

## Tracking and observability

Disclosure filters only the user-facing layer; internal observability is
unchanged (consistent with `knowledge/execution/public-endpoints.md` §4):

- `output.message.completed` and `turn.failed` events carry
  `error_disclosure` (the applied mode) alongside the disclosed
  `error_code`/`error_fields`.
- Error message metadata records `error_disclosure` and `source_error_code`
  (the pre-disclosure decision), so generic-mode failures remain
  attributable in analytics.
- Full diagnostic detail (raw provider error strings) stays available to
  operators via `reason.completed` failure events, logs, and tracing in every
  mode; disclosure filters only the user-facing `error_code`/`error_fields`/
  message text.

## Boundaries

- Public endpoints sanitize independently via `PublicError`
  (`knowledge/execution/public-endpoints.md`); disclosure modes govern the authenticated
  session surface, not the public one. `provider_quota_exhausted` and
  `provider_attestation_required` both map to the public `service_unavailable`,
  so neither the gate types nor the confirmation URL reach an unauthenticated
  caller.
- The durable worker's DLQ path (retry exhaustion) currently emits at
  `standard` disclosure because it classifies from persisted task-error
  strings without capability context.
