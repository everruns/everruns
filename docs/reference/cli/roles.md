---
title: everruns roles
description: "Role sets: who may give an agent work, approve held calls, assign roles. CLI reference for everruns roles: usage, flags and examples."
sidebar:
  label: roles
appliesTo: [platform, cloud]
---

<!-- Generated from the everruns CLI by `UPDATE_CLI_REFERENCE=1 cargo test -p everruns-cli the_cli_reference`. Edit command descriptions and examples in the code, not here. -->

Role sets: who may give an agent work, approve held calls, assign roles.

| Command | What it does |
|---|---|
| [`roles assign`](#roles-assign) | Give a role of a role set to an actor (a person) or an agent. |
| [`roles create-set`](#roles-create-set) | Create a role set: named roles, which may steer the agent, which may assign which, and rules that give a role by binding (provider + realm). |
| [`roles delete-set`](#roles-delete-set) | Archive a role set. |
| [`roles get-set`](#roles-get-set) | Get a role set and its roles. |
| [`roles of`](#roles-of) | List the roles an actor (a person) or an agent holds in every role set, assigned or given by a rule. |
| [`roles holders`](#roles-holders) | List the actors and agents each role of a set is assigned to. |
| [`roles sets`](#roles-sets) | List the organization's role sets and their roles. |
| [`roles remove`](#roles-remove) | Take an assigned role from an actor or an agent. |
| [`roles update-set`](#roles-update-set) | Replace a role set's name, description, steering default and roles. |

## roles assign

Give a role of a role set to an actor (a person) or an agent. Org membership is untouched.

```bash
everruns roles assign [OPTIONS] --holder <holder> --role <role> [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | The role set (`roleset_...`). |
| `--holder <HOLDER>` | Required. The holder: an actor (`identity_...`) or an agent (`agent_...`). |
| `--role <ROLE>` | Required. Role name in the set. |

Example:

```bash
# Make a Slack person a maintainer
everruns roles assign roleset_01h9 --role Maintainer --holder identity_01h9 --reason 'Owns the repository'
```

## roles create-set

Create a role set: named roles, which may steer the agent, which may assign which, and rules that give a role by binding (provider + realm).

```bash
everruns roles create-set [OPTIONS] --name <name>
```

| Flag | Description |
|---|---|
| `--description <DESCRIPTION>` |  |
| `--everyone-steers` | Whether people holding no role of the set may give the agent work. |
| `--name <NAME>` | Required. Set name, unique in the org (any case). |
| `--roles <ROLES>` | The set's roles. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Create a set where only maintainers may give the agent work
everruns roles create-set --name Repository --everyone-steers false --roles '[{"name":"Maintainer","can_assign":["Maintainer"]}]' --reason 'Housekeeping takes work from maintainers only'
```

## roles delete-set

Archive a role set. Agents that still name it hold no role and nobody may steer them until they name another set.

```bash
everruns roles delete-set [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier (`roleset_...`). |

Example:

```bash
# Archive a role set no agent uses
everruns roles delete-set roleset_01h9 --reason 'Replaced by the Repository set'
```

## roles get-set

Get a role set and its roles.

```bash
everruns roles get-set [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier (`roleset_...`). |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Show a role set
everruns roles get-set roleset_01h9
```

## roles of

List the roles an actor (a person) or an agent holds in every role set, assigned or given by a rule.

```bash
everruns roles of [OPTIONS] [HOLDER]
```

| Flag | Description |
|---|---|
| `--holder <HOLDER>` | An actor (`identity_...`) or an agent (`agent_...`). |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# See what a person may ask agents to do
everruns roles of identity_01h9
```

## roles holders

List the actors and agents each role of a set is assigned to. People a rule gives a role to are not listed; the role's rules say who they are.

```bash
everruns roles holders [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier (`roleset_...`). |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# See who holds each role of a set
everruns roles holders roleset_01h9
```

## roles sets

List the organization's role sets and their roles. An agent uses one through its `roles` capability.

```bash
everruns roles sets [OPTIONS]
```

| Flag | Description |
|---|---|
| `--include-archived` | Include archived role sets. |

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# See which role sets agents can use
everruns roles sets
```

## roles remove

Take an assigned role from an actor or an agent. A role a rule gives stays until the rule or the binding goes.

```bash
everruns roles remove [OPTIONS] --holder <holder> --role <role> [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | The role set (`roleset_...`). |
| `--holder <HOLDER>` | Required. The holder: an actor (`identity_...`) or an agent (`agent_...`). |
| `--role <ROLE>` | Required. Role name in the set. |

Example:

```bash
# Take the maintainer role away
everruns roles remove roleset_01h9 --role Maintainer --holder identity_01h9 --reason 'Left the team'
```

## roles update-set

Replace a role set's name, description, steering default and roles. A role kept by name keeps its holders; a role left out is archived and its assignments stop counting.

```bash
everruns roles update-set [OPTIONS] --name <name> [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier (`roleset_...`). |
| `--description <DESCRIPTION>` |  |
| `--everyone-steers` | Whether people holding no role of the set may give the agent work. |
| `--name <NAME>` | Required. Set name, unique in the org (any case). |
| `--roles <ROLES>` | The set's roles. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Let everyone give the agent work again
everruns roles update-set roleset_01h9 --name Repository --everyone-steers true --roles '[{"name":"Maintainer"}]' --reason 'Open the agent to the whole team'
```
