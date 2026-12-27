---
title: Framework event triggers and native services
description: Route events through durable replay protection and shared filters, and bind application credentials to Cursor and Browserless native tools.
date: 2026-11-15
kind: feature
significance: notable
products: [framework]
release: "0.53.0"
surfaces: [code]
links:
  docs: [/framework/event-triggers/, /framework/native-services/]
---

![Everruns Framework with Cursor and Browserless](./integration@2x.png)

Framework applications can route events through shared filters, change detection and templates, with a durable outbox and stable Engine input identities. GitHub and MCP adapters authenticate deliveries before normalization. Applications retain scheduling and subscription ownership.

With the `triggers` Cargo feature:

```rust
use everruns::triggers::SqliteStore;

let outbox = SqliteStore::open("private-triggers.sqlite")?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

[Event triggers](/framework/event-triggers/) explains recovery and session routing. [Native services](/framework/native-services/) provides explicit application credentials for Cursor and Browserless, using their existing native operations. Complete real-model examples cover dispatch, browser cleanup and vendor calls.

## Update 2026-12-27

The Cursor service is removed. Browserless and E2B remain; see
[Cursor Cloud Agents integration removed](/changelog/2026-12-27-cursor-integration-removed/).
