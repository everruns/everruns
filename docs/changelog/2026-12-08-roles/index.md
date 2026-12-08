---
title: Roles decide who can make an agent merge
description: Organizations define role sets; each agent picks one and names the tools that need a role. Anyone can ask, but only a maintainer can merge or approve.
date: 2026-12-08
kind: feature
significance: major
products: [platform, cloud]
surfaces: [agent, api, cli]
links:
  docs: [/capabilities/roles/]
---

Put an agent in a public Slack channel or on an open GitHub repository and it
hears from everyone. Until now, everyone could also make it do everything its
tools allow.

[Roles](/capabilities/roles/) fix that. Your organization defines role sets,
like `maintainer` and `triager`, and gives them to people (or to everyone in a
Slack workspace with one rule). Each agent picks a set and lists the tools that
need a role:

```json
{
  "role_set": "maintainers",
  "restrict": [{ "tools": ["github_merge_*"], "roles": ["maintainer"] }]
}
```

Now anyone can ask the agent to look into a failing build, but when a visitor
asks it to merge, the call waits until a maintainer approves it. An "always
allow" doesn't sneak past a role, and a scheduled run acts with the agent's own
roles. The agent sees who it is working for, so it can tell the visitor why it
is waiting. Maintainers can hand out roles by asking the agent, limited to the
roles theirs allow. A role set can also stop people without a role from
talking to the agent at all.
