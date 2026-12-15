---
title: "0.55.0: agentd runs every agent, 75,000 at once"
description: "Every Everruns agent now runs on agentd, which held 74,790 agents at once; everruns serve runs it all in one process, and roles guard merges."
date: 2026-12-15
kind: release
significance: major
products: [platform, framework, cli]
surfaces: [ui, api, cli, agent, operations]
release: "0.55.0"
---

![Everruns 0.55.0 release card](./card@2x.png)

## Highlights

- **agentd runs every Everruns agent** - Data plane v1 and its workers are gone: Helm, Compose, `everruns serve` and the managed demo all run sessions on agentd, upgrades move v1 organizations by themselves, and agentd also runs standalone as the session backend of your own app ([changelog](https://everruns.com/docs/changelog/2026-12-15-agentd-runs-every-agent/), [#6028](https://github.com/everruns/everruns/pull/6028), [#6023](https://github.com/everruns/everruns/pull/6023), [#5924](https://github.com/everruns/everruns/pull/5924), [#6002](https://github.com/everruns/everruns/pull/6002)).
- **75,000 agents at once** - The 75k gate held 74,790 agents on three shards through a shard node and executor kill, with 0 errors, 162 MB per 1,000 sessions and $0.000036 per agent-hour ([changelog](https://everruns.com/docs/changelog/2026-12-15-75000-agents/), [#5772](https://github.com/everruns/everruns/pull/5772)).
- **All of Everruns in one process** - `everruns serve` runs the API, agentd, the console and a bundled PostgreSQL on one port with no Docker, and `ghcr.io/everruns/everruns` is the same as one image ([changelog](https://everruns.com/docs/changelog/2026-12-10-everruns-serve/), [#6017](https://github.com/everruns/everruns/pull/6017), [#6016](https://github.com/everruns/everruns/pull/6016)).
- **Roles decide who can make an agent merge** - Anyone in a Slack channel can ask, only a maintainer can merge; each agent gets its own identity, and people link their Slack and GitHub accounts ([changelog](https://everruns.com/docs/changelog/2026-12-08-roles/), [changelog](https://everruns.com/docs/changelog/2026-12-10-link-slack-and-github-accounts/), [#6000](https://github.com/everruns/everruns/pull/6000), [#6008](https://github.com/everruns/everruns/pull/6008), [#5999](https://github.com/everruns/everruns/pull/5999), [#6024](https://github.com/everruns/everruns/pull/6024)).
- **Safer GitHub agents** - GitHub triggers run saved-script sensors that wake the agent only on a finding, session tokens hold only their agent's rights, and guardrails check untrusted text before merges and posts ([changelog](https://everruns.com/docs/changelog/2026-12-08-github-sensors-and-scoped-tokens/), [changelog](https://everruns.com/docs/changelog/2026-12-08-guardrail-watch-hold-points/), [#5996](https://github.com/everruns/everruns/pull/5996), [#6001](https://github.com/everruns/everruns/pull/6001), [#5993](https://github.com/everruns/everruns/pull/5993)).
- **Applications offline, agents that speak up** - Install an Application and read or draft offline, agents report broken tools to Health, and Claude tools keep running between replies ([changelog](https://everruns.com/docs/changelog/2026-12-08-install-applications-on-desktop/), [changelog](https://everruns.com/docs/changelog/2026-12-09-agents-report-problems/), [changelog](https://everruns.com/docs/changelog/2026-12-10-claude-async-tool-results/), [#5995](https://github.com/everruns/everruns/pull/5995), [#6003](https://github.com/everruns/everruns/pull/6003), [#6018](https://github.com/everruns/everruns/pull/6018)).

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
- [75,000 agents at once, with zero errors](/changelog/2026-12-15-75000-agents/)
- [agentd runs every Everruns agent, and yours](/changelog/2026-12-15-agentd-runs-every-agent/)

[GitHub release](https://github.com/everruns/everruns/releases/tag/v0.55.0) · [Full release notes](https://github.com/everruns/everruns/blob/v0.55.0/CHANGELOG.md#0550---2026-12-15)
