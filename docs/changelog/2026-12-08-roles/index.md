---
title: Roles decide who can make an agent merge
description: Organizations define role sets; each agent picks one and names the tools that need a role. Anyone can ask, but only a maintainer can merge or approve.
date: 2026-12-08
kind: feature
significance: major
products: [platform, cloud]
surfaces: [agent, api, cli, ui]
links:
  docs: [/capabilities/roles/]
release: "0.55.0"
---

Put an agent in a public Slack channel and it hears from everyone. Until now,
everyone could also make it use every tool it has.

[Roles](/capabilities/roles/) fix that. Your organization defines role sets,
such as `maintainer`, and gives them to people (or to a whole Slack workspace
with one rule). Each agent picks a set and lists the tools that need a role:

```json
{
  "role_set": "maintainers",
  "restrict": [
    {
      "tools": [
        "github_merge_*"
      ],
      "roles": [
        "maintainer"
      ]
    }
  ]
}
```

Anyone can ask the agent about a failing build, but a visitor's merge waits
until a maintainer approves it. "Always allow" doesn't get past a role, and a
scheduled run uses the agent's own roles. Maintainers can hand out roles by
asking the agent, or in the console under Identities > Roles.
