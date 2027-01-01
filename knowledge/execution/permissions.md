---
type: Specification
title: "Permissions"
description: "One schema for what an agent may do alone, what it asks a person for in chat, who may allow it and for how long, and how that is recorded and taken back."
tags:
  - everruns
  - execution
  - capabilities
  - safety
  - security
---

# Permissions

Status: implemented (2026-12-29). Design approved by the owner the same day.

## Purpose

An agent often stops at something its owner did not switch on: merging a pull
request, adding an MCP server, giving someone a role. Before, each of these had
its own switch, and the person in the chat could only go and find it. A
permission lets the agent ask in the chat, and lets the person who may decide
allow it there, for as long as they choose.

Every such action goes through one schema, whatever capability it comes from.

## Words

| Word | Meaning |
|---|---|
| Permission | A named action (`github.pull_request.merge`) a capability declares on its tool in code |
| Group | Several permissions allowed together (`mcp.manage`). A grant keeps the list as it was, so an action added to a group later asks again |
| Setting | What applies to a permission for an agent: `allow`, `auto`, `ask` or `never`, and the longest a person may allow it for |
| Request | What a person is asked. Written by the platform; only `reason` is the agent's |
| Grant | What a person allowed: once, for this chat, or always. A separate record, never an edit of the agent |

## Sources of truth

- [`crates/contracts/src/permissions/mod.rs`](../../crates/contracts/src/permissions/mod.rs):
  names, settings, requests, grants and the question a runtime asks its control
  plane.
- [`crates/core/src/builtins/permissions/mod.rs`](../../crates/core/src/builtins/permissions/mod.rs):
  the `permissions` capability, its gate and `request_permission`.
- [`crates/server/src/domains/permissions/mod.rs`](../../crates/server/src/domains/permissions/mod.rs):
  stored grants, who may approve, and the list and revoke commands.
- [`crates/core/src/session_commands/approval_outcome.rs`](../../crates/core/src/session_commands/approval_outcome.rs):
  what an answer leaves behind for the retried call.

## How a call is decided

In this order; the first that applies wins.

1. The setting is `never`: refused. Nobody can allow it from a chat.
2. A [role](../runtime-resources/roles.md) restriction the person does not meet:
   held for someone with the role, or refused.
3. The setting is `allow`, or a live grant covers the action and its target: it
   runs.
4. The setting is `auto`: the [reviewer](tool-approval.md#auto-mode) decides and
   hands unclear calls to a person. A reviewer never lets an agent gain
   something it did not have.
5. A person is asked.

A setting names a permission, a group, or a pattern ending in `.*`. An exact
name beats a group, and a group beats a pattern. When an organization and an
agent both say something, the more careful one applies. Without a setting, the
default the capability declares applies, which is `ask` for anything sensitive.

A tool that declares nothing goes by `tool.<name>`, or `mcp.<server>.<tool>` for
an MCP server's tool, and keeps following [Tool Approval](tool-approval.md)
unless a setting names it. An MCP tool whose `_meta` says
`anthropic/requiresUserInteraction` is asked about on every call: no reviewer
and no longer answer stands in, and `never` still refuses.

## Asking

The gate asks when the agent makes the call. The agent can also ask ahead of
time with `request_permission`, for example once for a group before several
changes. A typed "yes" in the chat is not an answer: only the card, or the same
answer through the API, is. The agent hears that answer as a
message that opens with fixed words (`PERMISSION_ANSWER_OPENS`), and its prompt
names them. Told only to distrust a "yes" in chat, a model also distrusted the
real answer and said it was still waiting. Copying the words gains nothing: the
retried call checks the stored answer.

The card opens on the single action. A group is offered beside it only when the
person may allow every action in it, and has no "once".

Decision: a request carries `details` as data (fields, text, list, table, diff,
image, file, link), never markup or generated UI. A card an agent could draw is
a card that could lie about what is being allowed.

After a no, the agent is told, with the person's note if they left one, and the
same request is not raised again in that turn.

An unanswered request stays open for seven days with the turn paused, so a
scheduled run asked on Friday can be answered on Monday.

## Who may allow it

| The action uses | Who may allow it |
|---|---|
| A person's own account or settings | Only that person: once, for this chat, or always for themselves |
| The agent's account | A member of the organization who uses the agent: once or for this chat |
| The agent's account, when a role set lists who may approve | Holders of those roles, up to the longest their role allows |
| The agent's account, always | Someone who may edit the agent, since it changes what the agent does for everyone |

A yes for one chat covers the person it was given for, not everyone in it.
Someone who is not a member of the organization can only answer for their own
linked account. An agent never approves anything, and being an organization
admin is not itself a reason to be asked. A no is anyone's to give, since it
gives nothing away.

The runtime does not decide this. It asks its control plane
(`PermissionsQuery`), which reads the agent, the session and the person from its
own records. When no answer arrives, the action does not run.

## Grants

- A grant is written when the retried call is authorized, not when the button
  is clicked, so a yes from someone who may not give it never becomes one.
- Revoking works from the agent's next call. Grants are never deleted.
- Losing a role stops a person approving; what they allowed earlier stays until
  someone takes it back.
- `everruns permissions list` and `revoke`, the agent's Access tab and
  Settings > My approvals show them. Giving and revoking are in the audit log.

## Surfaces

| Surface | Answer |
|---|---|
| Console | The card in the chat, or the session's approvals page |
| Slack | Buttons. A click counts for the linked Everruns user; an unlinked person can only refuse a request made for them. A helper's request is posted there too ([Stuck Agents](../runtime-resources/stuck-agents.md)) |
| Agent API, AG-UI | `permission`, `scope` and `note` on the approval answer. The person is the turn's linked user. "Always" for the agent's own account needs the console |
| Framework | `.permission_approver(..)` while the turn waits, or `Session::answer_permission` after it paused |
| agentd | `/v1/sessions/{session}/permission-requests`; without a control plane, grants stay in the session and last at most for this chat |

## Old switches

They keep their meaning and gain a middle: `allow_merge` and `manage` set to
`true` allow, `false` takes the tools away, and left out they ask.

## Beside the other approval layers

- [Tool Approval](tool-approval.md) asks by risk, for tools that declare no
  permission. Both use one card, one endpoint and one parked turn.
- [Soft approval](soft-approval.md) is the agent checking its plan with a
  person. It never creates a grant and never satisfies a permission.

## Known limits

- The GitHub MCP server's own merge tool declares no permission; name it in
  settings (`mcp.github.merge_pull_request`) to ask for it.
- A Slack card shows fields and text; tables, diffs and images are in the
  console.
- A held call carries the agent's reason only when it asked ahead with
  `request_permission`.
