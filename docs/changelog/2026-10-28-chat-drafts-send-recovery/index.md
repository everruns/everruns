---
title: Chat restores drafts and uncertain message sends
description: Chat keeps unsent text and pending messages through a tab reload, preserves safe retry identities, and shares live conversation subscriptions.
date: 2026-10-28
kind: improvement
significance: notable
products: [platform]
release: "0.50.1"
surfaces: [ui, api]
links:
  docs: [/built-ins/harnesses/platform-chat/, /features/agent-api/]
---

Chat restores drafts and pending messages after reload. **Retry** keeps the
message ID; **Discard** removes the local copy. Storage failures leave text editable.

[Platform Chat](/built-ins/harnesses/platform-chat/) reconnects after network
return. Hosted Work Chat also recovers uncertain sends and stops retries on
access rejection. Both use [idempotent sends](/features/agent-api/).

Recovery is scoped to the login and conversation; logout clears it.

![Hosted Work Chat offers Retry and Discard for a recovered send](./recovery@2x.png)

## Update 2026-10-31

Hosted Work Chat streams stay open past 30 seconds. Worker recovery retains
saved answers, work counters and keyed retry responses across restarts.

## Update 2026-12-03

First sends retain drafts and attachments.

![First-send recovery](./first-send@2x.png)

## Update 2026-12-23

Uploaded images and files now reach data-plane sessions through Chat's retry-safe
command route. Timeouts and connection failures read **Delivery unconfirmed**;
explicit rejections show the reason and request ID beside Retry.
