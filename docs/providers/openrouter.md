---
title: OpenRouter
description: Run Everruns agents across OpenRouter's multi-vendor model catalog with one key, plus provider routing, fallbacks, and capacity controls.
sidebar:
  label: OpenRouter
---

<svg role="img" aria-label="OpenRouter logo" width="56" height="56" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg" style="float: right; margin-left: 16px;"><path fill-rule="evenodd" d="M16.804 1.957l7.22 4.105v.087L16.73 10.21l.017-2.117-.821-.03c-1.059-.028-1.611.002-2.268.11-1.064.175-2.038.577-3.147 1.352L8.345 11.03c-.284.195-.495.336-.68.455l-.515.322-.397.234.385.23.53.338c.476.314 1.17.796 2.701 1.866 1.11.775 2.083 1.177 3.147 1.352l.3.045c.694.091 1.375.094 2.825.033l.022-2.159 7.22 4.105v.087L16.589 22l.014-1.862-.635.022c-1.386.042-2.137.002-3.138-.162-1.694-.28-3.26-.926-4.881-2.059l-2.158-1.5a21.997 21.997 0 00-.755-.498l-.467-.28a55.927 55.927 0 00-.76-.43C2.908 14.73.563 14.116 0 14.116V9.888l.14.004c.564-.007 2.91-.622 3.809-1.124l1.016-.58.438-.274c.428-.28 1.072-.726 2.686-1.853 1.621-1.133 3.186-1.78 4.881-2.059 1.152-.19 1.974-.213 3.814-.138l.02-1.907z"/></svg>

Everruns runs agents on [OpenRouter](https://openrouter.ai/)'s model catalog
through its OpenAI-compatible Responses API. One OpenRouter key gives you access
to a large multi-vendor catalog, plus routing controls that decide which upstream
provider actually serves each request.

## What you get

- **One key, many models**: a single provider exposing OpenRouter's full catalog.
- **OAuth one-click connect**: authorize in the browser instead of copy-pasting
  an API key. See [Connecting](#connecting) below.
- **Actual-cost reporting**: OpenRouter returns the real money spent per
  generation, which Everruns records as authoritative cost. See
  [Actual cost](#actual-cost) below.
- **Built-in server tools**: let the model use OpenRouter-executed tools such as
  `web_search` and `web_fetch` without wiring up a separate integration. See
  [Server tools](#server-tools) below.
- **Provider routing**: order, allow/deny lists, data-retention and
  zero-data-retention policies, and price/throughput sorting.
- **Capacity strategy**: use OpenRouter's shared capacity, prefer your own
  bring-your-own-key (BYOK) providers first, or require BYOK-only routing.
- **Routing presets**: high-level intents such as cheapest-with-tools,
  lowest-latency, or reasoning-required that compile into the underlying routing
  flags.
- **Capability profiling**: OpenRouter's richer `/models` metadata is parsed into
  capability profiles, so reasoning support surfaces correctly even for models
  without a built-in profile.
- **Logs**: OpenRouter's dashboard shows each generation's trace, and can
  forward generations to observability tools. See
  [Logs, traces, and observability](#logs-traces-and-observability) below.

## Connecting

Providers are configured by organization admins under **Models** →
**Providers** → **Connect provider** → **OpenRouter**. Under **How to connect**,
pick one of two ways:

The same options are available during organization setup. Browser sign-in returns
to the same organization's **Configure** step and opens model review. Other
connected providers and the saved default remain available.

### OAuth (recommended)

Choose **Sign in with OpenRouter**, click **Continue to OpenRouter** and
authorize in the browser. OpenRouter's
one-click [PKCE](https://openrouter.ai/docs/use-cases/oauth-pkce) flow returns a
user-controlled API key that Everruns stores org-wide, no key copy-pasting, and
no app registration. The consent screen's key label is preset to
`Everruns <organization name>`, which is also the name of the key OpenRouter
creates. An admin authorizes once; everyone in the org then uses the
models the provider serves against the single stored credential. The key is
encrypted at rest and never returned by the API.

> OpenRouter's callback URL must be HTTPS on port 443 or 3000 for non-localhost
> deployments.

### API key

Choose **Paste an API key** and paste a key from the
[OpenRouter keys page](https://openrouter.ai/keys).

To rotate the credential later, click the key button on the provider's card. The
same drawer shows the current credential and offers **Sign in again with
OpenRouter** or **Paste a different API key**.

Everruns syncs the catalog after browser sign-in or saving an API key. On a new
provider, calibrated decision models are available in **Models → Defaults →
Decisions**. Review the provider's card to choose additional models.

## Routing controls

OpenRouter-specific routing (model fallbacks, provider ordering, capacity
strategy, and presets) is configured per agent and applied only to OpenRouter
requests, direct OpenAI or other providers ignore these extensions. BYOK-only
routing requires you to list at least one upstream provider, and fails closed if
none is configured.

## Server tools

OpenRouter can run **provider-executed server tools**: `web_search`,
`web_fetch`, `datetime`, `image_generation`, and more, during a generation.
OpenRouter executes them server-side and folds the results into the same answer,
so your agent gets built-in web reach without a separate search
[integration](/integrations/) or an extra round-trip through Everruns.

Enable them per agent with the
[OpenRouter Server Tools capability](/capabilities/openrouter-server-tools/).
The capability is a harmless no-op on non-OpenRouter providers, so it is safe to
leave on for agents that may switch providers. Because the model gains
provider-executed web access, the capability is rated High risk, grant it only
to agents you trust with outbound web access.

## Actual cost

OpenRouter's API reports the **real money spent** per generation, not just an
estimate. Everruns records this as the generation's authoritative
`actual_cost_usd` (sourced from OpenRouter's `usage.cost`, reconciled against the
[generation endpoint](https://openrouter.ai/docs/api-reference/get-a-generation)
when needed) alongside its own estimated cost. Budgets debit the actual cost when
present and fall back to the estimate otherwise, so spend tracking and
[budgeting](/capabilities/budgeting/) reflect what OpenRouter actually charged.

## Low balance

When a request does not set a token limit, OpenRouter reserves the model's full
output limit against your credits and rejects the call with HTTP 402 ("can only
afford N tokens") if the balance cannot cover it. Set **Max output tokens** under
**More** on the agent (`max_output_tokens` in the API, `--max-output-tokens` in the CLI) to
a value below that number so each call fits. Everruns sends it as `max_tokens`
and never asks for more than the model's own output limit.

## Logs, traces, and observability

OpenRouter's own activity logs show each request's trace, often enough to
debug a run without leaving OpenRouter. Everruns does not send OpenRouter's
`session_id`: a request that carries one is served through OpenRouter's
router-side tool search, which returns one tool call per step and often drops
its arguments. Generations are therefore not grouped by Everruns session in the
dashboard; the session id stays in the request metadata. When you need richer tracing, OpenRouter can forward your
generations to external observability tools such as Braintrust or LangSmith;
configure that on the OpenRouter side. This complements Everruns' own
[Framework context inspection](/framework/agents/#inspect-effective-context) rather than replacing it.

## Links

- [OpenRouter](https://openrouter.ai/)
- [OpenRouter docs](https://openrouter.ai/docs)
- [OpenRouter Server Tools capability](/capabilities/openrouter-server-tools/)
- [`everruns-drivers` on crates.io](https://crates.io/crates/everruns-drivers), feature `openrouter`
- [Integrations overview](/integrations/)
- [Migrate between providers](/how-to/migrate-providers/)
