---
title: "Yolop provider setup works from the terminal and editor"
description: "Open local settings with /setup web, sign out with /logout and manage the model menu in Yolop or an ACP editor, even when a model fails."
date: 2026-12-28
kind: improvement
significance: notable
products: [yolop]
surfaces: [cli, ui]
links:
  docs: ["https://github.com/everruns/yolop#providers-and-models"]
  prs: [everruns/yolop#997]
---

Click the provider in the terminal footer or type `/provider` to see which
accounts are connected. Use `/logout codex` to clear a saved ChatGPT login.
In the terminal or an ACP editor, `/setup web` opens a private page on the
machine running Yolop. From a shell, run `yolop setup web`.

![The Yolop provider picker shows connected accounts and shortcuts for configuration, logout and web setup.](./provider@2x.png)

Use `/model search` with a query to find model IDs, then `/model add`,
`/model move` or `/model remove` to change the menu. These commands work
even when the current model fails. If a provider rejects a request, the
terminal shows the error alongside a recovery step.

See [Providers and models](https://github.com/everruns/yolop#providers-and-models)
and [#997](https://github.com/everruns/yolop/pull/997).
