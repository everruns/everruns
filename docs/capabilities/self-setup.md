---
title: Self-Setup
description: Let each person shape a shared agent for themselves in chat, with their own schedules, extra instructions, and the capabilities you allow.
appliesTo: [platform]
---

| | |
|---|---|
| **ID** | `self_setup` |
| **Category** | Platform |
| **Features** | None |
| **Dependencies** | None |
| **Risk** | Medium |

The agent you write is a shared base. With self-setup, each person who talks to
it can add their own layer on top by asking: "every weekday at 8, send me my
calendar", "always answer me in Ukrainian", "turn on web search". The layer
belongs to that person. It never changes the agent, and nobody else's
conversations run with it.

The [personal agent example](https://github.com/everruns/everruns/tree/main/examples/agents/personal-agent)
puts it together with memory, MCP servers and a browser, ready to import, with a
conversation to try in Slack. For the same idea in your own program, see the
[Framework example](/framework/examples/personal-agent/).

## What each person can add

| What | How it works |
|---|---|
| Schedules | Run as the person who made them, with their MCP servers. In Slack the result arrives in their direct messages with the agent. Up to 20 per person and agent. |
| Instructions | Added after yours, never in place of them. |
| Capabilities | Only the ones you list in `capabilities`. |
| Memory | With [Memory](/capabilities/memory/), what the agent remembers about them stays theirs. |
| MCP servers | Add [User MCP Servers](/capabilities/user-mcp-servers/) for these. Each person has one list, with their own sign-ins. |

You keep the model, the sandbox, budgets and everything that decides what the
agent may do. When you improve the base, everyone gets the new version with
their own layer still on top.

## Settings

| Setting | Default | Effect |
|---|---|---|
| `capabilities` | none | IDs of the capabilities people may turn on and off for themselves |
| `instructions` | `true` | Let people add instructions |

```json
{
  "ref": "self_setup",
  "config": { "capabilities": ["web_search", "browser_use"] }
}
```

Capabilities that decide what the agent may do, such as `permissions`,
`guardrails` and `platform`, cannot be on the list. Taking a capability off the
list also takes it out of the setups people already saved.

## Tools

| Tool | What it does | Asks the person |
|---|---|---|
| `get_my_setup` | Reads the person's layer and what they may change | No |
| `save_my_schedule` | Creates a schedule, or replaces the one of that name | Yes |
| `delete_my_schedule` | Deletes one of their schedules | No |
| `set_my_capability` | Turns a listed capability on or off | To turn it on |
| `edit_my_instructions` | Adds to their instructions, or swaps a passage | Yes, every time |

The cards follow [Permissions](/capabilities/permissions/). Only the person
whose setup it is can answer them.

In Slack, that takes an Everruns account linked to the person's Slack user, so
schedules, instructions and capabilities need one. Memory and conversation do
not. Someone without a link who clicks the card is told how to link it.

## Where it applies

A person's layer applies while they are the only person in the conversation:
their chats in the console and their direct messages in Slack. As soon as
someone else writes in it, the agent goes back to the base. Changes apply from
the next message.

Only people who write count. When someone mentions the agent in a Slack channel
and nobody else has written in that conversation, it answers with their setup,
and everyone in the channel can read the answer. Keep private work in direct
messages.

A scheduled run can read the setup but not change it, so text the agent reads
while nobody is there cannot rewrite how it works.
