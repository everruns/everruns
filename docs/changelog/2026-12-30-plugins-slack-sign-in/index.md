---
title: "Agents with plugins start again, and Slack shows the sign-in button"
description: "An agent with an attached plugin could not start a conversation, and a tool that needed a sign-in left people in Slack without a way to connect."
date: 2026-12-30
kind: fix
significance: minor
products: [platform]
surfaces: [agent]
links:
  docs: [/capabilities/slack/, /capabilities/user-mcp-servers/]
---

Starting a conversation with an agent that had an approved plugin attached
failed with a 409. It works again, and a plugin's MCP server keeps the sign-in
it was installed with.

When a tool stops because someone is not signed in, for example to one of
[their own MCP servers](/capabilities/user-mcp-servers/), the agent's reply in
[Slack](/capabilities/slack/) now carries a **Connect account** button. It opens
Connections in Everruns; sign in there and ask again. Before, the agent could
only describe the way.

Agents that search the web no longer leave stray source markers, such as
`cite:turn1view0`, in the messages they send to Slack.
