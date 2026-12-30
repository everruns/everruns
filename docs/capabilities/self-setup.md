---
title: Self-Setup
description: Let each person shape a shared agent for themselves in chat, with their own schedules, instructions, skills, scripts and repositories, and the plugins and capabilities you allow.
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
| Skills | How to do one job, such as their weekly report, in their words. The agent sees what each one is for and reads it when a request matches. Up to 20 per person and agent. |
| Scripts | Shell scripts they run by name in any of their conversations and schedules, only when you turn `scripts` on and the agent has [Shell Code Mode](/capabilities/shell-code-mode/). Up to 20 per person and agent. |
| Plugins | Only those an admin [approved](/capabilities/plugins/), and only when you turn `plugins` on. A plugin's skills, MCP servers and tools come with it. Up to 10 per person and agent. |
| Repositories | GitHub repositories the agent reads, edits and opens pull requests in, with the person's own GitHub sign-in, only when you turn `repositories` on. Works [without a sandbox](/capabilities/repositories/#without-a-sandbox). Up to 10 per person and agent. |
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
| `skills` | `true` | Let people save skills |
| `plugins` | `false` | Let people add approved plugins |
| `scripts` | `false` | Let people save scripts for the agent's shell |
| `repositories` | `false` | Let people add GitHub repositories |

```json
{
  "ref": "self_setup",
  "config": { "capabilities": ["web_search", "browser_use"], "plugins": true }
}
```

Capabilities that decide what the agent may do, such as `permissions`,
`guardrails` and `platform`, cannot be on the list. Taking a capability off the
list also takes it out of the setups people already saved. So does disabling a
plugin, and a plugin that turns on one of those capabilities cannot be added.

## Tools

| Tool | What it does | Asks the person |
|---|---|---|
| `get_my_setup` | Reads the person's layer and what they may change | No |
| `save_my_schedule` | Creates a schedule, or replaces the one of that name | Yes |
| `delete_my_schedule` | Deletes one of their schedules | No |
| `set_my_capability` | Turns a listed capability on or off | To turn it on |
| `edit_my_instructions` | Adds to their instructions, or swaps a passage | Yes, every time |
| `save_my_skill` | Saves a skill, or replaces the one of that name | Yes, every time |
| `read_my_skill` | Reads one of their skills, or one from their plugins | No |
| `delete_my_skill` | Deletes one of their skills | No |
| `save_my_script` | Saves a script, or replaces the one of that name | Yes, every time |
| `read_my_script` | Reads one of their scripts | No |
| `delete_my_script` | Deletes one of their scripts | No |
| `set_my_repository` | Adds a repository to read, or to change; or removes it | To add it, and again to go from read to write |
| `find_my_plugins` | Lists approved plugins, and ones an admin could approve | No |
| `set_my_plugin` | Adds or removes an approved plugin | To add it |

The cards follow [Permissions](/capabilities/permissions/). Only the person
whose setup it is can answer them.

In Slack, that takes an Everruns account linked to the person's Slack user, so
schedules, instructions, skills, scripts, repositories, plugins and capabilities need one.
Memory and conversation do not. Someone without a link who clicks the card is told how to link it.

## Scripts and skills

A skill is text the agent reads and follows, for work that takes judgment. A
script is the same steps every time, for work that does not: the agent runs it
without reading it, so it costs no model time however long it is.

```bash
tools scripts expenses '{"month": "2026-12"}'
```

The input arrives on stdin as JSON, and what the script prints is the result. It
runs in [Bashkit](/capabilities/bashkit-shell/) and can call the agent's other
tools through `tools`. Those calls are the agent's own: one that needs a yes
still asks for it. A script the agent has for everyone keeps its name, so nobody
can put their own in its place.

## Repositories

"Add acme/app, you can change it" puts a repository in the person's setup. The
agent reaches it as them, so it sees nothing they could not open on GitHub
themselves, and only the repositories they named. With `write` it can push its
own work branch, never the branch it started from, and it asks before it opens
a pull request.

A person's GitHub sign-in works where nobody else can read along: their chats in
the console and a direct message with the agent in Slack. They can add a repository
from a channel, but the agent reads its code only in the direct message, and says so.

The code is plain files, so nothing is built or run. For work that needs tests,
put [`sandbox_fleet`](/capabilities/sandbox-fleet/) on the `capabilities` list:
a person can then turn it on for themselves, and the agent starts a sandbox for
that job, copies the files in, and deletes it afterwards. An idle one stops after
5 minutes. Sandboxes cost money, so this is your choice and off unless you list it.

An agent that has [Repositories](/capabilities/repositories/) from you keeps
your list, and people cannot add to it.

## Where it applies

A person's layer applies while they are the only person in the conversation:
their chats in the console and their direct messages in Slack. As soon as
someone else writes in it, the agent goes back to the base. Changes apply from
the next message.

Only people who write count. When someone mentions the agent in a Slack channel
and nobody else has written in that conversation, it answers with their setup,
and everyone in the channel can read the answer. Keep private work in direct
messages.

Asked to install a skill from a link, the agent reads the page and saves what it
says; the card shows the text before you allow it, and says so when it is too
long to show in full. A plugin's skill files are
read through `read_my_skill`, not copied into the workspace, so a script in one
runs only after the agent writes it there.

A scheduled run can read the setup but not change it, so text the agent reads
while nobody is there cannot rewrite how it works.
