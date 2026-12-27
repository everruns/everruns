---
title: Worker Harness
description: The harness for agents that do work, with files, a shell, the web, skills and memory.
---

Worker inherits [Base](/built-ins/harnesses/base/) and adds what a working agent needs: session
files, project instructions (`AGENTS.md`), session tools, the `/btw` side question, agent memory and [Dreaming](/features/dreaming/),
durable and distilled tool output, skills, todo lists, task controls,
[Web Search](/capabilities/web-search/) on the organization's default provider, Web Fetch,
[Image Generation](/capabilities/image-generation/) on the organization's default image model, and a shell.

Choose it for research, triage, integration, data and automation agents, and for any agent that
reads and writes files.

## Where the shell runs

The shell is not a harness choice. Worker runs the same way everywhere, and the Agent's sandbox
policy decides where commands execute:

- With no sandbox policy, Worker runs the managed Bashkit Virtual Workspace: a durable virtual
  filesystem and a Bash-like shell that need no sandbox provider. It cannot install native packages,
  start processes or servers, open ports or attach a terminal.
- With an Agent [sandbox policy](/features/sandbox-templates/) that names a container or a managed
  provider such as Daytona, E2B or Modal, the sandbox's own shell replaces the Bashkit shell.

Worker does not start other agents on its own. Add [Spawn agents](/capabilities/spawn-agents/) for
one-off calls or [Threads](/capabilities/threads/) for followed work to the agent that needs it; an
agent uses one or the other, never both.

Secret and KV tools, organization memory mounts and session scheduling remain opt-in. Recurring
agent execution is configured with Agent Triggers.

Members cannot assign Worker themselves, because it includes the high-risk shell and Web Fetch
capabilities. Organization admins can.

Choose `worker` with the API's `harness` field or the CLI's `--harness` option.

```rust
let harness = everruns::Harness::worker();
```

Framework constructors load the same capability data as the hosted presets. Enable the host integrations required by the tools you use; a preset does not compile optional integrations into your application. Delegation also needs a host with subagent and task backends. The default in-memory framework host does not supply these services; unregistered capability references remain inert.

For software work on GitHub repositories, use [Coding](/built-ins/harnesses/coding/), which builds
on Worker. See [Harnesses](/features/harnesses/) for selection and inheritance.
