---
title: Generative UI cards arrive in Slack as native messages
description: An Agent with A2UI that answers in Slack now sends its card as Block Kit, with a real table and buttons that post the choice as the person who clicked.
date: 2026-11-29
kind: improvement
significance: minor
products: [platform, cloud]
release: "0.54.0"
surfaces: [ui]
links:
  docs: [/features/generative-ui/]
---

An Agent with the [A2UI](/features/generative-ui/) capability that answered in
Slack used to send its card as a block of JSON. Now the card arrives as a native
Slack message: headings, key and value rows, a table, images and buttons.

A button with a message posts it into the thread as the person who clicked,
after Slack shows them the exact text:

```json
{
  "id": "merge",
  "component": "Button",
  "label": "Merge as is",
  "variant": "primary",
  "onClick": {
    "event": {
      "name": "merge",
      "userMessage": "Merge everruns#5702 as is"
    }
  }
}
```

The buttons then turn into a note naming who sent what. A chart becomes a table
of its data; forms stay in the Everruns session.

Scheduled and triggered runs that finish with nothing to say no longer post
"The agent finished without a reply".
