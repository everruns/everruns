---
title: Permissions
description: Let an agent ask in the chat for something it may not do yet, and choose who can allow it and for how long.
sidebar:
  order: 94
appliesTo: [framework, platform]
---

| | |
|---|---|
| **ID** | `permissions` |
| **Category** | Safety |
| **Tools** | `request_permission` |
| **Dependencies** | None |

Some actions need a person's say, such as merging a pull request or adding an
MCP server. When an agent reaches one, it shows a card in the chat. The person
allows it once, for this chat, or always, or says no. Nobody has to open the
agent's settings.

Every agent has this capability. You only configure it to change what an action
needs.

## Settings

Each action has a name, such as `github.pull_request.merge`, and one of four
settings:

| Setting | What happens |
|---|---|
| `allow` | It runs without asking |
| `auto` | A reviewer model decides, and asks a person when unsure |
| `ask` | A person decides, on a card in the chat |
| `never` | It is refused, and nobody can allow it from a chat |

Set them in the console on the agent's **Access** tab, or in the capability's
config:

```json
{
  "ref": "permissions",
  "config": {
    "permissions": {
      "github.pull_request.merge": { "mode": "ask", "up_to": "once" },
      "mcp.manage": "ask",
      "mcp.linear.*": "auto",
      "tool.send_email": "never"
    }
  }
}
```

`up_to` limits how long a person may allow it for: `once`, `chat` or `always`.

A name can be an action, a group of actions (`mcp.manage`), or a pattern ending
in `.*`. The exact name wins over its group, and a group wins over a pattern. A
tool that declares no permission goes by `tool.<name>`, and a tool of an MCP
server by `mcp.<server>.<tool>`.

## Built-in permissions

| Permission | Without a setting |
|---|---|
| `github.pull_request.create`, `github.pull_request.ready` | Ask. The [GitHub](/capabilities/github/) settings `allow_pull_requests` and `allow_merge` change it |
| `github.pull_request.merge` | Ask. `allow_merge` changes it |
| `github.branch.merge` | Ask. `allow_merge` changes it. For repositories with pull requests turned off |
| `mcp.server.add`, `mcp.server.enable` | Ask. The [User MCP servers](/capabilities/user-mcp-servers/) setting `manage` changes it |
| `mcp.server.add_custom` | Off, until `allow_custom_urls` is on |
| `mcp.server.disable`, `mcp.server.remove` | Allow |
| `personal.schedule.save`, `personal.capability.turn_on` | Ask. For the person's own [self-setup](/capabilities/self-setup/), as are the next two rows |
| `personal.instructions.edit` | Ask, every time |
| `personal.schedule.delete`, `personal.capability.turn_off` | Allow |
| `personal.browser.use` | Ask. The [browser on the person's computer](/capabilities/personal-browser/) |
| `roles.assign` | Ask, unless the person's own [role](/capabilities/roles/) may give the role |

Two groups let a person allow several at once: `github.pull_requests` (open and
mark ready, not merge) and `mcp.manage` (add from the catalog, turn on, turn
off, remove).

## Who can allow it

- **Your own account.** When the agent acts as you, only you can allow it.
- **The agent's account.** Any member of the organization who uses the agent
  can allow it once or for the chat. If the agent follows a
  [role set](/capabilities/roles/#who-may-approve), the roles decide.
- **Always, for the agent.** Only someone who can edit the agent.

Allowing something for a chat covers the person it was asked for, not everyone
in the chat. A request stays open for seven days, and the agent continues when
someone answers.

## See and take back

The agent's **Access** tab lists what people allowed, and **Settings > My
approvals** lists what you allowed. **Revoke** works from the agent's next
action. From the command line:

```bash
everruns permissions list --agent-id agent_01h9
everruns permissions revoke grant_01h9
```

## Answer from your own client

A held call appears in `pending_approvals` with a `permission` object: the
action, its target, the facts, and the `options` that can be allowed. Answer
it with [`POST /sessions/{session_id}/tool-approvals`](/features/agent-api/#questions-and-tool-approvals):

```json
{
  "decisions": [
    {
      "tool_call_id": "tool_approval_toolu_01933b5a00007000800000000000002",
      "decision": "allow",
      "permission": "github.pull_request.merge",
      "scope": "chat"
    }
  ],
  "partial": true
}
```

Leave out `permission` for the single action and `scope` for the shortest time.
A `reject` can carry a `note` for the agent. `partial` leaves the other held
calls open.

In a Rust app, see [Permissions in the Framework](/framework/agents/#permissions).

## Beside the other approvals

- [Tool Approval](/capabilities/tool-approval/) asks by risk, for tools that
  declare no permission.
- [Soft Approval](/capabilities/soft-approval/) is the agent checking its plan
  with you. Agreeing to a plan does not allow an action that needs permission.
