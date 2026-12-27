---
title: Coding Harness
description: Worker plus repositories, GitHub, language servers and code navigation, on a full sandbox.
---

**Coding** inherits [Worker](/built-ins/harnesses/worker/) and adds what an agent needs for software
work on one or several GitHub repositories. It is built in; there is nothing to adopt.

It adds:

- a coding system prompt with the working habits for changing code
- [Repositories](/capabilities/repositories/): a set of repositories per session, with a work branch
- [GitHub](/capabilities/github/) with pull requests allowed, and GitHub Scout for read-only research
- [Spawn agents](/capabilities/spawn-agents/), so the agent can start a copy of itself for a subtask
- [code navigation](/capabilities/code-navigation/): language servers, structural search and edit,
  and a repository map

## Requires a full sandbox

Coding needs real processes, packages and builds. Creating a session on it fails unless the Agent's
[sandbox policy](/features/sandbox-templates/) names a container or a managed provider such as
Daytona, E2B or Modal. A policy that only allows Bashkit is rejected, and the session never falls
back to Bashkit quietly.

In the Framework, `Harness::coding()` needs an Environment that provides native processes.

Members cannot assign Coding themselves, because it inherits Worker's high-risk shell and Web Fetch
capabilities. Organization admins can.

Choose `coding` with the API's `harness` field or the CLI's `--harness` option.

```rust
let harness = everruns::Harness::coding();
```

See [Harnesses](/features/harnesses/) for selection and inheritance.
