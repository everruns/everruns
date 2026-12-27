---
type: Decision
title: Retirement of the experimental Serve framework
description: Scope of the experimental host retirement and the supported hosting alternatives.
tags: [everruns, framework]
---

# Retirement of the experimental Serve framework

The experimental host duplicated session recovery, storage, protocol routing and
configuration. Maintaining another host increased the cost of changes to the
[Engine session contract](engine-durable-sessions.md). The Serve runtime, build
helper, macros, AgentCore adapter and standalone examples have been retired.

Embed the Framework to own the application lifecycle. Use the platform for
managed channels and the Agent API. The self-hosted platform command
`everruns serve` and the agent daemon remain independent.
