---
title: Prompt Caching
description: Turns on provider prompt caching for Anthropic, OpenAI, Gemini, Bedrock, OpenRouter, and Mistral requests, and records the cache mode on each llm.generation event.
appliesTo: [framework, platform]
---

| | |
|---|---|
| **ID** | `prompt_caching` |
| **Category** | Optimization |
| **Tools** | None |
| **Features** | None |
| **Dependencies** | None |

Prompt caching lets a provider reuse the unchanged start of a request (system
prompt, tool definitions, earlier conversation) instead of processing it again
on every model call. Cached input is usually cheaper and faster. This capability
sets the request options each driver needs. It adds no tools and no prompt
text.

Drivers that support caching translate the setting into their provider's
request fields. A driver or model without support ignores it, and the request
proceeds unchanged.

The [Platform Chat](/built-ins/harnesses/platform-chat/) harness includes it.

## What each provider gets

| Provider | With `strategy: auto` (default) | With `strategy: explicit` |
|---|---|---|
| Anthropic | `cache_control` breakpoints on the system prompt, the last tool definition, and the two most recent stable conversation messages, four in total | Breakpoints on the system prompt and the last tool definition only, so the conversation is never written to cache |
| OpenAI | A `prompt_cache_key` derived from the session (or agent, harness, or organization) and model, so a tool or instructions change keeps the session on the same cache. On models whose profile supports cache options, also `prompt_cache_options` with mode `implicit` and the selected TTL (30 minutes by default at `api.openai.com`) | `prompt_cache_key`, and on supporting models `prompt_cache_options` with mode `explicit`: the instructions move into a developer message marked as the cache breakpoint, so only that prefix is written to cache |
| Gemini | The provider's default behavior, such as implicit caching on supported models | Same as `auto` |
| Bedrock (Claude, Nova) | `cachePoint` blocks after the system prompt, after the tool definitions (Claude only; Nova does not cache tools), and on the two most recent messages | `cachePoint` blocks after the system prompt and tools only |
| OpenRouter, Claude models | A top-level `cache_control`, which turns on Anthropic's automatic caching through OpenRouter. Other OpenRouter models keep their vendor's implicit caching | Nothing extra: automatic caching cannot exclude the conversation |
| Mistral | A `prompt_cache_key` derived from the session (or agent, harness, or organization) and model, so requests sharing a prefix reach the same cache | Same as `auto` |

Requests through the OpenAI Responses protocol (OpenAI, OpenRouter, Meta,
Vercel AI Gateway) carry that `prompt_cache_key` even when an agent does not
use this capability, because those providers cache on their own and the key is
what sends a session's calls to the same cache. Without it, Muse Spark misses
the cache on every prompt above roughly 100k tokens. Setting `enabled: false`
removes the key. On qualified OpenAI Responses models at `api.openai.com`,
Everruns also sends a 30-minute implicit cache lifetime by default, even without
this capability. Add the capability to choose a longer lifetime, explicit
strategy, or disable Everruns-managed controls.

On Gemini, setting `gemini_cached_content` sends that existing cached content
resource in the request's `cachedContent` field.

On GPT-6.3 Astra, GPT-6.2 Astra and GPT-6.2 Sol, `auto` moves reusable instructions into the leading
developer message because top-level instructions are outside the cacheable input.
It uses implicit caching plus explicit boundaries on the last two stable user or
tool-result prefixes, before volatile runtime facts. This caches growing history
even when the instructions alone are shorter than the provider minimum. Parallel
tool results share a boundary after the last result.

On OpenAI with explicit mode, or GPT-6.2 auto mode, the driver replays the full transcript
instead of chaining with `previous_response_id`, so the developer prefix is not
appended again on each continuation.

Use `explicit` when many short, unrelated sessions share long instructions or
tools, such as a support agent: caching every conversation would cost more in
cache writes than it saves in reads.

## Tool changes during a session

Tool definitions sit at the front of the cached prompt, so a tool list that
changes mid-session (a tool revealed by [Tool Search](/capabilities/tool-search/),
for example) used to throw the whole cache away. Sessions now record their tool
list on the first model call and each later change in the conversation. On
Claude Opus 5.6, Opus 5.5, Opus 5, Opus 4.8, Sonnet 5.6, Sonnet 5.5, Haiku 5.5
and Fable 5.1 through the Claude API, and on GPT-6 Astra, Sol, Luna and 6.1 Sol and GPT-5.6 Sol,
Terra and Luna through the OpenAI API, the request keeps the first tool list
and sends each change in the conversation, so the cache survives it. GPT-5.5
and GPT-5.4 keep the cache when tools are added; a revealed tool there still
costs one cache write.
Instructions a capability adds when it is switched on mid-session travel the
same way on those models: the request keeps the first system prompt and sends
the new instructions in the conversation.
Other models and endpoints receive the current tool list. Tools already sent
keep their places and a revealed tool goes at the end, so a change costs a
cache write only from that point on. A tool that goes away there (a capability switched off, for
example) stays in the list while the cache is warm and nothing else changes,
and a call to it is refused; it leaves with the next change, or once the
session has been idle longer than the cache retention.

## Retention

`retention` sets how long the provider keeps a cached prefix after its last
use. Drivers snap down to a supported tier, or up to the shortest tier when none is shorter. Retention is a minimum reuse lifetime, not a deletion deadline.

| Provider | `default` | `5m` | `30m` | `1h` | `12h` |
|---|---|---|---|---|---|
| Anthropic | 5 minutes | 5 minutes | 5 minutes | 1 hour | 1 hour |
| Bedrock, Claude models with 1-hour TTL support | 5 minutes | 5 minutes | 5 minutes | 1 hour | 1 hour |
| OpenRouter, Claude models | 5 minutes | 5 minutes | 5 minutes | 1 hour | 1 hour |
| OpenAI Responses with cache options, at `api.openai.com` | 30 minutes | 30 minutes | 30 minutes | 30 minutes | 12 hours |
| Azure or custom Responses endpoints with cache options | 30 minutes | 30 minutes | 30 minutes | 30 minutes | 30 minutes |
| Others | Provider default | Provider default | Provider default | Provider default | Provider default |

The 30-minute default applies to direct Responses calls on models whose Everruns
profile supports cache options (GPT-5.6 and later). Omitting retention or using
`default` selects thirty minutes, matching OpenAI. Select `12h` explicitly for
reuse across longer pauses. It is not sent to Chat
Completions, older OpenAI models, ChatGPT subscription endpoints, or compatible
gateways. Native batch request encoding does not apply these cache controls.
Bedrock TTL availability is model-specific. Models outside the documented
one-hour allowlist, including unknown models and Nova, use five minutes.

A longer retention costs more per write: Anthropic bills a 1 hour cache write at
2x the input rate instead of 1.25x, and cost estimates include that. Choose `1h`
for agents whose turns are often more than five minutes apart, such as agents
that wait on a person or run on a schedule, where a 5 minute cache would have
expired before the next turn.

OpenAI's 12-hour writes cost 2.5x the uncached input rate, versus 1.25x for
30-minute writes; reads use the same discounted rate. A prefix needs at least
two full reads per 12-hour write to beat uncached input. Upgrading a warm
30-minute prefix to 12 hours can charge a new write. Cost estimates use the
provider-reported 12-hour subset, including mixed lifetimes, and the served
service tier; the requested retention alone is not proof of a write or hit.
See [OpenAI prompt caching](https://developers.openai.com/api/docs/guides/prompt-caching)
for minimum prefix lengths, billing and data retention. OpenAI documents all
prompt caching as Zero Data Retention compatible. It may retain encrypted
key/value tensors as application state for up to 24 hours; the twelve-hour TTL
is a minimum reuse lifetime, not a deletion deadline. It does not change the
Responses `store` setting or the organization's data controls. See
[OpenAI data controls](https://developers.openai.com/api/docs/guides/your-data).

## Configuration

```json
{
  "ref": "prompt_caching",
  "config": { "strategy": "auto", "retention": "1h" }
}
```

| Field | Default | Description |
|---|---|---|
| `enabled` | `true` | `false` disables Everruns-managed controls and routing hints. It cannot disable provider implicit caching or erase existing caches. |
| `strategy` | `auto` | `auto` lets each driver pick its provider behavior. `explicit` caches only the stable prefix (instructions, and tools on Anthropic) on providers that support it. |
| `retention` | `default` | `default`, `5m`, `30m`, `1h`, or `12h`. `default` means thirty minutes for qualified OpenAI Responses calls; other providers keep their existing defaults. Explicit values snap to supported tiers. |
| `gemini_cached_content` | none | An existing Gemini cached content resource name, `cachedContents/{id}` |

To keep the lower 30-minute write rate on OpenAI Responses:

```json
{
  "ref": "prompt_caching",
  "config": { "retention": "30m" }
}
```

To remove Everruns-managed cache options and routing hints:

```json
{ "ref": "prompt_caching", "config": { "enabled": false } }
```

The provider may still cache implicitly. To cache only the stable instructions
prefix, set `strategy: "explicit"`; its OpenAI retention defaults to thirty minutes.

## Observability

Each `llm.generation` event records the request in
`request_options.prompt_cache`: whether caching was enabled, the strategy, and
a `provider_mode` naming what the driver did, and the `retention` it requested
after endpoint translation when a completed call captures its request. Pre-call or failed-call metadata can only describe intent. The modes are `cache_control`
(Anthropic), `implicit`, `explicit`, or `prompt_cache_key` (OpenAI), and
`implicit` or `cached_content` (Gemini). Cache read and write token counts, when
the provider reports them, appear in the event's token usage.

In a session's Trace view, each model call shows its prompt split into cache
read, cache write and uncached tokens. When a call reuses less than half of
what the previous call left cached, the trace marks a cache reset and names the
likely cause: the model, the tool definitions, the system prompt or earlier
messages changed, or the session sat idle longer than the cache retention. A
long prompt sent with caching off is marked as one that caching would help. A
call that changed the tool list lists the tools added, updated or removed.

## See also

- [Platform Chat harness](/built-ins/harnesses/platform-chat/)
- [OpenTelemetry](/observability/opentelemetry/), which exports prompt-cache token counts per call
- [Tool Search](/capabilities/tool-search/), another request-level optimization
