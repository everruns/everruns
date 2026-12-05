---
title: Start here
description: Choose how you run Everruns, the Framework, a self-hosted Platform, or Everruns Demo, and go to the right first page.
sidebar:
  label: Start here
---

Everruns is a durable agentic harness engine built on Rust. You can use it in
three ways. They run the same agent model (agents, sessions, capabilities,
events) and differ in what you operate.

![One agent, three places to run it: the Framework embeds the everruns crate in your Rust process, the self-hosted Platform runs the control plane, the agentd data plane and PostgreSQL on your infrastructure, and Everruns Demo is the same Platform hosted at app.everruns.com. The self-hosted Platform and Demo share one API: REST, SDKs, CLI, UI and MCP.](../images/concepts/run-modes.svg)

| | Framework | Self-hosted | Everruns Demo |
|---|---|---|---|
| **For** | Rust developers who want agents inside their own application | Teams that need the full Platform on their own infrastructure | Anyone who wants the Platform without operating it |
| **You operate** | Your application process. No server, database, or worker | The Platform: API server, agentd, PostgreSQL, UI | Nothing. Everruns runs the Platform at [app.everruns.com](https://app.everruns.com) |
| **You talk to it through** | The `everruns` Rust crate, in process | The REST API, SDKs, CLI, UI, and MCP | The REST API, SDKs, CLI, UI, and MCP |
| **Cost** | Free and open source (MIT). You pay your model provider | Free and open source (MIT). You pay for your infrastructure and model providers | Available promotional credit for built-in models, or your own provider keys. No credit purchases or top-ups |
| **First page** | [Framework quickstart](/framework/quickstart/) | [On your machine](/getting-started/run-locally/), [Docker Compose](/getting-started/docker-compose/) or [Kubernetes](/getting-started/kubernetes/) | [Everruns Demo quickstart](/getting-started/cloud/) |

Pages across these docs carry an **Applies to** row under the title that names
which of the three the page covers.

:::tip[Set it up with your agent]
Give your coding agent the Everruns skill, then ask it to install Everruns or
build with the Framework. It covers all three ways.

```bash
npx skills add everruns/everruns
```

More options: [Use in AI Tools](/getting-started/use-in-ai-tools/).
:::

## Framework

Embed agents in a Rust process with the `everruns` crate. The agent runs inside
your application, so there is nothing else to deploy. Bring a model provider
key.

```rust
let agent = Agent::builder().instructions("Be concise.")
    .provider(OpenAI::from_env()?).model("gpt-6.2-sol").build()?;
let session = Engine::new().create(agent);
println!("{}", session.send_and_wait("Say hello.").await?.response);
```

Next: [Framework quickstart](/framework/quickstart/), which sets up the crate
and runs this program end to end.

## Self-hosted

Run the full Platform on infrastructure you control: the API server,
[agentd](/sre/agentd/) (the data plane that holds and runs sessions), PostgreSQL,
and the management UI. Use it when you need remote clients, multi-tenant
organizations, or durable execution that survives a process restart, and want to keep the deployment and data in your own environment.

```bash
brew install everruns/tap/everruns
everruns docker up     # UI and API on http://localhost:9300
```

Pick the page for where it runs:

- [On your machine](/getting-started/run-locally/): `everruns docker up` asks a
  few questions, starts the Platform in Docker and signs the CLI in.
- [Docker Compose](/getting-started/docker-compose/): the same stack set up by
  hand on a server.
- [Kubernetes](/getting-started/kubernetes/): the official Helm chart, with your
  own PostgreSQL and workers that can scale on queue depth.

Operators continue with [Environment variables](/sre/environment-variables/).

## Everruns Demo

Use the Platform at [app.everruns.com](https://app.everruns.com) without running
it. Explore the hosted demo with available promotional credit for built-in models,
or connect your own provider keys. Credit purchases and top-ups are unavailable.

```bash
everruns login
SESSION=$(everruns sessions create -q)
everruns chat --session "$SESSION" "Say hello."
```

Next: [Everruns Demo quickstart](/getting-started/cloud/), which covers sign-up,
tokens, the SDK, CLI and AI-tool setup, and how credit works.

## After the first page

- [Concepts](/getting-started/concepts/): agents, sessions, harnesses,
  capabilities, and events.
- [Use in AI Tools](/getting-started/use-in-ai-tools/): give Claude Code,
  Codex, Cursor or Gemini CLI the Everruns skill.
- [Build your first agent](/tutorials/building-agents-using-sdk/): a guided SDK
  lesson for the self-hosted Platform or Everruns Demo.
- [Capabilities](/capabilities/): the tools an agent can use, each marked with
  where it is available.
