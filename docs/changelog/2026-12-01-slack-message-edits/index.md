---
title: Slack message edits reach the agent
description: Editing a Slack message sends the correction to the same conversation, steering an active agent or starting a turn when the session is idle.
date: 2026-12-01
kind: feature
significance: minor
products: [platform, cloud]
release: "0.54.0"
surfaces: [agent]
links:
  docs: [/how-to/publish-to-slack/]
---

You can now correct an instruction by editing your Slack message. The revised
text reaches the agent in the same conversation, subject to the channel's
response policy. It steers a running agent or starts a new turn when idle.

For example, change your original Slack request to:

```text
Book an evening train instead of a morning train.
```

The agent receives the revised text labeled as a correction. Earlier history stays intact,
and edits do not undo completed actions.

Repeated deliveries of an edit are deduplicated. Bot edits and link-preview updates do not
trigger another turn. See [Publish an Agent to Slack](/how-to/publish-to-slack/).
