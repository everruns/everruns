---
title: "Let an agent push to main without a pull request"
description: "Name a repository and branch in the Repositories capability, and the agent can land its commits there directly. Off by default."
date: 2026-12-29
kind: feature
significance: minor
products: [platform]
surfaces: [agent, api]
links:
  docs: [/capabilities/repositories/]
  prs: [everruns/everruns#6252]
---

An agent can now land commits in a repository that has pull requests turned
off. Name the repository and the branch in the `direct_push` setting of its
Repositories capability:

```json
{
  "add_repositories": "write",
  "direct_push": [
    {
      "repo": "acme/site",
      "branch": "main"
    }
  ]
}
```

The agent works on its own branch, then calls `repo_push` with `direct: true`.
It never forces, so it cannot overwrite a commit someone else pushed first.
Every other repository still gets a work branch and a pull request.

Nothing reviews a direct push before it lands. See
[Pushing without a pull request](/capabilities/repositories/#pushing-without-a-pull-request).
