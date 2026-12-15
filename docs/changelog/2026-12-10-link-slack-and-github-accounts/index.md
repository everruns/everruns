---
title: "Link your Slack and GitHub accounts to yourself"
description: "Prove you own a Slack or GitHub account and agents treat it as you: your roles, approvals and sessions, with its past sessions and roles moved over."
date: 2026-12-10
kind: feature
significance: minor
products: [platform, cloud]
surfaces: [ui, api]
links:
  docs: [/getting-started/concepts/]
release: "0.55.0"
---

Until now the Slack user who asked an agent for something and the console user
who approved it were two different actors, even when they were the same person.
**Settings → Profile → Linked accounts** joins them:

- **GitHub:** sign in to GitHub from the card.
- **Slack:** send the one-time code to any agent in a direct message. The agent
  never sees it.

```text
link K7QM-3XPA
```

A confirm screen shows what moves: the account's sessions and its roles.
Connections stay behind; connect again as yourself. Its old actor is archived, not deleted. Unlinking starts the account
over as a separate person and keeps what it brought with you.

Only the person can link, by proving the account is theirs (see
[actors](/getting-started/concepts/)). Admins can unlink
from the actor's **Linked identities** tab, and accounts are never matched by
email.
