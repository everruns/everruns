---
title: everruns harnesses
description: "Built-in runtime presets (base, conversation, worker, coding) agents run on. CLI reference for everruns harnesses: usage, flags and examples."
sidebar:
  label: harnesses
appliesTo: [platform, cloud]
---

<!-- Generated from the everruns CLI by `UPDATE_CLI_REFERENCE=1 cargo test -p everruns-cli the_cli_reference`. Edit command descriptions and examples in the code, not here. -->

Built-in runtime presets (base, conversation, worker, coding) agents run on.

| Command | What it does |
|---|---|
| [`harnesses get`](#harnesses-get) | Show one harness preset (base, conversation, worker or coding) with its capabilities. |
| [`harnesses list`](#harnesses-list) | List the harness presets an agent or session can run on: base, conversation, worker and coding. |

## harnesses get

Show one harness preset (base, conversation, worker or coding) with its capabilities.

```bash
everruns harnesses get [OPTIONS] [ID]
```

| Flag | Description |
|---|---|
| `--id <ID>` | Preset name: `base`, `conversation`, `worker` or `coding`. |

Output: one JSON object. Read fields with jq; nested settings stay nested, such as '.config.target', and a list sits in one named field.

Example:

```bash
# Show what the Worker harness gives an agent
everruns harnesses get worker
```

## harnesses list

List the harness presets an agent or session can run on: base, conversation, worker and coding.

```bash
everruns harnesses list [OPTIONS]
```

Output: a JSON array. Read the items with jq '.[]'.

Example:

```bash
# See which harness presets an agent can run on
everruns harnesses list
```
