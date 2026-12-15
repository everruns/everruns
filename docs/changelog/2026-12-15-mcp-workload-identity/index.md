---
title: Use an agent’s workload identity for remote MCP
description: Self-hosted operators can approve specific MCP tools for an agent and exchange signed workload grants for short-lived access without a user login.
date: 2026-12-15
kind: feature
significance: notable
products: [platform]
surfaces: [operations, agent]
links:
  docs: [/integrations/mcp-credentials/]
---

Scheduled and API sessions can now call compatible MCP servers as the agent’s
service identity. The experimental integration signs a fresh grant for each
operation. Operators approve a specific agent revision, destination, scopes
and tools.

Organizations can opt in and manage approvals in **Settings → Organization**.
Admins can generate and rotate signing keys, review recent activity and revoke
access. Operators can also use files for deployment-managed approvals.

Mount the issuer manifest and signing key on the control plane, then set
the manifest path before startup.

```bash
export EVERRUNS_WORKLOAD_ISSUERS=/etc/everruns/issuers.json
```

Follow [workload identity setup](/integrations/mcp-credentials/) to register
the public key with the partner and approve the agent.
