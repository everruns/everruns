---
title: Generative UI cards arrive in Slack as native messages
description: An Agent with A2UI that answers in Slack now sends its card as Block Kit, with a real table and buttons that post the choice as the person who clicked.
date: 2026-11-29
kind: improvement
significance: minor
products: [platform, cloud]
surfaces: [ui]
links:
  docs: [/features/generative-ui/]
---

An Agent with the [A2UI](/features/generative-ui/) capability could draw a
report card in the console, but in Slack the same reply arrived as a block of
JSON. A daily report with a table of merged pull requests and two decisions to
make was unreadable exactly where people read it.

Now the card is sent as a native Slack message. Headings, key and value rows, a
table with right-aligned numbers, dividers, images and buttons keep their shape.
A button with a message posts it into the thread as the person who clicked, after
Slack shows them the exact text, and the buttons then turn into a note such as
"@ana sent: Merge as is". Link buttons open their page. A chart becomes a table
of its data; forms stay in the Everruns session and the message says so.

Scheduled and triggered runs that finish without anything to say no longer post
"The agent finished without a reply" into the channel.
