---
title: Dreaming, Monitoring, and Knowledge for every organization
description: Worker Dreaming, organization Monitoring, and Knowledge collections are available without an organization feature toggle on Cloud and Platform.
date: 2026-11-20
kind: improvement
significance: notable
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui, api, agent]
links:
  docs: [/features/dreaming/, /observability/monitoring/, /capabilities/knowledge/]
---

Open **Activity → Monitoring** to see your organization’s execution, or open **Blocks → Knowledge** to create and manage collections. Workers have access to Dreaming when the session has an authorized writable Memory destination. Existing feature overrides for these three features are ignored.

![Knowledge collections available directly from the Blocks menu](./knowledge@2x.png)

For setup and access details, see [Dreaming](/features/dreaming/), [Monitoring](/observability/monitoring/), and [Knowledge](/capabilities/knowledge/).

```bash
everruns knowledge list
```
