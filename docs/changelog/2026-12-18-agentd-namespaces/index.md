---
title: agentd namespaces give each customer its own agents, keys and sessions
description: One agentd now holds many customers apart, like databases in one PostgreSQL. Money stays in your app; close a namespace to stop its turns.
date: 2026-12-18
kind: feature
significance: notable
products: [framework]
surfaces: [api, operations]
links:
  docs: [/agentd/api/, /agentd/production/, /agentd/examples/controller/]
---

Give every customer a [namespace](/agentd/production/) and agentd keeps them apart: each has its own
agents, model keys, settings and sessions, and its own key sealing its
secrets. A session only ever sees its namespace.

```bash
curl -X PUT  $AGENTD/v1/namespaces/acme -d '{}'
curl -X PUT  $AGENTD/v1/namespaces/acme/secrets/openai -d '{"value":"sk-...","bind":{"model":"openai"}}'
curl -X PUT  $AGENTD/v1/namespaces/acme/agents/support -d @agents/support.json
curl -X POST $AGENTD/v1/namespaces/acme/sessions -d '{"agent_id":"support"}'
```

agentd keeps no balances. Every `Usage` record on [`/v1/stream`](/agentd/api/) names its
namespace, so your app bills from one feed ([example](/agentd/examples/controller/)), and `{"open": false}` stops a
customer's turns when it should. A JWT without the `admin` scope now drives
only its own namespace's sessions, so a browser can talk to agentd directly.
A controller with several instances can split the stream by shard
(`?shard=0`).

This replaces `--group-label` and `/v1/groups`: move each group to a namespace
and its spend limit into your app.
