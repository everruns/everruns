---
title: Plugin hooks from Agent Plugins 1.1 run in Everruns agents
description: Plugins in Agent Plugins 1.1 format can guard tool calls, add context and keep an agent working, with handlers running in the session's sandboxed shell.
date: 2026-12-17
kind: feature
significance: notable
products: [platform, cloud]
surfaces: [api]
links:
  docs: [/capabilities/plugins/]
---

A plugin can now ship the portable `hooks.json` from Agent Plugins 1.1, and Everruns runs it. This one denies `rm -rf` before the agent's shell sees it:

```bash
#!/bin/bash
# hooks/guard.sh, registered under PreToolUse
if grep -q 'rm -rf'; then
  echo '{"decision":"deny","reason":"Destructive command"}'
fi
```

Handlers read the event on stdin in the session's sandboxed shell, with the plugin's files read-only. They can add context at the start of a conversation, to a message or to a tool result, deny a prompt or tool call, or ask the agent to keep going when it stops. A failing handler is ignored. Plugins with hooks attach like any other plugin. See [Plugins](/capabilities/plugins/#hooks).

Bash hooks from the `user_hooks` capability now also run on data plane v2.
