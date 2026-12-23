---
title: "Public Chat, Lua and the self-hosted Docker sandbox are removed"
description: "Remove Lua and Docker sandbox references from agents, migrate Public Chat clients and update paths to the Durable Object example before upgrading."
date: 2026-12-23
kind: breaking
significance: notable
products: [platform, framework, cli]
surfaces: [api, ui, cli, code]
links:
  docs: [/features/channels/, /framework/durable-objects/]
---

Before upgrading, remove `lua`, `lua_code_mode` and `container_sandbox` from
agents and harnesses. Remove the corresponding deployment flags and clean up
any Docker containers created by the retired sandbox. Managed sandbox providers
remain available.

Public Chat links stop working. The migration disables existing channels and
preserves their records. Use Work Chat for organization members or build a
client with an [AG-UI channel](/features/channels/) and configure authentication
for that client. Existing links do not redirect.

The [Durable Object reference](/framework/durable-objects/) now lives in
[`examples/durable-object`](https://github.com/everruns/everruns/tree/main/examples/durable-object).
Update local path dependencies and build scripts
that used `crates/durable-object`.

From the repository root, check the reference with its new manifest path.

```sh
cargo check --locked --manifest-path examples/durable-object/Cargo.toml
```
