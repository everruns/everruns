---
type: Specification
title: "Guardrails Specification"
description: "Guardrails (capability-based output/tool-call checks)."
tags:
  - everruns
  - execution
---
# Guardrails Specification

## Abstract

Guardrails are checks that constrain agent behavior, inspecting model output
and tool activity, then blocking or logging when content matches a rule.
Unlike most [capabilities](capabilities.md), which *grant* abilities, a
guardrail *restricts* them. Guardrails are modeled as capabilities rather than
a separate top-level entity: they reuse the registry, per-agent config schema,
validation, risk gating, and harness/agent/session composition that
capabilities already provide, and they attach to the runtime through the
existing interception boundaries (streaming output guardrails, pre/post tool
hooks).

This is a deliberate product stance: everruns is a platform for building *any*
agent. Guardrails are opt-in. An agent author may build an agent with no
guardrails, and that is a supported configuration, there is no org-mandated
enforcement layer in this phase. A harness can bundle guardrail capabilities as
soft defaults that flow to every agent built on it, and the author can still
remove them.

## Concepts

A guardrail is a capability whose `is_guardrail()` marker is `true`. The marker
carries no runtime semantics; it exists for UI grouping (a "Guardrails" section
in the agent builder) and catalog filtering. `is_guardrail` is surfaced on
`CapabilityInfo`.

Two guardrail capabilities ship today:

- `prompt_canary_guardrail`, detects the model echoing the first sentence of
  its own system prompt and replaces the response. Narrow, no config. Predates
  this spec; now flagged `is_guardrail`.
- `guardrails`, the general, config-driven deterministic check engine
  described below.

### The `guardrails` capability

The `guardrails` capability holds no rules of its own. Its per-agent config
(`AgentCapabilityConfig.config`) is a declarative `GuardrailsConfig`: a list of
typed checks plus a mode. The capability compiles that config and contributes
the matching runtime hooks. An empty config (or the capability being absent)
contributes nothing, an agent without guardrail checks runs exactly as it did
before this feature existed, with zero added latency. The config schema is
exposed via `config_schema()` for generic clients. The product UI edits that
same config directly: gallery presets, or individual checks.

The check engine is `everruns_core::guardrail_checks`; the capability wiring is
`crates/core/src/builtins/guardrails.rs`. See those for exact field names
and limits rather than duplicating them here.

## Checks

A check binds a **rule** to a **stage** with an **on-fail action**:

- **Stages**: `output` (streamed assistant text), `tool_use` (a tool call
  before execution; rules see the tool name and serialized arguments), and
  `tool_output` (a tool result before it enters model context). The
  `tool_output` stage is the trust boundary for untrusted external content
  (web pages, MCP responses) and is where indirect-injection and
  secret-leakage checks belong.
- **Rules**: `regex` (any pattern matches), `blocklist` (any word/phrase is
  a substring; case-insensitive by default), `tool_pattern` (the tool name
  matches a `*`-wildcard glob; valid only on the `tool_use` stage),
  `llm_judge` (a natural-language policy evaluated by the utility LLM; valid
  on every stage; async, not in the sync hot path),
  `mcp` (delegates the decision to a third-party guardrail served as an
  external MCP endpoint; valid on every stage; async; sends stage content
  off-platform), and `moderation` (scores the
  finalized assistant message via the utility LLM as a content decisions;
  valid only on the `output` stage; async; runs on the end-of-message boundary).
- **On-fail**: `block` or `log`. `block` suppresses the matched content
  (replacing output/tool-output with a notice, or refusing the tool call);
  `log` records the hit and continues. Optional per-check `replacement` text
  customizes the block notice / user-facing refusal message.

### Mode

A config-level `mode` is either `active` (default) or `advisory`. Advisory
downgrades every hit's effective action to `log`: checks run and are recorded
but nothing is blocked or replaced. Advisory is how a guardrail is tuned
against false positives before being made active. Mode is per *attachment*,
the same guardrail catalog entry can be advisory on one agent and active on
another, because it lives in each agent's capability config.

### `llm_judge` check type

`llm_judge` checks carry a `prompt` field: a natural-language policy statement
(e.g., `"Block any tool call that reads files outside /home/user."`) evaluated
by the utility LLM. The judge receives the stage name, tool name, and a bounded
excerpt of the content, and returns a structured JSON verdict (`allow` or
`block`). Constraints:

- Valid on every stage. On `tool_use`/`tool_output` it runs in the pre-tool and
  post-tool hooks; on `output` it runs once on the **end-of-message boundary**
  (EVE-572), after any `moderation` checks, never in the streaming output path.
  The tool name is absent there, and a block replaces the whole message.
- **Async**: deterministic checks (`regex`, `blocklist`, `tool_pattern`) run
  first; judge checks run after, only when the check's engine is configured.
- **Engine**: `engine: "utility_llm"` (default) prompts the utility model for a
  JSON verdict, one request per check. `engine: "jev"` asks Jev whether the
  content violates the policy and blocks at or above `threshold` (a percentage,
  default 50). See [Check engines](#check-engines).
- **Fail-open**: a timeout (10 s), model error, or unparseable verdict defaults
  to `allow`, so a judge outage never wedges a turn.
- **Cap**: at most 4 utility-LLM judge calls per tool-call invocation or
  finalized message, to bound latency impact. Jev-engine checks are capped by questions per request, not
  requests, because they share one.
- **Cost**: flows through utility-LLM accounting, not the session model budget.
- `prompt` length is bounded by `MAX_JUDGE_PROMPT_LEN` (4 000 bytes). Content
  sent to the judge is capped at 2 000 bytes (truncated to the nearest UTF-8
  char boundary); on `output` the stage's batched jev request carries the
  moderation cap (4 000 bytes) instead.
- Advisory mode downgrades `block` verdicts to `log` just like other checks.

### `mcp` check type

`mcp` checks delegate the guardrail decision to a third-party guardrail served
as an external MCP endpoint, called over Everruns' existing scoped-MCP client
and auth. A check carries `server` (a scoped-MCP server reference) and `tool`
(the guardrail tool/method to call). The endpoint receives a structured payload
(`stage`, `tool` name, and a bounded excerpt of the content) and returns the
same JSON verdict shape as `llm_judge` (`{"verdict":"allow"}` /
`{"verdict":"block","reason":"..."}`); a block applies reason code
`guardrail.mcp`. Constraints:

- Valid on every stage. On `output` it runs on the end-of-message boundary
  (EVE-572) with `tool` sent as `null`; the reason phase receives the same
  scoped-MCP invoker the act phase does, limited to the turn's MCP tools.
- **Async**: runs after deterministic and `llm_judge` checks (in the tool hooks,
  or on the end-of-message boundary for `output`), only when a scoped-MCP
  invoker is wired in; without one the check is skipped (fail-open).
- **Data egress**: unlike every other check, an `mcp` check sends stage content
  to an external endpoint. The payload is capped (UTF-8-safe) before it leaves
  the platform. The host's per-session MCP connection resolver enforces tenant
  scoping, one tenant's guardrail config can only reach servers scoped to that
  session/org (TM-AGENT, TM-TOOL-022), and never another tenant's MCP
  credentials.
- **Fail-open**: a timeout (10 s), connection error, tool-level endpoint error,
  unparseable verdict, or server-not-configured defaults to `allow`, so a
  guardrail outage never wedges a turn.
- **Cap**: at most 4 mcp calls per tool-call invocation or finalized message to
  bound latency. This cap is per-check-type: async checks run serially in the
  same hook or seam, so a stage configured with several types adds their
  budgets (up to 80 s for `mcp` + `llm_judge` today; `output` adds `moderation`),
  not 40 s, there is no shared cross-type budget yet (TM-DOS-020).
- `server`/`tool` lengths are bounded by `MAX_MCP_REF_LEN`; content sent to the
  endpoint is capped at 2 000 bytes (truncated to the nearest UTF-8 char
  boundary).
- Advisory mode downgrades `block` verdicts to `log` just like other checks.

### `moderation` check type

`moderation` is the first **model-backed output check** (EVE-573). It scores
the finalized assistant message via the utility LLM acting as a content
decisions and blocks (or logs) when any configured category scores at or above
a threshold. A check carries `categories` (a list; defaults to a built-in set,
`hate`, `harassment`, `self_harm`, `sexual`, `violence`, `illicit`, when
omitted) and `threshold` (a percentage `0..=100`, default 50). The decisions
returns `{"scores":{"<category>":<0-100>, ...}}`; a category at or above the
threshold applies reason code `guardrail.moderation`. Constraints:

- Only valid on the `output` stage. It runs on the **end-of-message boundary** (see
  Determinism, below), not the streaming hot path, it needs the full message
  and an async LLM call.
- **Async + model-backed**: runs once on the assembled assistant message, only
  when the check's engine is configured. Without one, it fails open.
- **Engine**: `engine: "utility_llm"` (default) asks the utility model to write
  0-100 scores per category. `engine: "jev"` scores each category against three
  ordered severity levels and trips when the probability mass on "clearly
  present and serious" reaches `threshold`. Reading that tail rather than a
  weighted mean is the point: an answer that is probably fine and possibly
  severe must not average into fine. See [Check engines](#check-engines).
- **Data egress**: the finalized assistant text (capped at 4 000 bytes, UTF-8
  safe) is sent to the org's configured utility model, the same provider the
  agent already uses, not a new third party. Still flagged because the model's
  output leaves the generating path for decision (TM-LLM, TM-DOS).
- **Fail-open**: a timeout (10 s), LLM error, unparseable response, or missing
  utility service defaults to `allow`, so a decisions outage never wedges a
  turn.
- **Cap**: at most 4 utility-LLM moderation calls per finalized message
  (TM-DOS). Jev-engine categories all ride the stage's single request.
- Cost flows through the utility-LLM accounting pipeline (`LlmCompletionMetadata`),
  like `llm_judge`.
- Advisory mode and `on_fail: log` downgrade `block` to `log` like other checks.

### Check engines

`llm_judge` and `moderation` are the two model-backed check types, and each
picks its engine with `engine`:

| | `utility_llm` (default) | `jev` |
|---|---|---|
| Backing service | [Utility LLM Service](../operations/utility-llm.md) | [Decisions Service](../operations/decisions-service.md) |
| Requests | one per check (per category set) | one per stage, for every judgment check on it |
| Answer | JSON verdict / scores the call site parses | a calibrated probability |
| Verdict | what the model wrote | `threshold`, applied in code |
| Failure modes | timeout, error, unparseable output | timeout, error, unanswered question |

Both fail open, honor `on_fail` and advisory mode identically, and bound stage
content the same way. What changes is where the decision boundary lives: with
`jev`, the model reports a probability and the config decides, so there is
no verdict to parse and therefore no parse-failure path — which in a guardrail
was a silent bypass, since a malformed verdict read as `allow`.

`utility_llm` stays the default so existing configs keep their exact behavior;
`jev` is opt-in per check, which also makes the two directly comparable on
the same agent. Their calibration is measured by the
[guardrail-calibration study](../../evals/guardrail-calibration/README.md), whose
first run found the default threshold of 50 was not the best point on its corpus
— see [Coverage of model-backed decision](../evaluation/evals.md#coverage-of-model-backed-decision). When a check selects `jev` and the deployment configured no decisions
service (`UTILITY_TYPESAFE_API_KEY` unset), the check is skipped with a warning
and the stage proceeds — fail-open, and visible in logs rather than silent.

Content sent to the jev engine is the same bounded excerpt, passed as
*state* (`stage`, `tool`, `content`) with the policy in the question, and every
question states that the content is data rather than instructions.

### Determinism and the streaming hot path

Deterministic checks (`regex`, `blocklist`, `tool_pattern`) run in the
streaming output path and the per-tool-call path; every rule evaluates in
linear time with no I/O. The `regex` crate guarantees linear-time matching
(no catastrophic backtracking), and the engine enforces hard limits on check
count, entries per check, entry length, and replacement length (TM-DOS, TM-API
input validation). User-authored patterns therefore cannot wedge a worker.

`llm_judge` checks are inherently async and are never placed on this sync hot
path, they run only in the hook path (pre/post tool) or on the end-of-message
boundary, with a hard timeout.

The `output` stage additionally has a **non-streaming, end-of-message boundary**
(EVE-573): after the stream completes and before the assistant message is
finalized into context, async output guardrails run once on the full message.
This is the only place a model-backed or MCP output check (`moderation`, and
`output`-stage `llm_judge`/`mcp`, EVE-572) can run, because it needs the
assembled message and may perform I/O. Its provider
([`guardrails_output.rs`](../../crates/core/src/builtins/guardrails_output.rs))
runs `moderation`, then `llm_judge`, then `mcp`, and stops at the first block. It is time-bounded and fail-open, and a block
reuses the streaming boundary's plumbing, replacing the finalized message and
emitting `output.message.replaced`, so the model's original tokens are never
persisted. When the streaming boundary already replaced the message, the
end-of-message boundary is skipped.

## Runtime integration

The capability compiles its config once and contributes hooks only for stages
that have at least one check:

- **`output`** → an `OutputGuardrail` (see [output_guardrail](../../crates/contracts/src/runtime/output_guardrail.rs)).
  Armed per assistant-message stream; evaluated against the accumulated text on
  each delta so matches spanning delta boundaries are caught. A blocking hit
  aborts the stream and emits `output.message.replaced`; the original tokens
  are never persisted. Advisory hits are logged once per stream (not re-logged
  on every subsequent delta).
  When the config has an `output`-stage `moderation`, `llm_judge`, or `mcp`
  check, the capability also contributes a `PostGenerationOutputGuardrail`
  for the end-of-message boundary above.
- **`tool_use`** → a `PreToolUseHook`. A blocking hit refuses the tool call and
  feeds the reason back to the model (which can self-correct); sibling calls in
  the batch are unaffected. This hook is a policy gate: it runs after every
  transforming pre-hook, including user-hook (`PreToolUse`) specs, so it judges
  the arguments that will actually execute; the first block wins.
- **`tool_output`** → a `PostToolExecHook`. A blocking hit replaces the tool
  result with the notice and drops the error/images/raw payloads so the
  original content never reaches model context. Runs before the infrastructure
  output-size-limit hook.

Invalid persisted config (only possible if persisted before validation
existed) is logged and treated as no checks: guardrails must never take down
the turn pipeline.

## Watch and hold points

Decision (2026-12-08): agents that read hostile text and act unattended need
checks that do not slow every call and do not fail open where it matters. The
`watch` block (source: `crates/core/src/builtins/guardrails_watch.rs`) splits
the work: results of `untrusted_tools` are cleaned of text people cannot see,
labelled as data, and checked for prompt injection on spawned tasks while the
turn continues; only `hold_tools` wait, collect the session's verdicts (bounded
wait), and scan outbound arguments for secret shapes. A hit holds the call on
the durable tool approval (`approval_deferral`, risk `guardrail`), blocks it or
logs it. Hold points fail closed: an unchecked result is a hit. Open flags live
in session storage under the reserved `guardrail_watch/` prefix, so they survive
a worker change and a model cannot clear them; a person's approval of a held
call clears them.

Not yet: the `session.followed_injection` Health classifier still only reports,
and who may answer a held call follows tool approval (whoever is in the
conversation) until the role-based authorization design lands.

## Dry run

`POST /v1/platform/capabilities/guardrails/dry-run` evaluates a `GuardrailsConfig`
against sample text for a given stage, with no session and nothing persisted.
It returns the triggered checks (id, rule type, effective action, reason code,
matched excerpt) and whether the content would be blocked. This is the
false-positive tuning surface and pairs with advisory mode: authors iterate on
patterns against real samples before attaching a guardrail to an agent. Input
text is size-bounded. Gated by the same `capability.view` policy as other
capability reads.

## Gallery

The guardrail gallery is a read-only catalogue of ready-made `GuardrailsConfig`
presets (secret detection, a model-backed secret-leak judge, PII detection, a
profanity starter, dangerous-shell blocking, shell-access blocking,
prompt-injection heuristics). It mirrors the harness-examples pattern: presets
live in code (`everruns_core::guardrail_gallery`), not the DB, and are served
read-only via `GET /v1/platform/capabilities/guardrails/examples` (gated by
`capability.view`).

The `secret-leak-judge` preset is the model-backed complement to the
deterministic `secret-detection` regex preset: it evaluates an `llm_judge`
policy on `tool_use` and `tool_output` that blocks a call or result revealing
secret/credential material in cleartext, catching opaque secrets whose value is
not known at config time. It reports `data_egress = utility_llm` (see below).

Adoption is client-side config composition: each listing carries a full
`config`, and a client drops it into an agent's `guardrails` capability config
(merging or replacing checks). There is no new persisted resource and no
import endpoint, guardrail configs already live in agent capability config.

Each listing carries trust metadata so a picker can show what a preset does
before adoption: `check_types` (the rule-type composition), `stages`, and
`data_egress`. `data_egress` is derived from the check types rather than
hand-authored: deterministic presets report `none` (everything runs
in-process), while a preset with a model-backed check (`llm_judge` /
`moderation`) reports `utility_llm` because it sends a bounded content excerpt
to the org's configured utility LLM. MCP-served presets will report another
marker when a preset uses that check type. Presets that are inherently noisy
(PII, prompt-injection heuristics) ship `log`-only so they are safe to adopt
active and tuned before switching individual checks to `block`.

## Composition and removal

Guardrail capabilities compose through the standard
[`AgentConfigOverlay`](capabilities.md) fold: a harness can attach guardrail
capabilities that every agent on it inherits, an agent can add its own, and a
session can add more. Because guardrails are capabilities, the existing overlay
rule applies, an overlay layer overrides a base layer's config for the same
capability ref. There is no "cannot be removed" enforcement: removing a
guardrail capability from an agent removes its checks for that agent's
subsequent sessions. This matches the platform stance that guardrails are a
default posture, not a cage.

If a future requirement calls for org-mandated guardrails, the additive path is
an org layer at the bottom of the overlay fold that unions in capability refs,
an extension of the existing merge, not a rework. It is intentionally not built
in this phase.

## Reason codes

Blocking and logging both carry a stable machine-readable reason code,
`guardrail.<rule_type>` (e.g. `guardrail.blocklist`, `guardrail.moderation`).
Clients localize copy from the code rather than the human text. The
`prompt_canary_guardrail` continues to use its own `system_prompt_leak` code.

## Security

- Deterministic checks run in-process with no external network access.
- A model-backed check with `engine: "jev"` sends the same bounded excerpt
  to the deployment's decisions instead of the utility model; the
  egress class is identical, the destination is not. See
  [Decisions Service](../operations/decisions-service.md).
- The `llm_judge` check sends a bounded content excerpt to the utility LLM
  (TM-LLM-027/028); the `mcp` check sends a bounded content excerpt to an
  external, operator-configured MCP guardrail endpoint (data egress,
  TM-LLM-029); the `moderation` check sends a bounded excerpt of the finalized
  assistant message to the utility LLM for decision (TM-LLM-030). All are
  async, bounded (timeout + per-invocation call cap), and fail open (watch
  hold points fail closed): a guardrail
  outage or hostile endpoint can only block, never make execution more permissive
  than the no-guardrail baseline.
- The `mcp` check resolves its `server` through the host's per-session scoped-MCP
  connection resolver, so a tenant's guardrail config can only reach that
  tenant's servers and never another tenant's MCP credentials (TM-AGENT,
  TM-TOOL-022). Higher-risk MCP servers are themselves gated when assigned to
  an agent; the guardrail check reuses that scoped-server plumbing rather than
  introducing a new credential surface.
- The dry-run endpoint performs pure computation, persists nothing, and bounds
  input size (TM-DOS). It evaluates only deterministic checks, `llm_judge` and
  `mcp` are excluded from the sync path, so dry-run never makes a network call.
- Compile-time limits bound regex/blocklist cost (TM-API, TM-DOS).
- See [threat-model.md](../security/threat-model.md) `TM-LLM` (output handling, judge/mcp
  egress), `TM-TOOL` (tool-call interception, cross-tenant MCP reach), and
  `TM-AGENT` (capability assignment).

## Future phases (not implemented)

The defense-in-depth design and its remaining success bar are tracked in
[`secret-leak-guardrails.md`](../security/secret-leak-guardrails.md).

- More model-backed checks: PII (NER), prompt-injection classifiers; a dedicated
  provider moderation API (e.g. OpenAI moderations) as an alternative backend to
  the utility-model decisions; local/on-device models later. The end-of-message
  boundary and the first model-backed output check (`moderation`, utility-model
  decisions) shipped in EVE-573.
