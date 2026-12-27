---
title: "Boxd, E2B and Modal sandbox providers are retired"
description: "Move workloads to Daytona or an Isolated sandbox before upgrading. The new release cannot resume or clean up machines on the retired providers."
date: 2026-12-23
kind: breaking
significance: notable
products: [platform, framework]
surfaces: [api, ui, code]
links:
  docs: [/features/sandbox-templates/, /features/isolated-sandboxes/]
---

Before upgrading, check for accounts, template bindings and machines that
still depend on Boxd, E2B or Modal. Run this inventory on a read replica
with visibility across organizations.

```sh
psql -X -v ON_ERROR_STOP=1 -f scripts/sandbox-provider-usage.sql
```

Review existing sessions and check each provider's inventory for untracked
machines. Export files you need, then stop and delete old resources with the
previous release or the provider console. Unattended resources can keep
accruing charges.

Update [Sandbox Templates](/features/sandbox-templates/) to use Daytona or
an [Isolated sandbox](/features/isolated-sandboxes/). Remove provider-specific
tools and the Framework's `e2b` feature. Existing snapshots cannot transfer
automatically between providers.
