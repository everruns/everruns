---
title: Read-only AI clients, and admins choose which clients may act
description: Approve Claude, ChatGPT or Cursor for read only or for some organizations, and let organization admins decide which AI clients may act there.
date: 2026-12-18
kind: feature
significance: notable
products: [platform, cloud]
surfaces: [api, ui]
links:
  docs: [/features/mcp/]
---

Connecting an AI client used to mean every tool in every organization. The authorization page now asks two questions ([MCP](/features/mcp/#client-trust-and-attribution)): **Read and run** or **Read only**, and all your organizations or the ones you tick. A client can ask for read access itself:

```text
GET /oauth/authorize?response_type=code&client_id=...&scope=mcp:read
```

A read-only client sees only read tools. **Manage** in **Settings > My AI clients** changes either choice later without a new approval.

Organization admins get **Settings > AI clients**: who uses which client here, and which clients may act at all. Any client, only verified ones (identified by a metadata document), or only ones an admin allowed. Block a client for everyone or remove it for one person; it keeps working in their other organizations.

Self-hosted operators can refuse self-registered clients instance-wide with `MCP_OAUTH_CLIENT_POLICY=verified`.
