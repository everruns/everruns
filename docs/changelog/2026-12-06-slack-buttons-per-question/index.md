---
title: Answering one question in Slack keeps the others' buttons
description: When an agent's Slack message asks several questions, clicking a button now answers only that question; the other rows of buttons stay clickable.
date: 2026-12-06
kind: fix
significance: minor
products: [platform, cloud]
release: "0.54.0"
surfaces: [agent]
links:
  docs: [/integrations/slack/]
---

A daily report that asked about two blocked items showed two rows of
buttons, but answering the first removed both rows, so the second question
could only be answered by typing. Now a click replaces just its own row with
"you sent: …" and leaves the other rows in place, so each question gets its
own answer. See [Slack](/integrations/slack/).
