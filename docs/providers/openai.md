---
title: OpenAI
description: Run Everruns agents on OpenAI models via the Responses API or Chat Completions, including Azure OpenAI and any OpenAI-compatible endpoint.
sidebar:
  label: OpenAI
---

<svg role="img" aria-label="OpenAI logo" width="56" height="56" viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg" style="float: right; margin-left: 16px;"><path d="M22.2819 9.8211a5.9847 5.9847 0 0 0-.5157-4.9108 6.0462 6.0462 0 0 0-6.5098-2.9A6.0651 6.0651 0 0 0 4.9807 4.1818a5.9847 5.9847 0 0 0-3.9977 2.9 6.0462 6.0462 0 0 0 .7427 7.0966 5.98 5.98 0 0 0 .511 4.9107 6.051 6.051 0 0 0 6.5146 2.9001A5.9847 5.9847 0 0 0 13.2599 24a6.0557 6.0557 0 0 0 5.7718-4.2058 5.9894 5.9894 0 0 0 3.9977-2.9001 6.0557 6.0557 0 0 0-.7475-7.0729zm-9.022 12.6081a4.4755 4.4755 0 0 1-2.8764-1.0408l.1419-.0804 4.7783-2.7582a.7948.7948 0 0 0 .3927-.6813v-6.7369l2.02 1.1686a.071.071 0 0 1 .038.052v5.5826a4.504 4.504 0 0 1-4.4945 4.4944zm-9.6607-4.1254a4.4708 4.4708 0 0 1-.5346-3.0137l.142.0852 4.783 2.7582a.7712.7712 0 0 0 .7806 0l5.8428-3.3685v2.3324a.0804.0804 0 0 1-.0332.0615L9.74 19.9502a4.4992 4.4992 0 0 1-6.1408-1.6464zM2.3408 7.8956a4.485 4.485 0 0 1 2.3655-1.9728V11.6a.7664.7664 0 0 0 .3879.6765l5.8144 3.3543-2.0201 1.1685a.0757.0757 0 0 1-.071 0l-4.8303-2.7865A4.504 4.504 0 0 1 2.3408 7.872zm16.5963 3.8558L13.1038 8.364l2.0201-1.1638a.0757.0757 0 0 1 .071 0l4.8303 2.7913a4.4944 4.4944 0 0 1-.6765 8.1042v-5.6772a.79.79 0 0 0-.4043-.6813zm2.0107-3.0231l-.142-.0852-4.7735-2.7818a.7759.7759 0 0 0-.7854 0L9.409 9.2297V6.8974a.0662.0662 0 0 1 .0284-.0615l4.8303-2.7866a4.4992 4.4992 0 0 1 6.6802 4.66zM8.3065 12.863l-2.02-1.1638a.0804.0804 0 0 1-.038-.0567V6.0742a4.4992 4.4992 0 0 1 7.3757-3.4537l-.142.0805L8.704 5.459a.7948.7948 0 0 0-.3927.6813zm1.0976-2.3654l2.602-1.4998 2.6069 1.4998v2.9994l-2.5974 1.4997-2.6067-1.4997Z"/></svg>

Everruns runs agents on [OpenAI](https://openai.com/) models through a uniform
driver, mapping its provider-neutral messages, tools, and reasoning onto the
OpenAI wire format. The same driver also powers any **OpenAI-compatible
endpoint** through a custom base URL. For Azure deployments, use the dedicated
[Azure OpenAI](/providers/azure-openai/) provider instead.

## What you get

- **Responses API** (recommended), the default driver, with stateful
  continuation and server-side context compaction on `api.openai.com` and Azure
  OpenAI hosts.
- **Chat Completions**: a compatibility driver (`openai_completions`) for legacy
  integrations and OpenAI-compatible gateways.
- **Streaming, tool calls, and reasoning** mapped to provider-neutral Everruns
  types, including extended thinking on reasoning models.
- **Prompt caching** via a deterministic cache key derived from the session
  (or agent, harness, organization) and model.
- **Structured output**: a direct model call can require a reply that matches
  a JSON Schema, enforced by OpenAI (`text.format` on the Responses API,
  `response_format` on Chat Completions).
- **Background mode** for `xhigh` and `max` reasoning on OpenAI and Azure: the
  response keeps running at OpenAI if the connection drops or the worker
  running the turn restarts, and Everruns picks the stream back up instead of
  paying for the call twice. A cancelled turn cancels the response. Background mode stores the response, so organizations
  with zero data retention fall back to a normal streaming call.
- **WebSocket transport (opt-in)**: on `api.openai.com`, a call can stream over
  OpenAI's Responses WebSocket mode instead of HTTP streaming, keeping one
  connection open across the turns of a tool loop. OpenAI recommends it for
  the `ultrafast` speed tier. It is off by default; see
  [WebSocket transport](#websocket-transport).

## Configure in Everruns

1. Go to **Settings** → **Providers** and click **Add provider**.
2. Choose **OpenAI** (Responses API) for new setups, or **OpenAI Completions**
   for Chat Completions compatibility. For Azure, choose the dedicated
   [Azure OpenAI](/providers/azure-openai/) provider instead.
3. Paste your OpenAI API key. Get one from the
   [OpenAI API keys page](https://platform.openai.com/api-keys).
4. (Optional) Set a **base URL** to target another OpenAI-compatible endpoint.
5. Save. Everruns discovers available models automatically.

## OpenAI-compatible endpoints

The OpenAI driver works with any OpenAI-compatible API. Set the **base URL** to
your endpoint. Self-hosted and proxy gateways are treated as stateless, so the
driver replays the full transcript each turn instead of relying on server-side
continuation. For Microsoft Azure deployments, use the dedicated
[Azure OpenAI](/providers/azure-openai/) provider, which is recognized as a
stateful host.

## WebSocket transport

HTTP streaming (SSE) is the default. To use OpenAI's
[WebSocket mode](https://developers.openai.com/api/docs/guides/websocket-mode)
instead, opt in per call with the `openai/websocket` driver option set to
`true` (`false` opts a call out), or for a whole provider when you build it in
code:

```rust
use everruns_drivers::openai::OpenAIChatDriver;

let driver = OpenAIChatDriver::new().with_websocket_transport(true);
```

Each turn of a tool loop continues on the connection the previous turn used,
sending only the new tool results. The transport applies to `api.openai.com`
only; Azure OpenAI and custom endpoints keep using HTTP streaming. If the socket
cannot connect, or drops or reports an error before the response starts, the
call is sent over HTTP streaming instead, so opting in never fails a call that
HTTP would have served. Background-mode calls always use HTTP.

## Models

Models are discovered when the provider is created and on each sync. OpenAI's
`/models` listing carries only identifiers, so capability and cost metadata come
from Everruns' built-in model profiles, matched by model id.

### GPT-6.3 Astra

OpenAI's [automatic research pick](/providers/#organization-research-model)
is `gpt-6.3-astra` on the Responses API. Choose Standard or Fast speed and a
reasoning level from `low`, `medium`, `high`, `xhigh`, or `max`. Astra 6.3
doesn't support Ultrafast or Flex.

### GPT-6.2 Astra and Sol

Use `gpt-6.2-sol` for the balanced model or select `gpt-6.2-astra` to keep
using the previous flagship. The budget default remains `gpt-6-luna`.

Both GPT-6.2 models require the **Responses API for function tools**. Reasoning
levels are `low`, `medium` (the default), `high`, `xhigh`, and `max`; `none` and
`minimal` are rejected before sending. Standard, Fast (`fast` or `priority`),
and Ultrafast are supported, but Flex is not. Ultrafast requires a US processing
endpoint and costs 3x Standard through February 28, 2027, then 6x from March 1
Pacific time. Fast is 2x Standard.

Keep prior conversation input and encrypted reasoning items unchanged. Append
new instructions instead of rewriting earlier messages: GPT-6.2 may drop
reasoning after prefix edits, model downgrades, or user/organization changes.
See [OpenAI's migration guide](https://developers.openai.com/api/docs/guides/latest-model).

## Links

- [OpenAI Platform](https://platform.openai.com/)
- [`everruns-drivers` on crates.io](https://crates.io/crates/everruns-drivers), feature `openai`
- [Migrate between providers](/how-to/migrate-providers/)
