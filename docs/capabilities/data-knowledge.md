---
title: Data Knowledge (removed)
description: Removed capability. Curated data knowledge now lives in a Knowledge Base or organization Memory.
appliesTo: [platform, cloud]
---

> **This capability has been removed.** Agents that still list
> `data_knowledge` keep running, but it mounts nothing and adds no system
> prompt.

| | |
|---|---|
| **ID** | `data_knowledge` |
| **Category** | Data |
| **Status** | Retired |
| **Tools** | None |
| **Replacement** | [`knowledge`](/capabilities/knowledge/) |

## Why it was removed

It mounted a fixed, empty `/knowledge/` scaffold that explained how to document
tables, metrics and queries, but gave no way to put your own documents in it.
It was only ever paired with the retired Data Analyst harness.

## What to do

Put curated table docs, business rules and validated queries in a
[Knowledge Base](/capabilities/knowledge-base/) (OKF bundles import directly)
and give the agent the [Knowledge](/capabilities/knowledge/) capability, or
keep them in an organization [Memory](/capabilities/memory/). Then remove
`data_knowledge` from the agent.
