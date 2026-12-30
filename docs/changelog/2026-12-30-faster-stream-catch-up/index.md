---
title: "agentd's stream catches up in 4,096-record pages"
description: "A controller that fell behind on agentd's /v1/stream now gets up to 4,096 records or 4 MiB per request, so a long backlog replays far sooner."
date: 2026-12-30
kind: improvement
significance: minor
products: [platform]
surfaces: [api]
links:
  docs: [/agentd/api/]
---

A controller reading `/v1/stream` after an outage used to get at most 256
records and 1 MiB per request, and agentd read the same archive file again for
every slice. A 12-hour backlog took Everruns' own server about an hour to
replay.

A page now holds up to 4,096 records or 4 MiB, the size of one feed batch.
Ask for it with `limit` (see the [agentd API](/agentd/api/)):

```bash
curl -H "Authorization: Bearer $AGENTD_TOKEN" \
  "http://localhost:7700/v1/stream?shard=0&limit=4096&after=$CURSOR"
```

In a local test, 40,000 archived records now replay in 10 pages instead of
157, about four times faster. Everruns' server asks for full pages on its own.
