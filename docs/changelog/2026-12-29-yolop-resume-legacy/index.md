---
title: Reopen older Yolop conversations after an upgrade
description: "Resume saved Yolop sessions in the terminal or an ACP editor after changes to memory and approvals, with history and slash commands available again."
date: 2026-12-29
kind: fix
significance: minor
products: [yolop]
surfaces: [cli, ui]
links:
  docs: ["https://github.com/everruns/yolop#sessions-checkpoints-and-undo"]
  prs: [everruns/yolop#1000]
---

If an older conversation failed to load with
`retained_configuration_unavailable`, reopen it in Yolop or your ACP editor.
Sessions saved with the previous memory or approval settings can now load
their history and slash commands again.

Yolop translates those settings when it opens the session. The saved
conversation stays intact. You can select a connected model and continue
in the same thread.

See [Sessions, checkpoints, and undo](https://github.com/everruns/yolop#sessions-checkpoints-and-undo)
and [#1000](https://github.com/everruns/yolop/pull/1000).
