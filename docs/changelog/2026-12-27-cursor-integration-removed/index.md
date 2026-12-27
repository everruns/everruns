---
title: "Cursor Cloud Agents integration removed"
description: "The Cursor capability, its cursor_* tools, the Cursor connection, the Cursor Agent Manager example and the Framework cursor feature are removed."
date: 2026-12-27
kind: breaking
significance: minor
products: [platform, framework]
surfaces: [ui, api, code]
links:
  docs: [/integrations/, /framework/native-services/]
---

The integration that launched Cursor Cloud Agents from an Everruns agent is
removed: the `cursor` capability and its `cursor_*` tools, the Cursor entry in
**Settings > Connections**, and the Cursor Agent Manager example. The
[integrations catalog](/integrations/) lists what remains.

An agent that still has the `cursor` capability cannot start new sessions until
you remove it from the agent. Saved Cursor connections stay in the database,
encrypted and unused. Cursor as an MCP client of Everruns is unaffected.

In the Framework, the `cursor` Cargo feature and `AgentBuilder::cursor` are gone.
[Native services](/framework/native-services/) covers Browserless and E2B:

```diff
- everruns = { version = "0.55", features = ["cursor", "browserless"] }
+ everruns = { version = "0.55", features = ["browserless"] }
```
