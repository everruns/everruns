---
title: agentd installs start ready and drain on stop
description: Standalone agentd waits for its shard before opening the API, drains turns on shutdown, and supports TLS client certificates on HA gateways.
date: 2026-12-04
kind: fix
significance: notable
products: [platform]
release: "0.54.0"
surfaces: [operations, cli, api]
links:
  docs: [/getting-started/agentd/]
---

Standalone `agentd serve` now opens its public API after its shard is ready.
On SIGTERM or SIGINT, it drains running turns for up to 30 seconds and
releases its saved internal port for restart. API keys and client certificates
work even when an org JWKS is configured.

`agentd gateway --install` accepts the same TLS certificate, key, and client
CA options as `serve`. For example:

```bash
agentd serve --data ./agentd-data --api-keys-file ./keys/api-keys \
  --tls-cert ./tls/server.crt --tls-key ./tls/server.key
```

See [Run agents with agentd](/getting-started/agentd/) for setup and
authentication details.
