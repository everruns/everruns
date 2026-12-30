---
type: Decision
title: "Personal browser: relay actions to the person's own machine"
description: "An agent works in a dedicated Chrome window on the person's computer; the platform queues actions and gets results, and never holds a browser protocol connection, cookies or passwords."
tags:
  - everruns
  - integrations
  - browser
  - security
---

# Personal browser: relay actions to the person's own machine

Status: accepted 2026-12-30. Public docs: `docs/capabilities/personal-browser.md`.

## Problem

A hosted browser (`browser_use` on Browserless) costs money per minute and is
signed in to nothing. A personal agent needs the sites its person is signed in
to, without handing those sign-ins to the platform.

## Decision

`everruns browser` starts Chrome on the person's machine with a profile of its
own and asks the server for work over HTTPS. The `personal_browser` capability
queues one **action** (the vocabulary of `browser_use`) and waits for its
result. The machine runs it with the same code as the hosted browser.

```
agent -> personal_browser tool -> control plane queue <- long poll <- everruns browser -> Chrome
```

- **Actions, not a browser protocol connection.** Relaying the DevTools protocol
  would let whoever holds the relay read every cookie and open any page. An
  action is small, checked on both ends, and can be shown on a permission card.
- **The machine calls out.** Nothing listens on it, so routers, proxies and
  several API replicas need no setup. The queue is in PostgreSQL.
- **A separate profile.** The everyday Chrome profile stays out of reach, and
  Chrome refuses remote debugging on it anyway.
- **One browser per person.** A new connection closes the old one, which is told.

## Rules

- A call reaches only the browser of the person the turn is recorded for, only
  while they are alone in the session.
- It needs `personal.browser.use`, answered by that person
  ([permissions](../execution/permissions.md)).
- Private and loopback addresses are refused on the machine, and the network
  access lists of agent and session travel with each action.
- Payloads are cleared when a call ends. Rows stay.

## Limits

The window has to be open and the machine awake. Page content can steer the
agent ([threat model](../security/threat-model.md), TM-AGENT-044): the card and
the prompt reduce that, they do not remove it.
