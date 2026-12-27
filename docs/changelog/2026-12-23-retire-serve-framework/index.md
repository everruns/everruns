---
title: "The experimental Serve framework is retired"
description: "Move Rust applications off the Serve crates before upgrading. The self-hosted platform command remains available for local and production use."
date: 2026-12-23
kind: breaking
significance: notable
products: [framework]
surfaces: [code]
links:
  docs: [/framework/deployment/, /features/agent-api/]
---

The workspace no longer ships `everruns-serve`, `everruns-serve-build`,
`everruns-serve-macros` or `everruns-serve-agentcore`. Applications using
these experimental packages should keep their current versions pinned
until they migrate.

Use the [Framework](/framework/deployment/) to own the Rust process and
session storage. For an HTTP endpoint, publish an [Agent API channel](/features/agent-api/)
and update client URLs and credentials. Export any session data you need
before taking the old host offline. The platform does not import Serve
bucket snapshots automatically.

The `everruns serve` command still starts the self-hosted platform.

Find Rust manifests that still depend on the retired crates before upgrading.

```sh
git grep -n 'everruns-serve\b' -- '*Cargo.toml'
```
