---
type: Specification
title: "Dependency Outage"
description: "Tool failures caused by a service unreachable from Everruns are marked as platform outages; a per-organization breaker per dependency answers further calls without running them, hands out one probe at a time, and wakes parked sessions through durable checks that read the breaker without a model call."
tags:
  - everruns
  - execution
  - tools
  - durability
---

# Dependency Outage

## Problem

On 2026-12-22 an egress block made GitHub, Slack and memory tools fail for
about three hours. GitHub tools said "connect GitHub" (the credential lookup
failed, and its failure fell through to "no connection") and other tools said
"an internal error occurred". Four sessions of one organization spent $2.87 in
38 minutes: 691 tool calls, 199 failed, each session rediscovering the outage
and working around it with `web_fetch` and `bash`.

## Decisions

- **Honest errors.** A failure to reach a service carries
  [`OUTAGE_MARKER`](../../crates/contracts/src/dependency_outage.rs): failed
  GitHub token lookups, internal errors whose chain is a transport failure, and
  failed credential relays in agentd. Nothing else counts, so a slow site in
  `web_fetch` or a policy-blocked URL never trips a breaker.
- **One breaker per organization and dependency**, keyed by the tool's
  capability (else its name), in process memory
  ([`dependency_outage.rs`](../../crates/core/src/engine/dependency_outage.rs)).
  Three outage failures within two minutes open it. While open, the tool
  pipeline ([`act_hooks.rs`](../../crates/core/src/engine/execution/act_hooks.rs))
  answers the dependency's calls without running them.
- **Half-open probing.** After the cooldown (1 minute, doubling to 15) one call
  runs as a probe. Success closes the breaker; failure reopens it. A probe that
  never reports is replaced after two minutes.
- **No automatic turn stop.** The engine never ends a turn on its own here
  (earlier automatic stops misfired). The refusal tells the model to end the
  turn; the model decides.
- **Wake without the model.** A refused call queues one session schedule per
  dependency, the same durable timer [Credit Shortfall](credit-shortfall.md)
  uses. A check turn reads the breaker before any model call: still open, it
  queues the next check and ends quietly; otherwise it cancels queued checks
  and the model continues. Checks run at 5, 15, 35 and 75 minutes, then hourly
  for twelve hours.
- **Restarts forget.** A restarted process has no breaker: the next check lets
  the model continue, and the first failures open the breaker again.

## Not covered

Spend-rate rules on budgets (steer, ask, stop when spend in a window passes a
threshold) are the backstop for loops this does not recognise. A platform
notice to the owner that does not depend on the agent's own channel is an open
proposal.
