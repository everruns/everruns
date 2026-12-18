---
title: Connect AI clients through your company identity provider
description: Organizations can trust Okta, Entra ID or another identity provider, so AI clients connect with an ID-JAG instead of a consent screen.
date: 2026-12-18
kind: feature
significance: notable
products: [platform, cloud]
surfaces: [api, ui]
links:
  docs: [/features/mcp/]
---

Until now each member approved Claude, ChatGPT or Cursor on a consent screen. Admins can now trust the company identity provider in **Settings > AI clients > Enterprise sign-in** ([MCP](/features/mcp/#enterprise-sign-in-for-ai-clients)). The client signs the person in at the provider, gets an Identity Assertion JWT Authorization Grant (ID-JAG) for Everruns, and trades it here:

```text
POST /oauth/token
grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer&assertion=<ID-JAG>
```

The token works only in that organization, as the member the provider named, and never above the access the admin set. Members see the connection as "Managed by Acme Okta". Removing the provider ends every connection it gave.
