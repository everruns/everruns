---
title: Inspect work and interrupt a turn in Yolop
description: "See what Enter will do, cancel a running turn, and inspect tool output without losing a draft in inline mode. Expand commands in Paseo to see their output."
date: 2026-12-28
kind: improvement
significance: minor
products: [yolop]
surfaces: [cli, ui]
links:
  docs: ["https://github.com/everruns/yolop/blob/main/docs/simulation.md"]
  prs: [everruns/yolop#999]
---

The composer shows whether Enter will steer the current turn or queue a
message. Press Escape twice within five seconds to stop the turn. Editing
your draft dismisses the confirmation.

In inline mode, Ctrl+O opens work details without changing scrollback.
Press it again to return to your draft. Direct replies skip empty work cards.

![A direct answer in the light terminal with the composer ready for a follow-up.](./reply@2x.png)

In Paseo Desktop, expand a running command to see its first output. Each
completed command shows its own results and exit status.

Pipe a prompt into Yolop with `-p -`. A failed provider turn leaves stdout
empty and sends the diagnostic to stderr.

```sh
printf 'Review session expiry' | yolop --simulate conversation -p -
```

Try the [simulation guide](https://github.com/everruns/yolop/blob/main/docs/simulation.md).
