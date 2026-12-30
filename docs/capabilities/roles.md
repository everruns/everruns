---
title: Roles
description: Decide who may talk to an agent, which tools need a role, and who may approve a held call, using role sets your organization defines.
sidebar:
  order: 95
appliesTo: [platform]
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
    { "name": "maintainer",
      "can_assign": ["maintainer", "triager"],
      "can_approve": [{ "permission": "github.*", "up_to": "chat" }] },
    { "name": "triager",
      "rules": [{ "provider": "slack", "realm": "T0123ABC" }] }
  ]
}
```

| Field | Meaning |
|---|---|
| `everyone_steers` | Anyone may start a turn. When `false`, only people holding a role with `can_steer` (default `true`) may |
| `can_assign` | Roles a holder may give to or take from others |
| `can_approve` | [Permissions](/capabilities/permissions/) a holder may allow when the agent asks, and for up to how long: `once` (default), `chat` or `always` |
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
| `restrict` | Tools or permissions (with `*` wildcards) that only some roles may use |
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

## Who may approve

When the agent asks for a [permission](/capabilities/permissions/) on its own
account and a role in its set lists that permission in `can_approve`, only
holders of such a role can allow it. The person who asked sees who the request
waits for. If no role lists it, any member of the organization who uses the
agent can allow it once or for the chat.

An approval covers the person who asked, not their whole role. Someone with
several roles gets the longest time any of them allows. A role never lets
someone answer for another person's account, and an agent that holds a role
still cannot approve anything.

Taking a role away stops new approvals. What that person allowed before stays
until someone revokes it on the agent's **Access** tab.

An answer in Slack or over the agent API counts when that person's account is
linked to a member of your organization.
