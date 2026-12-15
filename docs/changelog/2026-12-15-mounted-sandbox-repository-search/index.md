---
title: Sandbox file tools can search mounted sessions’ repositories
description: "Agents can list and search local checkouts under /repos, and grep skips the mounted Session files unless the agent selects them."
date: 2026-12-15
kind: fix
significance: minor
products: [platform, cloud]
surfaces: [agent]
links:
  docs: [/features/sandbox-templates/]
---

When a [Sandbox mounts Session files](/features/sandbox-templates/), `list_directory`
and `glob` now follow `/repos` paths to the local checkout. Previously they looked
inside `/workspace` and could miss the repository entirely.

By default, `grep` searches the local checkouts on these Sandboxes. To search a
folder of Session files instead, pass its path to `grep`.

```json
{
  "pattern": "TODO",
  "path": "/workspace/notes"
}
```
