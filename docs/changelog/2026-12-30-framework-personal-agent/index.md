---
title: "A personal agent you can run from your terminal"
description: "A Framework example where each person adds rules, MCP servers and schedules by asking in chat, and allows each one. The Slack version has a guide too."
date: 2026-12-30
kind: feature
significance: notable
products: [framework, platform]
surfaces: [code, agent]
links:
  docs: [/framework/examples/personal-agent/, /capabilities/self-setup/]
---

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

Agents that search the web no longer leave stray source markers, such as
`cite:turn1view0`, in the messages they send to Slack.

An agent that opens a page in a browser is now told that opening is not reading,
so its answer comes from that page and not from an older copy in a web search.
