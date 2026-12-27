---
title: A2A
description: Delegate work to remote A2A agents from a Framework app.
---

[A2A](https://a2a-protocol.org) is an open protocol for agents to call each
other over HTTP: a JSON-RPC endpoint plus a public Agent Card that says what the
agent is and how to reach it. Use the [Platform A2A channel](/features/a2a/) to expose an agent.

## Call remote A2A agents

Turn on the feature and add the capability, listing the agents your agent may
call:

```toml
[dependencies]
everruns = { version = "*", features = ["a2a", "local", "openai"] }
```

```rust
use everruns::{Agent, CapabilityRef, Engine, LocalConfig, OpenAI};
use serde_json::json;

let agent = Agent::builder()
    .name("writer")
    .instructions(
        "Before writing, ask the `researcher` agent for notes with `spawn_agent` \
         (agent `researcher`, wait `true`). Then write one paragraph from its notes.",
    )
    .provider(OpenAI::from_env()?)
    .model("gpt-6.2-sol")
    .capability(CapabilityRef::new("a2a_agent_delegation").config(json!({
        "agents": [{
            "id": "researcher",
            "name": "Researcher",
            "description": "Researches a topic and answers with short factual notes.",
            "base_url": "https://agents.example.com/v1/channels/researcher/a2a"
        }]
    })))
    // Delegated runs are recorded in session storage.
    .local(LocalConfig::new("./writer-state"))
    .build()?;

let session = Engine::new().create(agent);
```

The model sees one `spawn_agent` tool and passes the remote agent's `id` or
name as `agent`. It can only reach the agents in `agents`; it never supplies a
URL.

- `base_url` is where the Agent Card is resolved
  (`{base_url}/.well-known/agent-card.json`).
- `wait: true` waits for the remote task and returns its reply as the tool
  result. Without it, the call returns a `task_id` at once and wakes the
  session when the remote task finishes.
- `result_schema` on `spawn_agent` requires a structured result and validates
  the remote agent's first data part against it.
- URLs are checked before each call: localhost, private ranges, and metadata
  addresses are refused, resolved addresses are pinned, and redirects are not
  followed. Set `"allow_local_urls": true` on an agent entry only while
  developing against a server on your machine under `DEPLOYMENT_GRADE=dev`.

The remote agent can be anything that speaks A2A 1.0: an Everruns
A2A endpoint, or another vendor's agent.

## See also

- [A2A](/features/a2a/), the Everruns A2A endpoint and the hosted delegation
  capability.
- [Serve AG-UI](/framework/ag-ui/), the protocol for agent-to-UI rather than
  agent-to-agent.
