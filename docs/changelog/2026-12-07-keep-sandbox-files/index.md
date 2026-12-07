---
title: Sandboxes are disposable; agents keep the files that matter
description: A sandbox no longer copies its files back after every command. Agents save a file with keep_file, and a replaced sandbox tells the agent what came back.
date: 2026-12-07
kind: improvement
significance: notable
products: [platform, cloud]
surfaces: [agent]
---

A managed sandbox's disk is now treated as scratch space. The session's files
still go into `/workspace` before each command, but nothing the sandbox writes
is copied back on its own. That copy ran after every command, read changed
files in bulk, and made large checkouts slow and memory hungry.

When an agent makes something worth keeping, such as a report, a build artifact
or an image to send, it calls **`keep_file`**:

```json
{ "path": "/workspace/report.pdf", "to": "/outputs/report.pdf" }
```

The file becomes a session file. It shows in the session's Files, can be sent
with `send_message`, and is put back into `/workspace` if the sandbox is
replaced. One call keeps one file of up to 32 MiB.

If a sandbox is lost, the session gets a new one with its files, and the
agent's next command says so: installed packages, running processes and files
it never kept are gone, so it knows what to set up again. The Coding harness
also tells agents to commit and push to a working branch at each checkpoint,
so code survives a lost machine.
