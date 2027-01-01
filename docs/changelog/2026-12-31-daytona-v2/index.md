---
title: "Daytona sandboxes migrate to the v2 API"
description: "New sandboxes use Daytona v2, and supported legacy workspaces migrate on access without replacing a verified checkpoint with an empty workspace."
date: 2026-12-31
kind: improvement
significance: notable
products: [platform]
surfaces: [agent, code]
links:
  docs: [/capabilities/daytona/]
---

New [Daytona sandboxes](/capabilities/daytona/) use the v2 platform API. Existing
synced API keys continue to work. When a legacy managed sandbox is resumed,
Everruns looks for its imported recovery volume, verifies the committed archive,
and restores it into separate v2 storage before promoting the new sandbox.

Archived containers without a recovery volume are imported only when the
original ownership and provider import receipt can be verified. A missing or
incomplete backup now produces an explicit error instead of a new empty
workspace. The legacy recovery data remains available during the provider's
migration window.

Before migrating existing workspaces, operators can inventory the legacy
sandboxes and imported volumes accessible to a scoped Daytona project key:

```bash
# With DAYTONA_API_KEY already set in the environment:
python3 scripts/daytona-v2-inventory.py
```

The inventory reports counts only. It does not import sandboxes or read
workspace contents.
