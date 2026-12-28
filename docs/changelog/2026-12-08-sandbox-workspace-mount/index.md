---
title: Daytona sandboxes mount the session's files at /workspace
description: New Daytona sandboxes see the session's files through a FUSE mount, so a file the agent writes there is a session file at once, with no keep_file call.
date: 2026-12-08
kind: feature
significance: notable
products: [platform]
surfaces: [agent]
links:
  docs: [/explanation/architecture/#session-files-in-sandboxes, /agentd/production/#sandbox-file-mounts]
---

A new Daytona sandbox no longer gets a copy of the session's files before each
command. It mounts them at `/workspace` from a new file service, `fsd`, so
what the agent writes there shows in Files and the API as soon as it is
saved:

```bash
# in the sandbox
echo "done" > /workspace/reports/status.md
```

Repository checkouts stay on the sandbox's own disk under `/repos`, and the
file tools follow both paths. The mount survives a stop and start of the
sandbox, and each mount's access is limited to its own session and sandbox.

Self-hosted installs [turn it on](/agentd/production/#sandbox-file-mounts) by giving the deployment a public address the
provider can reach (`publicUrl` in the Helm chart, `PUBLIC_APP_URL` in Docker
Compose), and a shared private data-plane link token. Sandboxes created before that, and other providers, keep the
copy-in behavior with [`keep_file`](/features/sandbox-templates/#keep-files-from-a-sandbox).
The all-in-one `everruns` image also includes the mount client for its CPU
architecture.
See [Session files in sandboxes](/explanation/architecture/#session-files-in-sandboxes).
