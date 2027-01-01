---
title: Review edits and branch conversations in Yolop editors
description: Editors connected to Yolop over ACP can show file diffs, context usage and delegated work, and branch or rewind a conversation without changing files.
date: 2027-01-01
kind: improvement
significance: notable
products: [yolop]
surfaces: [cli]
links:
  prs: [everruns/yolop#1015]
  docs: [/framework/sessions/]
---

Yolop now shows file changes in editors using either version of ACP. In clients
with subagent support you can inspect delegated work and stop a child agent
without stopping the parent.

Connect Yolop to your editor using one of these commands.

```bash
yolop into paseo
yolop into zed
```

Editors that support forking can start an independent conversation with the
text and images from an open session. Rewinding a conversation leaves files
alone. See [Sessions](/framework/sessions/) for how Everruns retains history.
