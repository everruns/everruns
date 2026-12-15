---
title: Framework disk grep searches beyond the old buffer limit
description: Framework filesystem grep now scans one file at a time, so eligible repositories above 5 MiB stay searchable within independent work and response limits.
date: 2026-12-15
kind: fix
significance: minor
products: [framework]
surfaces: [code, agent]
links:
  docs: [/framework/workspaces-and-environments/]
---

The real-disk backend for [local disk workspaces](/framework/workspaces-and-environments/)
can search eligible text across repositories larger than the previous 5 MiB
aggregate buffer. Grep releases each scanned file before reading the next,
while preserving regex and path filters, context, match pagination and ignore
rules.

Per-file reads, match counts, candidate paths, response bytes and scan work
remain bounded independently. Reaching a work or per-file match limit returns
an explicit tool error so a partial search cannot look complete. Response
truncation keeps its byte and resume metadata. Requests for complete backend
results refuse if they exceed the separate response-memory ceiling. The legacy flat-only store
method refuses an oversized response because it cannot report truncation.

Write-blocklist decorators continue to forward contextual grep options
unchanged. This change requires no changes to the agent's `grep` arguments.
