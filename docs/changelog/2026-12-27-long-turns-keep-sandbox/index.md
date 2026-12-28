---
title: "Long agent turns keep their sandbox running"
description: "The idle check no longer stops a sandbox while its agent is still working in it, and a paused sandbox gets its workspace files back when it resumes."
date: 2026-12-27
kind: fix
significance: minor
products: [platform]
surfaces: [agent]
---

An agent that worked longer than its sandbox's idle limit could lose the
sandbox in the middle of a turn. The check counted idle time from the end of
the previous turn, so with a 15-minute limit a longer turn had its machine
stopped while a command was still using it.

The check now asks the session whether it is working before it stops
anything. A running turn, or a tool call that runs in the background, keeps
the sandbox up. Only a session that records nothing for six hours is treated
as stuck.

Resuming is fixed too. A paused Daytona sandbox came back with an empty
workspace folder that the agent could not write to; it now gets the session's
files mounted again, and `/repos` points at the same checkouts as before.
