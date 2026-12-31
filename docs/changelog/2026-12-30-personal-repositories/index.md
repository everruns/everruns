---
title: "Give your agent a repository, get a pull request, start no sandbox"
description: "People can add their own GitHub repositories to an agent they share. It reads, edits and pushes code with their sign-in, on plain files, without a sandbox."
date: 2026-12-30
kind: feature
significance: notable
products: [platform]
surfaces: [agent]
links:
  docs: [/capabilities/repositories/, /capabilities/self-setup/, /capabilities/sandbox-fleet/]
---

"Add acme/app, you can change it." A card asks you, and from then on "fix the
typos in the README and open a pull request" ends with a pull request made with
your own GitHub sign-in, from an agent you share with your team.

[Repositories](/capabilities/repositories/) used to need a full sandbox. Now an
agent without one edits the code as plain files in
[Bashkit](/capabilities/bashkit-shell/), and pushes to its own work branch. It
refuses to push workflow files.

To run tests, an agent with [Sandbox Fleet](/capabilities/sandbox-fleet/) starts
a sandbox for that one job and copies the files in. Your GitHub sign-in never
goes there.

Colleagues don't see the repositories you added. To allow this on your agent,
turn on `repositories` in [Self-Setup](/capabilities/self-setup/):

```json
{
  "ref": "self_setup",
  "config": {
    "repositories": true
  }
}
```
