---
title: "write_file no longer replaces a file the agent has not read"
description: "Replacing a workspace file that already has content now takes its current content hash, so an agent cannot silently overwrite work it never saw."
date: 2026-12-31
kind: improvement
significance: notable
products: [platform]
surfaces: [agent]
links:
  docs: [/capabilities/file-system/]
---

The `write_file` tool of the [file system capability](/capabilities/file-system/)
used to replace whatever was at a path. Now, when the file already has content,
the agent must pass `expected_hash`, the `content_hash` it got from `read_file`
or from its own last write:

```json
{
  "path": "/workspace/report.md",
  "content": "# December report",
  "expected_hash": "sha256:9f2c…"
}
```

Without the hash, or when someone changed the file in the meantime, nothing is
written and the agent is told to read the file first. Creating new files works
as before, and so does repeating the same write. If your instructions tell an
agent to overwrite a file on every run, it will now read the file first.

This covers the session workspace, in the console and in Framework agents. The
`write_file` of a sandbox environment is unchanged.
