---
title: Roles
description: Decide who may talk to an agent, which tools need a role, and who may approve a held call, using role sets your organization defines.
sidebar:
  order: 95
appliesTo: [platform, cloud]
---

| | |
|---|---|
| **ID** | `roles` |
| **Category** | Safety |
| **Tools** | `roles_current`, `roles_list`, `roles_assign`, `roles_remove` |
| **Dependencies** | None |
| **Risk** | Low |

Roles answer one question: what may *this* person ask the agent to do? An
agent in a busy Slack channel or on a public GitHub repository hears from many
people. With roles, anyone can ask it a question, but only a maintainer can
make it merge, and a held merge waits for a maintainer to approve it.

Roles are separate from organization membership. A role belongs to the person
the agent talks to (their Slack, GitHub or console identity), or to the agent
itself.

## Role sets

An organization defines **role sets**: named lists of roles. Each agent picks
one set, so a support agent and a coding agent can use different sets.

```json
{
  "name": "maintainers",
  "everyone_steers": true,
  "roles": [
    { "name": "maintainer", "can_assign": ["maintainer", "triager"] },
    { "name": "triager",
      "rules": [{ "provider": "slack", "realm": "T0123ABC" }] }
  ]
}
```

| Field | Meaning |
|---|---|
| `everyone_steers` | Anyone may start a turn. When `false`, only people holding a role with `can_steer` (default `true`) may |
| `can_assign` | Roles a holder may give to or take from others |
| `rules` | Everyone with an active identity for this provider and realm holds the role |

In the console, **Identities > Roles** lists the role sets, their roles and
who holds them, and an agent's **Access** tab picks its set, its own roles and
the tools only some roles may use. From the command line, manage sets with
`everruns roles create-set`, `update-set`, `sets` and `delete-set`, and holders
with `everruns roles assign`, `remove`, `holders` and `of` (API:
`/v1/platform/role-sets`). Org admins manage everything; a holder can assign
what their roles allow, also by asking the agent.

## Agent config

```json
{
  "role_set": "maintainers",
  "restrict": [
    { "tools": ["github_merge_*", "github_delete_*"], "roles": ["maintainer"] },
    { "tools": ["shell_*"], "roles": ["maintainer"], "on_miss": "deny" }
  ]
}
```

| Field | Meaning |
|---|---|
| `role_set` | The organization's role set this agent uses |
| `restrict` | Tools (with `*` wildcards) that only some roles may use |
| `on_miss` | `hold` (default): ask someone with the role. `deny`: refuse |
| `manage_tools` | `true` (default) adds the role tools; `false` keeps only `roles_current` |
| `approval_timeout_seconds` | How long a held call waits |

## Whose roles count

The person whose message started the turn. A turn nobody spoke, such as a
schedule or a trigger, acts as the agent itself, with the roles assigned to
the agent. The agent sees who it works for and what is restricted, and the
runtime enforces it: the model cannot pick a different person.

When a call is held, only a one-off approval from someone holding one of the
listed roles lets it run. "Always allow" does not apply to role holds. If the
agent cannot learn the roles, the turn holds none.

Approvals from Slack buttons and the agent API cannot release a role hold
yet; approve from the console.
