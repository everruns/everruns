---
title: "Sandbox running time shows up in costs again"
description: "Sessions that run on a data plane showed zero sandbox time, and their spending limits left it out. Both now count each sandbox from start to release."
date: 2026-12-31
kind: fix
significance: minor
products: [platform]
surfaces: [ui, api]
---

A session that ran on a data plane showed zero sandbox time in its Cost tab,
however long its sandboxes had been up. Spending limits and cost reports left
that time out as well.

Each sandbox is now counted from its start to its release, including the wait
after its last use, which is often most of the time. It is priced from the
provider's list price or your own rate, once the sandbox is gone.

Sandboxes from before the upgrade stay uncounted, because the exact times were
not kept. If a spending limit covers agents that use sandboxes, expect it to
fill faster than before.
