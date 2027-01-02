---
title: Serve ACP
description: Put a Framework agent into Zed or any other Agent Client Protocol client, with permissions, questions, plans and file diffs shown in the client.
---

The [Agent Client Protocol](https://agentclientprotocol.com) (ACP) connects an
agent to the application a person works in. The client, such as
[Zed](https://zed.dev), starts your program, sends prompts on its stdin and
draws the answers, tool calls and plans it reads from stdout. The `acp` feature
serves any Framework agent this way:

```bash
cargo add everruns --features acp,bashkit,openai
```

```rust
use everruns::acp::{AcpServer, OpenSession};
use everruns::permissions::{PermissionScope, Permissions};
use everruns::{Agent, BashkitShell, OpenAI, WorkspacePolicy};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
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
    .title("Release notes")
    .serve_stdio()
    .await?;
    Ok(())
}
```

The function runs once for every session the client opens. `open.cwd()` is the
folder the person has open, so each session gets an agent that works there.
Without the [workspace policy](/framework/workspaces-and-environments/) the
agent can read that folder but not change it.

Stdout belongs to the protocol. Print logs to stderr.

## Add it to a client

In Zed, add the program to `settings.json`, then pick it in the agent panel:

```json
{
  "agent_servers": {
    "Release notes": {
      "type": "custom",
      "command": "/path/to/release-notes",
      "env": { "OPENAI_API_KEY": "sk-..." }
    }
  }
}
```

Other clients ask for the same two things, a command and its environment. The
client starts the program itself, so there is no port to open and no server to
run.

## Ask the person

| You write | The person sees |
|---|---|
| `.permission_approver(open.approver())` | A permission request before a tool runs, with the choices your [permissions](/framework/agents/#permissions) allow. |
| `.approver(open.approver())` | A yes or no for tools that [need approval](/framework/agents/#approval). |
| `.ask_user(open.questions())` | The agent's [questions](/framework/ask-user/) as a form. |

No answer is a no: a client that disconnects or cancels refuses the call. A
client that cannot show forms declines the questions, and the agent asks in the
conversation instead.

## Sessions

Sessions live as long as the program by default. To let a client open earlier
conversations after a restart, give the server an engine that keeps them, here
with the `local` feature:

```rust
# use everruns::acp::AcpServer;
use everruns::hosting::SqliteHosting;
use everruns::Engine;

# fn keep(server: AcpServer) -> Result<AcpServer, Box<dyn std::error::Error>> {
let engine = Engine::builder()
    .hosting(SqliteHosting::open("sessions.db")?)
    .build();
let server = server.engine(engine).load_sessions(true);
# Ok(server)
# }
```

## MCP servers from the client

Clients send the MCP servers a person configured there, and the session gets
their tools. A local MCP server is a command your program starts. Call
`.client_mcp_servers(false)` when the client must not start programs.

## Protocol versions

Version 1 is always served. Version 2 is still a draft: the `acp-v2` feature
adds it for clients that ask for it, with file diffs, terminals, token usage
and background work. Its wire format can change between releases.

## Applications with their own sessions

An application that stores its own sessions, settings or slash commands
implements `AcpHost` and `AcpSession` from `everruns::acp::host` and calls
`serve`. [Yolop](https://github.com/everruns/yolop) does this, so both use the
same protocol code. The traits are in the
[API docs](https://docs.rs/everruns/latest/everruns/acp/host/).

Use `HostFeatures::editor_activity(true)` on your host to enable bounded
text diffs on version 1 and reminders for long-running tools. The
`children` option exposes linked subagents to clients that support them.

Enable `history` when your sessions can copy conversation history into a new
session. Clients can fork an open, idle session. Version 2 clients that
negotiate rewind can also return to a checkpoint your host announced.

A host that signs people in lists its methods in `auth_methods`. Clients that
can show a terminal also receive the terminal methods, which start your
program with more arguments. Implement `auth_status` to tell clients who is
signed in. A session that is not ready to answer, for example because no model
is picked yet, can hold a message with `hold_prompt` and send it later from a
slash command with `command_prompt`.

## Related

- [Runnable example](https://github.com/everruns/everruns/blob/main/crates/everruns/examples/acp_agent.rs)
- [Serve AG-UI](/framework/ag-ui/), for an agent inside your own web application
- [Attach and control](/framework/attach-control/), for a second process of your own
