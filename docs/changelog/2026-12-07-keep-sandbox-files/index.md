---
title: Sandboxes are disposable; agents keep the files that matter
description: A sandbox no longer copies its files back after every command. Agents save a file with keep_file, and a replaced sandbox tells the agent what came back.
date: 2026-12-07
kind: improvement
significance: notable
products: [platform, cloud]
surfaces: [agent]
links:
  docs: [/features/sandbox-templates/]
release: "0.55.0"
---

A managed sandbox's disk is now scratch space. The session's files still go
into `/workspace` before each command, but nothing the sandbox writes is copied
back on its own, which made large checkouts slow and memory hungry.

To keep a report, an artifact or an image to send, the agent calls
**`keep_file`**:

```json
{
  "path": "/workspace/report.pdf",
  "to": "/outputs/report.pdf"
}
```

The file becomes a session file: it shows in Files, can be sent with
`send_message`, and comes back if the sandbox is replaced. If a sandbox is
lost, the agent's next command says what came back and what is gone. See
[Keep files from a Sandbox](/features/sandbox-templates/).
