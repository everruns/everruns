---
title: "Set up model providers on agentd by name"
description: "agentd now keeps model providers apart from their keys, lists drivers and models, and lets one agent or session use its own key on the same provider."
date: 2026-12-29
kind: feature
significance: notable
products: [platform]
surfaces: [api, cli]
links:
  docs: [/agentd/api/#providers, /agentd/quickstart/]
---

A model provider on agentd used to be part of a secret. It is now an object of
its own that names a driver and a secret
([providers](/agentd/api/#providers)), so a key can change without touching
the endpoint:

```bash
agentd secrets set openai-key --from-env OPENAI_API_KEY
agentd providers set openai --secret openai-key
agentd providers models openai
agentd providers set-key openai --secret orders-key --agent orders
```

The third command asks the vendor which models the key can use. The last gives
one agent its own key; a session can have one too. Pushing an agent whose
provider is missing now returns a warning. The same steps work over HTTP, as the
[quickstart](/agentd/quickstart/) shows.

`bind` on a secret still works and is deprecated. Upgrade every executor before
you set a key for an agent or session: an older one uses the namespace's key.
