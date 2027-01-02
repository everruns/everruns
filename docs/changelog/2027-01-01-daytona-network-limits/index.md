---
title: "Daytona sandboxes with network limits start again"
description: "New Daytona sandboxes that limit which sites they can reach failed to start, because a policy still being applied was read as a refusal."
date: 2027-01-01
kind: fix
significance: minor
products: [platform]
surfaces: [agent]
links:
  docs: [/capabilities/daytona/]
---

Since the move to Daytona's v2 API, a [Daytona sandbox](/capabilities/daytona/)
with an allowed or blocked list of sites could fail to start with "failed to
enforce the requested network policy".

Daytona applies the list while the sandbox boots and reports "waiting for a live
runner" until it is done. Everruns took that note for a refusal. It now waits up
to 30 seconds for the list to apply, and no command runs before it does. If
Daytona does refuse, the error carries Daytona's own reason.

A command that runs past its time limit also explains itself again: the error
says that the next command will work, and suggests a longer timeout or smaller
steps.
