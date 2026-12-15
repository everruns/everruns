---
title: "0.54.0: agent memory, Spawn agents and Threads, Applications"
description: "Agents remember decisions, start other agents two ways, get plugins and publish as Applications, and answer in Discord and email."
date: 2026-12-06
kind: release
significance: major
products: [platform, framework, cli]
surfaces: [ui, api, code, cli, operations]
release: "0.54.0"
---

![Everruns 0.54.0 release card](./card@2x.png)

## Highlights

- **Agents remember what you decided** - Tell an agent "allow it" once and next week's run follows that: agents keep decisions, rules and facts as Markdown memory for themselves, their team, you and the organization, and Rooms show the current decision next to the one it replaced ([changelog](https://everruns.com/docs/changelog/2026-11-26-agent-memory/), [changelog](https://everruns.com/docs/changelog/2026-11-25-room-memory/), [#5690](https://github.com/everruns/everruns/pull/5690), [#5659](https://github.com/everruns/everruns/pull/5659)).
- **Spawn agents or hand off a Thread** - Spawn agents for one-off calls, Threads for followed work that reports back, and subagents can run on a cheaper helper model ([changelog](https://everruns.com/docs/changelog/2026-11-25-spawn-agents-and-threads/), [changelog](https://everruns.com/docs/changelog/2026-11-20-subagents-on-a-different-model/), [#5654](https://github.com/everruns/everruns/pull/5654), [#5545](https://github.com/everruns/everruns/pull/5545)).
- **Plugins for every agent** - Approve a plugin once and every agent set to "All approved" gets it, and each Work Chat user turns plugins on or off for themselves ([changelog](https://everruns.com/docs/changelog/2026-11-25-plugins-for-everyone/), [#5662](https://github.com/everruns/everruns/pull/5662)).
- **Applications and MCP Apps** - Publish Agents, Rooms and shared Memory as one workspace with its own sign-in, serve it to MCP Apps hosts, and see connected MCP servers draw charts under the tool call ([changelog](https://everruns.com/docs/changelog/2026-11-25-publish-multi-agent-applications/), [changelog](https://everruns.com/docs/changelog/2026-11-29-publish-and-host-mcp-apps/), [changelog](https://everruns.com/docs/changelog/2026-11-20-mcp-apps-from-any-server/), [#5677](https://github.com/everruns/everruns/pull/5677), [#5725](https://github.com/everruns/everruns/pull/5725), [#5558](https://github.com/everruns/everruns/pull/5558)).
- **Agents in Discord and email** - Mention an agent in a Discord channel, give one an AgentMail inbox to triage, and Slack gets generative UI cards as native Block Kit with working buttons ([changelog](https://everruns.com/docs/changelog/2026-11-30-discord-agent-channels/), [changelog](https://everruns.com/docs/changelog/2026-11-26-agentmail-email-channels/), [changelog](https://everruns.com/docs/changelog/2026-11-29-generative-ui-in-slack/), [#5735](https://github.com/everruns/everruns/pull/5735), [#5688](https://github.com/everruns/everruns/pull/5688), [#5713](https://github.com/everruns/everruns/pull/5713)).
- **Faster, leaner model calls** - Gemini keeps the conversation on Google's side and drives screens with its own computer use tool, Claude Opus 5.5 and Fable 5.2 get fast mode, and Amazon Ergo runs through Bedrock or OpenRouter ([changelog](https://everruns.com/docs/changelog/2026-11-21-gemini-interactions/), [changelog](https://everruns.com/docs/changelog/2026-11-21-gemini-computer-use/), [changelog](https://everruns.com/docs/changelog/2026-11-21-claude-fast-mode/), [changelog](https://everruns.com/docs/changelog/2026-12-01-amazon-ergo-support/), [#5574](https://github.com/everruns/everruns/pull/5574), [#5557](https://github.com/everruns/everruns/pull/5557)).
- **Python Code Mode with Monty** - Agents can call their tools from Python in isolated Monty workers, with policy-checked operations and approvals that survive restarts ([changelog](https://everruns.com/docs/changelog/2026-11-25-monty-python-code-mode/), [#5680](https://github.com/everruns/everruns/pull/5680)).
- **The 75,000-agent milestone passes** - The cell-based data plane passed its 75,000-agent gate (74,790 agents), a whole organization works end to end on it, and self-hosted installs now run on it ([#5772](https://github.com/everruns/everruns/pull/5772), [#5736](https://github.com/everruns/everruns/pull/5736), [#5817](https://github.com/everruns/everruns/pull/5817)).

## Upgrade notes

- Self-hosted installs run data plane v2 only. The Helm chart, `everruns k8s up`, `everruns docker up` and Docker Compose no longer offer v1: a Helm release whose values still say `dataPlane.version=v1` is refused, and `--data-plane v1` is refused. Organizations an older install ran on v1 keep running on the workers until you move them with `dataplane move-orgs` ([admin container](https://everruns.com/docs/sre/admin-container/), [#5817](https://github.com/everruns/everruns/pull/5817)).
- Machine payments and the experimental Docker Container capability are removed, and Mistral AI no longer needs a flag. Remove `FEATURE_MISTRAL`, `FEATURE_MACHINE_PAYMENTS` and `FEATURE_DOCKER_CAPABILITY` from your environment; use the Container sandbox for self-hosted Docker execution ([changelog](https://everruns.com/docs/changelog/2026-11-21-mistral-built-in-payments-docker-removed/), [#5568](https://github.com/everruns/everruns/pull/5568)).

## In the changelog

- [Declare Serve sandboxes alongside each agent](/changelog/2026-11-16-serve-agent-sandbox/)
- [Auto approval lets a reviewer model answer routine tool calls](/changelog/2026-11-17-auto-approval-mode/)
- [GPT-6.2 Astra and Sol join the model catalog](/changelog/2026-11-17-gpt-6-2-models/)
- [One Everruns skill for every coding agent](/changelog/2026-11-17-one-everruns-skill/)
- [Long sessions keep portable context checkpoints](/changelog/2026-11-17-portable-session-continuity/)
- [Ask why a Sandbox stopped, and get an answer](/changelog/2026-11-17-sandbox-diagnosis/)
- [Scheduled triggers recover without duplicate dispatch](/changelog/2026-11-17-scheduled-trigger-retries/)
- [File edits in chat show as highlighted diffs](/changelog/2026-11-18-highlighted-edit-diffs/)
- [Sessions find exact IDs and keep errors contained](/changelog/2026-11-18-session-search-and-error-layout/)
- [Agents can find and adopt the Coding harness without the console](/changelog/2026-11-19-adopt-harness-examples-cli-mcp/)
- [Console navigation regrouped into Build, Activity and Blocks](/changelog/2026-11-19-console-navigation-groups/)
- [Framework crates need Rust 1.96](/changelog/2026-11-19-framework-rust-1-96/)
- [Gemini 4 Hydrogen, Neon and Carbon join Argon](/changelog/2026-11-19-gemini-4-hydrogen-neon-carbon/)
- [GitHub's MCP server works for repository tools](/changelog/2026-11-19-mcp-parameter-headers/)
- [Model presets put an agent on one provider's models in one pick](/changelog/2026-11-19-model-presets/)
- [Slack agents can share session files](/changelog/2026-11-19-slack-session-file-uploads/)
- [Workers can save larger generated media files](/changelog/2026-11-19-worker-media-file-writes/)
- [Published Agent views in Platform Chat and Work Chat](/changelog/2026-11-20-agent-views/)
- [Agents know what their session cost, in dollars](/changelog/2026-11-20-agents-know-what-they-spent/)
- [Route Kubernetes Ingress directly to Everruns](/changelog/2026-11-20-direct-kubernetes-ingress/)
- [Dreaming, Monitoring, and Knowledge for every organization](/changelog/2026-11-20-dreaming-monitoring-knowledge-availability/)
- [Generate an agent's avatar in one command](/changelog/2026-11-20-generate-agent-avatar/)
- [Eval import reads Harbor's draft ATIF v2 trajectories](/changelog/2026-11-20-harbor-atif-v2-import/)
- [MCP servers can draw their results in the chat](/changelog/2026-11-20-mcp-apps-from-any-server/)
- [Opt into compaction quality monitoring](/changelog/2026-11-20-opt-in-compaction-quality-monitoring/)
- [Agents send files with their messages](/changelog/2026-11-20-send-message-files/)
- [Subagents can run on a different model](/changelog/2026-11-20-subagents-on-a-different-model/)
- [Browser agents stay signed in between sessions](/changelog/2026-11-21-browserless-saved-logins/)
- [Fast mode for Claude Opus 5.5 and Fable 5.2](/changelog/2026-11-21-claude-fast-mode/)
- [Gemini 4 drives the screen with its own computer use tool](/changelog/2026-11-21-gemini-computer-use/)
- [Gemini agents stop resending the whole conversation](/changelog/2026-11-21-gemini-interactions/)
- [Mistral AI without a flag; machine payments and Docker removed](/changelog/2026-11-21-mistral-built-in-payments-docker-removed/)
- [Organizations can set a monthly session limit](/changelog/2026-11-21-monthly-session-limits/)
- [Parallel answers yes, which one and how much from the web](/changelog/2026-11-21-parallel-web-decisions/)
- [Session traces report shell exits and fetch failures](/changelog/2026-11-21-runtime-trace-reliability/)
- [Forks and subagents can copy the Sandbox](/changelog/2026-11-21-sandbox-fork/)
- [Agents no longer lose MCP servers silently when sign-in expires](/changelog/2026-11-22-mcp-sign-in-health/)
- [Agent limits reset every month](/changelog/2026-11-22-monthly-agent-limits/)
- [Platform REST APIs use a dedicated namespace](/changelog/2026-11-22-platform-api-namespace/)
- [Thread reports stay in their thread](/changelog/2026-11-22-thread-reports-stay-in-thread/)
- [Agent loops cache history and check completion evidence](/changelog/2026-11-23-agent-loop-evidence-caching/)
- [Completion reviews now contribute to session usage](/changelog/2026-11-24-auxiliary-completion-usage/)
- [Slack channels use checkpointed delivery](/changelog/2026-11-24-slack-checkpointed-delivery/)
- [Agent exports and GitHub sync keep portraits](/changelog/2026-11-25-agent-portrait-portability/)
- [Chat replies stream with 3.5x less CPU](/changelog/2026-11-25-faster-chat-markdown/)
- [Health alerts explain unattended agent spending](/changelog/2026-11-25-health-spend-alert-details/)
- [Long sessions summarize less and no longer fail on a short summary](/changelog/2026-11-25-long-history-summary-retry/)
- [MCP event webhooks follow the final Events contract](/changelog/2026-11-25-mcp-events-final-contract/)
- [Monty adds Python Code Mode to Everruns agents](/changelog/2026-11-25-monty-python-code-mode/)
- [Faster Mermaid diagrams across the UI](/changelog/2026-11-25-pele-diagrams/)
- [Investigate background work from Platform Chat](/changelog/2026-11-25-platform-chat-investigation-evidence/)
- [Plugins for every agent, and for each person in Work Chat](/changelog/2026-11-25-plugins-for-everyone/)
- [Database pools size themselves from PostgreSQL's connection limit](/changelog/2026-11-25-pools-sized-from-database/)
- [Publish Applications with Chats, Rooms and Memory](/changelog/2026-11-25-publish-multi-agent-applications/)
- [Chat and traces adapt to narrow panes](/changelog/2026-11-25-responsive-chat-and-traces/)
- [Retired Apps and their compatibility routes are removed](/changelog/2026-11-25-retired-apps-removed/)
- [Rooms remember what they decided](/changelog/2026-11-25-room-memory/)
- [Add to Slack no longer fails with a server error on small pools](/changelog/2026-11-25-slack-install-small-pool/)
- [Agents start other agents with Spawn agents or Threads](/changelog/2026-11-25-spawn-agents-and-threads/)
- [Tool refreshes are distinguished from history compaction](/changelog/2026-11-25-tool-refresh-compaction-estimates/)
- [Agents remember what you decided](/changelog/2026-11-26-agent-memory/)
- [Connect AgentMail inboxes to Everruns agents](/changelog/2026-11-26-agentmail-email-channels/)
- [Slack channel agents go live on install and react on their own](/changelog/2026-11-26-slack-channel-agent-setup/)
- [Coordinators in Slack can start threads, and GitHub writes go through](/changelog/2026-11-26-slack-coordinators-start-threads/)
- [Agents that merge can re-run their own failed CI](/changelog/2026-11-28-merging-agents-rerun-ci/)
- [Agent Stats show the agents that did the work](/changelog/2026-11-29-agent-stats-by-agent/)
- [External agents collaborate in Application Rooms](/changelog/2026-11-29-application-agent-collaboration/)
- [Applications get unique default addresses](/changelog/2026-11-29-application-default-addresses/)
- [Chat navigation works the same in every layout](/changelog/2026-11-29-chat-navigation/)
- [Generative UI cards arrive in Slack as native messages](/changelog/2026-11-29-generative-ui-in-slack/)
- [Retry Framework inputs with submission keys](/changelog/2026-11-29-idempotent-inputs/)
- [Connect several providers during organization setup](/changelog/2026-11-29-onboarding-provider-connections/)
- [Publish Applications and Work Chat as MCP Apps](/changelog/2026-11-29-publish-and-host-mcp-apps/)
- [Applications and Work Chat add themes and languages](/changelog/2026-11-29-published-chat-themes/)
- [Sync with GitHub can start from an Agent you built in Everruns](/changelog/2026-11-29-sync-agents-into-empty-repositories/)
- [Agent files now hold schedules, every channel and what the Agent needs](/changelog/2026-11-30-agent-definitions-carry-triggers/)
- [Agents can answer mentions in Discord channels](/changelog/2026-11-30-discord-agent-channels/)
- [Save reasoning levels with your model defaults](/changelog/2026-11-30-model-reasoning-defaults/)
- [An Agent's team now sits in a team/ folder](/changelog/2026-11-30-team-folder-in-agent-packages/)
- [Adopt agent templates with guided setup](/changelog/2026-12-01-agent-template-adoption/)
- [Run Everruns agents with Amazon Ergo 1.0](/changelog/2026-12-01-amazon-ergo-support/)
- [One runaway session can no longer take the server down](/changelog/2026-12-01-long-sessions-cannot-crash-the-server/)
- [Slack message edits reach the agent](/changelog/2026-12-01-slack-message-edits/)
- [Model-call prompts are stored once, not in every event](/changelog/2026-12-02-prompts-stored-apart/)
- [Active worker IDs survive compaction and recovery](/changelog/2026-12-03-active-worker-compaction-recovery/)
- [Long sessions compact when the model needs it, not at 64k](/changelog/2026-12-03-compaction-follows-the-model/)
- [Dismiss individual health warnings](/changelog/2026-12-03-dismiss-individual-warnings/)
- [Automatic email replies handle routine support requests](/changelog/2026-12-03-email-automatic-reply-gates/)
- [Local compaction summaries retain data-handling policy](/changelog/2026-12-03-local-summary-data-policy/)
- [Sandbox running time stops when the provider stops the box](/changelog/2026-12-03-sandbox-meter-counts-stopped-boxes/)
- [Sign-in and secret prompts reach Work Chat, Slack and MCP clients](/changelog/2026-12-03-sign-in-prompts-everywhere/)
- [agentd installs start ready and drain on stop](/changelog/2026-12-04-agentd-ready-shutdown/)
- [Sealed turns now end agentd waits](/changelog/2026-12-04-agentd-sealed-turns/)
- [agentd secret sources use an explicit sealed type](/changelog/2026-12-04-agentd-secret-sources/)
- [Shard snapshot installs preserve live reads on disk failure](/changelog/2026-12-04-agentd-snapshot-visibility/)
- [agentd rejects corrupt committed data](/changelog/2026-12-04-agentd-storage-integrity/)
- [Health tells you when an agent's GitHub App lacks a permission](/changelog/2026-12-04-github-app-permission-check/)
- [agentd reads its own cgroup memory limit](/changelog/2026-12-05-agentd-cgroup-memory-limits/)
- [Explicit agents get one reminder when an answer stays in notes](/changelog/2026-12-05-explicit-agents-reminded-to-send/)
- [Answering one question in Slack keeps the others' buttons](/changelog/2026-12-06-slack-buttons-per-question/)
- [Modal sandboxes start again after a Modal change](/changelog/2026-12-06-modal-sandboxes-start-again/)

[GitHub release](https://github.com/everruns/everruns/releases/tag/v0.54.0) · [Full release notes](https://github.com/everruns/everruns/blob/v0.54.0/CHANGELOG.md#0540---2026-12-06)
