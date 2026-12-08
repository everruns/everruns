---
title: Revoke compromised data-plane org signing keys
description: Data-plane operators can revoke compromised org signing keys, and gateways stop trusting cached signing keys when a refresh is overdue.
date: 2026-12-03
kind: feature
significance: minor
products: [platform]
surfaces: [operations, cli]
links:
  docs: [/sre/runbooks/authentication/]
---

Self-hosted operators can revoke a compromised org token signing key. The control
plane removes the key from its published key set and generates a replacement on
demand. Gateways stop trusting the revoked key when they refresh their cache,
and they stop accepting tokens with stale keys if a refresh is unavailable.

```bash
everruns-dataplane revoke-org-signing-key "$COMPROMISED_KID"
```

Upgrade the control plane, edge, and gateways before running the command. See the
[authentication runbook](/sre/runbooks/authentication/) for the affected tokens
and verification steps.
