---
title: Start here
description: Choose how you run Everruns (Framework, agentd, self-hosted Platform, or Everruns Demo) and go to the right first page.
sidebar:
  label: Start here
---

Everruns is a durable agentic harness engine built on Rust. You can run it in
four ways. They share the same agent model (agents, sessions, capabilities,
events) and differ in how much infrastructure you operate.

![One agent, four places to run it: the Framework embeds the everruns crate in your Rust process; agentd runs standalone as a durable session backend over HTTP and SSE; the self-hosted Platform adds the control plane, PostgreSQL, channels, and UI on top of agentd; and Everruns Demo is the same Platform hosted at app.everruns.com.](../images/concepts/run-modes.svg)

| | Framework | `agentd` | Self-hosted Platform | Everruns Demo |
|---|---|---|---|---|
| **For** | Rust developers embedding agents inside their own binary | Teams building their own app/auth/UI who want a durable agent backend | Teams that want multi-tenant orgs, channels, and an operator UI on their own infrastructure | Anyone who wants to try the Platform without operating it |
| **You operate** | Your application process. No server, database, or daemon | One `agentd` binary (or 3-node Raft shards + executors + S3 for HA) | Control plane (API server, PostgreSQL, UI) + `agentd` data plane | Nothing. Everruns runs the Platform at [app.everruns.com](https://app.everruns.com) |
| **You talk to it through** | The `everruns` Rust crate, in process | HTTP API, SSE stream, and `agentd` CLI | The REST API, SDKs, CLI, UI, and MCP | The REST API, SDKs, CLI, UI, and MCP |
| **Cost** | Free and open source (MIT). You pay your model provider | Free and open source (MIT). You pay for your infrastructure and model providers | Free and open source (MIT). You pay for your infrastructure and model providers | Available promotional credit for built-in models, or your own provider keys. No credit purchases or top-ups |
| **First page** | [Framework quickstart](/framework/quickstart/) | [agentd overview](/agentd/) & [quickstart](/agentd/quickstart/) | [On your machine](/getting-started/run-locally/), [Docker Compose](/getting-started/docker-compose/), or [Kubernetes](/getting-started/kubernetes/) | [Everruns Demo quickstart](/getting-started/cloud/) |

Pages across the Platform docs carry an **Applies to** row under the title that
names which targets a feature covers.

:::tip[Set it up with your agent]
Give your coding agent the Everruns skill, then ask it to install Everruns or
build with the Framework.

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

## agentd

Run `agentd` on its own as a durable backend for your own application, the way
you run a database. Push agent definitions and model keys in, create labeled
sessions, send messages, and read one ordered stream of events, usage, and cost
out. No users, organizations, UI, or billing: your app owns identity and
policy, and `agentd` handles durable execution, spend caps, and crash recovery.

```bash
agentd serve --dev --data ./agentd-data
```

Next: [agentd overview](/agentd/) and [agentd quickstart](/agentd/quickstart/).

## Self-hosted Platform

Run the full Platform on infrastructure you control: the API server,
[agentd](/agentd/) (the data plane that holds and runs sessions), PostgreSQL,
and the management UI. Use it when you need multi-tenant organizations, user
auth, Slack/webhook/schedule channels, and an operator console in your own
environment.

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
  own PostgreSQL and scalable `agentd` shards and executors.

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
