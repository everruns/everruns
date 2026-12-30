---
type: Decision
title: "Personal agents: a shared base with one layer per person"
description: "An agent people shape in chat keeps its definition; each person's schedules, instructions, skills, scripts, repositories, plugins, capabilities and MCP servers belong to that person and apply only to conversations they are alone in."
tags:
  - everruns
  - agents
  - identity
  - personal
---

# Personal agents: a shared base with one layer per person

Status: accepted 2026-12-30 (owner). Public docs: `docs/capabilities/self-setup.md`.

## Problem

A personal agent (Muse or Dot-like) extends itself when asked: it adds MCP
servers, schedules, instructions and capabilities. Letting it edit its own
agent gives every person who talks to it the power to change it for everyone,
and needs the right to manage agents, which a Slack member does not have.

## Decision

The agent is a **starter base** its owner writes. What a person changes by
talking to it is bound to that **person** (an actor, so no Everruns account is
needed) and to that agent. The `self_setup` tools never write the agent.

| What | Where it lives | Runs as |
|---|---|---|
| Instructions, capabilities, skills, scripts | `agent_personal_setups` | n/a, a config layer over the agent |
| Repositories | the same row | the person, with their GitHub sign-in |
| Plugins | a ref in the same row; the install stays the organization's | n/a, the same layer |
| Schedules | `agent_triggers` with `owner_actor_id` | the person, unattended |
| MCP servers | the person's own list ([user MCP servers](../integrations/user-mcp-servers.md)) | the person |
| Memory | the `user` store ([memory](memory.md)) | the person |
| Browser | the person's machine ([personal browser](../integrations/personal-browser.md)) | the person |

Owners keep the model, sandbox, budgets, permissions and guardrails: they
decide cost and what the agent may do.

## Rules

- **The layer applies only while one person is in the session.** When a second
  one joins, the session is rebuilt from the base before their message is read,
  and self-setup is refused there. Source: `domains/data_plane/personal.rs`.
- **The owner's limits are read when the layer is built**, not when it was
  saved. Taking a capability off the list reaches setups saved earlier.
- **A failed rebuild fails the message.** Running with someone else's layer, or
  without knowing, is worse than an error.
- **Protected capabilities can never be on the owner's list**: those that decide
  what the agent may do (`PROTECTED_CAPABILITIES`).
- **Skills are read, never copied.** The layer lists what each skill is for and
  the control plane serves the text on request, so nothing of a person's stays in
  a workspace someone else can join. Skills from their plugins are read the same way.
- **A person's scripts are data in their row, not the agent's scripts.** The data
  plane asks for the list on every turn, and the control plane adds the person's
  while they are alone. Making them agent scripts would show them to everyone who
  manages the agent and need the right to manage it. The agent's own script wins
  on a name, and calls made from one pass the same checks as any other call.
- **A person's repositories need no sandbox.** Reading, editing and pushing code
  works on session files with the token kept in the control plane, which is also
  the only place a person's own GitHub sign-in may be used (TM-GITHUB-009). The
  row becomes the ordinary `repositories` and `github` capabilities acting as the
  person; the agent's own ones win. Nothing is copied until the work needs it.
  In Slack the sign-in works in direct messages only, since a channel can have
  readers who may not see the code ([bound secrets](../security/bound-secrets.md)).
- **A sandbox is started for a job, never for the agent.** Bashkit stays the
  shell. An owner who lists `sandbox_fleet` lets a person turn on sandboxes that
  the agent creates, copies session files into and deletes. Code goes in as files
  (`sandbox_copy_in`), so the GitHub sign-in stays out of it, and the edits that
  get pushed are the ones in the session, not whatever ran in the sandbox.
- **A person picks from approved plugins, never installs one.** What an
  organization runs stays an admin's decision. A plugin that turns on a protected
  capability is refused, and one that was disabled or no longer builds is left
  out of the next message's session instead of failing it. This differs from
  `load_plugin`, which gives a plugin to one chat and keeps nothing.
- **An unattended turn changes nothing.** A person's schedule runs as them, so
  their MCP servers work, but its text and what it reads cannot change the
  setup or the MCP server list. The run is recorded as unattended. When it fires
  into a turn the person started, that whole turn counts as unattended from
  then on; their next message starts a clean one.
- **Personal schedules are not the agent's triggers.** Agent-level listings and
  commands leave them out. They answer in the person's Slack direct messages,
  or in a session of their own outside channels.

## Who is speaking in Slack

A channel records the speaker as the turn's person only for agents that use
[roles](roles.md) or carry a person-bound capability (`user_mcp`, `self_setup`,
`personal_browser`). It is not recorded for every agent: a connection lookup
with a person uses that person's connections and never falls back to the
agent's service login, so recording it everywhere would take away the shared
GitHub login of agents such as a repository maintainer.

## Rejected

- **The agent edits itself.** One person's wish would change everyone's agent.
- **One agent copy per person.** Improvements to the base would not reach the
  copies, and each copy would need its own Slack app.
