---
type: Decision
title: Runtime module layout
description: Subsystem directories organize the shared runtime while root exports preserve existing consumers.
tags: [architecture, rust]
---

# Runtime module layout

Keep one runtime crate. The standalone host and hosted adapter share types and
execution semantics, and several session operations cross the storage and Raft
boundaries. New crates would require additional public interfaces between them.

- `cli` and `install` compose the process. Other subsystems must not invoke CLI
  parsing, push or Kubernetes commands.
- `api`, `gateway` and `stream` serve shard calls, client requests and event readers.
- `cluster`, `raft`, `state` and `storage` handle placement, replication, deterministic
  application and persistence.
- `session`, `execution`, `runtime`, `capabilities` and `security` own session resources,
  turns, Everruns hosting, integrations and credentials.
- `observability` collects diagnostics. Keep it and `raft` independent of HTTP
  handlers and standalone startup.

Use native Rust module discovery. Place a module's unit tests under that module,
and cross-module tests under `tests/`. Keep only the two crate entry points
in the source root. Preserve existing imports with explicit re-exports in
`lib.rs`. A new internal module should stay private unless a consumer needs it.

Both copies use the same directory names. Mirror layout changes while preserving
each package's dependency source, features, fixtures and product boundaries.
The layout check catches direct crate references and path attributes. Review
indirect dependencies and grouped imports separately.
