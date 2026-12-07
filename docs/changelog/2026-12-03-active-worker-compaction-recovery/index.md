---
title: Active worker IDs survive compaction and recovery
description: Coordinators rebuild active task IDs from the session registry after compaction, keeping the latest correction when ordinary history has no room left.
date: 2026-12-03
kind: fix
significance: minor
products: [platform, framework, cloud]
release: "0.54.0"
surfaces: [agent, code]
links:
  docs: [/advanced/compaction/]
---

A coordinator can now see its active worker IDs after history compaction and
interrupted-turn recovery. The runtime rebuilds a small identity view from the
existing session task registry, so it does not depend on an earlier spawn result
or a generated summary retaining the ID. Use `list_tasks` for the complete list.

Emergency trimming also keeps system context and the latest user input when
ordinary carryover is exhausted. An oversized optional history item cannot evict
that correction. These changes preserve the information needed to continue
existing work; they do not guarantee a model's tool choice or grant approval.
See [compaction](/advanced/compaction/).
