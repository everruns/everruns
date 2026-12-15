---
title: "GitHub triggers know who sent the event"
description: "GitHub events carry the sender's id and their association with the repository, so a trigger can ignore strangers, and agent keys speak as their own application."
date: 2026-12-09
kind: improvement
significance: minor
products: [platform, cloud]
surfaces: [api]
links:
  docs: [/features/agent-triggers/]
release: "0.55.0"
---

Anyone who can comment on a public repository can wake an agent that listens to
it. GitHub events now carry `github.sender_id` and `github.author_association`,
taken only from what the sender wrote, so one filter condition keeps strangers
out:

```json
{
  "path": "github.author_association",
  "any_of": [
    "OWNER",
    "MEMBER",
    "COLLABORATOR"
  ]
}
```

A comment by someone with no relationship to the repository on a member's pull
request reads `NONE`, not the pull request author's `MEMBER`. Each delivery
also records the sender as a person of the organization.

Agent keys now speak as their own application: a message an application sends
without naming an end user shows that application as the speaker, instead of
nobody. The agent still acts with its own connections on those turns.

See [Agent triggers](/features/agent-triggers/#only-github-people-you-trust).
