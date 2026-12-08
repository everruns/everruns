---
title: Yolop no longer opens sessions saved before SQLite
description: Yolop stops importing sessions saved as events.jsonl before the SQLite authority, and removes the sessions migration-check command.
date: 2026-12-08
kind: breaking
significance: notable
products: [yolop]
surfaces: [cli]
links:
  prs: [everruns/yolop#976]
  docs: [https://github.com/everruns/yolop/blob/main/README.md]
---

Yolop no longer imports sessions saved by versions that predate its SQLite
authority, a session folder holding `events.jsonl` but no `engine.sqlite`.
Those sessions drop out of `yolop sessions search`, history and editor session
lists, and resuming one fails instead of importing it. Their files are left
untouched. Older coordination state in `everruns-local/local.db` is no longer
imported either, and `yolop sessions migration-check` is removed.

Before:

```bash
yolop --session session_0193...   # imported the old events.jsonl, then resumed
```

After:

```bash
yolop --session session_0193...
# error: session session_0193... was saved by an older Yolop and can no
# longer be opened; start a new session
```

To keep an old session, resume it once with Yolop 0.24 or earlier before
upgrading; that converts it to SQLite. See the
[Yolop README](https://github.com/everruns/yolop/blob/main/README.md).
