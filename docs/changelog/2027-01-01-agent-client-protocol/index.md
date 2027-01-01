---
title: "Framework agents run inside Zed and other ACP clients"
description: "The Framework's new acp feature serves your Rust agent over the Agent Client Protocol, with permission requests and questions shown in the client."
date: 2027-01-01
kind: feature
significance: notable
products: [framework, yolop]
surfaces: [code]
links:
  docs: [/framework/acp/]
---

Your own agent can now sit in Zed's agent panel next to the built-in ones. With
the `acp` feature, the client starts your program, and your agent works in the
folder that is open there:

```rust
use everruns::acp::{AcpServer, OpenSession};
use everruns::permissions::{PermissionScope, Permissions};
use everruns::{Agent, BashkitShell, OpenAI, WorkspacePolicy};

# async fn run() -> Result<(), Box<dyn std::error::Error>> {
let provider = OpenAI::from_env()?;
AcpServer::new("release-notes", move |open: &OpenSession| {
    Agent::builder()
        .instructions("Write release notes from the folder you work in.")
        .provider(provider.clone())
        .model("gpt-6.2-sol")
        .workspace(open.cwd())
        .workspace_policy(WorkspacePolicy::read_write())
        .capability(BashkitShell::new())
        .permissions(Permissions::new().ask_up_to("tool.bash", PermissionScope::Chat))
        .permission_approver(open.approver())
        .ask_user(open.questions())
        .build()
})
.serve_stdio()
.await?;
# Ok(())
# }
```

Before this agent runs a command, the client asks you, and its questions appear as
a form. Tool calls, plans and reasoning show up as they happen.
[Serve ACP](/framework/acp/) covers setup, saved sessions and the draft protocol
version 2. Yolop now runs on the same implementation.
