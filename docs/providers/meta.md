---
title: Meta
description: Run Everruns agents on Muse Wonder, Muse Spark 1.3 and Muse Ember through Meta Model API, including the discounted Contributor tier.
sidebar:
  label: Meta
---

<svg role="img" aria-label="Meta logo" width="56" height="56" viewBox="0 11.34 14.004 9.32" fill="currentColor" xmlns="http://www.w3.org/2000/svg" style="float: right; margin-left: 16px;"><path d="M10.0469 11.3486C8.90014 11.3486 8.00191 12.2136 7.18978 13.3056C6.07237 11.8848 5.13892 11.3486 4.02346 11.3486C1.74559 11.3486 0 14.3134 0 17.4504C0 19.4073 0.949114 20.6519 2.54402 20.6519C3.68882 20.6519 4.51269 20.1118 5.97648 17.5521L7.00779 15.7322C7.15456 15.9709 7.30916 16.2253 7.47158 16.5012L8.15847 17.6558C9.49506 19.8926 10.2406 20.6519 11.5909 20.6519C13.1408 20.6519 14.0038 19.3975 14.0038 17.3916C13.9999 14.1079 12.2152 11.3486 10.0469 11.3486ZM4.85712 16.8594C3.66926 18.7204 3.2583 19.1314 2.59881 19.1314C1.93932 19.1314 1.51467 18.5443 1.51467 17.4699C1.51467 15.1921 2.64969 12.8633 4.00389 12.8633C4.73578 12.8633 5.34831 13.286 6.28764 14.6245C5.39723 16.0003 4.85712 16.8594 4.85712 16.8594ZM9.33654 16.6265L8.51463 15.2566C8.2935 14.8946 8.08019 14.5639 7.87471 14.2586C8.61443 13.1177 9.22499 12.5482 9.95102 12.5482C11.4579 12.5482 12.6653 14.7694 12.6653 17.4954C12.6653 18.5345 12.3248 19.1372 11.6183 19.1372C10.9432 19.1314 10.6203 18.6911 9.33654 16.6265Z"/><path d="M8.51465 15.2566C6.7358 12.3623 5.55185 11.3428 4.02348 11.3428L4.00391 12.8633C5.0039 12.8633 5.78081 13.6461 7.46768 16.4954L7.57141 16.6676L8.51465 15.2566Z"/></svg>

Everruns runs Muse models through [Meta Model API](https://dev.meta.ai/). The
dedicated `meta` driver uses Meta's OpenAI-compatible Responses API at
`https://api.meta.ai/v1`, including streaming, parallel tool calls, reasoning
replay, message phases, hosted tool search, and server-managed response history.

## Configure in Everruns

1. Create an API key in the [Meta Model API dashboard](https://dev.meta.ai/).
2. Go to **Settings** → **Providers** and click **Add provider**.
3. Choose **Meta**, paste the key, and save.
4. Sync models to import the Muse models available to your team.

The hosted endpoint is used by default. An optional base URL can point the
driver at a compatible proxy; model discovery is disabled for non-Meta hosts.

## Muse Wonder

Muse Wonder (`muse-wonder-1.0`, preview) is Meta's most capable Muse model, for
complex software engineering, multi-hour agent runs and sub-agent orchestration.
It has the same 1,048,576-token context window and inputs as Muse Spark 1.3, and
takes the same requests, so switching is a model ID change.

| Model | Data use | Input / cached input / output per million tokens |
|---|---|---|
| `muse-wonder-1.0` | Prompts and completions are not used to train Meta models | $4.00 / $0.20 / $20.00 |

Muse Wonder has no Contributor tier on pay-as-you-go. Muse Wonder Full is only
available inside Meta's Muse Code, not through the API.

## Muse Ember

Muse Ember 1.1 (`muse-ember-1.1`) is Meta's efficient execution model for
high-volume work: sub-agent tasks, tool calls, routing, and processing images,
files, or records. It improves agentic task completion, coding subtasks, and
multimodal understanding over 1.0, and is the Meta driver's recommended small
model. Both versions accept text, images, audio, video, and PDFs, with a
1,048,576-token context window and up to 524,288 output tokens.

| Model | Input tokens in the request | Input / cached input / output per million tokens |
|---|---|---|
| `muse-ember-1.1` | Any length | $0.07 / $0.002 / $0.35 |
| `muse-ember-1.0` | Up to 200K | $0.10 / $0.004 / $0.50 |
| `muse-ember-1.0` | Over 200K | $0.30 / $0.012 / $1.50 |

Ember 1.1 has no long-context premium. Meta offers it free through December 15,
2026; Everruns records the published list prices above for cost estimates.
Existing 1.0 selections keep working, with their original pricing: a request
over 200K input tokens is billed entirely at the higher rates. Both versions
are Standard only: prompts and completions are not used to train Meta models.
They default to Max reasoning; select a lower effort for quick routing.

## Muse Spark 1.3 tiers

Muse Spark 1.3 is built for long-horizon coding and multi-step agentic work,
with native tool calling and MCP support. Both 1.3 model IDs have a
1,048,576-token context window and accept text, images, audio, video, and PDFs
while producing text.

| Model | Data use | Input / cached input / output per million tokens |
|---|---|---|
| `muse-spark-1.3` | Prompts and completions are not used to train Meta models | $1.25 / $0.15 / $4.25 |
| `muse-spark-1.3-contributor` | Prompts and completions are used to train and improve Meta models; rate-limited by tokens | $0.10 / $0.002 / $0.20 |

Choose the Contributor model only when the organization accepts its data-use
terms. The distinction is part of the model ID, so changing tiers is an explicit
model selection rather than a hidden provider setting.

The previous `muse-spark-1.2` and `muse-spark-1.2-contributor` IDs remain
available with the same tiers and pricing, and so does the original
`muse-spark-1.1` (Standard tier only).

## Through OpenRouter and open weights

The same Muse models are also reachable through [OpenRouter](/providers/openrouter/)
as `meta/muse-ember`, `meta/muse-wonder`, `meta/muse-spark-1.3` and so on.
OpenRouter currently lists Ember 1.1 as `meta/muse-ember-1.1:free`; sync models
to import its availability, capabilities, and zero pricing from the provider.
The unversioned `meta/muse-ember` alias still describes 1.0 and its pricing.
Meta's open-weight models, Muse Spark Open (`meta/muse-spark-open`)
and Muse Glimmer 30B (`meta/muse-glimmer-30b`), are not on Meta Model API; reach
them through OpenRouter or any OpenAI-compatible host that serves them.

## Reasoning effort

Every Muse model lets you pick a reasoning effort per agent or per message:
Minimal, Low, Medium, High, Extra High and, on Muse Wonder, Muse Ember and Muse
Spark 1.3 (both tiers), Max. Muse Spark 1.1 and 1.2 stop at Extra High. No Muse model accepts
`none`. Leave effort unset and Meta picks a level for the model.

## Links

- [Muse Wonder model card](https://research.meta.ai/static/muse-wonder-model-card)

- [Meta Model API documentation](https://dev.meta.ai/docs/overview/)
- [Muse Ember 1.1 announcement](https://research.meta.ai/blog/muse-ember-1-1)
- [Muse Ember model page](https://dev.meta.ai/docs/muse-ember)
- [Muse Spark model page](https://developer.meta.com/ai/models/muse-spark/)
- [Migrate between providers](/how-to/migrate-providers/)
