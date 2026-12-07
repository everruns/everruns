---
title: "Connect several providers during organization setup"
description: "Add OpenAI, Anthropic and OpenRouter alongside existing accounts, review their models and explicitly choose your organization's default model."
date: 2026-11-29
cloud: 2026-11-30
kind: improvement
significance: notable
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui]
links:
  docs: [/providers/, /providers/openrouter/]
---

![Configure with connected provider accounts, independent connection actions and a default model picker](./provider-connections@2x.png)

Organization setup keeps provider connections visible when an account is already
connected. Add OpenAI or Anthropic with an API key, or sign in to OpenRouter and
return to the same organization to review its models.

Choose a default from the combined catalog; each option names its provider
account. Continue saves that choice before completing setup. Cancelling another
connection preserves the existing accounts and default.

See [providers](/providers/) and [OpenRouter](/providers/openrouter/) for
configuration.
