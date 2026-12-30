---
title: CLI command reference
description: Every everruns CLI command, grouped by what it manages, with flags and a worked example.
sidebar:
  label: Overview
  order: 0
appliesTo: [platform]
---

<!-- Generated from the everruns CLI by `UPDATE_CLI_REFERENCE=1 cargo test -p everruns-cli the_cli_reference`. Edit command descriptions and examples in the code, not here. -->

Every command below is also in `everruns --help`, and an agent running on Everruns types the same words in its shell. Install the CLI and sign in first; see [CLI](/features/cli/).

## Flags every command takes

| Flag | Description |
|---|---|
| `--reason <TEXT>` | Why you are making this change. Recorded in the changed entity's history; give one on every command that changes something. |
| `--context-revision <N>` | The revision of the entity's manager notes you read (`everruns context get`). The change is refused if the notes changed since. |
| `-o`, `--output <FORMAT>` | `text` (default), `json` or `yaml`. |
| `-q`, `--quiet` | Print only the essential identifier, for capturing ids in scripts. |
| `--color <WHEN>` | `auto` (default), `always` or `never`. `auto` colors a terminal unless `NO_COLOR` is set, `CLICOLOR=0` or `TERM=dumb`; `CLICOLOR_FORCE=1` colors piped output too. |
| `--no-color` | Same as `--color never`. |

## Session and account

| Command | What it does |
|---|---|
| `everruns browser` | Let an agent you talk to work in a browser window on this computer |
| `everruns chat` | Send a message and stream the response |
| `everruns login` | Interactive login (localhost OAuth callback) |
| `everruns logout` | Remove stored credentials |
| `everruns serve` | Run all of Everruns on this machine in one process, without Docker |
| `everruns status` | Show current user and org |
| `everruns whoami` | Show who the server says you are, and your token's access |

## Command groups

| Group | What it manages |
|---|---|
| [`actors`](/reference/cli/actors/) | People who use agents (end users), each with their own connections and profile. |
| [`agent-skill`](/reference/cli/agent-skill/) | The Everruns skill for coding agents, as shipped with this CLI |
| [`agents`](/reference/cli/agents/) | Agent definitions and their configuration |
| [`applications`](/reference/cli/applications/) | Published workspaces with Chats, Rooms, shared Memory and one audience. |
| [`budgets`](/reference/cli/budgets/) | Usage policies: limits on what sessions, agents, people and the organization use. |
| [`capabilities`](/reference/cli/capabilities/) | Capabilities agents can use, including declarative ones you define. |
| [`connections`](/reference/cli/connections/) | Your LLM provider API keys |
| [`context`](/reference/cli/context/) | Notes managers keep about an entity, read by agents that manage it. |
| [`costs`](/reference/cli/costs/) | What usage cost the organization, its price list and cost settings. |
| [`credential-bindings`](/reference/cli/credential-bindings/) | Declare, list and revoke write-only credential bindings. |
| [`docker`](/reference/cli/docker/) | Run Everruns on this machine with Docker |
| [`durable`](/reference/cli/durable/) | Durable scheduled tasks and their executions. |
| [`evals`](/reference/cli/evals/) | Evaluation cases, runs, results and scores. |
| [`files`](/reference/cli/files/) | Sync files between a local folder and a session |
| [`harnesses`](/reference/cli/harnesses/) | Built-in runtime presets (base, conversation, worker, coding) agents run on. |
| [`health-issues`](/reference/cli/health-issues/) | Operational problems detected in this installation. |
| [`history`](/reference/cli/history/) | Recorded changes to entities: list, compare, restore. |
| [`images`](/reference/cli/images/) | Uploaded images. |
| [`k8s`](/reference/cli/k8s/) | Run Everruns in a Kubernetes cluster with the Helm chart |
| [`knowledge`](/reference/cli/knowledge/) | File collections with optional indexed retrieval. |
| [`mcp-servers`](/reference/cli/mcp-servers/) | Registered MCP servers available to agents and sessions. |
| [`memories`](/reference/cli/memories/) | Workspace memories in the organization. |
| [`model-presets`](/reference/cli/model-presets/) | Named sets of models, one per job, that agents can use instead of the organization defaults. |
| [`models`](/reference/cli/models/) | LLM models available to agents, and organization defaults. |
| [`notifications`](/reference/cli/notifications/) | Your in-app notifications. |
| [`observers`](/reference/cli/observers/) | Online scoring of live traces. |
| [`organization-accounts`](/reference/cli/organization-accounts/) | Organization account names, without retrieving credentials. |
| [`orgs`](/reference/cli/orgs/) | Organizations you belong to, and which one is active |
| [`permissions`](/reference/cli/permissions/) | What people allowed agents to do from chats; take it back. |
| [`plugin-marketplaces`](/reference/cli/plugin-marketplaces/) | Sources of installable plugins. |
| [`plugins`](/reference/cli/plugins/) | Plugins installed in this organization. |
| [`providers`](/reference/cli/providers/) | LLM providers and their credentials. |
| [`resources`](/reference/cli/resources/) | Access to credentials and connections. |
| [`roles`](/reference/cli/roles/) | Role sets: who may give an agent work, approve held calls, assign roles. |
| [`rooms`](/reference/cli/rooms/) | Conversations where people and agents talk; addressed agents wake. |
| [`sandbox-targets`](/reference/cli/sandbox-targets/) | Sandbox providers this deployment offers. |
| [`sandbox-template-metadata`](/reference/cli/sandbox-template-metadata/) | Sandbox Template names and descriptions, without execution settings. |
| [`sandbox-templates`](/reference/cli/sandbox-templates/) | Reusable sandbox configurations and their provider snapshots. |
| [`sandboxes`](/reference/cli/sandboxes/) | Sandboxes across providers: state, history, usage. |
| [`sessions`](/reference/cli/sessions/) | Running and archived sessions, their state and participants |
| [`skills`](/reference/cli/skills/) | Skill packages and their content. |
| [`system`](/reference/cli/system/) | Server status. |
| [`tasks`](/reference/cli/tasks/) | Background tasks across every session in the organization. |
| [`tracing`](/reference/cli/tracing/) | Customer tracing destinations and routing. |
| [`user`](/reference/cli/user/) | Your own account settings. |
| [`users`](/reference/cli/users/) | People in the current organization. |
| [`workspaces`](/reference/cli/workspaces/) | Durable working areas holding the files agents work on. |
