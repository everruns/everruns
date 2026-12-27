---
title: Timed-out evals stop the agent process they started
description: Mira kills a command-line agent when its eval case times out, retries rate-limited cases on time, and stops waiting on servers that never answer.
date: 2026-12-27
kind: fix
significance: notable
products: [mira]
surfaces: [cli, code]
links:
  docs: [https://github.com/everruns/mira/blob/main/docs/subjects.md]
  prs: [everruns/mira#99]
---

When a case times out or is cancelled, Mira now kills the program that
[`CliSubject`](https://github.com/everruns/mira/blob/main/docs/subjects.md)
started. Before, the agent kept running, and kept spending, after the case was
recorded as failed.

```bash
mira run --study study.rs --timeout 300
```

Three hangs are also fixed: large prompts sent on stdin no longer deadlock,
`HostedAgent` gives up on a server that stops answering, and a rate-limited case
retries when its backoff ends instead of waiting for another provider's case.

Building Mira from source now needs Rust 1.88, or 1.100 for `mira-everruns`.
