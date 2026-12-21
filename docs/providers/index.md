---
title: Model Providers
description: Connect Everruns to OpenAI, Anthropic, Google Gemini, Meta, Mistral AI, AWS Bedrock, OpenRouter, Fireworks AI, Cloudflare and Vercel AI Gateway, and more.
sidebar:
  label: Overview
  order: 0
---

A **provider** is an organization-scoped account on an AI model vendor, OpenAI,
Anthropic, AWS Bedrock, OpenRouter, and others. You configure a provider once
with credentials and connection settings, and it powers the models your agents
run on. Everruns abstracts every vendor behind one uniform driver interface, so
the same agent, prompt, and capabilities run unchanged whether the model is
served by OpenAI, Claude, Gemini, or any OpenAI-compatible endpoint.

## Supported providers

| Provider | Driver | Notes |
|---|---|---|
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M22.2819 9.8211a5.9847 5.9847 0 0 0-.5157-4.9108 6.0462 6.0462 0 0 0-6.5098-2.9A6.0651 6.0651 0 0 0 4.9807 4.1818a5.9847 5.9847 0 0 0-3.9977 2.9 6.0462 6.0462 0 0 0 .7427 7.0966 5.98 5.98 0 0 0 .511 4.9107 6.051 6.051 0 0 0 6.5146 2.9001A5.9847 5.9847 0 0 0 13.2599 24a6.0557 6.0557 0 0 0 5.7718-4.2058 5.9894 5.9894 0 0 0 3.9977-2.9001 6.0557 6.0557 0 0 0-.7475-7.0729zm-9.022 12.6081a4.4755 4.4755 0 0 1-2.8764-1.0408l.1419-.0804 4.7783-2.7582a.7948.7948 0 0 0 .3927-.6813v-6.7369l2.02 1.1686a.071.071 0 0 1 .038.052v5.5826a4.504 4.504 0 0 1-4.4945 4.4944zm-9.6607-4.1254a4.4708 4.4708 0 0 1-.5346-3.0137l.142.0852 4.783 2.7582a.7712.7712 0 0 0 .7806 0l5.8428-3.3685v2.3324a.0804.0804 0 0 1-.0332.0615L9.74 19.9502a4.4992 4.4992 0 0 1-6.1408-1.6464zM2.3408 7.8956a4.485 4.485 0 0 1 2.3655-1.9728V11.6a.7664.7664 0 0 0 .3879.6765l5.8144 3.3543-2.0201 1.1685a.0757.0757 0 0 1-.071 0l-4.8303-2.7865A4.504 4.504 0 0 1 2.3408 7.872zm16.5963 3.8558L13.1038 8.364l2.0201-1.1638a.0757.0757 0 0 1 .071 0l4.8303 2.7913a4.4944 4.4944 0 0 1-.6765 8.1042v-5.6772a.79.79 0 0 0-.4043-.6813zm2.0107-3.0231l-.142-.0852-4.7735-2.7818a.7759.7759 0 0 0-.7854 0L9.409 9.2297V6.8974a.0662.0662 0 0 1 .0284-.0615l4.8303-2.7866a4.4992 4.4992 0 0 1 6.6802 4.66zM8.3065 12.863l-2.02-1.1638a.0804.0804 0 0 1-.038-.0567V6.0742a4.4992 4.4992 0 0 1 7.3757-3.4537l-.142.0805L8.704 5.459a.7948.7948 0 0 0-.3927.6813zm1.0976-2.3654l2.602-1.4998 2.6069 1.4998v2.9994l-2.5974 1.4997-2.6067-1.4997Z"/></svg>[OpenAI](/providers/openai/) | `openai`, `openai_completions` | Responses API (recommended) and Chat Completions. Also drives OpenAI-compatible endpoints via a base URL. |
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M13.05 4.24L6.56 18.05L2 18.22L7.68 7.32L13.05 4.24ZM14.15 5.56L16.65 10.25L12.38 18.04L22 18.25L14.15 5.56Z"/></svg>[Azure OpenAI](/providers/azure-openai/) | `azure_openai` | OpenAI models deployed in your Azure OpenAI resource. A dedicated provider type. |
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M17.304 3h-3.437l5.73 18h3.437L17.304 3zM6.696 3l-5.73 18H4.43l1.307-4.26h5.905L12.95 21h3.466L10.696 3H6.696zm.64 10.74L9.2 7.895l1.864 5.845H7.336z"/></svg>[Anthropic](/providers/anthropic/) | `anthropic` | Claude models via the Messages API, with extended thinking. |
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M11.04 19.32Q12 21.51 12 24q0-2.49.93-4.68.96-2.19 2.58-3.81t3.81-2.55Q21.51 12 24 12q-2.49 0-4.68-.93a12.3 12.3 0 0 1-3.81-2.58 12.3 12.3 0 0 1-2.58-3.81Q12 2.49 12 0q0 2.49-.96 4.68-.93 2.19-2.55 3.81a12.3 12.3 0 0 1-3.81 2.58Q2.49 12 0 12q2.49 0 4.68.96 2.19.93 3.81 2.55t2.55 3.81"/></svg>[Google Gemini](/providers/gemini/) | `gemini` | Gemini 4 Hydrogen, Neon, Carbon, and Argon with long decode, reasoning, and implicit caching; explicit caching on supported Gemini models. |
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 0 24 24" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M12 2L2 7l10 5 10-5-10-5zM2 17l10 5 10-5M2 12l10 5 10-5" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>[AWS Bedrock](/providers/bedrock/) | `bedrock` | Models hosted on Amazon Bedrock via the `ConverseStream` API. |
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" xmlns="http://www.w3.org/2000/svg"><path d="M11 6l-6 6 6 6"/><path d="M19 6l-6 6 6 6"/></svg>[OpenRouter](/providers/openrouter/) | `openrouter` | One key for a large multi-vendor catalog, with provider routing controls. |
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M2 2h9.2v9.2H2zM12.8 2H22v9.2h-9.2zM2 12.8h9.2V22H2zM12.8 12.8H22V22h-9.2z"/></svg>[Microsoft MAI](/providers/mai/) | `mai` | Microsoft MAI models via Azure AI Foundry, with API-key or Entra ID (OAuth) auth. |
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" xmlns="http://www.w3.org/2000/svg"><circle cx="12" cy="12" r="1.6" fill="currentColor" stroke="none"/><path d="M12 2.5V6M12 18v3.5M2.5 12H6M18 12h3.5M5.2 5.2l2.5 2.5M16.3 16.3l2.5 2.5M18.8 5.2l-2.5 2.5M7.7 16.3l-2.5 2.5"/></svg>[Fireworks AI](/providers/fireworks/) | `fireworks` | Fast, low-cost inference for open models (Llama, Qwen, DeepSeek, Kimi, GLM, gpt-oss, ...), with automatic model discovery. |
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M17.143 3.429v3.428h-3.429v3.429h-3.428V6.857H6.857V3.43H3.43v13.714H0v3.428h10.286v-3.428H6.857v-3.429h3.429v3.429h3.429v-3.429h3.428v3.429h-3.428v3.428H24v-3.428h-3.43V3.429z"/></svg>[Mistral AI](/providers/mistral/) | `mistral` | Mistral Large, Medium, Small and Codestral from La Plateforme, with reasoning and automatic model discovery. |
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 11.34 14.004 9.32" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M10.0469 11.3486C8.90014 11.3486 8.00191 12.2136 7.18978 13.3056C6.07237 11.8848 5.13892 11.3486 4.02346 11.3486C1.74559 11.3486 0 14.3134 0 17.4504C0 19.4073 0.949114 20.6519 2.54402 20.6519C3.68882 20.6519 4.51269 20.1118 5.97648 17.5521L7.00779 15.7322C7.15456 15.9709 7.30916 16.2253 7.47158 16.5012L8.15847 17.6558C9.49506 19.8926 10.2406 20.6519 11.5909 20.6519C13.1408 20.6519 14.0038 19.3975 14.0038 17.3916C13.9999 14.1079 12.2152 11.3486 10.0469 11.3486ZM4.85712 16.8594C3.66926 18.7204 3.2583 19.1314 2.59881 19.1314C1.93932 19.1314 1.51467 18.5443 1.51467 17.4699C1.51467 15.1921 2.64969 12.8633 4.00389 12.8633C4.73578 12.8633 5.34831 13.286 6.28764 14.6245C5.39723 16.0003 4.85712 16.8594 4.85712 16.8594ZM9.33654 16.6265L8.51463 15.2566C8.2935 14.8946 8.08019 14.5639 7.87471 14.2586C8.61443 13.1177 9.22499 12.5482 9.95102 12.5482C11.4579 12.5482 12.6653 14.7694 12.6653 17.4954C12.6653 18.5345 12.3248 19.1372 11.6183 19.1372C10.9432 19.1314 10.6203 18.6911 9.33654 16.6265Z"/><path d="M8.51465 15.2566C6.7358 12.3623 5.55185 11.3428 4.02348 11.3428L4.00391 12.8633C5.0039 12.8633 5.78081 13.6461 7.46768 16.4954L7.57141 16.6676L8.51465 15.2566Z"/></svg>[Meta](/providers/meta/) | `meta` | Muse Wonder, Muse Spark and Muse Ember through Meta's stateful, OpenAI-compatible Responses API. |
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M16.5088 16.8447c.1475-.5068.0908-.9707-.1553-1.3154-.2246-.3164-.6045-.499-1.0615-.5205l-8.6592-.1123a.1559.1559 0 0 1-.1333-.0713c-.0283-.042-.0351-.0986-.021-.1553.0278-.084.1123-.1484.2036-.1562l8.7359-.1123c1.0351-.0489 2.1601-.8868 2.5537-1.9136l.499-1.3013c.0215-.0561.0293-.1128.0147-.168-.5625-2.5463-2.835-4.4453-5.5499-4.4453-2.5039 0-4.6284 1.6177-5.3876 3.8614-.4927-.3658-1.1187-.5625-1.794-.499-1.2026.119-2.1665 1.083-2.2861 2.2856-.0283.31-.0069.6128.0635.894C1.5683 13.171 0 14.7754 0 16.752c0 .1748.0142.3515.0352.5273.0141.083.0844.1475.1689.1475h15.9814c.0909 0 .1758-.0645.2032-.1553l.12-.4268zm2.7568-5.5634c-.0771 0-.1611 0-.2383.0112-.0566 0-.1054.0415-.127.0976l-.3378 1.1744c-.1475.5068-.0918.9707.1543 1.3164.2256.3164.6055.498 1.0625.5195l1.8437.1133c.0557 0 .1055.0263.1329.0703.0283.043.0351.1074.0214.1562-.0283.084-.1132.1485-.204.1553l-1.921.1123c-1.041.0488-2.1582.8867-2.5527 1.914l-.1406.3585c-.0283.0713.0215.1416.0986.1416h6.5977c.0771 0 .1474-.0489.169-.126.1122-.4082.1757-.837.1757-1.2803 0-2.6025-2.125-4.727-4.7344-4.727"/></svg>[Cloudflare AI Gateway](/providers/cloudflare/) | `cloudflare` | Many upstream vendors plus Cloudflare's own Workers AI models behind one account token. |
| <svg width="18" height="18" aria-hidden="true" style="vertical-align: -0.2em; margin-right: 0.45em;" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="m12 1.608 12 20.784H0Z"/></svg>[Vercel AI Gateway](/providers/vercel/) | `vercel` | Many upstream vendors behind one Vercel endpoint, over the Open Responses API. |

Need a vendor that isn't listed? Any OpenAI-compatible endpoint works through the
[OpenAI](/providers/openai/) provider with a custom base URL (use the dedicated
[Azure OpenAI](/providers/azure-openai/) provider for Azure deployments), and
embedders can register additional drivers through the platform definition.

## Configure a provider

Providers are managed by organization admins:

1. Go to **Models** → **Providers**.
2. Click **Connect provider** and choose the provider type.
3. Enter the credentials (API key, or the provider-specific fields described on
   each provider's page). Credentials are validated before they are saved.
4. Connect, then review the discovered models and enable the ones your agents
   should use.

You can configure more than one provider for the same vendor, for example two
Azure OpenAI regions, or a direct OpenAI key alongside an OpenRouter key.

During organization setup, **Configure** offers the same connections even when
a provider is already connected. Connect one or several, review their models,
then choose a default from the combined catalog. **Continue** saves that choice;
adding a connection keeps the existing default until you change it.

## Providers vs. connections

Providers and [connections](/integrations/) look similar but are deliberately
separate:

| | **Provider** | **Connection** |
|---|---|---|
| Scope | Organization | User |
| Purpose | Infrastructure that runs agents | A user's identity on an external service, used by tools |
| Configured in | Models → Providers | Settings → Connections |
| Examples | OpenAI, Anthropic, Bedrock | Daytona, GitHub, Slack |

Use a provider to decide **which model runs your agents**. Use a connection to
give an agent access to an **external tool or service**.

## Models and switching providers

Agents and sessions bind to a specific model on a specific provider. Because the
driver interface is uniform, you can move an agent from one provider to another
without rewriting prompts or capabilities. See
[Migrate between providers](/how-to/migrate-providers/) for the model-resolution
rules and the API calls to add a provider, switch an agent's default model, or
run an A/B comparison per session.

## Credential security

- Credentials are encrypted at rest with AES-256-GCM envelope encryption.
- Credential values are never returned by the API, only a "configured" flag is
  exposed.
- Resolution is **fail-closed**: each organization resolves its own configured
  credentials. A turn with no configured provider fails with a clear error
  rather than running on another organization's credentials.


## Organization research model

Under **Models → Defaults**, the **Research model** row names the
organization's strongest model for hard reasoning and long research. Agents
set to **Organization research model** in their model picker run on it, so
moving every research agent to a new flagship is one change.

Left on **Automatic**, it resolves when used: Anthropic's recommended research
model (Claude Fable 5.2) when an Anthropic provider is connected, else OpenAI's
(GPT-6.3 Astra), else another connected provider's recommendation, else the
default model. The row shows what Automatic picks today.

Use `PATCH /v1/platform/orgs/{org_id}` to set `research_model_id`, or `null` to return
to Automatic. The response's `effective_research_model_id` is the model it
resolves to now. An agent follows it with `model_role: "research"`, which
replaces `default_model_id`:

```bash
everruns agents update agent_01h9 --name researcher --instructions "Research and cite sources" --model-role research
```

## Organization coding model

Under **Models → Defaults**, the **Coding model** row picks the model for
agents on the Coding harness that set no model of their own. Left unset, they
use the default model. Use `PATCH /v1/platform/orgs/{org_id}` with `coding_model_id`, or
`null` to clear it.

## Model presets

A model preset is a named set of models, one for each job: Default, Chat,
Coding, Research, Small and Decision. The organization defaults stay what
every agent uses; a preset is an alternative set an agent can pick under
**Models from** on its page. **Models → Presets** lists them:

- **Automatic**: the best usable model for each job across your connected
  providers, following each provider's recommended models.
- **One preset per connected provider**, such as **OpenAI** or **Gemini**,
  filled from that provider's recommended models. These are read only and
  follow new recommendations. If a recommended model is not enabled in your
  organization, the previous model of the same family is used if you have it,
  otherwise the provider's next recommended model, and the job is marked.
- **Your own presets**: start blank or duplicate any preset, then change jobs
  one at a time. A job left as **Organization default** follows the Defaults
  tab.

An agent's own default model still wins for its turns. On a preset, a research
agent uses the Research job and a Coding harness agent the Coding job; other
agents use Default. **Copy to organization defaults** writes a preset's models
into the Defaults tab in one step.

Presets work the same from the API, MCP and the CLI:

```bash
everruns model-presets list
everruns model-presets create --name "Cheap council" --from provider:gemini
everruns agents update agent_01h9 --name reviewer --instructions "Review the diff" --model-preset provider:gemini
everruns model-presets apply provider:gemini
```

## Organization small-model default

Under **Models → Defaults**, admins can select a **Small model** for lightweight
work. This is a shared chat model on a specific provider, independent of the main
chat and Decisions defaults. Personal providers and Decisions models cannot be
selected here.

[Automatic session titles](/capabilities/automatic-session-titles/) use this
setting by default. Individual capabilities can select another model or always
inherit the session model. Leaving or clearing Small model means title generation
inherits the session model. Setting a default does not enable any capability.

Use `PATCH /v1/platform/orgs/{org_id}` to set `small_model_id` to a model's public ID, or
`null` to clear it. Omitted fields remain unchanged. A disabled or unavailable
selection stays selected and skips generation without electing a replacement;
deleting its model clears the selection. Requests use the selected provider's
organization credentials and count toward session usage and budgets.
