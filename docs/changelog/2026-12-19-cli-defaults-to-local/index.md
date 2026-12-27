---
title: "The CLI talks to your own Everruns by default"
description: "Without a profile or EVERRUNS_API_URL, the everruns CLI now targets a Platform on this machine at http://localhost:9300/api, where everruns docker up serves it."
date: 2026-12-19
kind: breaking
significance: minor
products: [cli]
surfaces: [cli]
links:
  docs: [/features/cli/#configure]
  prs: [everruns/everruns#6137]
---

`everruns login` and every command without a saved profile now go to
`http://localhost:9300/api`, the address `everruns docker up` serves, instead of
app.everruns.com. Profiles made by `everruns docker up` and `everruns k8s up`
are unchanged. For any other deployment, [sign in once with its
address](/features/cli/#configure):

```bash
everruns login --api-url https://everruns.example.com/api
```
