---
title: "Task webhooks work again on agentd installs"
description: "Adding a push config to a session task no longer fails with 501 on an agentd install, so task webhooks fire again on every Everruns setup."
date: 2026-12-26
kind: fix
significance: minor
products: [platform]
surfaces: [api]
links:
  docs: [/reference/cli/sessions/]
---

Since sessions moved onto agentd installs, adding a push config to a task
answered `501 Not Implemented`, so a task could not call your webhook when it
finished, waited for input or posted a message. Organization task webhooks
were unaffected.

Push configs are accepted again. A signing secret is sealed with your
organization's key where the request arrives, and Everruns opens it only to
sign the webhook. See the [sessions CLI](/reference/cli/sessions/) for
`everruns sessions tasks push-configs create`.
