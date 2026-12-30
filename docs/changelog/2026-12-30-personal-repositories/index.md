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

"Add acme/app, you can change it." A card asks you, and from then on the agent
you share with your team can work on that repository for you. "Fix the typos in
the README and open a pull request" ends with a branch and a pull request made
with your own GitHub sign-in.

Until now, [Repositories](/capabilities/repositories/) needed a full sandbox,
which is a lot of machine for a changed sentence. Now an agent without one gets
the code as plain files: it searches and edits them in
[Bashkit](/capabilities/bashkit-shell/), and pushing makes one commit on its own
work branch. It never touches the branch it started from, and it refuses to
push workflow files.

When a change needs tests, an agent with [Sandbox Fleet](/capabilities/sandbox-fleet/)
can start a sandbox for that one job, copy the files in with the new
`sandbox_copy_in`, run the tests, fix the files and copy again. Your GitHub
sign-in never goes there. The agent's owner decides whether people may use one.

The repositories belong to the person who added them. The agent sees only the
ones you named, and a colleague who joins the conversation sees none.

To allow it, turn on `repositories` in
[Self-Setup](/capabilities/self-setup/). The
[personal agent example](https://github.com/everruns/everruns/tree/main/examples/agents/personal-agent)
has it on.
