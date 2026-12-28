---
title: Rehearse Yolop terminal and editor sessions offline
description: "Run scripted Yolop interactions without a model key. Pause provider calls, try cancellation during a shell check, and replay the same scenario over ACP."
date: 2026-12-28
kind: feature
significance: minor
products: [yolop]
surfaces: [cli]
links:
  docs: ["https://github.com/everruns/yolop/blob/main/docs/simulation.md"]
---

Start a simulation in a scratch workspace.

```sh
yolop --simulate long-running-tool
```

Ask for a
check, then send a correction or press Escape twice while the command runs.
The provider follows a fixed script. Shell commands and session storage are
real.

Add `--acp` to try the same scenario from an editor. The
[simulation guide](https://github.com/everruns/yolop/blob/main/docs/simulation.md)
shows how to pause before a question arrives and check that a draft survives.
