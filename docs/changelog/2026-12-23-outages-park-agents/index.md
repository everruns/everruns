---
title: "Agents park during an outage instead of spending through it"
description: "When GitHub or another service is unreachable from Everruns, its tools say so, answer at once while it is down, and the session continues when it is back."
date: 2026-12-23
kind: improvement
significance: notable
products: [platform, framework]
surfaces: [agent]
links:
  docs: [/how-to/handle-errors-and-cancellation/]
---

A GitHub tool that could not reach GitHub used to say "connect GitHub", and
other tools said "an internal error occurred". Agents tried workarounds: in one
outage, four sessions of one organization made 199 failed calls in 38 minutes.

Now such a failure reads as a platform outage. After three within two minutes,
the organization's calls to that service are [answered at once without
running](/how-to/handle-errors-and-cancellation/#when-a-service-is-unreachable),
saying since when it has been down and that retrying will not help.

```text
This tool did not run: GitHub has been unreachable from Everruns since 00:02 UTC
(platform outage, parked); 3 calls failed in this organization. This is a problem
on Everruns' side, not this agent's setup. Retrying or working around it will not
help. Note what is blocked and end your turn. Do not report it again: Everruns
checks GitHub and continues this session when it is back.
```

A parked session checks again on a thinning timer without calling the model,
and continues once the service is back. A slow website or a blocked URL never
counts as an outage.
