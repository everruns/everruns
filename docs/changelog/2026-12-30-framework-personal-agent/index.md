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

Tell your agent how you like your standup written, once. It shows you the skill,
you allow it, and from then on "my standup" is enough, in every conversation you
have with it. Colleagues who use the same agent don't get it.

Plugins work the same way. Ask what there is, pick one, and its skills, MCP
servers and tools are yours to keep. People choose only from plugins an admin
[approved](/capabilities/plugins/), and only on agents whose owner turned
`plugins` on in [Self-Setup](/capabilities/self-setup/).

## Run one in your terminal

Tell it to add an MCP server, answer you in two lines, or check a page every
weekday at 8. It asks, you say yes, and it is there from your next message.
Whoever talks to it next starts from the plain agent, with none of what you added.

```bash
export OPENAI_API_KEY="your-key"
cargo run -p everruns-personal-agent
```

The [example](/framework/examples/personal-agent/) runs on the Framework with
Bashkit as its shell, and keeps each person in a folder of their own. No server
is involved.

For Slack, import the
[personal-agent package](https://github.com/everruns/everruns/tree/main/examples/agents/personal-agent).
Its README goes from an empty machine to a conversation you can show someone,
including one where the agent works in your own browser.

A plugin's skills now reach agents built with `AgentBuilder::plugin`. Before,
`skills` could not find them.

Agents that search the web no longer leave stray source markers, such as
`cite:turn1view0`, in the messages they send to Slack.

An agent that opens a page in a browser is now told that opening is not reading,
so its answer comes from that page and not from an older copy in a web search.
