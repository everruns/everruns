---
title: everruns actors
description: "People who use agents (end users), each with their own connections and profile. CLI reference for everruns actors: usage, flags and examples."
sidebar:
  label: actors
appliesTo: [platform, cloud]
---

<!-- Generated from the everruns CLI by `UPDATE_CLI_REFERENCE=1 cargo test -p everruns-cli the_cli_reference`. Edit command descriptions and examples in the code, not here. -->

People who use agents (end users), each with their own connections and profile.

| Command | What it does |
|---|---|
| [`actors create`](#actors-create) | Create a new actor (org-scoped runtime account for a consumer or service). |
| [`actors delete`](#actors-delete) | Archive an actor (soft delete). |
| [`actors destroy`](#actors-destroy) | Permanently delete an actor. |
| [`actors get`](#actors-get) | Get a single actor by ID. |
| [`actors list`](#actors-list) | List actors by usage and search. |
| [`actors update`](#actors-update) | Update an actor. |
| [`actors self-profile get`](#actors-self-profile-get) | Read your own organization profile. |
| [`actors self-profile update`](#actors-self-profile-update) | Update your own organization profile without changing lifecycle. |

## actors create

Create a new actor (org-scoped runtime account for a consumer or service).

```bash
everruns actors create [OPTIONS] --name <name>
```

| Flag | Description |
|---|---|
| `--avatar-url <AVATAR_URL>` | Profile image URL. |
| `--description <DESCRIPTION>` | Human-readable description. |
| `--locale <LOCALE>` | Locale used for agent-facing defaults. |
| `--name <NAME>` | Required. Human-readable name. |
| `--timezone <TIMEZONE>` | IANA time zone used for agent-facing defaults. |
| `--usage <USAGE>` | Actor is a durable virtual principal. One of `end_user`, `service`. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Create a service account for unattended agent runs
everruns actors create --name ops-bot --usage service --description 'Runs the nightly triage' --reason 'Dedicated identity for nightly triage'
```

## actors delete

Archive an actor (soft delete). Can be restored.

```bash
everruns actors delete [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier. |

Example:

```bash
# Archive an actor that is no longer needed; it can be restored
everruns actors delete identity_01h9 --reason 'Integration decommissioned'
```

## actors destroy

Permanently delete an actor.

```bash
everruns actors destroy [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier. |

Example:

```bash
# Permanently remove an actor
everruns actors destroy identity_01h9 --reason 'Integration decommissioned'
```

## actors get

Get a single actor by ID.

```bash
everruns actors get [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Show an actor's profile and status
everruns actors get identity_01h9
```

## actors list

List actors by usage and search. Supports pagination (limit/offset) and include_archived.

```bash
everruns actors list [OPTIONS]
```

| Flag | Description |
|---|---|
| `--include-archived` | Include archived runtime accounts. |
| `--limit <LIMIT>` | Maximum results per page, capped at the platform pagination limit. |
| `--offset <OFFSET>` | Zero-based page offset. |
| `--search <SEARCH>` | Search runtime names and descriptions. |
| `--usage <USAGE>` |  |

Output: one page as {data, total, offset, limit}. Read the items with jq '.data[]'; page with --offset and --limit.

Example:

```bash
# Find service accounts by name
everruns actors list --usage service --search ops
```

## actors update

Update an actor. Only provided fields are changed.

```bash
everruns actors update [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Prefixed public identifier. |
| `--avatar-url <AVATAR_URL>` | Profile image URL. |
| `--description <DESCRIPTION>` | Human-readable description. |
| `--locale <LOCALE>` | Locale used for agent-facing defaults. |
| `--name <NAME>` | Human-readable name. |
| `--status <STATUS>` |  |
| `--timezone <TIMEZONE>` | IANA time zone used for agent-facing defaults. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Change an actor's display name
everruns actors update identity_01h9 --name triage-bot --reason 'Match the team naming'
```

## actors self-profile get

Read your own organization profile.

```bash
everruns actors self-profile get [OPTIONS] --id <id>
```

| Flag | Description |
|---|---|
| `--id <ID>` | Required. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Read the organization profile bound to your signed-in account
everruns actors self-profile get --id identity_01h9
```

## actors self-profile update

Update your own organization profile without changing lifecycle.

```bash
everruns actors self-profile update [OPTIONS] --id <id>
```

| Flag | Description |
|---|---|
| `--avatar-url <AVATAR_URL>` | Profile image URL. |
| `--description <DESCRIPTION>` | Human-readable description. |
| `--id <ID>` | Required. |
| `--locale <LOCALE>` | Locale used for agent-facing defaults. |
| `--name <NAME>` | Human-readable name. |
| `--status <STATUS>` |  |
| `--timezone <TIMEZONE>` | IANA time zone used for agent-facing defaults. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Set your own organization profile timezone without management authority
everruns actors self-profile update --id identity_01h9 --timezone Europe/London --reason 'Use my local timezone'
```
