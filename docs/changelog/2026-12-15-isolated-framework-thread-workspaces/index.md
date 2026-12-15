---
title: Framework threads can use separate workspaces
description: "Local Framework hosts can provision an isolated workspace per child, reopen it after restart, and identify the session requesting shell approval."
date: 2026-12-15
kind: fix
significance: minor
products: [framework]
surfaces: [api]
links:
  docs: [/framework/coordination/]
---

Local Framework hosts can give each thread its own workspace instead of sharing
the parent's files. A trusted provider provisions an isolated workspace head;
file tools and host shell containment use that session's filesystem. Shell
approval requests include the requesting session id.

```rust
// Requires everruns features: local.
use std::sync::Arc;
use everruns::threads::{ThreadWorkspaceProvider, Threads};
use everruns::{Agent, BuildError, LocalConfig, Model};

fn agent(workspaces: Arc<dyn ThreadWorkspaceProvider>) -> Result<Agent, BuildError> {
    Agent::builder()
        .instructions("Work in the assigned workspace.")
        .model(Model::simulated("Ready."))
        .capability(Threads::new())
        .local(LocalConfig::new("./.everruns"))
        .thread_workspaces(workspaces)
        .build()
}
```

Resume reopens the recorded head and refuses invalid or unavailable bindings.
Existing sessions and profiles without the opt-in keep their workspace behavior.
See [separate local thread workspaces](/framework/coordination/#separate-local-thread-workspaces)
for the provider and persistence contract.
