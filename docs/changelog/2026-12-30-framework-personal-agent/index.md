---
title: "Teach your personal agent a skill, or give it a plugin"
description: "Each person can now save skills and add approved plugins by asking in chat, and keep them. There is a Framework version to run in your terminal."
date: 2026-12-30
kind: feature
significance: notable
products: [framework, platform]
surfaces: [code, agent]
links:
  docs: [/framework/examples/personal-agent/, /capabilities/self-setup/]
---

Tell your agent once how you like your standup written. It shows you the skill,
you allow it, and from then on "my standup" is enough, in every conversation you
have with it. Colleagues who use the same agent don't get it.

Plugins work the same way: pick one that an admin
[approved](/capabilities/plugins/), and its skills, MCP servers and tools are
yours. The agent's owner turns this on in
[Self-Setup](/capabilities/self-setup/).

To try it in your terminal, without a server, run the
[Framework example](/framework/examples/personal-agent/):

```bash
export OPENAI_API_KEY="your-key"
cargo run -p everruns-personal-agent
```

It asks before it adds a skill, an MCP server or a schedule, and keeps each
person in their own folder. In your own agent, a plugin's skills now reach the
`skills` capability, which could not find them before:

```rust
use everruns::Agent;

# fn demo() -> Result<(), Box<dyn std::error::Error>> {
let agent = Agent::builder()
    .name("personal-agent")
    .capability("skills")
    .plugin("plugins/standup")?;
# let _ = agent;
# Ok(())
# }
```

For Slack, import the
[personal-agent package](https://github.com/everruns/everruns/tree/main/examples/agents/personal-agent).
