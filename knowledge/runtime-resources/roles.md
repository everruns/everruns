---
type: Specification
title: "Roles"
description: "Org role sets on actors and agents: who may steer an agent, use restricted tools, approve held calls, and assign roles."
tags:
  - everruns
  - runtime-resources
  - security
---
# Roles

Roles say what a person may ask an agent to do. They replace the "trusted
people" tiers once proposed for hostile-input protection with one generic
mechanism.

## Decisions (user, 2026-12-08)

- Roles belong to actors (the runtime accounts of [Virtual Users](virtual-users.md))
  and to agents' own identities. They never touch org membership or the
  console's management roles.
- An org defines several **role sets**. Each agent picks one by name in its
  `roles` capability config, so two agents can treat the same people
  differently.
- Which tools need which role is per agent and dynamic (capability config),
  not an org-wide rule.
- The person whose role counts is the turn's own: the speaker whose message
  started the turn. A turn nobody spoke (schedule, trigger, wake-up) acts as
  the agent itself, with the roles assigned to the agent.
- Roles are both shown to the model (system prompt, `roles_current`) and
  enforced by the runtime. The model never chooses who it acts for.
- Roles are recursive: a role lists which roles its holders may assign or
  remove.

## Model

| Concept | Meaning |
|---|---|
| Role set | Named, org-scoped list of roles plus `everyone_steers` |
| Role | Name, `can_steer`, `can_assign` (roles in the same set), `can_approve` ([permissions](../execution/permissions.md) and the longest they may be allowed for) |
| Assignment | One role held by one actor or one agent; revoking keeps the row |
| Rule | Role held by anyone with an active binding for a provider and realm (for example a Slack workspace) |

Storage is in `crates/server/migrations/20261209022815_roles.sql`; the
domain is `crates/server/src/domains/roles/`. Nothing is purged: archived sets
and revoked assignments stay as history (DATA RULE).

## Grants

- **Steer**: whether a message from this person starts a turn at all. Checked
  on console messages and on channel ingress (`roles::steer`); a refusal is
  policy `role.steer` (HTTP 403). Allowed when the set says
  `everyone_steers` or any held role has `can_steer`.
- **Use restricted tools**: the `roles` capability's `restrict` entries. A call
  by someone without a listed role is held for a holder (`on_miss: hold`,
  default) or refused (`deny`). Overlapping entries intersect their roles; any
  `deny` makes the miss a refusal.
- **Approve**: a held call carries risk `role:<A>|<B>`. Only a one-off answer
  from a person who holds one of those roles releases it. "Always" answers are
  refused for these calls and earlier "always" answers do not count, so a
  standing approval cannot bypass a role.
- **Approve permissions**: when the agent asks for a
  [permission](../execution/permissions.md) on its own account and a role lists
  it in `can_approve`, only holders of such a role may allow it, up to the
  longest any of their roles names (default once). When no role lists it, any
  member who uses the agent may, once or for the chat. A yes covers the person
  who asked, never their role. Roles never let anyone answer for another
  person's account, and an agent holding a role approves nothing.
- **Assign roles**: `roles_assign` / `roles_remove` (model tools) and the
  management API, limited to roles the actor's held roles list in
  `can_assign`. `roles_assign` is itself a permission (`roles.assign`, once
  only): when the turn's person may not give the role, someone who may is asked.
  Org admins manage role sets and assignments in the API.

## Request path

The runtime asks `UserConnectionResolver::roles` with the turn's session and
input message. Workers reach it through the `worker_roles` command; agentd
forwards it as the injected `roles` credential call, which the control plane
answers after recording the turn (`person: true`). The answer is computed from
`runtime_invocations` (the speaker) and the agent's assignments. When no answer
arrives the turn holds no roles: fail closed.

Approvers are checked by user: the control plane requires org membership and
uses the member's own actor. v1 approvals take the console user; data plane v2
approvals take the verified org-token subject, sent to the shard with the
`SubmitApprovals` command.

## Known limits

- Slack, AG-UI and agent API answers count for the Everruns user linked to the
  person who answered; an unlinked person can only refuse.
- Losing a role leaves the grants that person gave; they stay until revoked.
- The steer gate reads the agent's own capability config, not session-level
  overrides.
- Agent-to-agent delegation has no role setting yet: a child session answers
  from its own turn records. A configurable inherit-or-own setting is a
  follow-up.
- Console: Identities (route `/identities`, tabs Actors and Roles) and the
  agent page's Access tab, which writes the `roles` and `permissions`
  capability config and lists what people allowed. Actor
  cards show assigned roles only; a rule-given role shows where the actor's
  bindings are known (`list_holder_roles`). `list_role_holders` backs the
  per-set holder lists.
