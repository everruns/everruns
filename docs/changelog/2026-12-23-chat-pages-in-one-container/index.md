---
title: Host chat pages from the single Everruns container
description: The all-in-one Everruns image now serves hosted chats and Applications on your own domain, with no second container to run.
date: 2026-12-23
kind: improvement
significance: notable
products: [platform]
surfaces: [operations]
links:
  docs: [/getting-started/everruns-serve/, /sre/runbooks/applications/]
---

The `ghcr.io/everruns/everruns` image now includes the chat pages that people open
outside the console. Before, sharing a chat or an
[Application](/sre/runbooks/applications/) from a
single-container install meant running a second image next to it.

Give the container a domain and an identity provider:

```bash
CHAT_DOMAIN=chat.example.com
CHAT_OIDC_ISSUER=https://id.example.com
CHAT_OIDC_CLIENT_ID=everruns-chat
CHAT_OIDC_CLIENT_SECRET=your-client-secret
```

Point `*.chat.example.com` at the same port, behind a proxy with HTTPS. The chat
pages run with their own database login, which reaches only their sign-in table, so
the public side never holds the server's keys. See
[Run Everruns in one process](/getting-started/everruns-serve/#in-a-container).
