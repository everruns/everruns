---
title: "0.55.0: everruns serve, Roles, GitHub sensors"
description: "Everruns runs as one process with everruns serve, roles decide who can make an agent merge, and GitHub agents run cheap sensors with scoped tokens."
date: 2026-12-15
kind: release
significance: major
products: [platform, framework, cli]
surfaces: [ui, api, cli, agent, operations]
release: "0.55.0"
---

![Everruns 0.55.0 release card](./card@2x.png)

## Highlights

- **All of Everruns in one process** - `everruns serve` starts the API, the data plane, the file service, the console and a bundled PostgreSQL in one process on one port, with no Docker, and `ghcr.io/everruns/everruns` ships the same thing as one image with one volume ([changelog](https://everruns.com/docs/changelog/2026-12-10-everruns-serve/), [#6017](https://github.com/everruns/everruns/pull/6017), [#6016](https://github.com/everruns/everruns/pull/6016)).
- **Roles decide who can make an agent merge** - Organizations define role sets and each agent names the tools that need a role, so anyone in a Slack channel can ask but only a maintainer can merge; every agent gets an identity of its own, and people prove they own a Slack or GitHub account so agents treat it as them ([changelog](https://everruns.com/docs/changelog/2026-12-08-roles/), [changelog](https://everruns.com/docs/changelog/2026-12-10-link-slack-and-github-accounts/), [#6000](https://github.com/everruns/everruns/pull/6000), [#6008](https://github.com/everruns/everruns/pull/6008), [#5999](https://github.com/everruns/everruns/pull/5999), [#6024](https://github.com/everruns/everruns/pull/6024)).
- **GitHub agents that read less and can do less** - GitHub triggers can run a saved script that wakes the agent only when it prints a finding, each session's GitHub token holds only its own agent's rights, triggers know who sent the event, and events can land in the agent's Slack conversation ([changelog](https://everruns.com/docs/changelog/2026-12-08-github-sensors-and-scoped-tokens/), [changelog](https://everruns.com/docs/changelog/2026-12-09-github-triggers-know-the-sender/), [changelog](https://everruns.com/docs/changelog/2026-12-07-github-triggers-in-slack-conversations/), [#5996](https://github.com/everruns/everruns/pull/5996), [#6001](https://github.com/everruns/everruns/pull/6001), [#5955](https://github.com/everruns/everruns/pull/5955)).
- **Guardrails watch untrusted text** - Results from tools you mark untrusted lose hidden text, arrive labelled as outside data and get a prompt-injection check beside the turn, and only the steps you mark as hold points, such as merging or posting, wait for it ([changelog](https://everruns.com/docs/changelog/2026-12-08-guardrail-watch-hold-points/), [#5993](https://github.com/everruns/everruns/pull/5993)).
- **Install Applications, read and draft offline** - Install a published Application from its URL, read recent chats and write drafts without a connection, with layouts built for phones ([changelog](https://everruns.com/docs/changelog/2026-12-08-install-applications-on-desktop/), [#5995](https://github.com/everruns/everruns/pull/5995)).
- **Agents say what's broken, and Claude tools keep running** - Agents turn "my token is refused" into a Health issue with a report_problem tool and get a wrap-up notice ten minutes before a turn's two-hour limit, and selected Claude tools keep running while the agent answers new messages ([changelog](https://everruns.com/docs/changelog/2026-12-09-agents-report-problems/), [changelog](https://everruns.com/docs/changelog/2026-12-10-claude-async-tool-results/), [#6003](https://github.com/everruns/everruns/pull/6003), [#6018](https://github.com/everruns/everruns/pull/6018)).

## Upgrade notes

- Data plane v1 is retired: workers are gone, and the server moves organizations still on v1 to v2 on its own. Remove `EVERRUNS_DATA_PLANE=v1` and `EVERRUNS_DEFAULT_DATA_PLANE_SINCE` ([moving from v1](https://everruns.com/docs/agentd/operations/#moving-from-data-plane-v1), [#6023](https://github.com/everruns/everruns/pull/6023), [#6028](https://github.com/everruns/everruns/pull/6028)).
- Virtual users are now actors: `/v1/platform/actors`, `everruns actors`, and `actor_id`/`identity_id` fields; old request names still work ([changelog](/changelog/2026-12-09-virtual-users-are-actors/)).

## In the changelog

- [Chat stays open during Markdown updates](/changelog/2026-12-07-chat-stays-open-during-markdown-updates/)
- [Event triggers can no longer run away with your budget](/changelog/2026-12-07-event-triggers-stop-runaway-spend/)
- [GitHub events can land in the Agent's Slack conversation](/changelog/2026-12-07-github-triggers-in-slack-conversations/)
- [Sandboxes are disposable; agents keep the files that matter](/changelog/2026-12-07-keep-sandbox-files/)
- [GitHub triggers run cheap sensors, and agent tokens stay in their lane](/changelog/2026-12-08-github-sensors-and-scoped-tokens/)
- [Guardrails watch untrusted text and hold risky steps](/changelog/2026-12-08-guardrail-watch-hold-points/)
- [Install Applications with offline chats and drafts](/changelog/2026-12-08-install-applications-on-desktop/)
- [Muse Ember 1.1 is the Meta small-model recommendation](/changelog/2026-12-08-muse-ember-1-1/)
- [Roles decide who can make an agent merge](/changelog/2026-12-08-roles/)
- [Saved scripts live in agent files and sync with GitHub](/changelog/2026-12-08-saved-scripts-in-agent-files/)
- [Slack agents report back when the work is done](/changelog/2026-12-08-slack-agents-report-back/)
- [Agents can report what's broken and get warned before the time limit](/changelog/2026-12-09-agents-report-problems/)
- [GitHub triggers know who sent the event](/changelog/2026-12-09-github-triggers-know-the-sender/)
- [Virtual users are now actors in the API and CLI](/changelog/2026-12-09-virtual-users-are-actors/)
- [Claude tools can keep running between replies](/changelog/2026-12-10-claude-async-tool-results/)
- [Run all of Everruns as one process with everruns serve](/changelog/2026-12-10-everruns-serve/)
- [Link your Slack and GitHub accounts to yourself](/changelog/2026-12-10-link-slack-and-github-accounts/)
- [OpenRouter agents get their tool call arguments back](/changelog/2026-12-10-openrouter-tool-call-arguments/)
- [GPT-6.3 Astra becomes the OpenAI research default](/changelog/2026-12-12-gpt-6-3-astra/)

[GitHub release](https://github.com/everruns/everruns/releases/tag/v0.55.0) · [Full release notes](https://github.com/everruns/everruns/blob/v0.55.0/CHANGELOG.md#0550---2026-12-15)
