---
title: agentd Examples
description: Three working examples showing how to use agentd standalone with your own app, private client-side tools, or a custom Rust binary.
sidebar:
  label: Overview
---

Three runnable examples show the main ways applications embed or talk to `agentd`
with no control plane, database, or separate UI:

| Example | Language | What it demonstrates |
| --- | --- | --- |
| [Multi-tenant controller](/agentd/examples/controller/) | Python (stdlib) | Push model keys and agents from JSON files, give each customer a namespace, label sessions, aggregate cost from `/v1/stream`, and close a namespace over its limit. |
| [Client-side tools](/agentd/examples/client-tools/) | Python (stdlib) | Keep private business data inside your app. Declare `client_side` tools on an agent, watch for `tool.call_requested` events, run the tool locally, and resume turns via `/tool-results`. |
| [Custom Rust binary](/agentd/examples/custom-binary/) | Rust | Embed `agentd` as a library with `StandardHost` so custom model providers and native tools live inside your own binary across `serve`, `node`, and `executor`. |

Every example runs against a real LLM (`gpt-6-luna` or `gpt-6.2-sol`) and works
against either a single-process `agentd serve --dev` install or a multi-node
cluster with API keys.

## Which pattern should you pick?

- **Start with [Multi-tenant controller](/agentd/examples/controller/)** if your
  backend speaks HTTP in any language and you want `agentd` to own sessions,
  retries, and spend enforcement while your app owns users and billing.
- **Add [Client-side tools](/agentd/examples/client-tools/)** when agents need to
  read or mutate state inside your app without exposing internal databases or
  credentials to `agentd`.
- **Use [Custom Rust binary](/agentd/examples/custom-binary/)** if you are
  already writing Rust and want to ship one self-contained daemon with built-in
  tools and provider credentials compiled into your host.
