---
title: GPT-6.3 Astra becomes the OpenAI research default
description: Automatic research selection now uses GPT-6.3 Astra on OpenAI. Agents explicitly pinned to earlier models keep their selections.
date: 2026-12-12
kind: feature
significance: minor
products: [platform, framework]
surfaces: [api]
links:
  docs: [/providers/openai/, /providers/#organization-research-model]
release: "0.55.0"
---

When [Automatic research selection](/providers/#organization-research-model)
chooses OpenAI, agents now use `gpt-6.3-astra`. If you selected a specific
research model, your agents keep using it.

[GPT-6.3 Astra](/providers/openai/#gpt-63-astra) supports Standard and Fast
speeds. For Ultrafast, you can still select GPT-6.2 Astra.

To follow the organization's research default, include this field when
creating an agent through the API.

```json
{
  "model_role": "research"
}
```
