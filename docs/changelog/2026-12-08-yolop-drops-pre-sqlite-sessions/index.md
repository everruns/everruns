---
title: Yolop memory runs on Everruns, and pre-SQLite sessions are gone
description: Yolop's durable memory moves to Everruns memory with a one-time import of MEMORY.md, and sessions saved before the SQLite authority no longer open.
date: 2026-12-08
kind: breaking
significance: notable
products: [yolop]
surfaces: [cli]
links:
  prs: [everruns/yolop#976, everruns/yolop#977]
  docs: [https://github.com/everruns/yolop/blob/main/README.md]
---

Yolop's durable memory now runs on Everruns memory. Personal memory lives in
`~/.config/yolop/memory/` and repository memory in `<repo>/.yolop/memory/`, as
one Markdown file per entry. The model uses `remember`, `recall`, `forget`,
`resolve` and `accept`, and every change still asks for your approval first.
On the first start, an existing `MEMORY.md` and `.yolop/memories.json` are
imported as notes and renamed to `*.imported`:

```text
~/.config/yolop/MEMORY.md            -> ~/.config/yolop/MEMORY.md.imported
~/.config/yolop/memory/notes/2026-06-13-prefer-terse-answers.md
```

The `memory` settings `disclosed_titles`, `recall_limit`, `soft_cap` and
`report_only_inspection` are gone.

Sessions saved before Yolop's SQLite authority (an `events.jsonl` without
`engine.sqlite`) no longer open, and `yolop sessions migration-check` is
removed:

```bash
yolop --session session_0193...
# error: session session_0193... was saved by an older Yolop and can no
# longer be opened; start a new session
```

To keep such a session, resume it once with Yolop 0.24 or earlier before
upgrading. See the [Yolop README](https://github.com/everruns/yolop/blob/main/README.md).
