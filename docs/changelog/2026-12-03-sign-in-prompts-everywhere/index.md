---
title: Sign-in and secret prompts reach Work Chat, Slack and MCP clients
description: When an MCP server needs a sign-in or the agent asks for a secret, published chats, Slack and MCP clients now offer the step instead of a dead end.
date: 2026-12-03
kind: improvement
significance: notable
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui, api]
links:
  docs: [/features/user-mcp-servers/]
visual: Published Work Chat with the Connect card under the agent reply and the password field for a secret question; crop to the two cards
---

An MCP server that needs someone to sign in used to show a Connect card only
in the console. Elsewhere the agent repeated an internal id, and on data plane
v2 a server acting as you lost its tools without a word. Now every surface
offers the step: a published Work Chat or Application shows **Connect**, Slack
posts a button to the right page, and the agent names the server in plain
words. A secret the agent asks for in Work Chat goes into a password field and
is stored encrypted; the agent sees only its name.

**In the API**, `session_get_status` reports what the person must do:

```json
{
  "sign_in_needed": [
    {
      "server": "Linear",
      "subject": "user",
      "provider": "mcp_oauth_8f1c",
      "url": "https://app.example.com/settings/connections"
    }
  ]
}
```

See [User MCP servers](/features/user-mcp-servers/).
