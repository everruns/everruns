---
title: "CLI file sync no longer downloads its own uploads"
description: "everruns files push and sync now record what the server stored for each upload, so a later pull keeps local edits and sync stops re-downloading."
date: 2026-12-03
kind: fix
significance: minor
products: [cli]
surfaces: [cli]
links:
  docs: [/reference/cli/files/]
---

`everruns files push` followed by `everruns files pull` could overwrite a file
you edited after the push with the copy you had already uploaded. Live
`everruns files sync` showed a related symptom: every file it uploaded was
downloaded again on the next poll.

The CLI now records the version the server returns for each upload, so a pull
or the next sync cycle treats the file as unchanged. Pulls keep local edits,
and sync output shows each change only once. See
[`everruns files`](/reference/cli/files/).
