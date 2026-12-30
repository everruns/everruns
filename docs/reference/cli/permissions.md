---
title: everruns permissions
description: "What people allowed agents to do from chats; take it back. CLI reference for everruns permissions: usage, flags and examples."
sidebar:
  label: permissions
appliesTo: [platform]
---

<!-- Generated from the everruns CLI by `UPDATE_CLI_REFERENCE=1 cargo test -p everruns-cli the_cli_reference`. Edit command descriptions and examples in the code, not here. -->

What people allowed agents to do from chats; take it back.

| Command | What it does |
|---|---|
| [`permissions list`](#permissions-list) | List what people allowed agents to do from chats, for a chat or from now on, newest first (at most 500). |
| [`permissions revoke`](#permissions-revoke) | Take back something a person allowed an agent to do. |

## permissions list

List what people allowed agents to do from chats, for a chat or from now on, newest first (at most 500). Grants for someone's own account are listed to that person and to organization admins.

```bash
everruns permissions list [OPTIONS]
```

| Flag | Description |
|---|---|
| `--agent-id <AGENT_ID>` | Only this agent's (`agent_...`). |
| `--include-revoked` | Include ones that were taken back. |
| `--mine` | Only those you allowed. |
| `--session-id <SESSION_ID>` | Only those given in this chat (`session_...`). |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# See what people allowed an agent to do
everruns permissions list --agent-id agent_01h9
```

## permissions revoke

Take back something a person allowed an agent to do. It counts from the agent's next call; the record stays. The person who allowed it, anyone who can edit the agent and organization admins may do it.

```bash
everruns permissions revoke [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier (`grant_...`). |

Example:

```bash
# Stop an agent from doing something you allowed
everruns permissions revoke grant_01h9
```
