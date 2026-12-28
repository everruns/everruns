---
title: "Sandbox calls always end when a sandbox stops answering"
description: "A shell or file call into a sandbox that never answers now fails with a clear error, and a session with a running turn shows as active."
date: 2026-12-28
kind: fix
significance: minor
products: [platform]
surfaces: [agent, api]
---

An agent could wait on its sandbox without limit. When a Daytona sandbox
accepted a request and did not answer it, for example just after a lost sandbox
was replaced, a short command could hold the turn for more than an hour.

Every request into a sandbox now has a time limit. A command ends close to its
own timeout, large file downloads still stream for as long as data arrives, and
the agent gets an error it can act on, so it can try again. Starting a sandbox
has a limit too, after which the next call starts it again.

The API also told such a session apart poorly: it said `idle` while a turn was
running. Reading one session now reports `active` until the turn ends.
