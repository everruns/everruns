---
title: "Daytona sandboxes now use v2"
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
