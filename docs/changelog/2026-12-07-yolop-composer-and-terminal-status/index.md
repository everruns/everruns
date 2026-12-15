---
title: Edit prompts with selection and undo in Yolop
description: Yolop's composer adds selection, undo, mouse editing and paste chips, and reports turn status, tasks and a resume command to terminals such as Rex.
date: 2026-12-07
kind: improvement
significance: notable
products: [yolop]
surfaces: [cli]
links:
  prs: [everruns/yolop#975]
  docs: [https://github.com/everruns/yolop/blob/main/docs/features/terminal-workflows.md]
---

The prompt box now edits like a text editor: **Shift+arrows** select,
**Ctrl+Z** and **Ctrl+Y** undo and redo, and in full screen a click places the
cursor and a drag selects. A long paste becomes one chip, such as
`[Pasted 1,013 chars]`, that deletes as a unit and sends the full text.
**Up** recalls history without losing an unsent draft.

Terminals that read program status, such as Rex, now see what Yolop is doing:

```text
working  Running · cargo test  50%
blocked  permission: rm -rf target
```

Running tasks appear as child records, and a pane restored after a restart
reopens the session. See [Terminal workflows](https://github.com/everruns/yolop/blob/main/docs/features/terminal-workflows.md).
