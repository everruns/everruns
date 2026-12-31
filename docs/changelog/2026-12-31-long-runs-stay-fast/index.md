---
title: "Long agent runs no longer slow down after a summary"
description: "In a long conversation, a run could wait half a minute before every step once its history was summarized, and hit the two-hour limit unfinished."
date: 2026-12-31
kind: fix
significance: minor
products: [platform, framework]
surfaces: [agent, code]
links:
  docs: [/advanced/compaction/]
---

When a run outgrows the model's context, Everruns
[summarizes the older history](/advanced/compaction/) and goes on. If that
summary also covered the message that started the run, every later step read the
whole conversation again to find that one message. In a conversation kept open
for weeks, such as an agent living in a Slack channel, that added about 30
seconds to each step. A daily job of 194 steps reached the two-hour limit before
it could post its report.

A run now reads that one message and the history after the summary, so the
length of the conversation no longer adds to each step. There is nothing to
change.
