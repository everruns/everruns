---
title: "Agents land changes in repositories without pull requests"
description: "An agent that may merge now follows the repository's own GitHub setting: a pull request where they are on, its branch directly where they are off."
date: 2026-12-29
kind: feature
significance: minor
products: [platform]
surfaces: [agent, api]
links:
  docs: [/capabilities/github/]
  prs: [everruns/everruns#6252]
---

Some repositories have pull requests turned off, and an agent's finished work
used to stop there on a branch. An agent whose GitHub capability has
`allow_merge` on can now land it, and one without the setting
[asks a person](/capabilities/permissions/) first. The agent asks GitHub how the repository
works: with pull requests on it opens and merges one, with pull requests off it
moves the default branch forward to its commit:

```json
{
  "allow_merge": true
}
```

You list no repositories. Change the setting on GitHub and the agent follows.

The new tool, `merge_github_branch`, never forces and refuses a commit whose
checks fail or are still running. Nobody reviews the change before it lands. See
[Repositories without pull requests](/capabilities/github/#repositories-without-pull-requests).
