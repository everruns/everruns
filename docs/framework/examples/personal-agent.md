---
title: Personal Agent
description: An agent each person extends in chat with instructions, skills, MCP servers, plugins and schedules, and that asks before every addition.
---

[Browse the complete example](https://github.com/everruns/everruns/tree/main/examples/personal-agent).

Everyone who talks to this agent starts from the same one. What they ask it to
add, such as a rule, a skill, an MCP server or a daily task, is saved in their own folder
and applies only to them. It runs in your terminal, with
[Bashkit](/capabilities/bashkit-shell/) as its shell and no server.

## What you learn

How to give an agent tools that change its own setup, hold each change until a
person allows it, add an MCP server to a running session, and keep people apart
in one process.

## Run it

Clone the repository and run from its root:

```bash
export OPENAI_API_KEY="your-key"
cargo run -p everruns-personal-agent
```

The configured model is `gpt-6.2-sol`. This is from a real run, with tool output
left out:

```text
Ann> Add the DeepWiki MCP server for me: https://mcp.deepwiki.com/mcp

  The agent asks to: Connect an MCP server for you
    https://mcp.deepwiki.com/mcp
  Allow? [y/N] y

Added the DeepWiki MCP server. Its tools will be available on your next message.

Ann> /as Bob

Bob> What do you know about me, and which MCP servers do I have?

I don’t have any saved notes about you, and you don’t have any MCP servers connected. You also have no custom instructions or scheduled tasks.
```

`/run <schedule>` starts a schedule now, `/as <name>` switches person and
`/quit` ends. The [README](https://github.com/everruns/everruns/tree/main/examples/personal-agent)
has a full conversation to try.

## One agent per person

The shared part is code. A person's part is a folder:

```text
people/ann/
  setup.json   # instructions, MCP servers, schedules and plugin names
  notes/       # what the agent remembers, mounted at /memory/notes
  files/       # the shell's workspace, with their skills in .agents/skills
```

`agent_for` puts the two together:

```rust ignore
let mut agent = Agent::builder()
    .name("personal-agent")
    .instructions(instructions)
    .model(model)
    .workspace(person.files())
    .workspace_policy(WorkspacePolicy::read_write())
    .memory(MemoryDirectory::directory("notes", person.notes()))
    .capability(BashkitShell::new())
    .capability("skills")
    .capability("web_fetch")
    .permission_approver(approver);
for tool in setup_tools(person) {
    agent = agent.tool(tool);
}
for plugin in &setup.plugins {
    agent = agent.plugin(plugins.join(plugin))?;
}
```

## Tools that ask first

Each tool that adds something names a [permission](/capabilities/permissions/),
so the call waits for the approver. `Once` means a yes to one server is not a
yes to the next:

```rust ignore
FunctionTool::new("add_mcp_server", description, schema, add_mcp_server)
    .permission(
        ToolPermission::new("setup.mcp_server")
            .title("Connect an MCP server for you")
            .target("address", "{url}")
            .longest(PermissionScope::Once),
    )
```

The approver here asks in the terminal. In another app, implement
[`Approver`](https://docs.rs/everruns) to ask where your people are.

## Changes to a running chat

A new instruction is already in the conversation, and joins the agent's
instructions the next time the program starts. An MCP server is added to the
[session](/framework/session-controls/#model-reasoning-effort-and-mcp-servers)
before the next message:

```rust ignore
self.session.add_mcp_server(McpServer::http(&server.name, &server.url)).await?;
```

A skill is a file the `skills` capability finds at once. Only `save_skill` writes
it: the [workspace policy](/framework/workspaces-and-environments/) keeps the
shell out of `.agents/skills`, so the agent cannot add one without a yes.

Plugins are part of the agent, so adding one starts a new chat with it. People
choose from the folders in `plugins/`; what may go there is your decision.

Schedules are the program's own job: it looks at the clock every 15 seconds and
sends the task to that person's chat. Nothing runs while the program is off, and
missed times are not made up for.

## Framework or platform

| | This example | [Personal agent on the platform](https://github.com/everruns/everruns/tree/main/examples/agents/personal-agent) |
| --- | --- | --- |
| Where people talk to it | Your program; here, a terminal | Slack and the console |
| Who someone is | Your program says | Their account, linked to Slack |
| Schedules | While the program runs | Always |
| Plugins to choose from | Folders you put in `plugins/` | Those an admin approved |
| MCP servers with a sign-in | Yours to add with [MCP authentication](/framework/mcp-authentication/) | On a card in chat |
| The person's own browser | No | [Personal Browser](/capabilities/personal-browser/) |

A Framework [channel](/features/channels/) serves one agent for everyone in it,
so putting this example in Slack takes your own handler that picks the person's
chat. The platform does that for you.

## Validate it

```bash
cargo test -p everruns-personal-agent
```

The tests run offline. They check what is allowed, refused, saved, kept apart and
due, not the model's answers.
