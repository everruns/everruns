# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.55.0] - 2026-12-15

Changelog: https://everruns.com/docs/changelog/2026-12-15-everruns-0-55-0/

### Highlights

- **All of Everruns in one process** - `everruns serve` starts the API, the data plane, the file service, the console and a bundled PostgreSQL in one process on one port, with no Docker, and `ghcr.io/everruns/everruns` ships the same thing as one image with one volume ([changelog](https://everruns.com/docs/changelog/2026-12-10-everruns-serve/), [#6017](https://github.com/everruns/everruns/pull/6017), [#6016](https://github.com/everruns/everruns/pull/6016)).
- **Roles decide who can make an agent merge** - Organizations define role sets and each agent names the tools that need a role, so anyone in a Slack channel can ask but only a maintainer can merge; every agent gets an identity of its own, and people prove they own a Slack or GitHub account so agents treat it as them ([changelog](https://everruns.com/docs/changelog/2026-12-08-roles/), [changelog](https://everruns.com/docs/changelog/2026-12-10-link-slack-and-github-accounts/), [#6000](https://github.com/everruns/everruns/pull/6000), [#6008](https://github.com/everruns/everruns/pull/6008), [#5999](https://github.com/everruns/everruns/pull/5999), [#6024](https://github.com/everruns/everruns/pull/6024)).
- **GitHub agents that read less and can do less** - GitHub triggers can run a saved script that wakes the agent only when it prints a finding, each session's GitHub token holds only its own agent's rights, triggers know who sent the event, and events can land in the agent's Slack conversation ([changelog](https://everruns.com/docs/changelog/2026-12-08-github-sensors-and-scoped-tokens/), [changelog](https://everruns.com/docs/changelog/2026-12-09-github-triggers-know-the-sender/), [changelog](https://everruns.com/docs/changelog/2026-12-07-github-triggers-in-slack-conversations/), [#5996](https://github.com/everruns/everruns/pull/5996), [#6001](https://github.com/everruns/everruns/pull/6001), [#5955](https://github.com/everruns/everruns/pull/5955)).
- **Guardrails watch untrusted text** - Results from tools you mark untrusted lose hidden text, arrive labelled as outside data and get a prompt-injection check beside the turn, and only the steps you mark as hold points, such as merging or posting, wait for it ([changelog](https://everruns.com/docs/changelog/2026-12-08-guardrail-watch-hold-points/), [#5993](https://github.com/everruns/everruns/pull/5993)).
- **Install Applications, read and draft offline** - Install a published Application from its URL, read recent chats and write drafts without a connection, with layouts built for phones ([changelog](https://everruns.com/docs/changelog/2026-12-08-install-applications-on-desktop/), [#5995](https://github.com/everruns/everruns/pull/5995)).
- **Agents say what's broken, and Claude tools keep running** - Agents turn "my token is refused" into a Health issue with a report_problem tool and get a wrap-up notice ten minutes before a turn's two-hour limit, and selected Claude tools keep running while the agent answers new messages ([changelog](https://everruns.com/docs/changelog/2026-12-09-agents-report-problems/), [changelog](https://everruns.com/docs/changelog/2026-12-10-claude-async-tool-results/), [#6003](https://github.com/everruns/everruns/pull/6003), [#6018](https://github.com/everruns/everruns/pull/6018)).

### Upgrade Notes

- Data plane v1 is retired. The worker binary, its image, and the worker services in Docker Compose and the Helm chart are gone; the API server runs agent triggers, scheduled channels and sandbox lease cleanup itself. On upgrade, the server moves organizations and sessions still on v1 to v2 on its own. `EVERRUNS_DATA_PLANE=v1`, `EVERRUNS_DEFAULT_DATA_PLANE_SINCE` and `dataplane to-v1` are removed, and `--data-plane v1` is refused ([moving from v1](https://everruns.com/docs/agentd/operations/#moving-from-data-plane-v1), [#6023](https://github.com/everruns/everruns/pull/6023), [#6028](https://github.com/everruns/everruns/pull/6028), [#6016](https://github.com/everruns/everruns/pull/6016)).
- Virtual users are now actors. The API moves from `/v1/platform/virtual-users` to `/v1/platform/actors` and from `/v1/virtual-users/me` to `/v1/actors/me`, the CLI from `everruns virtual-users` to `everruns actors`, and fields to `actor_id` and `identity_id` (requests still accept the old names). Self-hosted installs rename the database on upgrade ([changelog](https://everruns.com/docs/changelog/2026-12-09-virtual-users-are-actors/), [#6004](https://github.com/everruns/everruns/pull/6004), [#6005](https://github.com/everruns/everruns/pull/6005), [#6009](https://github.com/everruns/everruns/pull/6009)).

### What's Changed

- fix(github): merging agents get Contents write ([#6040](https://github.com/everruns/everruns/pull/6040)) by [@chaliy](https://github.com/chaliy)
- test(evals): add manual free Ember smoke ([#6038](https://github.com/everruns/everruns/pull/6038)) by [@chaliy](https://github.com/chaliy)
- feat(models): default OpenAI research to GPT-6.3 Astra ([#6037](https://github.com/everruns/everruns/pull/6037)) by [@chaliy](https://github.com/chaliy)
- feat(agentd-hosted): compose the product capabilities over a deployment's own host ([#6036](https://github.com/everruns/everruns/pull/6036)) by [@chaliy](https://github.com/chaliy)
- fix(github): stream pull request checkouts into session files in batches ([#6035](https://github.com/everruns/everruns/pull/6035)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): extract injected runtime capabilities ([#6006](https://github.com/everruns/everruns/pull/6006)) by [@chaliy](https://github.com/chaliy)
- perf: replace the AWS SDK and kube clients with small SigV4 and REST clients ([#6031](https://github.com/everruns/everruns/pull/6031)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): let a distribution run its own web search on executors ([#6033](https://github.com/everruns/everruns/pull/6033)) by [@chaliy](https://github.com/chaliy)
- refactor(server)!: fold the worker crate into the server ([#6032](https://github.com/everruns/everruns/pull/6032)) by [@chaliy](https://github.com/chaliy)
- perf: cut ~90 MB of embedded docs media and rare grammars from the server ([#6029](https://github.com/everruns/everruns/pull/6029)) by [@chaliy](https://github.com/chaliy)
- feat(worker)!: remove the data plane v1 worker turn loop, binary and deployments ([#6028](https://github.com/everruns/everruns/pull/6028)) by [@chaliy](https://github.com/chaliy)
- fix(durable): read one execution for the schedule pending check ([#6030](https://github.com/everruns/everruns/pull/6030)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): keep the feed workers to half the background pool ([#6027](https://github.com/everruns/everruns/pull/6027)) by [@chaliy](https://github.com/chaliy)
- fix(ui): Classic sidebar opens chats full screen ([#6026](https://github.com/everruns/everruns/pull/6026)) by [@chaliy](https://github.com/chaliy)
- feat(actors): self-service linking of Slack and GitHub accounts ([#6024](https://github.com/everruns/everruns/pull/6024)) by [@chaliy](https://github.com/chaliy)
- ci: run workflow tests and the channel budget E2E on data plane v2 ([#6025](https://github.com/everruns/everruns/pull/6025)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump rust from 1.100.0-slim-bookworm to 1.100.1-slim-bookworm in /docker ([#5992](https://github.com/everruns/everruns/pull/5992)) by [@dependabot](https://github.com/apps/dependabot)
- feat(data-plane): retire v1: move what it still holds to v2 on its own ([#6023](https://github.com/everruns/everruns/pull/6023)) by [@chaliy](https://github.com/chaliy)
- fix(openrouter): stop sending session_id, which loses tool call arguments ([#6022](https://github.com/everruns/everruns/pull/6022)) by [@chaliy](https://github.com/chaliy)
- feat: run all of Everruns in one process with `everruns serve` ([#6017](https://github.com/everruns/everruns/pull/6017)) by [@chaliy](https://github.com/chaliy)
- feat(dataplane): run the file service as its own deployment ([#6021](https://github.com/everruns/everruns/pull/6021)) by [@chaliy](https://github.com/chaliy)
- feat(tools): support Claude asynchronous tool results ([#6018](https://github.com/everruns/everruns/pull/6018)) by [@chaliy](https://github.com/chaliy)
- ci(docker): let one main snapshot become latest; fit the everruns-server build in runner memory ([#6013](https://github.com/everruns/everruns/pull/6013)) by [@chaliy](https://github.com/chaliy)
- feat(actors): agent identities hang off the organization principal; record created_by ([#6020](https://github.com/everruns/everruns/pull/6020)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): an edited agent reaches v2 sessions after their first turn ([#6019](https://github.com/everruns/everruns/pull/6019)) by [@chaliy](https://github.com/chaliy)
- feat(server): run agent triggers, scheduled channels and the lease sweep without workers ([#6016](https://github.com/everruns/everruns/pull/6016)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): a busy retry keeps a held schedule move ([#6015](https://github.com/everruns/everruns/pull/6015)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): a held schedule move is retried past its due time and kept on a failed retry ([#6014](https://github.com/everruns/everruns/pull/6014)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): add protocol-four custody and standalone lifecycle ([#6002](https://github.com/everruns/everruns/pull/6002)) by [@chaliy](https://github.com/chaliy)
- feat(actors): rename the database and code from virtual users to actors ([#6009](https://github.com/everruns/everruns/pull/6009)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): a schedule move whose answer was lost keeps its claim ([#6011](https://github.com/everruns/everruns/pull/6011)) by [@chaliy](https://github.com/chaliy)
- feat(dataplane): one schedule store per v2 session, custom workers stay on the control plane, move-orgs all-v1 ([#6010](https://github.com/everruns/everruns/pull/6010)) by [@chaliy](https://github.com/chaliy)
- feat(roles): Identities console with Actors and Roles tabs, agent Access tab ([#6008](https://github.com/everruns/everruns/pull/6008)) by [@chaliy](https://github.com/chaliy)
- feat(core): state turn call and time limits in the system prompt ([#6007](https://github.com/everruns/everruns/pull/6007)) by [@chaliy](https://github.com/chaliy)
- feat(actors): API fields name the actor or identity ([#6005](https://github.com/everruns/everruns/pull/6005)) by [@chaliy](https://github.com/chaliy)
- feat(actors): virtual users are actors in the API, CLI and schema ([#6004](https://github.com/everruns/everruns/pull/6004)) by [@chaliy](https://github.com/chaliy)
- feat(roles): role-based actors for sessions ([#6000](https://github.com/everruns/everruns/pull/6000)) by [@chaliy](https://github.com/chaliy)
- feat(core): agents report problems; wrap-up notice before the time limit ([#6003](https://github.com/everruns/everruns/pull/6003)) by [@chaliy](https://github.com/chaliy)
- feat(identity): agent keys speak as their application; GitHub deliveries record the sender ([#6001](https://github.com/everruns/everruns/pull/6001)) by [@chaliy](https://github.com/chaliy)
- docs(agentd): improve readability, explain cells and horizontal scaling ([#5990](https://github.com/everruns/everruns/pull/5990)) by [@chaliy](https://github.com/chaliy)
- feat(agents): one identity per agent, created with it and never shared ([#5999](https://github.com/everruns/everruns/pull/5999)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the cargo group with 5 updates (with fixes) ([#5998](https://github.com/everruns/everruns/pull/5998)) by [@everruns-housekeeping](https://github.com/apps/everruns-housekeeping)
- feat(agents): saved scripts travel in agent packages and GitHub sync ([#5997](https://github.com/everruns/everruns/pull/5997)) by [@chaliy](https://github.com/chaliy)
- feat(applications): installable offline apps with mobile layouts ([#5995](https://github.com/everruns/everruns/pull/5995)) by [@chaliy](https://github.com/chaliy)
- feat(github): scoped session tokens and GitHub trigger sensors ([#5996](https://github.com/everruns/everruns/pull/5996)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): reclaim stream buffers and ratchet memory soak ([#5941](https://github.com/everruns/everruns/pull/5941)) by [@chaliy](https://github.com/chaliy)
- feat(guardrails): watch untrusted tool results and hold risky steps ([#5993](https://github.com/everruns/everruns/pull/5993)) by [@chaliy](https://github.com/chaliy)
- fix(slack): agents report back after wake-ups and answer where the person asked ([#5991](https://github.com/everruns/everruns/pull/5991)) by [@chaliy](https://github.com/chaliy)
- feat(meta): support Muse Ember 1.1 ([#5989](https://github.com/everruns/everruns/pull/5989)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): fold yolop memory on Everruns into the 2026-12-08 entry ([#5988](https://github.com/everruns/everruns/pull/5988)) by [@chaliy](https://github.com/chaliy)
- fix(budgets): fence allowance caps and period rollover ([#5986](https://github.com/everruns/everruns/pull/5986)) by [@chaliy](https://github.com/chaliy)
- fix(server): a renamed data plane keeps its environment link ([#5987](https://github.com/everruns/everruns/pull/5987)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): mount session files in a folder of their own on Daytona ([#5985](https://github.com/everruns/everruns/pull/5985)) by [@chaliy](https://github.com/chaliy)
- test(agentd): model-check shard protocols on the real state machine ([#5982](https://github.com/everruns/everruns/pull/5982)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch glob (GHSA-c6wh-w8c3-cv3g, GHSA-qxr8-q827-836c) ([#5984](https://github.com/everruns/everruns/pull/5984)) by [@everruns-housekeeping](https://github.com/apps/everruns-housekeeping)
- fix(agentd): isolate plane trust and bound WAL replication ([#5978](https://github.com/everruns/everruns/pull/5978)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): start a node without a second copy of its snapshot ([#5981](https://github.com/everruns/everruns/pull/5981)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch minimatch (GHSA-cf2h-pxjq-68xw, GHSA-c859-jr93-m5j4) ([#5983](https://github.com/everruns/everruns/pull/5983)) by [@everruns-housekeeping](https://github.com/apps/everruns-housekeeping)
- fix(agentd): keep workspace commit replies out of shard memory ([#5980](https://github.com/everruns/everruns/pull/5980)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch cross-spawn (GHSA-ghv9-86vm-4v8m, GHSA-w3gc-668g-rf8f, GHSA-m6qr-m48x-3xhh) ([#5979](https://github.com/everruns/everruns/pull/5979)) by [@everruns-housekeeping](https://github.com/apps/everruns-housekeeping)
- docs(agentd): add example docs, crate logo assets, and remove v1/knowledge links ([#5977](https://github.com/everruns/everruns/pull/5977)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): session files mount into sandboxes (fsd + fsdmount), per-org blobs, lists out of memory ([#5969](https://github.com/everruns/everruns/pull/5969)) by [@chaliy](https://github.com/chaliy)
- fix(build): avoid core rebuilds for unrelated docs ([#5976](https://github.com/everruns/everruns/pull/5976)) by [@chaliy](https://github.com/chaliy)
- perf(agentd): batch move and fork storage imports ([#5974](https://github.com/everruns/everruns/pull/5974)) by [@chaliy](https://github.com/chaliy)
- chore(docs): sync site chrome from everruns.com ([#5975](https://github.com/everruns/everruns/pull/5975)) by [@chaliy](https://github.com/chaliy)
- docs(agentd): consolidate agentd docs and upgrade architecture diagrams ([#5973](https://github.com/everruns/everruns/pull/5973)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): version session responses and fix CI timeout ([#5967](https://github.com/everruns/everruns/pull/5967)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): yolop stops opening sessions saved before SQLite ([#5971](https://github.com/everruns/everruns/pull/5971)) by [@chaliy](https://github.com/chaliy)
- perf(agentd): batch attachments and scope local Rust lint ([#5970](https://github.com/everruns/everruns/pull/5970)) by [@chaliy](https://github.com/chaliy)
- chore(ci): remove the .deepsec scanning workspace ([#5972](https://github.com/everruns/everruns/pull/5972)) by [@everruns-housekeeping](https://github.com/apps/everruns-housekeeping)
- feat(agentd): serve standalone session storage safely ([#5959](https://github.com/everruns/everruns/pull/5959)) by [@chaliy](https://github.com/chaliy)
- feat(sandbox): disposable sandboxes, keep_file, replacement notice ([#5960](https://github.com/everruns/everruns/pull/5960)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep chat visible during markdown updates ([#5968](https://github.com/everruns/everruns/pull/5968)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): quarantine executor announces itself to every shard ([#5966](https://github.com/everruns/everruns/pull/5966)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): Yolop coordinates with Everruns threads ([#5962](https://github.com/everruns/everruns/pull/5962)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): faster executor memory check and quarantine for turns that kill executors ([#5950](https://github.com/everruns/everruns/pull/5950)) by [@chaliy](https://github.com/chaliy)
- perf(agentd): hydrate legacy code journal size before apply ([#5958](https://github.com/everruns/everruns/pull/5958)) by [@chaliy](https://github.com/chaliy)
- chore: remove dead code, unused deps, obsolete RPCs and retired infra ([#5957](https://github.com/everruns/everruns/pull/5957)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): resolve services and sign session context ([#5952](https://github.com/everruns/everruns/pull/5952)) by [@chaliy](https://github.com/chaliy)
- feat(triggers): run GitHub triggers in the agent's Slack conversation ([#5955](https://github.com/everruns/everruns/pull/5955)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump lru from 0.18.5 to 0.19.2 in the cargo group across 1 directory ([#5945](https://github.com/everruns/everruns/pull/5945)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps-dev): bump @playwright/test from 1.65.0 to 1.65.1 (with fixes) ([#5956](https://github.com/everruns/everruns/pull/5956)) by [@everruns-housekeeping](https://github.com/apps/everruns-housekeeping)
- refactor(agentd): leave connection prompts to control plane ([#5951](https://github.com/everruns/everruns/pull/5951)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): scope personal MCP grants to active turns ([#5949](https://github.com/everruns/everruns/pull/5949)) by [@chaliy](https://github.com/chaliy)
- fix(triggers): limit event triggers before they run ([#5953](https://github.com/everruns/everruns/pull/5953)) by [@chaliy](https://github.com/chaliy)
- fix(slack): post session schedule replies in the session's Slack conversation ([#5954](https://github.com/everruns/everruns/pull/5954)) by [@chaliy](https://github.com/chaliy)
- perf(agentd): page org exports and stream archive uploads ([#5948](https://github.com/everruns/everruns/pull/5948)) by [@chaliy](https://github.com/chaliy)
- test(agentd): exercise session writes in Raft fault simulation ([#5947](https://github.com/everruns/everruns/pull/5947)) by [@chaliy](https://github.com/chaliy)
- test(agentd): stabilize wiring snapshot for hosted MCP ([#5942](https://github.com/everruns/everruns/pull/5942)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): stamp proposal time on shard leader ([#5938](https://github.com/everruns/everruns/pull/5938)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): yolop composer editing and terminal status ([#5946](https://github.com/everruns/everruns/pull/5946)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the cargo group with 45 updates (with fixes) ([#5944](https://github.com/everruns/everruns/pull/5944)) by [@everruns-housekeeping](https://github.com/apps/everruns-housekeeping)
- perf(dataplane): batch feed org membership reads ([#5943](https://github.com/everruns/everruns/pull/5943)) by [@chaliy](https://github.com/chaliy)
- feat(dataplane): negotiate optional link capabilities ([#5940](https://github.com/everruns/everruns/pull/5940)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): replay session value takes by request id ([#5931](https://github.com/everruns/everruns/pull/5931)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch serde_json RawValue advisory in all locks ([#5937](https://github.com/everruns/everruns/pull/5937)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): replay lease release replies by request id ([#5930](https://github.com/everruns/everruns/pull/5930)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): sweep leases from authoritative shard state ([#5936](https://github.com/everruns/everruns/pull/5936)) by [@chaliy](https://github.com/chaliy)
- perf(agentd): share standalone gateway topology polling ([#5922](https://github.com/everruns/everruns/pull/5922)) by [@chaliy](https://github.com/chaliy)
- refactor(agentd): share terminal UI through CLI contract ([#5925](https://github.com/everruns/everruns/pull/5925)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): replay lease claim replies by request id ([#5929](https://github.com/everruns/everruns/pull/5929)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): run and chat with standalone agents ([#5924](https://github.com/everruns/everruns/pull/5924)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): page standalone session listings across shards ([#5919](https://github.com/everruns/everruns/pull/5919)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): inspect installed fleet by URL ([#5921](https://github.com/everruns/everruns/pull/5921)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): hard-cap executor credential caches ([#5917](https://github.com/everruns/everruns/pull/5917)) by [@chaliy](https://github.com/chaliy)
- test(agentd): prove live mixed-binary protocol upgrade ([#5909](https://github.com/everruns/everruns/pull/5909)) by [@chaliy](https://github.com/chaliy)
- perf(agentd): read tenant and placement via Raft index ([#5918](https://github.com/everruns/everruns/pull/5918)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): bound secret resolver egress and cache ([#5912](https://github.com/everruns/everruns/pull/5912)) by [@chaliy](https://github.com/chaliy)
- perf(agentd): journal workspace paths during apply ([#5910](https://github.com/everruns/everruns/pull/5910)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): hard-cap edge routing caches ([#5916](https://github.com/everruns/everruns/pull/5916)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): serve standalone session resources ([#5914](https://github.com/everruns/everruns/pull/5914)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): gate protocol ratchet on member support ([#5908](https://github.com/everruns/everruns/pull/5908)) by [@chaliy](https://github.com/chaliy)
- fix(core): never send an attachment to the model as a non-image ([#5915](https://github.com/everruns/everruns/pull/5915)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): page subagent event reads ([#5913](https://github.com/everruns/everruns/pull/5913)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): stream Raft snapshot transfer through files ([#5911](https://github.com/everruns/everruns/pull/5911)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): offload WAL disk writes from Raft runtime ([#5906](https://github.com/everruns/everruns/pull/5906)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.55.0. No published crate was retired or absorbed this cycle (`everruns-worker`, folded into the server, was never published).

## [0.54.0] - 2026-12-06

Changelog: https://everruns.com/docs/changelog/2026-12-06-everruns-0-54-0/

### Highlights

- **Agents remember what you decided** - Tell an agent "allow it" once and next week's run follows that: agents keep decisions, rules and facts as Markdown memory for themselves, their team, you and the organization, and Rooms show the current decision next to the one it replaced ([changelog](https://everruns.com/docs/changelog/2026-11-26-agent-memory/), [changelog](https://everruns.com/docs/changelog/2026-11-25-room-memory/), [#5690](https://github.com/everruns/everruns/pull/5690), [#5659](https://github.com/everruns/everruns/pull/5659)).
- **Spawn agents or hand off a Thread** - Spawn agents for one-off calls, Threads for followed work that reports back, and subagents can run on a cheaper helper model ([changelog](https://everruns.com/docs/changelog/2026-11-25-spawn-agents-and-threads/), [changelog](https://everruns.com/docs/changelog/2026-11-20-subagents-on-a-different-model/), [#5654](https://github.com/everruns/everruns/pull/5654), [#5545](https://github.com/everruns/everruns/pull/5545)).
- **Plugins for every agent** - Approve a plugin once and every agent set to "All approved" gets it, and each Work Chat user turns plugins on or off for themselves ([changelog](https://everruns.com/docs/changelog/2026-11-25-plugins-for-everyone/), [#5662](https://github.com/everruns/everruns/pull/5662)).
- **Applications and MCP Apps** - Publish Agents, Rooms and shared Memory as one workspace with its own sign-in, serve it to MCP Apps hosts, and see connected MCP servers draw charts under the tool call ([changelog](https://everruns.com/docs/changelog/2026-11-25-publish-multi-agent-applications/), [changelog](https://everruns.com/docs/changelog/2026-11-29-publish-and-host-mcp-apps/), [changelog](https://everruns.com/docs/changelog/2026-11-20-mcp-apps-from-any-server/), [#5677](https://github.com/everruns/everruns/pull/5677), [#5725](https://github.com/everruns/everruns/pull/5725), [#5558](https://github.com/everruns/everruns/pull/5558)).
- **Agents in Discord and email** - Mention an agent in a Discord channel, give one an AgentMail inbox to triage, and Slack gets generative UI cards as native Block Kit with working buttons ([changelog](https://everruns.com/docs/changelog/2026-11-30-discord-agent-channels/), [changelog](https://everruns.com/docs/changelog/2026-11-26-agentmail-email-channels/), [changelog](https://everruns.com/docs/changelog/2026-11-29-generative-ui-in-slack/), [#5735](https://github.com/everruns/everruns/pull/5735), [#5688](https://github.com/everruns/everruns/pull/5688), [#5713](https://github.com/everruns/everruns/pull/5713)).
- **Faster, leaner model calls** - Gemini keeps the conversation on Google's side and drives screens with its own computer use tool, Claude Opus 5.5 and Fable 5.2 get fast mode, and Amazon Ergo runs through Bedrock or OpenRouter ([changelog](https://everruns.com/docs/changelog/2026-11-21-gemini-interactions/), [changelog](https://everruns.com/docs/changelog/2026-11-21-gemini-computer-use/), [changelog](https://everruns.com/docs/changelog/2026-11-21-claude-fast-mode/), [changelog](https://everruns.com/docs/changelog/2026-12-01-amazon-ergo-support/), [#5574](https://github.com/everruns/everruns/pull/5574), [#5557](https://github.com/everruns/everruns/pull/5557)).
- **Python Code Mode with Monty** - Agents can call their tools from Python in isolated Monty workers, with policy-checked operations and approvals that survive restarts ([changelog](https://everruns.com/docs/changelog/2026-11-25-monty-python-code-mode/), [#5680](https://github.com/everruns/everruns/pull/5680)).
- **The 75,000-agent milestone passes** - The cell-based data plane passed its 75,000-agent gate (74,790 agents), a whole organization works end to end on it, and self-hosted installs now run on it ([#5772](https://github.com/everruns/everruns/pull/5772), [#5736](https://github.com/everruns/everruns/pull/5736), [#5817](https://github.com/everruns/everruns/pull/5817)).

### Upgrade Notes

- Self-hosted installs run data plane v2 only. The Helm chart, `everruns k8s up`, `everruns docker up` and Docker Compose no longer offer v1: a Helm release whose values still say `dataPlane.version=v1` is refused, and `--data-plane v1` is refused. Organizations an older install ran on v1 keep running on the workers until you [move them](https://everruns.com/docs/sre/agentd/#move-organizations-from-v1) ([#5817](https://github.com/everruns/everruns/pull/5817)).
- Machine payments and the experimental Docker Container capability are removed, and Mistral AI no longer needs a flag. Remove `FEATURE_MISTRAL`, `FEATURE_MACHINE_PAYMENTS` and `FEATURE_DOCKER_CAPABILITY` from your environment; use the Container sandbox for self-hosted Docker execution ([changelog](https://everruns.com/docs/changelog/2026-11-21-mistral-built-in-payments-docker-removed/), [#5568](https://github.com/everruns/everruns/pull/5568)).

### What's Changed

- fix(integrations): Modal image builder 2025.06 and refreshed Daytona specs ([#5900](https://github.com/everruns/everruns/pull/5900)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): bound gateway placement cache ([#5896](https://github.com/everruns/everruns/pull/5896)) by [@chaliy](https://github.com/chaliy)
- fix(triggers): deliver CI results on the agent's own pushes ([#5897](https://github.com/everruns/everruns/pull/5897)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): advertise Raft protocol range ([#5888](https://github.com/everruns/everruns/pull/5888)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): purge jemalloc arenas after shedding ([#5892](https://github.com/everruns/everruns/pull/5892)) by [@chaliy](https://github.com/chaliy)
- test(agentd): exercise S3 survivor recovery drill ([#5889](https://github.com/everruns/everruns/pull/5889)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): send an executor the session workspace only when it changed ([#5894](https://github.com/everruns/everruns/pull/5894)) by [@chaliy](https://github.com/chaliy)
- test(agentd): simulate directed Raft partitions ([#5890](https://github.com/everruns/everruns/pull/5890)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): batch event shedding under state lock ([#5886](https://github.com/everruns/everruns/pull/5886)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): sweep local indexes for departed sessions ([#5885](https://github.com/everruns/everruns/pull/5885)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): count inline workspace bytes in memory ledger ([#5884](https://github.com/everruns/everruns/pull/5884)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): calibrate follower resident event estimates ([#5883](https://github.com/everruns/everruns/pull/5883)) by [@chaliy](https://github.com/chaliy)
- test(agentd): inject store faults into durability fleet ([#5880](https://github.com/everruns/everruns/pull/5880)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): expose protocol readiness and reject future snapshots ([#5881](https://github.com/everruns/everruns/pull/5881)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): bound pending proposal queue ([#5879](https://github.com/everruns/everruns/pull/5879)) by [@chaliy](https://github.com/chaliy)
- fix(data-plane): keep hold refresh off allowance responses ([#5878](https://github.com/everruns/everruns/pull/5878)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): recover directory slot cleanup after failover ([#5877](https://github.com/everruns/everruns/pull/5877)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): serialize shard membership changes ([#5876](https://github.com/everruns/everruns/pull/5876)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): keep memory restarts behind voter quorum ([#5875](https://github.com/everruns/everruns/pull/5875)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): verify survivor snapshot ancestry before restore ([#5874](https://github.com/everruns/everruns/pull/5874)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): durably persist WAL commit hints off Raft workers ([#5873](https://github.com/everruns/everruns/pull/5873)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): release leases after a failed write pipe ([#5872](https://github.com/everruns/everruns/pull/5872)) by [@chaliy](https://github.com/chaliy)
- perf(data-plane): reuse tapped events for warehouse export ([#5871](https://github.com/everruns/everruns/pull/5871)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): let a rolling restart onto fleet-token auth catch up ([#5870](https://github.com/everruns/everruns/pull/5870)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): fence WAL after persistence errors ([#5869](https://github.com/everruns/everruns/pull/5869)) by [@chaliy](https://github.com/chaliy)
- perf(agentd): cache tenant turn counts ([#5868](https://github.com/everruns/everruns/pull/5868)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): flush snapshot files as they are written ([#5863](https://github.com/everruns/everruns/pull/5863)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): verify packed segment ranges ([#5866](https://github.com/everruns/everruns/pull/5866)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): checksum shipped log objects ([#5865](https://github.com/everruns/everruns/pull/5865)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): checksum local and archived snapshots ([#5864](https://github.com/everruns/everruns/pull/5864)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): run due dreams on v2 without an execution epoch ([#5862](https://github.com/everruns/everruns/pull/5862)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): let a distribution add model drivers to its executors ([#5861](https://github.com/everruns/everruns/pull/5861)) by [@chaliy](https://github.com/chaliy)
- fix(slack): answer only the clicked button row ([#5860](https://github.com/everruns/everruns/pull/5860)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): authenticate internal shard and Raft traffic ([#5859](https://github.com/everruns/everruns/pull/5859)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): gate startup reads on catch-up check ([#5858](https://github.com/everruns/everruns/pull/5858)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): refuse hosted startup without link auth ([#5857](https://github.com/everruns/everruns/pull/5857)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): protect shared shard state and pack collection ([#5856](https://github.com/everruns/everruns/pull/5856)) by [@chaliy](https://github.com/chaliy)
- Amortize live watcher cleanup ([#5851](https://github.com/everruns/everruns/pull/5851)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): prevent pack ID reuse after clock rollback ([#5852](https://github.com/everruns/everruns/pull/5852)) by [@chaliy](https://github.com/chaliy)
- Surface Raft HTTP status errors ([#5850](https://github.com/everruns/everruns/pull/5850)) by [@chaliy](https://github.com/chaliy)
- Wake schedulers after epoch forgiveness ([#5849](https://github.com/everruns/everruns/pull/5849)) by [@chaliy](https://github.com/chaliy)
- Bound shard SSE replay and slow watchers ([#5848](https://github.com/everruns/everruns/pull/5848)) by [@chaliy](https://github.com/chaliy)
- Use authority state for bounded turn cancellation ([#5846](https://github.com/everruns/everruns/pull/5846)) by [@chaliy](https://github.com/chaliy)
- Page events while waiting for a turn ([#5847](https://github.com/everruns/everruns/pull/5847)) by [@chaliy](https://github.com/chaliy)
- Reject standalone task push configs without delivery ([#5840](https://github.com/everruns/everruns/pull/5840)) by [@chaliy](https://github.com/chaliy)
- Bind agentd file and database writes to activation fence ([#5845](https://github.com/everruns/everruns/pull/5845)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): thread turns act as the parent turn's person ([#5820](https://github.com/everruns/everruns/pull/5820)) by [@chaliy](https://github.com/chaliy)
- Reject expired detached call events ([#5843](https://github.com/everruns/everruns/pull/5843)) by [@chaliy](https://github.com/chaliy)
- Expose authenticated standalone metrics ([#5842](https://github.com/everruns/everruns/pull/5842)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep a Chat render error inside Chat and log console crashes ([#5844](https://github.com/everruns/everruns/pull/5844)) by [@chaliy](https://github.com/chaliy)
- Recover standalone when saved internal port is occupied ([#5841](https://github.com/everruns/everruns/pull/5841)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): remind explicit agents once when an answer stays in notes ([#5815](https://github.com/everruns/everruns/pull/5815)) by [@chaliy](https://github.com/chaliy)
- Enable environment providers in agentd dev mode ([#5839](https://github.com/everruns/everruns/pull/5839)) by [@chaliy](https://github.com/chaliy)
- Remove unused agentd claim TTL option ([#5838](https://github.com/everruns/everruns/pull/5838)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the npm_and_yarn group across 3 directories with 1 update ([#5752](https://github.com/everruns/everruns/pull/5752)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- Back off channel data-plane stream reconnects ([#5836](https://github.com/everruns/everruns/pull/5836)) by [@chaliy](https://github.com/chaliy)
- Include data-plane error bodies in control-plane failures ([#5835](https://github.com/everruns/everruns/pull/5835)) by [@chaliy](https://github.com/chaliy)
- Fix agentd proof script fleet imports ([#5837](https://github.com/everruns/everruns/pull/5837)) by [@chaliy](https://github.com/chaliy)
- Reuse control-plane data-plane link context ([#5834](https://github.com/everruns/everruns/pull/5834)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch dompurify (GHSA-hrxw-jjj6-2g2j, GHSA-qm7q-q8h9-jg8q) ([#5830](https://github.com/everruns/everruns/pull/5830)) by [@everruns-housekeeping[bot]](https://github.com/apps/everruns-housekeeping)
- fix(agentd): stop background turns borrowing user identity ([#5833](https://github.com/everruns/everruns/pull/5833)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): avoid caching uncertain edge lookups ([#5832](https://github.com/everruns/everruns/pull/5832)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): require bearer header for data plane link ([#5831](https://github.com/everruns/everruns/pull/5831)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): read memory limits from process cgroup ([#5829](https://github.com/everruns/everruns/pull/5829)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): treat sealed turns as terminal outcomes ([#5824](https://github.com/everruns/everruns/pull/5824)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): persist snapshots before publishing state ([#5819](https://github.com/everruns/everruns/pull/5819)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): reject corrupt committed storage ([#5816](https://github.com/everruns/everruns/pull/5816)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): honor install auth and drain standalone ([#5814](https://github.com/everruns/everruns/pull/5814)) by [@chaliy](https://github.com/chaliy)
- feat(attribution): add private logical provider call ledger ([#5454](https://github.com/everruns/everruns/pull/5454)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): authenticate secret source type ([#5813](https://github.com/everruns/everruns/pull/5813)) by [@chaliy](https://github.com/chaliy)
- fix(sandboxes): stop v2 workspace sync 413 loop, bound Daytona calls, show gone v2 boxes as recoverable ([#5827](https://github.com/everruns/everruns/pull/5827)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): stream the whole turn and meter group spend after a push ([#5822](https://github.com/everruns/everruns/pull/5822)) by [@chaliy](https://github.com/chaliy)
- feat(install): self-hosted installs run data plane v2 only ([#5817](https://github.com/everruns/everruns/pull/5817)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): gate command execution on working directory ([#5808](https://github.com/everruns/everruns/pull/5808)) by [@chaliy](https://github.com/chaliy)
- fix(sandboxes): bound idle sweep steps so one stuck sandbox cannot wedge it ([#5823](https://github.com/everruns/everruns/pull/5823)) by [@chaliy](https://github.com/chaliy)
- fix(deps): bump bashkit to 0.23.0 for patched wasmtime ([#5825](https://github.com/everruns/everruns/pull/5825)) by [@chaliy](https://github.com/chaliy)
- docs: describe the agentd data plane as the architecture, mark v1 deprecated ([#5826](https://github.com/everruns/everruns/pull/5826)) by [@chaliy](https://github.com/chaliy)
- feat(examples): three direct agentd examples, run nightly on a real model ([#5821](https://github.com/everruns/everruns/pull/5821)) by [@chaliy](https://github.com/chaliy)
- fix(data-plane): keep v2 session work off the platform's workers ([#5818](https://github.com/everruns/everruns/pull/5818)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): preserve group data keys on re-enable ([#5812](https://github.com/everruns/everruns/pull/5812)) by [@chaliy](https://github.com/chaliy)
- fix(voice): stream cascaded OpenAI speech over Realtime by [@chaliy](https://github.com/chaliy)
- fix(agentd): ask again for a subagent's credentials until its record lands ([#5809](https://github.com/everruns/everruns/pull/5809)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): mark cost and warning fixes live on Cloud by [@chaliy](https://github.com/chaliy)
- feat(github): check agent App permissions against what the agent does ([#5810](https://github.com/everruns/everruns/pull/5810)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump next from 16.4.5 to 16.4.6 in /apps/ui ([#5747](https://github.com/everruns/everruns/pull/5747)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- fix(ui): refresh DOMPurify sanitizer floor by [@chaliy](https://github.com/chaliy)
- test(framework): verify retry parking after provider latency by [@chaliy](https://github.com/chaliy)
- fix(history): a session's message history fits a byte budget ([#5806](https://github.com/everruns/everruns/pull/5806)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): agent MCP grants need no turn; label v2 sandboxes with the real org ([#5805](https://github.com/everruns/everruns/pull/5805)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump astro from 7.4.12 to 7.4.13 in /apps/docs ([#5745](https://github.com/everruns/everruns/pull/5745)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- chore(deps): bump marked from 18.2.0 to 18.2.1 in /apps/docs ([#5744](https://github.com/everruns/everruns/pull/5744)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- chore(deps-dev): bump @playwright/test from 1.65.0 to 1.65.1 in /apps/docs ([#5743](https://github.com/everruns/everruns/pull/5743)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- feat(dataplane): rename a data plane without stopping it; name the pending turn in MCP grant lookups ([#5804](https://github.com/everruns/everruns/pull/5804)) by [@chaliy](https://github.com/chaliy)
- fix(injected): answer only control plane tokens; warn when an executor has no control plane ([#5803](https://github.com/everruns/everruns/pull/5803)) by [@chaliy](https://github.com/chaliy)
- fix(hardening): bound what one request, query or upstream can cost a process ([#5801](https://github.com/everruns/everruns/pull/5801)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): well-known control plane addresses, session-scoped tokens, bounded event reads ([#5800](https://github.com/everruns/everruns/pull/5800)) by [@chaliy](https://github.com/chaliy)
- fix(ui): dismiss warnings and preserve first-send drafts ([#5799](https://github.com/everruns/everruns/pull/5799)) by [@chaliy](https://github.com/chaliy)
- fix(costs): withdraw unverified estimates and show service costs ([#5798](https://github.com/everruns/everruns/pull/5798)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): v2 parity, wait for renewing grants and bind no-person turns ([#5797](https://github.com/everruns/everruns/pull/5797)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): preserve local summary data policies ([#5795](https://github.com/everruns/everruns/pull/5795)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): an edited agent reaches the v2 sessions already running it ([#5793](https://github.com/everruns/everruns/pull/5793)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): retain active worker identity through recovery ([#5794](https://github.com/everruns/everruns/pull/5794)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): a session's model changed mid-session reaches its v2 shard ([#5792](https://github.com/everruns/everruns/pull/5792)) by [@chaliy](https://github.com/chaliy)
- feat(dataplane): v2 parity S1/S2 production shapes, session model and moved capabilities ([#5790](https://github.com/everruns/everruns/pull/5790)) by [@chaliy](https://github.com/chaliy)
- fix(deps): bump markkit to 0.3.4 for calamine RUSTSEC-2026-0628 ([#5791](https://github.com/everruns/everruns/pull/5791)) by [@chaliy](https://github.com/chaliy)
- feat(auth): sign-in and secret prompts on every surface ([#5785](https://github.com/everruns/everruns/pull/5785)) by [@chaliy](https://github.com/chaliy)
- feat(dataplane): detached subagents on data plane v2 ([#5789](https://github.com/everruns/everruns/pull/5789)) by [@chaliy](https://github.com/chaliy)
- feat(verifiers): v2 parity verifier (W1 wiring diff) and the v2 gaps it found ([#5788](https://github.com/everruns/everruns/pull/5788)) by [@chaliy](https://github.com/chaliy)
- fix(data-plane): v2 subagent sandboxes, move check and sandbox settle, lease keys ([#5786](https://github.com/everruns/everruns/pull/5786)) by [@chaliy](https://github.com/chaliy)
- fix(sandboxes): stop idle sandboxes ourselves, close records the provider stopped ([#5783](https://github.com/everruns/everruns/pull/5783)) by [@chaliy](https://github.com/chaliy)
- chore(ci): dedupe Doppler action, bound timeouts, and clean scripts ([#5762](https://github.com/everruns/everruns/pull/5762)) by [@chaliy](https://github.com/chaliy)
- refactor: split oversized filesystem, subagents, durable, and auth modules ([#5784](https://github.com/everruns/everruns/pull/5784)) by [@chaliy](https://github.com/chaliy)
- fix(email): qualify automatic admission and reply gates ([#5778](https://github.com/everruns/everruns/pull/5778)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): longer credit wait, schemas on bad tool calls, model-sized compaction ([#5780](https://github.com/everruns/everruns/pull/5780)) by [@chaliy](https://github.com/chaliy)
- refactor: split oversized braintrust, daytona, bashkit, and lua modules ([#5782](https://github.com/everruns/everruns/pull/5782)) by [@chaliy](https://github.com/chaliy)
- fix(data-plane): move sessions with installed MCP ids or a removed sandbox account ([#5781](https://github.com/everruns/everruns/pull/5781)) by [@chaliy](https://github.com/chaliy)
- chore(lint): tighten clippy unwrap/expect lint floor ([#5760](https://github.com/everruns/everruns/pull/5760)) by [@chaliy](https://github.com/chaliy)
- fix(agents): name encrypted channels through the channel store ([#5779](https://github.com/everruns/everruns/pull/5779)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): agentd k8s up installs agentd on Kubernetes, one pod or HA ([#5776](https://github.com/everruns/everruns/pull/5776)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): close v2 parity gaps after the org move (repo sandbox, scoped credentials, trace and cost history) ([#5777](https://github.com/everruns/everruns/pull/5777)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): finish org moves to v2 (resume, reasons, OAuth MCP, utf-8 files) ([#5775](https://github.com/everruns/everruns/pull/5775)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): mark agent templates live on Cloud ([#5774](https://github.com/everruns/everruns/pull/5774)) by [@chaliy](https://github.com/chaliy)
- feat(agents): adopt reusable templates with guided setup ([#5768](https://github.com/everruns/everruns/pull/5768)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): mark Ergo and session fixes live on Cloud by [@chaliy](https://github.com/chaliy)
- feat(llm): support Amazon Ergo across Bedrock and OpenRouter by [@chaliy](https://github.com/chaliy)
- feat(events): store model-call prompts apart from llm.generation events ([#5769](https://github.com/everruns/everruns/pull/5769)) by [@chaliy](https://github.com/chaliy)
- test(email): add opt-in live webhook qualification ([#5759](https://github.com/everruns/everruns/pull/5759)) by [@chaliy](https://github.com/chaliy)
- chore(verifiers): record 75k gate rerun at full size (74,790 agents) ([#5772](https://github.com/everruns/everruns/pull/5772)) by [@chaliy](https://github.com/chaliy)
- chore(verifiers): record refreshed 75k L2 proofs on main ([#5770](https://github.com/everruns/everruns/pull/5770)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): page shard event reads by bytes ([#5764](https://github.com/everruns/everruns/pull/5764)) by [@chaliy](https://github.com/chaliy)
- fix(events): bound event reads by bytes and cap turn wall-clock time ([#5765](https://github.com/everruns/everruns/pull/5765)) by [@chaliy](https://github.com/chaliy)
- fix(verifiers): fit the 75k dispatch to the load workflow's window ([#5767](https://github.com/everruns/everruns/pull/5767)) by [@chaliy](https://github.com/chaliy)
- chore(verifiers): record 2026-12-01 75k gate run and its approval ([#5766](https://github.com/everruns/everruns/pull/5766)) by [@chaliy](https://github.com/chaliy)
- fix(channels): bound channel delivery recovery memory and give up on poison deliveries ([#5761](https://github.com/everruns/everruns/pull/5761)) by [@chaliy](https://github.com/chaliy)
- feat(slack): deliver message edits as agent corrections ([#5758](https://github.com/everruns/everruns/pull/5758)) by [@chaliy](https://github.com/chaliy)
- refactor: migrate remaining YAML parsing to serde-saphyr ([#5757](https://github.com/everruns/everruns/pull/5757)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): fix broken repo paths, enforce path guard, and refresh docs ([#5756](https://github.com/everruns/everruns/pull/5756)) by [@chaliy](https://github.com/chaliy)
- chore: remove dead shims, dedupe Rust helpers, and sync workspace deps ([#5750](https://github.com/everruns/everruns/pull/5750)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): a session without an agent runs on v2 ([#5754](https://github.com/everruns/everruns/pull/5754)) by [@chaliy](https://github.com/chaliy)
- fix(channels): show the platform sender ID in speaker labels ([#5755](https://github.com/everruns/everruns/pull/5755)) by [@chaliy](https://github.com/chaliy)
- perf(agentd): the proposal batcher gathers commands for a window under load ([#5753](https://github.com/everruns/everruns/pull/5753)) by [@chaliy](https://github.com/chaliy)
- feat(ui): share workspace components across published applications ([#5749](https://github.com/everruns/everruns/pull/5749)) by [@chaliy](https://github.com/chaliy)
- fix(contracts): our stalls stop using up a parked provider retry's window ([#5751](https://github.com/everruns/everruns/pull/5751)) by [@chaliy](https://github.com/chaliy)
- feat(agents): agent definitions carry team folder, triggers, channels and requirements ([#5734](https://github.com/everruns/everruns/pull/5734)) by [@chaliy](https://github.com/chaliy)
- fix(ui): wire Ukrainian quality-monitoring catalog and prune dead files ([#5718](https://github.com/everruns/everruns/pull/5718)) by [@chaliy](https://github.com/chaliy)
- fix(ci): gate isolation guards in ci-success and harden build scripts ([#5716](https://github.com/everruns/everruns/pull/5716)) by [@chaliy](https://github.com/chaliy)
- ci(agentd): shard image can be built for arm64 ([#5740](https://github.com/everruns/everruns/pull/5740)) by [@chaliy](https://github.com/chaliy)
- feat(channels): add Discord conversations through Channelkit ([#5735](https://github.com/everruns/everruns/pull/5735)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): a turn wait answers by its deadline; slow waits are not errors ([#5739](https://github.com/everruns/everruns/pull/5739)) by [@chaliy](https://github.com/chaliy)
- feat(dataplane): a full org works end to end on data plane v2 ([#5736](https://github.com/everruns/everruns/pull/5736)) by [@chaliy](https://github.com/chaliy)
- fix(server): turn latency replay reads timings, not whole events ([#5738](https://github.com/everruns/everruns/pull/5738)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): mark verified Cloud availability ([#5733](https://github.com/everruns/everruns/pull/5733)) by [@chaliy](https://github.com/chaliy)
- feat(models): persist reasoning with model defaults ([#5731](https://github.com/everruns/everruns/pull/5731)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): mark Application updates live on Cloud ([#5732](https://github.com/everruns/everruns/pull/5732)) by [@chaliy](https://github.com/chaliy)
- feat(applications): enable external agent room collaboration ([#5728](https://github.com/everruns/everruns/pull/5728)) by [@chaliy](https://github.com/chaliy)
- fix(ui): redirect retired Knowledge URL before rendering by [@chaliy](https://github.com/chaliy)
- feat(applications): scope slugs and preserve published addresses by [@chaliy](https://github.com/chaliy)
- feat(mcp): publish apps and host widgets in consumer chats ([#5725](https://github.com/everruns/everruns/pull/5725)) by [@chaliy](https://github.com/chaliy)
- feat(onboarding): connect providers and choose a default model ([#5727](https://github.com/everruns/everruns/pull/5727)) by [@chaliy](https://github.com/chaliy)
- feat(chat-ui): add themes and browser localization ([#5724](https://github.com/everruns/everruns/pull/5724)) by [@chaliy](https://github.com/chaliy)
- feat(agents): first two-way GitHub sync writes the Agent into an empty location ([#5722](https://github.com/everruns/everruns/pull/5722)) by [@chaliy](https://github.com/chaliy)
- feat(ui): agent Stats show the agents that did the work ([#5726](https://github.com/everruns/everruns/pull/5726)) by [@chaliy](https://github.com/chaliy)
- feat(framework): add native session submission keys ([#5721](https://github.com/everruns/everruns/pull/5721)) by [@chaliy](https://github.com/chaliy)
- fix(slack): allow non-ASCII agent names in app manifests ([#5720](https://github.com/everruns/everruns/pull/5720)) by [@chaliy](https://github.com/chaliy)
- fix(ui): collapse secondary sidebar groups by default ([#5723](https://github.com/everruns/everruns/pull/5723)) by [@chaliy](https://github.com/chaliy)
- feat(ui): one chat navigation model across every Chat placement ([#5717](https://github.com/everruns/everruns/pull/5717)) by [@chaliy](https://github.com/chaliy)
- fix(engine): a session lease counts its ttl from the control plane's grant ([#5715](https://github.com/everruns/everruns/pull/5715)) by [@everruns-housekeeping[bot]](https://github.com/apps/everruns-housekeeping)
- feat(slack): send generative UI replies as native Slack messages ([#5713](https://github.com/everruns/everruns/pull/5713)) by [@chaliy](https://github.com/chaliy)
- fix(slack): complete soft approvals and adopt Channelkit alpha.8 ([#5712](https://github.com/everruns/everruns/pull/5712)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): executors judge their memory against their own limit ([#5710](https://github.com/everruns/everruns/pull/5710)) by [@chaliy](https://github.com/chaliy)
- docs(acp): describe preview admission and recovery behavior ([#5711](https://github.com/everruns/everruns/pull/5711)) by [@chaliy](https://github.com/chaliy)
- chore(test): document Slack qualification accounts ([#5708](https://github.com/everruns/everruns/pull/5708)) by [@chaliy](https://github.com/chaliy)
- feat(github): agents that merge can re-run failed CI ([#5707](https://github.com/everruns/everruns/pull/5707)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): share provider request and completion contracts ([#5706](https://github.com/everruns/everruns/pull/5706)) by [@chaliy](https://github.com/chaliy)
- fix(memory): name an Application memory for its resource slug ([#5704](https://github.com/everruns/everruns/pull/5704)) by [@everruns-housekeeping[bot]](https://github.com/apps/everruns-housekeeping)
- refactor(slack): migrate provider operations to Channelkit ([#5650](https://github.com/everruns/everruns/pull/5650)) by [@chaliy](https://github.com/chaliy)
- feat(ui): render safe raw HTML in Markdown with Words 0.3.0 ([#5703](https://github.com/everruns/everruns/pull/5703)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): a thread of its parent's own agent records the parent's agent ([#5701](https://github.com/everruns/everruns/pull/5701)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): sync providers to the data plane after env keys connect them ([#5700](https://github.com/everruns/everruns/pull/5700)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): Compose agentd can write its volumes; suite retries create fresh agents ([#5699](https://github.com/everruns/everruns/pull/5699)) by [@chaliy](https://github.com/chaliy)
- feat(dataplane): v2 workflow checks, segment packs, resting executor mirrors ([#5697](https://github.com/everruns/everruns/pull/5697)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump @copilotkit/core from 1.83.0 to 1.89.0 in /apps/ui (with fixes) ([#5698](https://github.com/everruns/everruns/pull/5698)) by [@everruns-housekeeping[bot]](https://github.com/apps/everruns-housekeeping)
- chore(verifiers): record EKS 75k diagnostic run ([#5696](https://github.com/everruns/everruns/pull/5696)) by [@chaliy](https://github.com/chaliy)
- feat(memory): memory v2, stores under /memory with typed entries ([#5690](https://github.com/everruns/everruns/pull/5690)) by [@chaliy](https://github.com/chaliy)
- fix(ci): stabilize replicated config and chaos fixtures ([#5692](https://github.com/everruns/everruns/pull/5692)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): resume started turns under memory pressure; executors drop cold mirrors ([#5695](https://github.com/everruns/everruns/pull/5695)) by [@chaliy](https://github.com/chaliy)
- fix(durable): mirror trigger history index in bootstrap schema ([#5694](https://github.com/everruns/everruns/pull/5694)) by [@chaliy](https://github.com/chaliy)
- feat(platform): add background work investigation evidence ([#5686](https://github.com/everruns/everruns/pull/5686)) by [@chaliy](https://github.com/chaliy)
- feat(email): add governed AgentMail inbox channels ([#5688](https://github.com/everruns/everruns/pull/5688)) by [@chaliy](https://github.com/chaliy)
- test(ci): repair Gemini and Slack nightly fixtures ([#5691](https://github.com/everruns/everruns/pull/5691)) by [@chaliy](https://github.com/chaliy)
- feat(slack): smoother Slack channel agent setup ([#5689](https://github.com/everruns/everruns/pull/5689)) by [@chaliy](https://github.com/chaliy)
- fix(threads): let Slack coordinators start threads and run GitHub writes ([#5687](https://github.com/everruns/everruns/pull/5687)) by [@chaliy](https://github.com/chaliy)
- fix(platform): improve traces, compaction and agent branding ([#5684](https://github.com/everruns/everruns/pull/5684)) by [@chaliy](https://github.com/chaliy)
- fix(ci): isolate Monty qualification from shell test discovery ([#5685](https://github.com/everruns/everruns/pull/5685)) by [@chaliy](https://github.com/chaliy)
- feat(code-mode): add durable Monty execution and comparative evals ([#5680](https://github.com/everruns/everruns/pull/5680)) by [@chaliy](https://github.com/chaliy)
- test(agentd): give soak nodes a memory limit, their share of the machine ([#5683](https://github.com/everruns/everruns/pull/5683)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump Bashkit to 0.22.0 ([#5681](https://github.com/everruns/everruns/pull/5681)) by [@chaliy](https://github.com/chaliy)
- feat(applications): publish shared workspaces and retire Apps ([#5677](https://github.com/everruns/everruns/pull/5677)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): v2 threads get their parent tools, and slow lease renewals no longer seal healthy turns ([#5676](https://github.com/everruns/everruns/pull/5676)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): finish webhook identity and cursor semantics ([#5679](https://github.com/everruns/everruns/pull/5679)) by [@chaliy](https://github.com/chaliy)
- feat(server): size database pools from PostgreSQL's connection limit ([#5678](https://github.com/everruns/everruns/pull/5678)) by [@chaliy](https://github.com/chaliy)
- fix(slack): hold agent and channel install locks on one connection ([#5675](https://github.com/everruns/everruns/pull/5675)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): align webhook events with final SEP-3415 ([#5674](https://github.com/everruns/everruns/pull/5674)) by [@chaliy](https://github.com/chaliy)
- feat(ui): render Markdown with Words instead of Streamdown ([#5673](https://github.com/everruns/everruns/pull/5673)) by [@chaliy](https://github.com/chaliy)
- fix(verifiers): G1 records its node limit and unloads, and needs every turn ([#5672](https://github.com/everruns/everruns/pull/5672)) by [@chaliy](https://github.com/chaliy)
- chore(daytona): refresh the vendored management OpenAPI spec ([#5671](https://github.com/everruns/everruns/pull/5671)) by [@everruns-housekeeping[bot]](https://github.com/apps/everruns-housekeeping)
- fix(gemini): send plain-text tool results as text, not multimodal parts ([#5670](https://github.com/everruns/everruns/pull/5670)) by [@everruns-housekeeping[bot]](https://github.com/apps/everruns-housekeeping)
- chore(deps): bump astro from 7.4.11 to 7.4.12 in /apps/docs ([#5524](https://github.com/everruns/everruns/pull/5524)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- fix(ui): one @openuidev/react-lang version across the UI packages ([#5669](https://github.com/everruns/everruns/pull/5669)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): a leader restarting for memory hands leadership over first ([#5668](https://github.com/everruns/everruns/pull/5668)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): a call a stopped turn left open no longer blocks every summary ([#5667](https://github.com/everruns/everruns/pull/5667)) by [@chaliy](https://github.com/chaliy)
- feat(plugins): plugins for every agent and each Work Chat user ([#5662](https://github.com/everruns/everruns/pull/5662)) by [@chaliy](https://github.com/chaliy)
- feat(agents): Spawn agents and Threads, two ways to start agents ([#5654](https://github.com/everruns/everruns/pull/5654)) by [@chaliy](https://github.com/chaliy)
- test(agentd): U13, B2, B3 and G1 checks for the 75k verifier ([#5655](https://github.com/everruns/everruns/pull/5655)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): count each resident event once in the memory estimate ([#5666](https://github.com/everruns/everruns/pull/5666)) by [@chaliy](https://github.com/chaliy)
- feat(rooms): room memory with recall, superseding facts and session publishing ([#5659](https://github.com/everruns/everruns/pull/5659)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): the stats handler reads the shard state once ([#5664](https://github.com/everruns/everruns/pull/5664)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): restarts the 75k local runs found stuck ([#5663](https://github.com/everruns/everruns/pull/5663)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): tap a pointer to events, the control plane reads them from history ([#5661](https://github.com/everruns/everruns/pull/5661)) by [@chaliy](https://github.com/chaliy)
- fix(usage): account for tool-less session completions ([#5660](https://github.com/everruns/everruns/pull/5660)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump @openuidev/react-lang from 1.0.1 to 1.1.1 in /apps/ui ([#5527](https://github.com/everruns/everruns/pull/5527)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- chore(deps): bump @astrojs/markdown-satteri from 0.4.8 to 0.4.10 in /apps/docs ([#5526](https://github.com/everruns/everruns/pull/5526)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- chore(deps): bump @astrojs/starlight from 0.42.10 to 0.43.1 in /apps/docs ([#5525](https://github.com/everruns/everruns/pull/5525)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- fix(agentd): keep events off the shard-wide change channel ([#5657](https://github.com/everruns/everruns/pull/5657)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump astro from 7.4.9 to 7.4.11 in /apps/docs ([#5658](https://github.com/everruns/everruns/pull/5658)) by [@everruns-housekeeping[bot]](https://github.com/apps/everruns-housekeeping)
- fix(tools): report refusals to the agent as tool errors, not internal errors ([#5656](https://github.com/everruns/everruns/pull/5656)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): release expired provider leases from agentd ([#5652](https://github.com/everruns/everruns/pull/5652)) by [@chaliy](https://github.com/chaliy)
- fix(dataplane): MCP OAuth grants stay with the control plane ([#5653](https://github.com/everruns/everruns/pull/5653)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): ship-first writes reach the object store before they are answered ([#5648](https://github.com/everruns/everruns/pull/5648)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): long sessions mask large results and retry cut-off summaries with more room ([#5647](https://github.com/everruns/everruns/pull/5647)) by [@chaliy](https://github.com/chaliy)
- chore(verifiers): goal targets fit 100 ms batching and 10 s shipping; owner can carry evidence across a goal edit ([#5651](https://github.com/everruns/everruns/pull/5651)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): cap the feed waiting for the control plane and count it ([#5649](https://github.com/everruns/everruns/pull/5649)) by [@chaliy](https://github.com/chaliy)
- feat(ui): render Mermaid diagrams with Pele ([#5646](https://github.com/everruns/everruns/pull/5646)) by [@chaliy](https://github.com/chaliy)
- fix(coordination): let scheduled coordinator runs start threads ([#5645](https://github.com/everruns/everruns/pull/5645)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): an event store outage no longer seals accepted turns ([#5644](https://github.com/everruns/everruns/pull/5644)) by [@chaliy](https://github.com/chaliy)
- fix(agents): clarify Team navigation and bundle ZIP members ([#5643](https://github.com/everruns/everruns/pull/5643)) by [@chaliy](https://github.com/chaliy)
- fix(channels): retain protocol rows across adapter upgrades by [@chaliy](https://github.com/chaliy)
- fix(engine): warn before the turn call limit; team members work threads ([#5640](https://github.com/everruns/everruns/pull/5640)) by [@chaliy](https://github.com/chaliy)
- chore(verifiers): record fault proofs at goal density ([#5641](https://github.com/everruns/everruns/pull/5641)) by [@chaliy](https://github.com/chaliy)
- feat(channels): checkpoint provider writes before dispatch ([#5637](https://github.com/everruns/everruns/pull/5637)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): retry a continuity summary cut off by reasoning ([#5638](https://github.com/everruns/everruns/pull/5638)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): announce inspectable Yolop terminal work ([#5636](https://github.com/everruns/everruns/pull/5636)) by [@chaliy](https://github.com/chaliy)
- fix(server): renew actor leases on a reserved connection ([#5634](https://github.com/everruns/everruns/pull/5634)) by [@chaliy](https://github.com/chaliy)
- feat(verifiers): split the 1M and 75k points by goal ([#5635](https://github.com/everruns/everruns/pull/5635)) by [@chaliy](https://github.com/chaliy)
- test(agentd): seed every shard to the asked density ([#5633](https://github.com/everruns/everruns/pull/5633)) by [@chaliy](https://github.com/chaliy)
- chore(verifiers): record U12 disk full at goal density ([#5632](https://github.com/everruns/everruns/pull/5632)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): plan Slack migration to Channelkit ([#5617](https://github.com/everruns/everruns/pull/5617)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): fence a node whose Raft stops on a fatal storage error ([#5631](https://github.com/everruns/everruns/pull/5631)) by [@chaliy](https://github.com/chaliy)
- fix(sandboxes): separate recoverable workspaces from live compute ([#5618](https://github.com/everruns/everruns/pull/5618)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): retry a failed snapshot upload so a store outage leaves no log hole ([#5630](https://github.com/everruns/everruns/pull/5630)) by [@chaliy](https://github.com/chaliy)
- test(agentd): fault proofs seed their shards to goal density ([#5629](https://github.com/everruns/everruns/pull/5629)) by [@chaliy](https://github.com/chaliy)
- fix(verifiers): fault proofs count at any size; read phased proof results ([#5628](https://github.com/everruns/everruns/pull/5628)) by [@chaliy](https://github.com/chaliy)
- chore(verifiers): record the nightly L2 run of 2026-11-24 ([#5627](https://github.com/everruns/everruns/pull/5627)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): improve completion evidence and provider caching ([#5623](https://github.com/everruns/everruns/pull/5623)) by [@chaliy](https://github.com/chaliy)
- test(agentd): prove a 10-minute object store outage loses no acknowledged write ([#5626](https://github.com/everruns/everruns/pull/5626)) by [@chaliy](https://github.com/chaliy)
- feat(api): namespace platform management with legacy compatibility by [@chaliy](https://github.com/chaliy)
- docs(changelog): announce Yolop terminal workflows by [@chaliy](https://github.com/chaliy)
- fix(verifiers): keep a run going past a broken check; local harnesses use the release build ([#5625](https://github.com/everruns/everruns/pull/5625)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): restart one replica at a time when a shard runs out of memory ([#5624](https://github.com/everruns/everruns/pull/5624)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): describe Yolop task continuity and steering ([#5622](https://github.com/everruns/everruns/pull/5622)) by [@chaliy](https://github.com/chaliy)
- fix(injected): read a session's capability config from its effective layers ([#5621](https://github.com/everruns/everruns/pull/5621)) by [@chaliy](https://github.com/chaliy)
- fix(data-plane): hold a subagent record until its parent is recorded ([#5620](https://github.com/everruns/everruns/pull/5620)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): announce Mira diagnostic workflows ([#5615](https://github.com/everruns/everruns/pull/5615)) by [@chaliy](https://github.com/chaliy)
- test(agentd): measure snapshot memory against a store on disk ([#5610](https://github.com/everruns/everruns/pull/5610)) by [@chaliy](https://github.com/chaliy)
- feat(verifiers): import gate runs in order, with the commit their image was built from ([#5613](https://github.com/everruns/everruns/pull/5613)) by [@chaliy](https://github.com/chaliy)
- feat(verifiers): count calibrated scaled shard soaks in the 75k verifier ([#5614](https://github.com/everruns/everruns/pull/5614)) by [@chaliy](https://github.com/chaliy)
- fix(verifiers): read the shard soak's memory signals ([#5612](https://github.com/everruns/everruns/pull/5612)) by [@chaliy](https://github.com/chaliy)
- chore(verifiers): record the 75k gate run on the bounded memory work ([#5611](https://github.com/everruns/everruns/pull/5611)) by [@chaliy](https://github.com/chaliy)
- fix(chart): point AGENTD_TOPOLOGY at the mounted topology ([#5609](https://github.com/everruns/everruns/pull/5609)) by [@chaliy](https://github.com/chaliy)
- refactor(verifiers): rename validators to verifiers, make the engine goal-agnostic ([#5608](https://github.com/everruns/everruns/pull/5608)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): bounded memory with an emergency fallback ([#5607](https://github.com/everruns/everruns/pull/5607)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): read a session's schedules behind a read barrier ([#5603](https://github.com/everruns/everruns/pull/5603)) by [@chaliy](https://github.com/chaliy)
- feat(validators): add the 75k validator with reliability and durability points ([#5606](https://github.com/everruns/everruns/pull/5606)) by [@chaliy](https://github.com/chaliy)
- feat(validators): add the 1M agents validator ([#5605](https://github.com/everruns/everruns/pull/5605)) by [@chaliy](https://github.com/chaliy)
- feat(models): mark vendor-announced model retirements on profiles ([#5604](https://github.com/everruns/everruns/pull/5604)) by [@chaliy](https://github.com/chaliy)
- feat(agentd): data plane v2 phases 2-4: two-zone storage, moving orgs off v1, agentd on its own ([#5601](https://github.com/everruns/everruns/pull/5601)) by [@chaliy](https://github.com/chaliy)
- feat!: remove machine payments and Docker Container, make Mistral built in ([#5568](https://github.com/everruns/everruns/pull/5568)) by [@chaliy](https://github.com/chaliy)
- fix(triggers): scheduled runs pin their session's sandbox; keep internal errors internal ([#5596](https://github.com/everruns/everruns/pull/5596)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): add Mira evaluation quality workflows ([#5597](https://github.com/everruns/everruns/pull/5597)) by [@chaliy](https://github.com/chaliy)
- feat(engine): skip unstarted tools on explicit redirect ([#5594](https://github.com/everruns/everruns/pull/5594)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): explain unavailable server presets ([#5593](https://github.com/everruns/everruns/pull/5593)) by [@chaliy](https://github.com/chaliy)
- fix(observability): trace Slack delivery outcomes ([#5592](https://github.com/everruns/everruns/pull/5592)) by [@chaliy](https://github.com/chaliy)
- fix(sandboxes): refresh provider state automatically ([#5591](https://github.com/everruns/everruns/pull/5591)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): session spend counts the current turn's calls ([#5580](https://github.com/everruns/everruns/pull/5580)) by [@chaliy](https://github.com/chaliy)
- feat(ui): keep thread reports out of the main chat ([#5590](https://github.com/everruns/everruns/pull/5590)) by [@chaliy](https://github.com/chaliy)
- refactor(agentd): delete the host-call path; shards reach the control plane only through injected servers ([#5589](https://github.com/everruns/everruns/pull/5589)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): never lose an agent's MCP server silently when its sign-in stops working ([#5587](https://github.com/everruns/everruns/pull/5587)) by [@chaliy](https://github.com/chaliy)
- fix(agentd): open Platform Chat before model setup ([#5588](https://github.com/everruns/everruns/pull/5588)) by [@chaliy](https://github.com/chaliy)
- fix(sandboxes): clarify provider state and retry idle pauses ([#5586](https://github.com/everruns/everruns/pull/5586)) by [@chaliy](https://github.com/chaliy)
- fix(console): improve trace, chat, and provider setup ([#5584](https://github.com/everruns/everruns/pull/5584)) by [@chaliy](https://github.com/chaliy)
- refactor(agentd): rename cell to shard, binary and image to agentd ([#5579](https://github.com/everruns/everruns/pull/5579)) by [@chaliy](https://github.com/chaliy)
- fix(triggers): keep a trace when a scheduled run fails ([#5583](https://github.com/everruns/everruns/pull/5583)) by [@chaliy](https://github.com/chaliy)
- fix(ui): mark only Chat's changes as "Changed by chat" ([#5582](https://github.com/everruns/everruns/pull/5582)) by [@chaliy](https://github.com/chaliy)
- fix(k8s): bootstrap storage on verified local clusters ([#5581](https://github.com/everruns/everruns/pull/5581)) by [@chaliy](https://github.com/chaliy)
- feat(agents): monthly agent creation limit, configurable in Settings → Limits ([#5578](https://github.com/everruns/everruns/pull/5578)) by [@chaliy](https://github.com/chaliy)
- feat(dataplane): hosted features reach v2 cells over MCP with session tokens ([#5577](https://github.com/everruns/everruns/pull/5577)) by [@chaliy](https://github.com/chaliy)
- refactor(agentd): move crates/cell to crates/agentd ([#5575](https://github.com/everruns/everruns/pull/5575)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): injected capabilities served by the control plane over MCP ([#5573](https://github.com/everruns/everruns/pull/5573)) by [@chaliy](https://github.com/chaliy)
- feat(gemini): Interactions API with server-kept conversation and native computer use ([#5574](https://github.com/everruns/everruns/pull/5574)) by [@chaliy](https://github.com/chaliy)
- feat(compaction): add opt-in quality monitoring ([#5571](https://github.com/everruns/everruns/pull/5571)) by [@chaliy](https://github.com/chaliy)
- feat(integrations): Browserless saved logins and Parallel web decisions ([#5572](https://github.com/everruns/everruns/pull/5572)) by [@chaliy](https://github.com/chaliy)
- feat(sandboxes): copy the parent's sandbox into forks and subagents ([#5566](https://github.com/everruns/everruns/pull/5566)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): Yolop 0.24.0 release notes ([#5570](https://github.com/everruns/everruns/pull/5570)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): enforce monthly quota for restricted ingress writers ([#5569](https://github.com/everruns/everruns/pull/5569)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): explain Yolop continuation wake fix ([#5567](https://github.com/everruns/everruns/pull/5567)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): enforce configurable monthly creation limits ([#5562](https://github.com/everruns/everruns/pull/5562)) by [@chaliy](https://github.com/chaliy)
- fix(data-plane): v2 release batch: move import hold, settings sync order, edge-down databases, WAL refusal, storage times ([#5565](https://github.com/everruns/everruns/pull/5565)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): recover shell results and clarify trace failures ([#5564](https://github.com/everruns/everruns/pull/5564)) by [@chaliy](https://github.com/chaliy)
- ci(docker): publish on-demand main snapshot images by SHA ([#5559](https://github.com/everruns/everruns/pull/5559)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): show connected MCP servers' interactive views (MCP Apps) ([#5558](https://github.com/everruns/everruns/pull/5558)) by [@chaliy](https://github.com/chaliy)
- feat(helm): route Kubernetes Ingress directly by default ([#5561](https://github.com/everruns/everruns/pull/5561)) by [@chaliy](https://github.com/chaliy)
- fix(ci): catch capability rollout regressions before merge ([#5560](https://github.com/everruns/everruns/pull/5560)) by [@chaliy](https://github.com/chaliy)
- feat(agents): publish Agent views in chat ([#5554](https://github.com/everruns/everruns/pull/5554)) by [@chaliy](https://github.com/chaliy)
- feat(anthropic): fast mode for Claude Opus 5.5 and Fable 5.2 ([#5557](https://github.com/everruns/everruns/pull/5557)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): recover tool evidence and qualify with Mira ([#5553](https://github.com/everruns/everruns/pull/5553)) by [@chaliy](https://github.com/chaliy)
- feat(evals): import Harbor ATIF-v2.0 trajectories as eval cases ([#5556](https://github.com/everruns/everruns/pull/5556)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): agents read their own session spend in dollars ([#5555](https://github.com/everruns/everruns/pull/5555)) by [@chaliy](https://github.com/chaliy)
- feat(conversation): send files with send_message ([#5551](https://github.com/everruns/everruns/pull/5551)) by [@chaliy](https://github.com/chaliy)
- feat(agents): generate an agent's avatar in one step ([#5552](https://github.com/everruns/everruns/pull/5552)) by [@chaliy](https://github.com/chaliy)
- feat(platform): enable Dreaming, Monitoring, and Knowledge ([#5550](https://github.com/everruns/everruns/pull/5550)) by [@chaliy](https://github.com/chaliy)
- feat(data-plane): wait=true, fork files, saved-script triggers and voice calls on cells ([#5548](https://github.com/everruns/everruns/pull/5548)) by [@chaliy](https://github.com/chaliy)
- test(cell): await the dream Memory lookup after its claim ([#5547](https://github.com/everruns/everruns/pull/5547)) by [@chaliy](https://github.com/chaliy)
- feat(data-plane): a session's own MCP servers join its turns on cells ([#5542](https://github.com/everruns/everruns/pull/5542)) by [@chaliy](https://github.com/chaliy)
- test(compaction): align preview checks and default docs ([#5546](https://github.com/everruns/everruns/pull/5546)) by [@chaliy](https://github.com/chaliy)
- feat(subagents): helper models, so subagents can run on a different model ([#5545](https://github.com/everruns/everruns/pull/5545)) by [@chaliy](https://github.com/chaliy)
- feat(data-plane): move running v1 sessions and orgs onto their data plane ([#5544](https://github.com/everruns/everruns/pull/5544)) by [@chaliy](https://github.com/chaliy)
- fix(data-plane): write host calls run once, settings syncs are never lost, push secrets stay off cells, cell subagents get a record ([#5543](https://github.com/everruns/everruns/pull/5543)) by [@chaliy](https://github.com/chaliy)
- feat(compaction): persist portable continuity for long sessions ([#5494](https://github.com/everruns/everruns/pull/5494)) by [@chaliy](https://github.com/chaliy)
- feat(models): model presets, Coding default and agent "Models from" ([#5540](https://github.com/everruns/everruns/pull/5540)) by [@chaliy](https://github.com/chaliy)
- feat(data-plane): the remaining capabilities and dreaming on cells ([#5541](https://github.com/everruns/everruns/pull/5541)) by [@chaliy](https://github.com/chaliy)
- feat(data-plane): Console Chat on cells ([#5538](https://github.com/everruns/everruns/pull/5538)) by [@chaliy](https://github.com/chaliy)
- feat(data-plane): session SQL databases live in the session's cell ([#5537](https://github.com/everruns/everruns/pull/5537)) by [@chaliy](https://github.com/chaliy)
- feat(data-plane): git, Changes, chat MCP servers and task push configs on cells ([#5539](https://github.com/everruns/everruns/pull/5539)) by [@chaliy](https://github.com/chaliy)
- feat(harnesses): list and adopt harness examples from the CLI and MCP ([#5536](https://github.com/everruns/everruns/pull/5536)) by [@chaliy](https://github.com/chaliy)
- feat(data-plane): Memory and capability files on cells ([#5535](https://github.com/everruns/everruns/pull/5535)) by [@chaliy](https://github.com/chaliy)
- fix(ui): improve sessions and gate extractions ([#5532](https://github.com/everruns/everruns/pull/5532)) by [@chaliy](https://github.com/chaliy)
- fix(worker): accept larger session media writes ([#5534](https://github.com/everruns/everruns/pull/5534)) by [@chaliy](https://github.com/chaliy)
- feat(data-plane): MCP servers that act as a person, and the shell's everruns command, on cells ([#5531](https://github.com/everruns/everruns/pull/5531)) by [@chaliy](https://github.com/chaliy)
- feat(slack): upload artifacts from session files ([#5533](https://github.com/everruns/everruns/pull/5533)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): send x-mcp-header tool parameters as Mcp-Param headers ([#5530](https://github.com/everruns/everruns/pull/5530)) by [@chaliy](https://github.com/chaliy)
- feat(gemini): add Gemini 4 Hydrogen, Neon and Carbon ([#5519](https://github.com/everruns/everruns/pull/5519)) by [@chaliy](https://github.com/chaliy)
- fix(workers): clear false System doctor worker warnings (versions, NATS) ([#5523](https://github.com/everruns/everruns/pull/5523)) by [@chaliy](https://github.com/chaliy)
- feat(data-plane): a v2 org's whole agent catalog reaches its cells ([#5522](https://github.com/everruns/everruns/pull/5522)) by [@chaliy](https://github.com/chaliy)
- fix(deps): bump Bashkit to 0.21.1 for patched Wasmtime 49.0.6 ([#5520](https://github.com/everruns/everruns/pull/5520)) by [@chaliy](https://github.com/chaliy)
- feat(ui): regroup console navigation into Build, Activity and Blocks ([#5521](https://github.com/everruns/everruns/pull/5521)) by [@chaliy](https://github.com/chaliy)
- feat(data-plane): sessions with their own settings run on a cell ([#5518](https://github.com/everruns/everruns/pull/5518)) by [@chaliy](https://github.com/chaliy)
- feat(cell): capabilities declare the host calls their tools make ([#5517](https://github.com/everruns/everruns/pull/5517)) by [@chaliy](https://github.com/chaliy)
- feat(cell): session commands and session route planes are declared once ([#5516](https://github.com/everruns/everruns/pull/5516)) by [@chaliy](https://github.com/chaliy)
- feat(cell): an org's settings travel with its data plane config ([#5515](https://github.com/everruns/everruns/pull/5515)) by [@chaliy](https://github.com/chaliy)
- test(stress): widen fsync shim timing margin for slow CI disks ([#5514](https://github.com/everruns/everruns/pull/5514)) by [@chaliy](https://github.com/chaliy)
- fix(cell): connection lookups act as the turn's person on a data plane ([#5513](https://github.com/everruns/everruns/pull/5513)) by [@chaliy](https://github.com/chaliy)
- feat(cell): host calls, the one way a cell asks its control plane ([#5512](https://github.com/everruns/everruns/pull/5512)) by [@chaliy](https://github.com/chaliy)
- feat(server): one reader for a session's events on either plane ([#5511](https://github.com/everruns/everruns/pull/5511)) by [@chaliy](https://github.com/chaliy)
- feat(cell): load driver signs in as an org of a joined control plane ([#5510](https://github.com/everruns/everruns/pull/5510)) by [@chaliy](https://github.com/chaliy)
- feat(self-hosted): data plane v2 by default for Docker Compose, Helm and local dev ([#5509](https://github.com/everruns/everruns/pull/5509)) by [@chaliy](https://github.com/chaliy)
- feat(ui): show edit_file results as highlighted diffs ([#5508](https://github.com/everruns/everruns/pull/5508)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): record the 75k feature-mix run that passed step 11.7 ([#5507](https://github.com/everruns/everruns/pull/5507)) by [@chaliy](https://github.com/chaliy)
- fix(cell): a cell short of memory starts no queued turns past a floor ([#5506](https://github.com/everruns/everruns/pull/5506)) by [@chaliy](https://github.com/chaliy)
- fix(openai): cache GPT-6.2 prompts with an explicit prefix breakpoint ([#5505](https://github.com/everruns/everruns/pull/5505)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the cargo group (18 updates, jsonwebtoken held) ([#5504](https://github.com/everruns/everruns/pull/5504)) by [@chaliy](https://github.com/chaliy)
- feat(cell): feature mix for the 75k load run ([#5501](https://github.com/everruns/everruns/pull/5501)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump Playwright to 1.65.0 in ui and docs ([#5503](https://github.com/everruns/everruns/pull/5503)) by [@chaliy](https://github.com/chaliy)
- test(cell): read control-plane events once the turns are committed ([#5502](https://github.com/everruns/everruns/pull/5502)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump rust from 1.99.1-slim to 1.100.0-slim in /crates/server ([#5471](https://github.com/everruns/everruns/pull/5471)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- fix(ui): start a new side chat beside the page from the switcher ([#5500](https://github.com/everruns/everruns/pull/5500)) by [@chaliy](https://github.com/chaliy)
- feat(cell): session SQL databases on cells; data plane link fails closed ([#5497](https://github.com/everruns/everruns/pull/5497)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump @astrojs/markdown-satteri from 0.4.6 to 0.4.8 in /apps/docs ([#5476](https://github.com/everruns/everruns/pull/5476)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- test(cell): wait for a caught-up read in stream ordering tests ([#5499](https://github.com/everruns/everruns/pull/5499)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump @astrojs/starlight from 0.42.8 to 0.42.10 in /apps/docs ([#5477](https://github.com/everruns/everruns/pull/5477)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- chore(deps): bump marked from 18.1.3 to 18.2.0 in /apps/docs ([#5478](https://github.com/everruns/everruns/pull/5478)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- chore(deps): bump astro from 7.4.7 to 7.4.9 in /apps/docs ([#5485](https://github.com/everruns/everruns/pull/5485)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- chore(deps): bump rust from 1.99.1-slim to 1.100.0-slim in /crates/worker ([#5472](https://github.com/everruns/everruns/pull/5472)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- chore(deps): bump rust from 1.99.1-slim-bookworm to 1.100.0-slim-bookworm in /docker ([#5473](https://github.com/everruns/everruns/pull/5473)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- feat(cell): Slack actions and product docs on data plane v2 cells ([#5496](https://github.com/everruns/everruns/pull/5496)) by [@chaliy](https://github.com/chaliy)
- feat(cell): Platform Chat on data plane v2 cells ([#5495](https://github.com/everruns/everruns/pull/5495)) by [@chaliy](https://github.com/chaliy)
- feat(cell): Poppy calls and org egress grants on data plane v2 cells ([#5493](https://github.com/everruns/everruns/pull/5493)) by [@chaliy](https://github.com/chaliy)
- feat(sandboxes): record lifecycle causes and diagnose sandboxes ([#5491](https://github.com/everruns/everruns/pull/5491)) by [@chaliy](https://github.com/chaliy)
- feat(cell): knowledge tools on data plane v2 cells ([#5492](https://github.com/everruns/everruns/pull/5492)) by [@chaliy](https://github.com/chaliy)
- feat(cell): answer tools' org lookups from the control plane (step 11.6b) ([#5490](https://github.com/everruns/everruns/pull/5490)) by [@chaliy](https://github.com/chaliy)
- feat(cell): a full org's session features and the hosted capability catalog on data plane v2 (step 11.6a parts 2-4, 11.6b) ([#5486](https://github.com/everruns/everruns/pull/5486)) by [@chaliy](https://github.com/chaliy)
- feat!: remove the Reports feature and drop its tables ([#5487](https://github.com/everruns/everruns/pull/5487)) by [@chaliy](https://github.com/chaliy)
- fix(health): link blocked Slack fixes to the step that unblocks them ([#5489](https://github.com/everruns/everruns/pull/5489)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove ambiguous new side chat header button ([#5488](https://github.com/everruns/everruns/pull/5488)) by [@chaliy](https://github.com/chaliy)
- feat(models): support GPT-6.2 Astra and Sol ([#5484](https://github.com/everruns/everruns/pull/5484)) by [@chaliy](https://github.com/chaliy)
- fix(cell): don't move an idle session whose schedule is about to fire ([#5483](https://github.com/everruns/everruns/pull/5483)) by [@chaliy](https://github.com/chaliy)
- feat(cell): serve a v2 session's trace, reactions, ratings, question answers, context and export (data plane v2 step 11.6a) ([#5480](https://github.com/everruns/everruns/pull/5480)) by [@chaliy](https://github.com/chaliy)
- fix(docs): sitemap lastmod is each page's last git change, not the build date ([#5481](https://github.com/everruns/everruns/pull/5481)) by [@chaliy](https://github.com/chaliy)
- fix(cell): keep retrying a new session's stream until its stream node has applied it ([#5470](https://github.com/everruns/everruns/pull/5470)) by [@chaliy](https://github.com/chaliy)
- feat(cell): channels, observers, trace exports and warehouse export on data plane v2 (step 11.5) ([#5469](https://github.com/everruns/everruns/pull/5469)) by [@chaliy](https://github.com/chaliy)
- feat(ui): auto approval mode settings, session switch and review marks ([#5468](https://github.com/everruns/everruns/pull/5468)) by [@chaliy](https://github.com/chaliy)
- feat(cell): schedules, triggers, detached calls and subagents on a v2 data plane ([#5467](https://github.com/everruns/everruns/pull/5467)) by [@chaliy](https://github.com/chaliy)
- feat(approval): auto approval mode with a reviewer model ([#5464](https://github.com/everruns/everruns/pull/5464)) by [@chaliy](https://github.com/chaliy)
- feat(cell): sandboxes on a v2 data plane ([#5466](https://github.com/everruns/everruns/pull/5466)) by [@chaliy](https://github.com/chaliy)
- feat(cell): MCP servers and OAuth grants on a v2 data plane ([#5465](https://github.com/everruns/everruns/pull/5465)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump next from 16.4.3 to 16.4.5 in /apps/chat-ui in the npm_and_yarn group across 1 directory ([#5458](https://github.com/everruns/everruns/pull/5458)) by [@dependabot[bot]](https://github.com/apps/dependabot)
- feat(cell): session files on a v2 data plane ([#5461](https://github.com/everruns/everruns/pull/5461)) by [@chaliy](https://github.com/chaliy)
- feat(llmsim): long-session and provider realism, long-lived load clients ([#5462](https://github.com/everruns/everruns/pull/5462)) by [@chaliy](https://github.com/chaliy)
- fix(schedules): make dispatch crash and retry idempotent ([#5463](https://github.com/everruns/everruns/pull/5463)) by [@chaliy](https://github.com/chaliy)
- fix(skills): check what changed before naming a cause; use the connected MCP server ([#5460](https://github.com/everruns/everruns/pull/5460)) by [@chaliy](https://github.com/chaliy)
- feat(skills): one everruns skill with task guides, everywhere ([#5459](https://github.com/everruns/everruns/pull/5459)) by [@chaliy](https://github.com/chaliy)
- feat(serve): declare sandbox and workspace policy per agent ([#5456](https://github.com/everruns/everruns/pull/5456)) by [@chaliy](https://github.com/chaliy)
- chore(cell): record step 10 overload and rejoin runs; bucket protection moves to step 11 ([#5457](https://github.com/everruns/everruns/pull/5457)) by [@chaliy](https://github.com/chaliy)
- fix(cell): rejoin without running out of memory; usage command for load runs ([#5455](https://github.com/everruns/everruns/pull/5455)) by [@chaliy](https://github.com/chaliy)
- docs: align runtime and operations guidance with session actors ([#5451](https://github.com/everruns/everruns/pull/5451)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.54.0.

## [0.53.1] - 2026-11-16

Changelog: https://everruns.com/docs/changelog/2026-11-16-everruns-0-53-1/

A patch release. `everruns-integrations` 0.53.0 does not compile on Windows when `kubernetes-sandbox` is on (`everruns-capabilities`' `hosted-integration-catalog` turns it on); 0.53.1 fixes that ([#5443](https://github.com/everruns/everruns/pull/5443)). It also carries the fixes and small UI changes merged since 0.53.0.

### What's Changed

- fix(evals): resolve default harness when an eval target names none ([#5406](https://github.com/everruns/everruns/pull/5406)) by [@chaliy](https://github.com/chaliy)
- fix(cell): only the leader copies its snapshots to the object store ([#5448](https://github.com/everruns/everruns/pull/5448)) by [@chaliy](https://github.com/chaliy)
- fix(cell): a follower killed under load rejoins and catches up ([#5447](https://github.com/everruns/everruns/pull/5447)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): show a page for agents when a browser opens /mcp ([#5446](https://github.com/everruns/everruns/pull/5446)) by [@chaliy](https://github.com/chaliy)
- fix(integrations): build the sandbox guest client on Windows ([#5443](https://github.com/everruns/everruns/pull/5443)) by [@chaliy](https://github.com/chaliy)
- feat(ui): one provider credentials drawer with sign-in vs API key choice ([#5444](https://github.com/everruns/everruns/pull/5444)) by [@chaliy](https://github.com/chaliy)
- feat(monitoring): hide live Execution for organizations on cells ([#5442](https://github.com/everruns/everruns/pull/5442)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.53.1.

## [0.53.0] - 2026-11-15

Changelog: https://everruns.com/docs/changelog/2026-11-15-everruns-0-53-0/

### Highlights

- **Isolated sandboxes on your own cluster** - A self-hosted Everruns runs agent sandboxes itself: one pod per sandbox on the deployment's own Kubernetes cluster, with its own kernel under AWS Nitro Sandboxes, gVisor or Kata, egress enforced by NetworkPolicy, pause and resume that keep the workspace, and a desktop image, with no sandbox provider account ([changelog](https://everruns.com/docs/changelog/2026-11-15-isolated-sandboxes/), [#5417](https://github.com/everruns/everruns/pull/5417)).
- **Native tracing to Langfuse and LangSmith** - Send agent traces to Langfuse and LangSmith with organization defaults, per-agent routing, encrypted credentials and explicit content capture ([changelog](https://everruns.com/docs/changelog/2026-11-12-native-tracing-destinations/), [#5394](https://github.com/everruns/everruns/pull/5394)).
- **Framework application services** - Framework agents extract typed fields without an agent loop, connect to GitHub, MCP and Slack with application credentials, project traces and run evaluations, route event triggers, keep session SQL and memory, drive E2B sandboxes, and can cancel one running tool call without ending the turn ([changelog](https://everruns.com/docs/changelog/2026-11-13-native-extractions/), [changelog](https://everruns.com/docs/changelog/2026-11-15-framework-authenticated-integrations/), [changelog](https://everruns.com/docs/changelog/2026-11-15-framework-evaluation-trace-projection/), [changelog](https://everruns.com/docs/changelog/2026-11-15-framework-session-data-services/), [#5397](https://github.com/everruns/everruns/pull/5397), [#5408](https://github.com/everruns/everruns/pull/5408), [#5384](https://github.com/everruns/everruns/pull/5384)).
- **Gemini Decision 1** - Google's decision model answers typed decisions under a Gemini or OpenRouter provider, reads attached images, audio, video and PDFs, and can answer a deployment's guardrail checks ([changelog](https://everruns.com/docs/changelog/2026-11-12-gemini-decision-1/), [changelog](https://everruns.com/docs/changelog/2026-11-12-gemini-decisions-media/), [#5371](https://github.com/everruns/everruns/pull/5371), [#5373](https://github.com/everruns/everruns/pull/5373)).
- **Classic layout with floating or docked Chat** - Classic is the default layout again, and its Chat can float over the page or dock beside it while still seeing the page ([changelog](https://everruns.com/docs/changelog/2026-11-15-classic-floating-docked-chat/), [#5402](https://github.com/everruns/everruns/pull/5402), [#5403](https://github.com/everruns/everruns/pull/5403)).
- **Shell Code Mode** - Tools in Shell is now Shell Code Mode, MCP replies print as plain JSON for `jq`, and a new example drives a 1,000-tool MCP server from one script ([changelog](https://everruns.com/docs/changelog/2026-11-15-shell-code-mode/), [changelog](https://everruns.com/docs/changelog/2026-11-15-shell-code-mode-mcp-json/), [#5415](https://github.com/everruns/everruns/pull/5415), [#5418](https://github.com/everruns/everruns/pull/5418), [#5412](https://github.com/everruns/everruns/pull/5412)).
- **Work toward 75,000 agents continues** - Sessions on the cell-based data plane now run end to end through the edge, cells recover from losing their storage node, and production-shaped load runs on EKS ([#5364](https://github.com/everruns/everruns/pull/5364), [#5375](https://github.com/everruns/everruns/pull/5375), [#5385](https://github.com/everruns/everruns/pull/5385)).

### Upgrade Notes

- Browserless, Modal and MCP Events no longer need feature flags; observers and evals keep organization opt-in. Agent changes always require a reason, with no warning-only opt-out. The Sprites sandbox integration is removed: close Sprites resources in the provider account and move agents to another sandbox provider before upgrading ([changelog](https://everruns.com/docs/changelog/2026-11-12-built-in-integrations/), [#5380](https://github.com/everruns/everruns/pull/5380)).

### What's Changed

- fix(server): recover NATS after startup polling fallback ([#5439](https://github.com/everruns/everruns/pull/5439)) by [@chaliy](https://github.com/chaliy)
- feat(monitoring): optional 10-second cell detail and changelog entry ([#5437](https://github.com/everruns/everruns/pull/5437)) by [@chaliy](https://github.com/chaliy)
- test(llm): re-sample the tool-reveal cache check when the model skips tool_search ([#5438](https://github.com/everruns/everruns/pull/5438)) by [@chaliy](https://github.com/chaliy)
- fix(providers): finish OpenRouter sign-in without a live session cookie ([#5434](https://github.com/everruns/everruns/pull/5434)) by [@chaliy](https://github.com/chaliy)
- feat(slack): default new channels to per-channel sessions and relevant replies ([#5435](https://github.com/everruns/everruns/pull/5435)) by [@chaliy](https://github.com/chaliy)
- fix(slack): finish local Socket Mode installs in Slack instead of OAuth ([#5433](https://github.com/everruns/everruns/pull/5433)) by [@chaliy](https://github.com/chaliy)
- feat(monitoring): fleet timeline with cells, sessions and agents ([#5419](https://github.com/everruns/everruns/pull/5419)) by [@chaliy](https://github.com/chaliy)
- fix(ci): allocate a free port for chaos NATS ([#5432](https://github.com/everruns/everruns/pull/5432)) by [@chaliy](https://github.com/chaliy)
- feat(github): let an agent merge its pull request ([#5430](https://github.com/everruns/everruns/pull/5430)) by [@chaliy](https://github.com/chaliy)
- feat(sandboxes): platform gate for isolated sandbox runs ([#5428](https://github.com/everruns/everruns/pull/5428)) by [@chaliy](https://github.com/chaliy)
- feat(cell): shed new work when a cell runs short of memory ([#5431](https://github.com/everruns/everruns/pull/5431)) by [@chaliy](https://github.com/chaliy)
- fix(ui): name saved changes, auto-dismiss the bar, fold model toggles ([#5427](https://github.com/everruns/everruns/pull/5427)) by [@chaliy](https://github.com/chaliy)
- fix(cli): k8s destroy checks the cluster first; add k8s/docker health ([#5424](https://github.com/everruns/everruns/pull/5424)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): share OAuth protocol across hosts ([#5420](https://github.com/everruns/everruns/pull/5420)) by [@chaliy](https://github.com/chaliy)
- test(cell): wait for restored history across replicas ([#5425](https://github.com/everruns/everruns/pull/5425)) by [@chaliy](https://github.com/chaliy)
- feat(ui): say when a link switched you to another org, with a way back ([#5426](https://github.com/everruns/everruns/pull/5426)) by [@chaliy](https://github.com/chaliy)
- test(cell): wait for a one-org restore to apply before reading ([#5423](https://github.com/everruns/everruns/pull/5423)) by [@chaliy](https://github.com/chaliy)
- fix(cell): free stored history before installing a snapshot ([#5421](https://github.com/everruns/everruns/pull/5421)) by [@chaliy](https://github.com/chaliy)
- fix(ui): open cross-org links in the owning org without reloading the app twice ([#5422](https://github.com/everruns/everruns/pull/5422)) by [@chaliy](https://github.com/chaliy)
- feat(sandboxes): isolated sandboxes as pods on the deployment's own cluster ([#5417](https://github.com/everruns/everruns/pull/5417)) by [@chaliy](https://github.com/chaliy)
- fix(shell-code-mode): print MCP text replies as JSON and measure many-call tasks ([#5418](https://github.com/everruns/everruns/pull/5418)) by [@chaliy](https://github.com/chaliy)
- fix(core): continue stopped turns and keep local credit waits going ([#5416](https://github.com/everruns/everruns/pull/5416)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): rename Tools in Shell to Shell Code Mode ([#5415](https://github.com/everruns/everruns/pull/5415)) by [@chaliy](https://github.com/chaliy)
- docs(examples): promote code mode to a full example with a recorded demo ([#5412](https://github.com/everruns/everruns/pull/5412)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): preserve workspace state and separate UI rendering ([#5413](https://github.com/everruns/everruns/pull/5413)) by [@chaliy](https://github.com/chaliy)
- chore(llmsim): move to llmsim 0.8.0 and its built-in scenarios ([#5393](https://github.com/everruns/everruns/pull/5393)) by [@chaliy](https://github.com/chaliy)
- fix(cell): ignore an old cell's reply after a session moves ([#5414](https://github.com/everruns/everruns/pull/5414)) by [@chaliy](https://github.com/chaliy)
- feat(cell): name stalled turns in load runs and show why a session waits ([#5411](https://github.com/everruns/everruns/pull/5411)) by [@chaliy](https://github.com/chaliy)
- fix(ci): install make for the cell image build ([#5410](https://github.com/everruns/everruns/pull/5410)) by [@chaliy](https://github.com/chaliy)
- fix(cell): a node's memory budget caps the whole process ([#5409](https://github.com/everruns/everruns/pull/5409)) by [@chaliy](https://github.com/chaliy)
- feat(framework): add standalone application services ([#5408](https://github.com/everruns/everruns/pull/5408)) by [@chaliy](https://github.com/chaliy)
- test(cell): gate debug streaming latency on batching, not burst ([#5407](https://github.com/everruns/everruns/pull/5407)) by [@chaliy](https://github.com/chaliy)
- fix(cell): keep only the last turn's response receipts in memory ([#5405](https://github.com/everruns/everruns/pull/5405)) by [@chaliy](https://github.com/chaliy)
- docs(examples): add code mode example over a 1,000-tool MCP server ([#5404](https://github.com/everruns/everruns/pull/5404)) by [@chaliy](https://github.com/chaliy)
- feat(ui): floating and docked Chat in the Classic layout ([#5403](https://github.com/everruns/everruns/pull/5403)) by [@chaliy](https://github.com/chaliy)
- feat(ui): make Classic the default layout and show the chat divider ([#5402](https://github.com/everruns/everruns/pull/5402)) by [@chaliy](https://github.com/chaliy)
- fix(ci): allocate the chaos postgres host port ([#5401](https://github.com/everruns/everruns/pull/5401)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump astro from 7.4.5 to 7.4.7 in /apps/docs ([#5400](https://github.com/everruns/everruns/pull/5400)) by [@chaliy](https://github.com/chaliy)
- feat(extractions): add native typed extraction services ([#5397](https://github.com/everruns/everruns/pull/5397)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): explain explicit yolop worktree choice ([#5398](https://github.com/everruns/everruns/pull/5398)) by [@chaliy](https://github.com/chaliy)
- perf(tasks): suppress unchanged task list polls ([#5396](https://github.com/everruns/everruns/pull/5396)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): budget model-visible tool schemas ([#5395](https://github.com/everruns/everruns/pull/5395)) by [@chaliy](https://github.com/chaliy)
- feat(tracing): add native Langfuse and LangSmith destinations ([#5394](https://github.com/everruns/everruns/pull/5394)) by [@chaliy](https://github.com/chaliy)
- refactor(slack): remove frozen App reads from channel actions ([#5372](https://github.com/everruns/everruns/pull/5372)) by [@chaliy](https://github.com/chaliy)
- feat(core): cancel one running tool call without cancelling its turn ([#5384](https://github.com/everruns/everruns/pull/5384)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch transitive hono, glob and minimatch advisories ([#5392](https://github.com/everruns/everruns/pull/5392)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump hono from 4.13.14 to 4.13.18 in /apps/chat-ui in the npm_and_yarn group across 1 directory ([#5388](https://github.com/everruns/everruns/pull/5388)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- test(ui): allow cold harness page compilation ([#5390](https://github.com/everruns/everruns/pull/5390)) by [@chaliy](https://github.com/chaliy)
- test(server): align catalog and agent-context fixtures ([#5389](https://github.com/everruns/everruns/pull/5389)) by [@chaliy](https://github.com/chaliy)
- fix(ui): load the complete capability catalog ([#5386](https://github.com/everruns/everruns/pull/5386)) by [@chaliy](https://github.com/chaliy)
- test(a2ui): align prompt contract with canonical wire version ([#5387](https://github.com/everruns/everruns/pull/5387)) by [@chaliy](https://github.com/chaliy)
- feat(cell): data plane v2 step 10: inspector, SLO gauges, runbooks, cell image, production-shaped load ([#5385](https://github.com/everruns/everruns/pull/5385)) by [@chaliy](https://github.com/chaliy)
- fix(ui): accept canonical A2UI 1.0 wire versions ([#5383](https://github.com/everruns/everruns/pull/5383)) by [@chaliy](https://github.com/chaliy)
- feat(flags): make integrations and agent reasons built in ([#5380](https://github.com/everruns/everruns/pull/5380)) by [@chaliy](https://github.com/chaliy)
- feat(core): always-check reviews answers that ran no tools ([#5382](https://github.com/everruns/everruns/pull/5382)) by [@chaliy](https://github.com/chaliy)
- fix(ci): stabilize checks and authoritative cell tenant lookup ([#5381](https://github.com/everruns/everruns/pull/5381)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): Yolop speaks ACP v2 ([#5378](https://github.com/everruns/everruns/pull/5378)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): runnable Gemini Decision 1 example with real output ([#5379](https://github.com/everruns/everruns/pull/5379)) by [@chaliy](https://github.com/chaliy)
- feat(slack): add requester-only private approval cards ([#5374](https://github.com/everruns/everruns/pull/5374)) by [@chaliy](https://github.com/chaliy)
- docs: fit prompts and diagrams to the page, add Framework integrations page ([#5377](https://github.com/everruns/everruns/pull/5377)) by [@chaliy](https://github.com/chaliy)
- chore(docs): page-view-only Google tag, sharper crate metadata ([#5376](https://github.com/everruns/everruns/pull/5376)) by [@chaliy](https://github.com/chaliy)
- feat(cell): disaster recovery for data plane v2 (step 9) ([#5375](https://github.com/everruns/everruns/pull/5375)) by [@chaliy](https://github.com/chaliy)
- feat(decisions): Gemini decisions read media; deployment gemini driver ([#5373](https://github.com/everruns/everruns/pull/5373)) by [@chaliy](https://github.com/chaliy)
- feat(decisions): serve Gemini Decision 1 through the Gemini provider ([#5371](https://github.com/everruns/everruns/pull/5371)) by [@chaliy](https://github.com/chaliy)
- test(cell): read a session's epoch from one view ([#5370](https://github.com/everruns/everruns/pull/5370)) by [@chaliy](https://github.com/chaliy)
- fix(ci): name why a dispatched revision is refused ([#5362](https://github.com/everruns/everruns/pull/5362)) by [@chaliy](https://github.com/chaliy)
- fix(cell): race-free test fleet ports, withdraw abandoned pulls ([#5369](https://github.com/everruns/everruns/pull/5369)) by [@chaliy](https://github.com/chaliy)
- fix(engine): fail the Engine claim on a busy database ([#5368](https://github.com/everruns/everruns/pull/5368)) by [@chaliy](https://github.com/chaliy)
- fix(ci): connect LlmSim in the Compose quickstart smoke ([#5363](https://github.com/everruns/everruns/pull/5363)) by [@chaliy](https://github.com/chaliy)
- feat(cell): data plane v2 step 8, v2 sessions end to end through the edge ([#5364](https://github.com/everruns/everruns/pull/5364)) by [@chaliy](https://github.com/chaliy)
- test(e2b): wait longer for a cleared egress proxy, report E2B state ([#5365](https://github.com/everruns/everruns/pull/5365)) by [@chaliy](https://github.com/chaliy)
- ci: give the S3 blob backend job room for a cold cache ([#5366](https://github.com/everruns/everruns/pull/5366)) by [@chaliy](https://github.com/chaliy)
- test(llm): retry a live turn whose request never reached the provider ([#5367](https://github.com/everruns/everruns/pull/5367)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.53.0. The crates were published from the release commit (a2cc6e5); #5419, #5432, #5433, #5434, #5435, #5437, #5438 and #5439 ship in the v0.53.0 server, worker, images and CLI binaries only.

## [0.52.0] - 2026-11-11

Changelog: https://everruns.com/docs/changelog/2026-11-11-everruns-0-52-0/

### Highlights

- **Install on Kubernetes** - `everruns k8s up` installs Everruns into a cluster, the Helm chart upgrades several servers without downtime, `docker up --tunnel` gives a local instance a public address, and Slack connects over Socket Mode ([changelog](https://everruns.com/docs/changelog/2026-11-08-everruns-k8s-up/), [#5277](https://github.com/everruns/everruns/pull/5277), [#5275](https://github.com/everruns/everruns/pull/5275), [#5276](https://github.com/everruns/everruns/pull/5276), [#5279](https://github.com/everruns/everruns/pull/5279)).
- **Agents acknowledge Slack messages** - An agent in Slack reacts 👀 when it starts on a message and ✅ when it has answered, unless its instructions say otherwise; connecting a Slack channel turns on reactions, and a new agent check flags a Slack agent without them ([docs](https://everruns.com/docs/capabilities/slack/#acknowledging-messages), [#5247](https://github.com/everruns/everruns/pull/5247), [#5271](https://github.com/everruns/everruns/pull/5271)).
- **New models** - Meta's Muse Ember, its cheapest model, arrives with Muse Spark 1.1, Spark Open and Glimmer 30B; Claude Fable 5.2 and Mythos 5.2 arrive for Anthropic providers; and an organization research model lets research agents follow one choice ([changelog](https://everruns.com/docs/changelog/2026-11-09-muse-ember/), [changelog](https://everruns.com/docs/changelog/2026-11-09-claude-fable-mythos-5-2/), [#5305](https://github.com/everruns/everruns/pull/5305), [#5299](https://github.com/everruns/everruns/pull/5299), [#5308](https://github.com/everruns/everruns/pull/5308)).
- **Rooms** - People and agents talk in one shared room. Agents wake when a message addresses them or is relevant to them, rooms keep versioned shared files, and the console shows the room live ([changelog](https://everruns.com/docs/changelog/2026-11-10-rooms/), [#5317](https://github.com/everruns/everruns/pull/5317), [#5326](https://github.com/everruns/everruns/pull/5326), [#5330](https://github.com/everruns/everruns/pull/5330), [#5342](https://github.com/everruns/everruns/pull/5342)).
- **Work toward 75,000 agents begins** - We started the milestone of running 75,000 agents at once: workers admit turns by memory instead of fixed slots, turn paths read less from the database, and the first steps of a cell-based data plane landed ([changelog](https://everruns.com/docs/changelog/2026-11-06-workers-run-thousands-of-turns/), [#5245](https://github.com/everruns/everruns/pull/5245), [#5257](https://github.com/everruns/everruns/pull/5257), [#5320](https://github.com/everruns/everruns/pull/5320), [#5356](https://github.com/everruns/everruns/pull/5356)).

### Upgrade Notes

- `POST /v1/orgs/{org}/members` now returns `403` unless the caller is a platform admin; add people with `POST /v1/orgs/{org}/invites` instead. Callers that name no organization land in the one the user joined first ([changelog](https://everruns.com/docs/changelog/2026-11-07-org-members-join-by-invitation/), [#5261](https://github.com/everruns/everruns/pull/5261)).

### What's Changed

- fix(slack): render agent Markdown on every Slack post, never broadcast ([#5358](https://github.com/everruns/everruns/pull/5358)) by [@chaliy](https://github.com/chaliy)
- fix(release): treat a 0.0.0 bootstrap placeholder as not yet released in the audit ([#5359](https://github.com/everruns/everruns/pull/5359)) by [@chaliy](https://github.com/chaliy)
- chore(deps-dev): bump oxfmt from 0.75.0 to 0.76.0 in /apps/ui ([#5351](https://github.com/everruns/everruns/pull/5351)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- fix(repositories): name the missing App permission on a refused push, add the changelog entry ([#5354](https://github.com/everruns/everruns/pull/5354)) by [@chaliy](https://github.com/chaliy)
- feat(cell): data plane v2 step 6, one thin complete cell, qualified ([#5356](https://github.com/everruns/everruns/pull/5356)) by [@chaliy](https://github.com/chaliy)
- chore(deps-dev): bump @tailwindcss/postcss from 4.3.3 to 4.3.4 in /apps/ui ([#5349](https://github.com/everruns/everruns/pull/5349)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- test(llm): retry the tool-reveal cache check once on a cache miss ([#5355](https://github.com/everruns/everruns/pull/5355)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the cargo group with 2 updates ([#5353](https://github.com/everruns/everruns/pull/5353)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps): bump cron-parser from 5.10.2 to 5.10.3 in /apps/ui ([#5352](https://github.com/everruns/everruns/pull/5352)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps): bump next from 16.4.2 to 16.4.5 in /apps/ui ([#5350](https://github.com/everruns/everruns/pull/5350)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps): bump mermaid from 12.2.0 to 12.3.0 in /apps/docs ([#5348](https://github.com/everruns/everruns/pull/5348)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps): bump the cargo group with 10 updates, hold arrow/parquet on 59 ([#5347](https://github.com/everruns/everruns/pull/5347)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps): bump @astrojs/starlight from 0.42.7 to 0.42.8 in /apps/docs ([#5336](https://github.com/everruns/everruns/pull/5336)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps): bump shiki from 4.5.0 to 4.6.0 in /apps/docs ([#5335](https://github.com/everruns/everruns/pull/5335)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps): bump @astrojs/markdown-satteri from 0.4.5 to 0.4.6 in /apps/docs ([#5334](https://github.com/everruns/everruns/pull/5334)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- feat(cell): data plane v2 step 5, the cell on the Engine with its storage proof ([#5341](https://github.com/everruns/everruns/pull/5341)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump astro from 7.4.2 to 7.4.5 in /apps/docs ([#5333](https://github.com/everruns/everruns/pull/5333)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps): bump marked from 18.1.2 to 18.1.3 in /apps/docs ([#5332](https://github.com/everruns/everruns/pull/5332)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- feat(ui): chat-first layout with a per-person layout preference ([#5346](https://github.com/everruns/everruns/pull/5346)) by [@chaliy](https://github.com/chaliy)
- fix(local): transfer session layouts and inspect journals directly ([#5345](https://github.com/everruns/everruns/pull/5345)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit from 0.20.2 to 0.21.0 ([#5344](https://github.com/everruns/everruns/pull/5344)) by [@chaliy](https://github.com/chaliy)
- fix(engine): preserve concurrent first-use keys and revisions ([#5343](https://github.com/everruns/everruns/pull/5343)) by [@chaliy](https://github.com/chaliy)
- feat(rooms): wake agents on relevant messages, fall back to the agent's model ([#5342](https://github.com/everruns/everruns/pull/5342)) by [@chaliy](https://github.com/chaliy)
- feat(coding): repositories in the console: agent settings, a picker for new chats and a Changes tab ([#5329](https://github.com/everruns/everruns/pull/5329)) by [@chaliy](https://github.com/chaliy)
- docs: agent-first setup: everruns-install and everruns-api skills, automated skill sync ([#5340](https://github.com/everruns/everruns/pull/5340)) by [@chaliy](https://github.com/chaliy)
- feat(auth): device-bound browser sessions (DBSC) ([#5338](https://github.com/everruns/everruns/pull/5338)) by [@chaliy](https://github.com/chaliy)
- feat(worker): gate the Engine lane locally and in CI, and fix what it found ([#5328](https://github.com/everruns/everruns/pull/5328)) by [@chaliy](https://github.com/chaliy)
- docs(site): re-sync everruns.com header and footer ([#5339](https://github.com/everruns/everruns/pull/5339)) by [@chaliy](https://github.com/chaliy)
- docs: present Everruns as a community project, demo as a demo instance ([#5331](https://github.com/everruns/everruns/pull/5331)) by [@chaliy](https://github.com/chaliy)
- feat(ui): rooms console, room recordings and Playground rooms ([#5330](https://github.com/everruns/everruns/pull/5330)) by [@chaliy](https://github.com/chaliy)
- fix(coding): check out repositories on E2B and offer the push and pull request tools ([#5327](https://github.com/everruns/everruns/pull/5327)) by [@chaliy](https://github.com/chaliy)
- feat(rooms): shared room files with every version kept, and room tools on the MCP server ([#5326](https://github.com/everruns/everruns/pull/5326)) by [@chaliy](https://github.com/chaliy)
- feat(rooms): rooms where people and agents talk, and agents are woken by what addresses them ([#5317](https://github.com/everruns/everruns/pull/5317)) by [@chaliy](https://github.com/chaliy)
- fix(server): stop integration tests relying on seeded catalog models ([#5325](https://github.com/everruns/everruns/pull/5325)) by [@chaliy](https://github.com/chaliy)
- fix(hosting): isolate local session SQLite authorities ([#5323](https://github.com/everruns/everruns/pull/5323)) by [@chaliy](https://github.com/chaliy)
- feat(worker): run platform sessions on the Everruns Engine (data plane v2 step 4) ([#5320](https://github.com/everruns/everruns/pull/5320)) by [@chaliy](https://github.com/chaliy)
- feat(chat): Main chat, side chats and threads, beside any page ([#5322](https://github.com/everruns/everruns/pull/5322)) by [@chaliy](https://github.com/chaliy)
- fix(github): ask for Contents write on the App of an agent that pushes code ([#5324](https://github.com/everruns/everruns/pull/5324)) by [@chaliy](https://github.com/chaliy)
- feat(core): agent continuation limits and a restarting completion-check window ([#5321](https://github.com/everruns/everruns/pull/5321)) by [@chaliy](https://github.com/chaliy)
- feat(cli): color, summary boxes, shown password, and destroy instead of reset ([#5318](https://github.com/everruns/everruns/pull/5318)) by [@chaliy](https://github.com/chaliy)
- feat(models): list only connected providers and follow them for the default model ([#5319](https://github.com/everruns/everruns/pull/5319)) by [@chaliy](https://github.com/chaliy)
- fix(ui): give Tracing its own settings icon ([#5316](https://github.com/everruns/everruns/pull/5316)) by [@chaliy](https://github.com/chaliy)
- feat(cli): offer OpenRouter in `k8s up` and `docker up` ([#5315](https://github.com/everruns/everruns/pull/5315)) by [@chaliy](https://github.com/chaliy)
- fix(ui): inset provider card footer and align detail rows ([#5314](https://github.com/everruns/everruns/pull/5314)) by [@chaliy](https://github.com/chaliy)
- chore(slack): drop the manual manifest validation workflow ([#5313](https://github.com/everruns/everruns/pull/5313)) by [@chaliy](https://github.com/chaliy)
- Yolop stops cutting off long tasks at ten minutes ([#5312](https://github.com/everruns/everruns/pull/5312)) by [@chaliy](https://github.com/chaliy)
- feat(coding): repositories capability and multi-repository coding harness (beta) ([#5311](https://github.com/everruns/everruns/pull/5311)) by [@chaliy](https://github.com/chaliy)
- feat(models): add an organization research model that agents can follow ([#5308](https://github.com/everruns/everruns/pull/5308)) by [@chaliy](https://github.com/chaliy)
- feat(server): soft delete sessions ([#5310](https://github.com/everruns/everruns/pull/5310)) by [@chaliy](https://github.com/chaliy)
- chore(durable): refresh the benchmark baseline from a three-run median on main ([#5309](https://github.com/everruns/everruns/pull/5309)) by [@chaliy](https://github.com/chaliy)
- feat(models): add Muse Ember, Spark 1.1, Spark Open and Glimmer 30B profiles ([#5305](https://github.com/everruns/everruns/pull/5305)) by [@chaliy](https://github.com/chaliy)
- chore: remove the OpenAI Agents API runtime backend ([#5306](https://github.com/everruns/everruns/pull/5306)) by [@chaliy](https://github.com/chaliy)
- feat(coding): code navigation capabilities for sandbox sessions ([#5307](https://github.com/everruns/everruns/pull/5307)) by [@chaliy](https://github.com/chaliy)
- fix(framework): corrections to data plane v2 steps 1 to 3 after the architecture review ([#5303](https://github.com/everruns/everruns/pull/5303)) by [@chaliy](https://github.com/chaliy)
- chore: remove unused UI files and gate durable benchmarks on the median of three runs ([#5304](https://github.com/everruns/everruns/pull/5304)) by [@chaliy](https://github.com/chaliy)
- chore: drop unused dependencies, repair dead doc links, unblock two weekly jobs ([#5301](https://github.com/everruns/everruns/pull/5301)) by [@chaliy](https://github.com/chaliy)
- docs: replace unrunnable model examples in Fable 5.2 changelog and CLI docs ([#5302](https://github.com/everruns/everruns/pull/5302)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): record the 2026-11-09 capacity baseline for data plane v1 ([#5300](https://github.com/everruns/everruns/pull/5300)) by [@chaliy](https://github.com/chaliy)
- feat(models): add Claude Fable 5.2 and Mythos 5.2 profiles ([#5299](https://github.com/everruns/everruns/pull/5299)) by [@chaliy](https://github.com/chaliy)
- feat(framework): agent definitions as data for data plane v2 (step 3) ([#5296](https://github.com/everruns/everruns/pull/5296)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): record coordinated yolop oauth refresh ([76ad9a049c](https://github.com/everruns/everruns/commit/76ad9a049c196a5a7e5364e65152ef5175da3d16)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): mark invisible controls in descriptive projections ([027c71a947](https://github.com/everruns/everruns/commit/027c71a94763573c0b2605d5a32de16566852b77)) by [@chaliy](https://github.com/chaliy)
- fix(security): scrub cookies in exported command text ([#5298](https://github.com/everruns/everruns/pull/5298)) by [@chaliy](https://github.com/chaliy)
- feat(framework): trusted host extensions for data plane v2 (step 2) ([#5294](https://github.com/everruns/everruns/pull/5294)) by [@chaliy](https://github.com/chaliy)
- feat(framework): Engine hooks for data plane v2 (step 1) ([#5283](https://github.com/everruns/everruns/pull/5283)) by [@chaliy](https://github.com/chaliy)
- fix(deps): upgrade sqlite past wal memory disclosure ([#5293](https://github.com/everruns/everruns/pull/5293)) by [@chaliy](https://github.com/chaliy)
- test(server): widen the supervisor restart test deadline ([#5292](https://github.com/everruns/everruns/pull/5292)) by [@chaliy](https://github.com/chaliy)
- fix(everruns): keep input queued behind a cancelled turn ([#5291](https://github.com/everruns/everruns/pull/5291)) by [@chaliy](https://github.com/chaliy)
- feat(framework): native conversation checkpoint and rewind API ([#5289](https://github.com/everruns/everruns/pull/5289)) by [@chaliy](https://github.com/chaliy)
- feat(framework): attached control for running sessions ([#5288](https://github.com/everruns/everruns/pull/5288)) by [@chaliy](https://github.com/chaliy)
- feat(framework): session MCP readiness, probe and change watch ([#5287](https://github.com/everruns/everruns/pull/5287)) by [@chaliy](https://github.com/chaliy)
- chore(deps): ignore RUSTSEC-2026-0459 until sqlx allows libsqlite3-sys 0.39 ([#5290](https://github.com/everruns/everruns/pull/5290)) by [@chaliy](https://github.com/chaliy)
- feat(framework): narration hook for facade tools ([#5285](https://github.com/everruns/everruns/pull/5285)) by [@chaliy](https://github.com/chaliy)
- fix(capabilities): return post-cancel task state from cancel_task ([#5284](https://github.com/everruns/everruns/pull/5284)) by [@chaliy](https://github.com/chaliy)
- ci: retry GitHub release downloads with a fixed delay ([#5286](https://github.com/everruns/everruns/pull/5286)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): data plane v2 design and protocol models (step 0) ([#5282](https://github.com/everruns/everruns/pull/5282)) by [@chaliy](https://github.com/chaliy)
- perf(events): grouped appends stop reading payloads back; feed shares one event copy ([#5278](https://github.com/everruns/everruns/pull/5278)) by [@chaliy](https://github.com/chaliy)
- chore(changelog): yolop names Rex tabs from session titles ([#5281](https://github.com/everruns/everruns/pull/5281)) by [@chaliy](https://github.com/chaliy)
- fix(framework): report the log end through Engine's readers ([#5280](https://github.com/everruns/everruns/pull/5280)) by [@chaliy](https://github.com/chaliy)
- feat(slack): connect Slack channels over Socket Mode, no public address needed ([#5279](https://github.com/everruns/everruns/pull/5279)) by [@chaliy](https://github.com/chaliy)
- feat(cli): give a local instance a public address with docker up --tunnel ([#5276](https://github.com/everruns/everruns/pull/5276)) by [@chaliy](https://github.com/chaliy)
- perf(live): plain NATS live delivery and session config reads from memory ([#5272](https://github.com/everruns/everruns/pull/5272)) by [@chaliy](https://github.com/chaliy)
- feat(cli): everruns k8s up installs Everruns into a Kubernetes cluster ([#5277](https://github.com/everruns/everruns/pull/5277)) by [@chaliy](https://github.com/chaliy)
- fix(schedules): fire schedules in their own timezone ([#5274](https://github.com/everruns/everruns/pull/5274)) by [@chaliy](https://github.com/chaliy)
- feat(helm): bring the chart to parity with the hosted EKS deployment ([#5275](https://github.com/everruns/everruns/pull/5275)) by [@chaliy](https://github.com/chaliy)
- fix(security): bind A2A tasks to the verified caller; one health check per org ([#5273](https://github.com/everruns/everruns/pull/5273)) by [@chaliy](https://github.com/chaliy)
- feat(examples): add Slack team assistant example and channel guidance in authoring skill ([#5271](https://github.com/everruns/everruns/pull/5271)) by [@chaliy](https://github.com/chaliy)
- feat(agents): flag capabilities repeated from the harness and workspace pieces on chat harnesses ([#5270](https://github.com/everruns/everruns/pull/5270)) by [@chaliy](https://github.com/chaliy)
- docs: move Request Signing from Operations to Features ([#5269](https://github.com/everruns/everruns/pull/5269)) by [@chaliy](https://github.com/chaliy)
- perf(sessions): serve turn-path session reads from their owner and memory ([#5268](https://github.com/everruns/everruns/pull/5268)) by [@chaliy](https://github.com/chaliy)
- perf(core): long-session turns read from the newest checkpoint and the log's end ([#5267](https://github.com/everruns/everruns/pull/5267)) by [@chaliy](https://github.com/chaliy)
- docs(mcp): document yolop readiness budget ([#5266](https://github.com/everruns/everruns/pull/5266)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): add optional interactive discovery readiness budgets ([#5265](https://github.com/everruns/everruns/pull/5265)) by [@chaliy](https://github.com/chaliy)
- fix(tracing): measure organization decision calls ([#5264](https://github.com/everruns/everruns/pull/5264)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): note native patch line-ending preservation ([#5263](https://github.com/everruns/everruns/pull/5263)) by [@chaliy](https://github.com/chaliy)
- perf(events): store a group of event appends in one statement ([#5262](https://github.com/everruns/everruns/pull/5262)) by [@chaliy](https://github.com/chaliy)
- fix(security): close the 2026-11 audit's medium findings ([#5261](https://github.com/everruns/everruns/pull/5261)) by [@chaliy](https://github.com/chaliy)
- fix(storage): preserve session deletion during rolling upgrades ([#5260](https://github.com/everruns/everruns/pull/5260)) by [@chaliy](https://github.com/chaliy)
- test(server): retry a lost port race when starting the NATS test broker ([#5259](https://github.com/everruns/everruns/pull/5259)) by [@chaliy](https://github.com/chaliy)
- ci: give the workflow test build 45 minutes for cold caches ([#5258](https://github.com/everruns/everruns/pull/5258)) by [@chaliy](https://github.com/chaliy)
- perf: 8k-agent budget in the stress bench, and the first cheap per-turn cuts ([#5257](https://github.com/everruns/everruns/pull/5257)) by [@chaliy](https://github.com/chaliy)
- fix(capabilities): keep declarative MCP sign-ins on their own server ([#5256](https://github.com/everruns/everruns/pull/5256)) by [@chaliy](https://github.com/chaliy)
- fix(server): lock lease rows in order when renewing a batch; count lost work in the stress bench ([#5255](https://github.com/everruns/everruns/pull/5255)) by [@chaliy](https://github.com/chaliy)
- fix(server): keep worker gRPC connections open under bursts of small calls ([#5254](https://github.com/everruns/everruns/pull/5254)) by [@chaliy](https://github.com/chaliy)
- feat(tracing): record durable human wait spans ([#5253](https://github.com/everruns/everruns/pull/5253)) by [@chaliy](https://github.com/chaliy)
- docs(yolop): explain Linux download compatibility hotfix ([#5250](https://github.com/everruns/everruns/pull/5250)) by [@chaliy](https://github.com/chaliy)
- test(server): prove completion-wait wakeups without a wall clock ([#5252](https://github.com/everruns/everruns/pull/5252)) by [@chaliy](https://github.com/chaliy)
- fix(durable-object): ship qualification secret with first Worker version ([#5251](https://github.com/everruns/everruns/pull/5251)) by [@chaliy](https://github.com/chaliy)
- fix(models): normalize model ids so a model listed under another spelling is not reported missing ([#5249](https://github.com/everruns/everruns/pull/5249)) by [@chaliy](https://github.com/chaliy)
- fix(core): in-process resume completes a turn that already answered ([#5248](https://github.com/everruns/everruns/pull/5248)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): cover Yolop OAuth resource continuity ([#5246](https://github.com/everruns/everruns/pull/5246)) by [@chaliy](https://github.com/chaliy)
- feat(reactions): acknowledge Slack messages with 👀/✅ by default ([#5247](https://github.com/everruns/everruns/pull/5247)) by [@chaliy](https://github.com/chaliy)
- feat(worker): admit turns by memory and runtime lag, not task slots ([#5245](https://github.com/everruns/everruns/pull/5245)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.52.0. `everruns-coding` (code navigation for coding agents) is published for the first time.

## [0.51.0] - 2026-11-05

Changelog: https://everruns.com/docs/changelog/2026-11-05-everruns-0-51-0/

### Highlights

- **Agent teams** - Agents hand work to other agents in one run, share a team folder, and bring questions back to the same conversation ([changelog](https://everruns.com/docs/changelog/2026-11-03-agents-using-agents/), [#5202](https://github.com/everruns/everruns/pull/5202)).
- **Whole-conversation evals** - Simulated users and tool fixtures test complete conversations, with argument checks and selected-case runs ([changelog](https://everruns.com/docs/changelog/2026-11-01-multistep-evals/), [#5160](https://github.com/everruns/everruns/pull/5160)).
- **MCP OAuth resource continuity** - Connections retain the resource selected at sign-in through refresh-token rotation and restart; legacy grants request another sign-in before refreshing ([changelog](https://everruns.com/docs/changelog/2026-11-05-mcp-oauth-resource-continuity/), [#5239](https://github.com/everruns/everruns/pull/5239)).
- **Compaction preserves sources and uncertainty** - Local summarization retains claim sources, unresolved assumptions, user confirmations and corrections across repeated summaries. Provider-native compaction is unchanged ([changelog](https://everruns.com/docs/changelog/2026-11-05-compaction-preserves-sources-and-uncertainty/), [#5240](https://github.com/everruns/everruns/pull/5240)).

### Upgrade Notes

- MCP credentials saved before this release need a new sign-in when their access token next needs refresh. An in-progress MCP sign-in must restart after the upgrade. Rolling back to an older server after new credentials have been saved can require reconnecting those MCP connections.
- Rust callers constructing MCP OAuth `TokenSet` values must initialize the new `resource` field; use the resource validated during authorization. An absent resource allows loading older records but cannot authorize refresh.
- Slack duplicate detection now includes the channel identity. A retry of an event first handled before the upgrade can be answered once more after the upgrade.

### What's Changed

- fix(slack): answer @-mentions under mentions-only and keep team_id on update ([#5244](https://github.com/everruns/everruns/pull/5244)) by [@chaliy](https://github.com/chaliy)
- test(llm): require observable hosted Python execution ([#5243](https://github.com/everruns/everruns/pull/5243)) by [@chaliy](https://github.com/chaliy)
- test(mcp): bind service refresh fixtures across gRPC ([#5242](https://github.com/everruns/everruns/pull/5242)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): preserve OAuth resource binding through refresh and restart ([#5239](https://github.com/everruns/everruns/pull/5239)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): preserve provenance and uncertainty ([#5240](https://github.com/everruns/everruns/pull/5240)) by [@chaliy](https://github.com/chaliy)
- feat(images): GPT Image 2.6 with animated GIFs, org default image model and image_generation capability ([#5238](https://github.com/everruns/everruns/pull/5238)) by [@chaliy](https://github.com/chaliy)
- test(models): isolate refusal fixture connection pools ([#5237](https://github.com/everruns/everruns/pull/5237)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): record Yolop saved-session resume fix ([#5224](https://github.com/everruns/everruns/pull/5224)) by [@chaliy](https://github.com/chaliy)
- feat(integrations): boxd sandboxes as a template target and agent tools ([#5236](https://github.com/everruns/everruns/pull/5236)) by [@chaliy](https://github.com/chaliy)
- fix(compose): verify real-provider onboarding with video ([#4764](https://github.com/everruns/everruns/pull/4764)) by [@chaliy](https://github.com/chaliy)
- test(mcp): restore streaming event trigger fixtures ([#5233](https://github.com/everruns/everruns/pull/5233)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): clarify consent and attribute client actions ([#5234](https://github.com/everruns/everruns/pull/5234)) by [@chaliy](https://github.com/chaliy)
- docs: simplify reader-facing prose and comments ([#5083](https://github.com/everruns/everruns/pull/5083)) by [@chaliy](https://github.com/chaliy)
- docs: add support section to README and resync site chrome for Discord ([#5235](https://github.com/everruns/everruns/pull/5235)) by [@chaliy](https://github.com/chaliy)
- fix: patch security dependencies and stabilize maintenance checks ([#4998](https://github.com/everruns/everruns/pull/4998)) by [@chaliy](https://github.com/chaliy)
- feat(providers): add bounded host dispatch contract ([#5053](https://github.com/everruns/everruns/pull/5053)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump fetchkit from 0.5.0 to 0.7.1 ([#5223](https://github.com/everruns/everruns/pull/5223)) by [@chaliy](https://github.com/chaliy)
- chore(security): design assignment-bound worker isolation ([#4987](https://github.com/everruns/everruns/pull/4987)) by [@chaliy](https://github.com/chaliy)
- Name which runtimes receive an HTTP credential binding ([#4939](https://github.com/everruns/everruns/pull/4939)) by [@chaliy](https://github.com/chaliy)
- chore(ci): stage weekly Rust CodeQL with extraction guards ([#5157](https://github.com/everruns/everruns/pull/5157)) by [@chaliy](https://github.com/chaliy)
- docs(example): simplify chat walkthrough and center diagrams ([#5129](https://github.com/everruns/everruns/pull/5129)) by [@chaliy](https://github.com/chaliy)
- fix(models): classify Responses refusals consistently ([#5232](https://github.com/everruns/everruns/pull/5232)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): bound HTTP response bodies during streaming ([#5231](https://github.com/everruns/everruns/pull/5231)) by [@chaliy](https://github.com/chaliy)
- fix(gemini): count hosted-tool prompt tokens as input ([#5230](https://github.com/everruns/everruns/pull/5230)) by [@chaliy](https://github.com/chaliy)
- feat(ui): redesign agent Execution card as External agent ([#5229](https://github.com/everruns/everruns/pull/5229)) by [@chaliy](https://github.com/chaliy)
- fix(egress): sign agent requests with spec-compliant Web Bot Auth ([#5228](https://github.com/everruns/everruns/pull/5228)) by [@chaliy](https://github.com/chaliy)
- feat(health): one-click fixers on health issues ([#5227](https://github.com/everruns/everruns/pull/5227)) by [@chaliy](https://github.com/chaliy)
- feat(core): channels say when an agent is not set up correctly ([#5226](https://github.com/everruns/everruns/pull/5226)) by [@chaliy](https://github.com/chaliy)
- feat(server): health issue when an agent's model is unavailable ([#5225](https://github.com/everruns/everruns/pull/5225)) by [@chaliy](https://github.com/chaliy)
- fix(slack): keep manifests inside the limits Slack actually enforces ([#5222](https://github.com/everruns/everruns/pull/5222)) by [@chaliy](https://github.com/chaliy)
- fix(server): repair models falsely marked no longer listed ([#5221](https://github.com/everruns/everruns/pull/5221)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): agent turns put less load on PostgreSQL ([#5220](https://github.com/everruns/everruns/pull/5220)) by [@chaliy](https://github.com/chaliy)
- perf(worker): batch a worker's lease renewals into one call and one statement ([#5219](https://github.com/everruns/everruns/pull/5219)) by [@chaliy](https://github.com/chaliy)
- perf(server): reporting facts from the listener feed, capability rows once per turn ([#5217](https://github.com/everruns/everruns/pull/5217)) by [@chaliy](https://github.com/chaliy)
- perf(trace-store): cache indexes and speed up session reads ([#5215](https://github.com/everruns/everruns/pull/5215)) by [@chaliy](https://github.com/chaliy)
- test(channels): allow worker readiness in legacy ingress fixture ([#5218](https://github.com/everruns/everruns/pull/5218)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the cargo group with 15 updates ([#5212](https://github.com/everruns/everruns/pull/5212)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps): bump cronstrue from 3.37.0 to 3.38.0 in /apps/ui ([#5211](https://github.com/everruns/everruns/pull/5211)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps): bump marked from 18.1.1 to 18.1.2 in /apps/docs ([#5208](https://github.com/everruns/everruns/pull/5208)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps-dev): bump oxfmt from 0.74.0 to 0.75.0 in /apps/ui ([#5210](https://github.com/everruns/everruns/pull/5210)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- refactor(contracts): split DriverRegistry into driver_registry/registry submodule ([#5216](https://github.com/everruns/everruns/pull/5216)) by [@chaliy](https://github.com/chaliy)
- chore(deps-dev): bump oxlint from 1.89.0 to 1.90.0 in /apps/ui ([#5209](https://github.com/everruns/everruns/pull/5209)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- chore(deps): bump @astrojs/starlight from 0.42.6 to 0.42.7 in /apps/docs ([#5207](https://github.com/everruns/everruns/pull/5207)) by [@dependabot[bot]](https://github.com/dependabot[bot])
- feat(caching): default OpenAI Responses caching to twelve hours ([#5213](https://github.com/everruns/everruns/pull/5213)) by [@chaliy](https://github.com/chaliy)
- feat(contracts): per-provider recommended models and provider info facade ([#5106](https://github.com/everruns/everruns/pull/5106)) by [@chaliy](https://github.com/chaliy)
- feat(slack): check Slack manifests daily and keep connections through outages ([#5204](https://github.com/everruns/everruns/pull/5204)) by [@chaliy](https://github.com/chaliy)
- perf(server): sticky sessions and windowed history cache ([#5214](https://github.com/everruns/everruns/pull/5214)) by [@chaliy](https://github.com/chaliy)
- perf(server): feed event listeners from committed events in the database ([#5198](https://github.com/everruns/everruns/pull/5198)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): agents in one run share a team folder, talk, and show as one run ([#5202](https://github.com/everruns/everruns/pull/5202)) by [@chaliy](https://github.com/chaliy)
- fix(ui): share session layout outside route modules ([#5206](https://github.com/everruns/everruns/pull/5206)) by [@chaliy](https://github.com/chaliy)
- fix(knowledge): adopt patched spreadsheet extraction ([94230a3473](https://github.com/everruns/everruns/commit/94230a34738321100146b74bad68f0fde4762a7a)) by [@chaliy](https://github.com/chaliy)
- feat(agents): Channels and triggers tab, Pause agent, and view URLs ([#5199](https://github.com/everruns/everruns/pull/5199)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): retry smaller or wait for credits when the provider refuses for lack of credits ([#5201](https://github.com/everruns/everruns/pull/5201)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): expose shared cards and full workspaces ([#5197](https://github.com/everruns/everruns/pull/5197)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): record Terra defaults reaching Cloud ([#5203](https://github.com/everruns/everruns/pull/5203)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): answer other agents' questions and approvals on the first session ([#5196](https://github.com/everruns/everruns/pull/5196)) by [@chaliy](https://github.com/chaliy)
- feat(triggers): fire any trigger with an event ([#5200](https://github.com/everruns/everruns/pull/5200)) by [@chaliy](https://github.com/chaliy)
- feat(evals): self-healing policy pauses repeating schedules from the finding ([#5180](https://github.com/everruns/everruns/pull/5180)) by [@chaliy](https://github.com/chaliy)
- ci(slack): validate worst-case manifests with Slack nightly ([#5195](https://github.com/everruns/everruns/pull/5195)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): retain delivered replies in session status ([#5190](https://github.com/everruns/everruns/pull/5190)) by [@chaliy](https://github.com/chaliy)
- perf(server): group fenced event appends into shared transactions ([#5194](https://github.com/everruns/everruns/pull/5194)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): continue unattended turns that announce work they did not do ([#5193](https://github.com/everruns/everruns/pull/5193)) by [@chaliy](https://github.com/chaliy)
- docs(storage): keep qualification evidence operator-owned ([7acad0adff](https://github.com/everruns/everruns/commit/7acad0adffd02abd6545251910530f5103483d77)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): update Cloud credit navigation and payment pause ([#5191](https://github.com/everruns/everruns/pull/5191)) by [@chaliy](https://github.com/chaliy)
- feat(framework): agents that hand work to other agents ([#5188](https://github.com/everruns/everruns/pull/5188)) by [@chaliy](https://github.com/chaliy)
- feat(slack): sync message reactions with Slack both ways ([#5187](https://github.com/everruns/everruns/pull/5187)) by [@chaliy](https://github.com/chaliy)
- feat(ui): show an installed Slack app as connected ([#5189](https://github.com/everruns/everruns/pull/5189)) by [@chaliy](https://github.com/chaliy)
- feat(storage): add optional DataFusion trace companion ([0048e82949](https://github.com/everruns/everruns/commit/0048e82949d766fa1a8e22ef88caf0e55ac4ed4f)) by [@chaliy](https://github.com/chaliy)
- perf(server): answer fenced appends before running event listeners ([#5186](https://github.com/everruns/everruns/pull/5186)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): render agent cards through MCP Apps templates ([#5185](https://github.com/everruns/everruns/pull/5185)) by [@chaliy](https://github.com/chaliy)
- docs(demo): align navigation and newsletter guidance ([#5172](https://github.com/everruns/everruns/pull/5172)) by [@chaliy](https://github.com/chaliy)
- feat(ui): show Slack channel install and settings on one page ([#5184](https://github.com/everruns/everruns/pull/5184)) by [@chaliy](https://github.com/chaliy)
- fix(slack): make Add to Slack work for long descriptions and resumable after an unfinished approval ([#5181](https://github.com/everruns/everruns/pull/5181)) by [@chaliy](https://github.com/chaliy)
- chore(screenshots): add Agents home dark screenshot ([#5182](https://github.com/everruns/everruns/pull/5182)) by [@chaliy](https://github.com/chaliy)
- feat(ui): reaction chips in the session trace ([#5179](https://github.com/everruns/everruns/pull/5179)) by [@chaliy](https://github.com/chaliy)
- feat(agents): agents that hand work to other agents ([#5175](https://github.com/everruns/everruns/pull/5175)) by [@chaliy](https://github.com/chaliy)
- feat(a2a): message reactions extension ([#5178](https://github.com/everruns/everruns/pull/5178)) by [@chaliy](https://github.com/chaliy)
- fix(durable): stop a schedule nothing runs from filling the task queue ([#5176](https://github.com/everruns/everruns/pull/5176)) by [@chaliy](https://github.com/chaliy)
- test(anthropic): verify message threads against live API ([#5177](https://github.com/everruns/everruns/pull/5177)) by [@chaliy](https://github.com/chaliy)
- feat(github): check out pull requests into session files on Bashkit and walk them fast ([#5170](https://github.com/everruns/everruns/pull/5170)) by [@chaliy](https://github.com/chaliy)
- chore(skills): point changelog and PR screenshots at sharp-screenshots skill ([#5174](https://github.com/everruns/everruns/pull/5174)) by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): stream message reactions as everruns.reaction CUSTOM events ([#5173](https://github.com/everruns/everruns/pull/5173)) by [@chaliy](https://github.com/chaliy)
- feat(anthropic): support optional message threads ([#5168](https://github.com/everruns/everruns/pull/5168)) by [@chaliy](https://github.com/chaliy)
- feat(ui): emoji reactions in Chat and Work Chat ([#5150](https://github.com/everruns/everruns/pull/5150)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): rewrite the Mira entry around hosted agents, with a screenshot ([#5171](https://github.com/everruns/everruns/pull/5171)) by [@chaliy](https://github.com/chaliy)
- feat(evals): suggested fixes for findings, checked by evals ([#5167](https://github.com/everruns/everruns/pull/5167)) by [@chaliy](https://github.com/chaliy)
- feat(docs): illustrated social cards for changelog entries ([#5169](https://github.com/everruns/everruns/pull/5169)) by [@chaliy](https://github.com/chaliy)
- fix(server): end worker notification streams on shutdown; drain defaults in Helm chart ([#5166](https://github.com/everruns/everruns/pull/5166)) by [@chaliy](https://github.com/chaliy)
- feat(evals): share datasets and experiments with Mira ([#5165](https://github.com/everruns/everruns/pull/5165)) by [@chaliy](https://github.com/chaliy)
- feat(evals): Eval Builder proposes eval cases from an agent's instructions and sessions ([#5164](https://github.com/everruns/everruns/pull/5164)) by [@chaliy](https://github.com/chaliy)
- feat(findings): Inspector writes up and clusters findings, dismiss, platform detections ([#5162](https://github.com/everruns/everruns/pull/5162)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): retry hosted-tool live calls lost to transport ([#5163](https://github.com/everruns/everruns/pull/5163)) by [@chaliy](https://github.com/chaliy)
- feat(observers): Observers v2, session and tool scope, review, backfill, live quality ([#5161](https://github.com/everruns/everruns/pull/5161)) by [@chaliy](https://github.com/chaliy)
- feat(evals): multistep cases with simulated users and tool fixtures ([#5160](https://github.com/everruns/everruns/pull/5160)) by [@chaliy](https://github.com/chaliy)
- feat(costs): org costs, price list and usage policies ([#5158](https://github.com/everruns/everruns/pull/5158)) by [@chaliy](https://github.com/chaliy)
- feat(ui): Evals section, experiment page and agent Evals tab ([#5159](https://github.com/everruns/everruns/pull/5159)) by [@chaliy](https://github.com/chaliy)
- feat(evals): experiments compare variants on the same cases ([#5154](https://github.com/everruns/everruns/pull/5154)) by [@chaliy](https://github.com/chaliy)
- fix(ui): reveal bidi controls in tool approvals ([#5156](https://github.com/everruns/everruns/pull/5156)) by [@chaliy](https://github.com/chaliy)
- feat(ui): org Home with needs-attention list and key numbers ([#5155](https://github.com/everruns/everruns/pull/5155)) by [@chaliy](https://github.com/chaliy)
- feat(health): decision-model session classifiers for abuse, stuck agents and injection ([#5153](https://github.com/everruns/everruns/pull/5153)) by [@chaliy](https://github.com/chaliy)
- feat(health): built-in session behavior detectors with a doctor check ([#5152](https://github.com/everruns/everruns/pull/5152)) by [@chaliy](https://github.com/chaliy)
- feat(evals): run spending caps shared by agents and grading ([#5151](https://github.com/everruns/everruns/pull/5151)) by [@chaliy](https://github.com/chaliy)
- feat(evals): shared graders with decision and judge scorers; cases run as the run's starter ([#5149](https://github.com/everruns/everruns/pull/5149)) by [@chaliy](https://github.com/chaliy)
- feat(messages): emoji reactions on user and agent messages ([#5146](https://github.com/everruns/everruns/pull/5146)) by [@chaliy](https://github.com/chaliy)
- feat(schedules): give recurring scheduled runs a short model view ([#5147](https://github.com/everruns/everruns/pull/5147)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): record skill cache fix Cloud availability ([#5148](https://github.com/everruns/everruns/pull/5148)) by [@chaliy](https://github.com/chaliy)
- feat(monitoring): add Timeline tab with recorded history ([#5145](https://github.com/everruns/everruns/pull/5145)) by [@chaliy](https://github.com/chaliy)
- feat(evals): run cases as durable tasks with repeated trials ([#5142](https://github.com/everruns/everruns/pull/5142)) by [@chaliy](https://github.com/chaliy)
- feat(schedules): poll with web_fetch probe monitors that wake the agent on a condition ([#5144](https://github.com/everruns/everruns/pull/5144)) by [@chaliy](https://github.com/chaliy)
- fix(schedules): reject past triggers during repeated hours ([#5143](https://github.com/everruns/everruns/pull/5143)) by [@chaliy](https://github.com/chaliy)
- fix(skills): preserve prompt cache during discovery updates ([#5141](https://github.com/everruns/everruns/pull/5141)) by [@chaliy](https://github.com/chaliy)
- feat(providers): unify setup and add Mistral Responses ([#5010](https://github.com/everruns/everruns/pull/5010)) by [@chaliy](https://github.com/chaliy)
- feat(health): detect runaway schedules and unattended spend, notify owners and authors ([#5140](https://github.com/everruns/everruns/pull/5140)) by [@chaliy](https://github.com/chaliy)
- chore(models): drop models past their vendor shutdown, seed GPT-6.1 Terra ([#5139](https://github.com/everruns/everruns/pull/5139)) by [@chaliy](https://github.com/chaliy)
- feat(ui): rebuild session Cost tab around cost categories ([#5136](https://github.com/everruns/everruns/pull/5136)) by [@chaliy](https://github.com/chaliy)
- feat(messages): mark messages the platform wrote with one origin ([#5135](https://github.com/everruns/everruns/pull/5135)) by [@chaliy](https://github.com/chaliy)
- fix(ci): restore green main after schedule spend caps and footer change ([#5138](https://github.com/everruns/everruns/pull/5138)) by [@chaliy](https://github.com/chaliy)
- docs(examples): split Cloudflare data agent into readable files ([#5137](https://github.com/everruns/everruns/pull/5137)) by [@chaliy](https://github.com/chaliy)
- feat(schedules): lifetime, stop condition and spend caps for unattended work ([#5134](https://github.com/everruns/everruns/pull/5134)) by [@chaliy](https://github.com/chaliy)
- fix(trace): make step errors read as part of their turn ([#5133](https://github.com/everruns/everruns/pull/5133)) by [@chaliy](https://github.com/chaliy)
- fix: keep long Muse sessions on the prompt cache ([#5130](https://github.com/everruns/everruns/pull/5130)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): idle a finished turn's session even on a poisoned lease ([#5132](https://github.com/everruns/everruns/pull/5132)) by [@chaliy](https://github.com/chaliy)
- fix(ui): trace minimap click scrolls to its turns and marks turns in view ([#5131](https://github.com/everruns/everruns/pull/5131)) by [@chaliy](https://github.com/chaliy)
- docs(example): embed the Cloudflare chat YouTube demo ([#5128](https://github.com/everruns/everruns/pull/5128)) by [@chaliy](https://github.com/chaliy)
- fix(discovery): normalize and segment Unicode tool search ([#5125](https://github.com/everruns/everruns/pull/5125)) by [@chaliy](https://github.com/chaliy)
- perf(server): cache the worker ingress floor while its notifications are live ([#5126](https://github.com/everruns/everruns/pull/5126)) by [@chaliy](https://github.com/chaliy)
- docs(examples): add the Cloudflare chat video walkthrough ([22b9abb29f](https://github.com/everruns/everruns/commit/22b9abb29f597ad8c3cfc2b64ab32d81cd928c5d)) by [@chaliy](https://github.com/chaliy)
- fix(filesystem): add bounded exact-edit recovery hints ([#5124](https://github.com/everruns/everruns/pull/5124)) by [@chaliy](https://github.com/chaliy)
- test(stress): warm up one session before measuring ([#5123](https://github.com/everruns/everruns/pull/5123)) by [@chaliy](https://github.com/chaliy)
- feat(ui): fold saved page changes into a compact bottom bar ([#5122](https://github.com/everruns/everruns/pull/5122)) by [@chaliy](https://github.com/chaliy)
- chore(release): make spending tags to repair a release a hard blocker ([#5121](https://github.com/everruns/everruns/pull/5121)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): list #5093 and #5117 in 0.50.1 ([#5120](https://github.com/everruns/everruns/pull/5120)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): retry native async live test on transport loss ([#5119](https://github.com/everruns/everruns/pull/5119)) by [@chaliy](https://github.com/chaliy)
- feat(channels): the person using the agent approves its tools ([#5113](https://github.com/everruns/everruns/pull/5113)) by [@chaliy](https://github.com/chaliy)
- fix(observability): bound repeated transient-failure reports ([#5118](https://github.com/everruns/everruns/pull/5118)) by [@chaliy](https://github.com/chaliy)
- fix(ui): show channel spending in one section ([#5109](https://github.com/everruns/everruns/pull/5109)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.51.0.

## [0.50.1] - 2026-10-31

Changelog: https://everruns.com/docs/changelog/2026-10-31-everruns-0-50-1/

0.50.0 was prepared but never published: its release checks found a regression. 0.50.1 is the first published release of this cycle and carries everything listed here.

### Highlights

- **Customer-hosted agent workers** - Register your own agent runtime with an HTTPS endpoint, or connect agent-scoped custom workers with private tools, and keep Everruns sessions, tool traces, conversation history and Slack replies ([changelog](https://everruns.com/docs/changelog/2026-10-29-customer-hosted-agent-workers/), [custom workers changelog](https://everruns.com/docs/changelog/2026-10-27-custom-agent-workers/), [#5022](https://github.com/everruns/everruns/pull/5022), [#5057](https://github.com/everruns/everruns/pull/5057)).
- **System health doctor** - A System → Health page, `everruns-server --doctor` and doctor gauges check every part of a self-hosted install, from migrations and workers to sign-in keys, NATS, Valkey and file storage, and say how to fix what they find ([changelog](https://everruns.com/docs/changelog/2026-10-27-system-health-doctor/), [#4963](https://github.com/everruns/everruns/pull/4963), [#4971](https://github.com/everruns/everruns/pull/4971), [#4976](https://github.com/everruns/everruns/pull/4976)).
- **Sandbox snapshot builder** - Build sandbox snapshots on Daytona from install scripts, verify them in fresh compute, and save them as Sandbox Template revisions ([changelog](https://everruns.com/docs/changelog/2026-10-29-sandbox-snapshot-builder/), [#5040](https://github.com/everruns/everruns/pull/5040)).
- **Agent cost estimates** - Plan per-task and monthly model spend from an agent's configuration, with suggested tasks, an adjustable task mix and live projections ([changelog](https://everruns.com/docs/changelog/2026-10-28-agent-cost-estimation/), [projections changelog](https://everruns.com/docs/changelog/2026-10-28-smart-agent-cost-projections/), [#5032](https://github.com/everruns/everruns/pull/5032), [#5050](https://github.com/everruns/everruns/pull/5050)).
- **Framework batch completions** - Submit independent completions as provider-native offline batches on Anthropic, OpenAI, Gemini, Mistral, Fireworks and Groq, and collect the results in another process ([changelog](https://everruns.com/docs/changelog/2026-10-27-framework-native-batch-requests/), [OpenAI and Gemini changelog](https://everruns.com/docs/changelog/2026-10-28-framework-openai-gemini-batches/), [Mistral, Fireworks and Groq changelog](https://everruns.com/docs/changelog/2026-10-28-framework-mistral-fireworks-groq-batches/), [#4978](https://github.com/everruns/everruns/pull/4978), [#5009](https://github.com/everruns/everruns/pull/5009), [#5027](https://github.com/everruns/everruns/pull/5027)).
- **Rolling deploys keep running work** - Servers drain connections and workers hand running turns to another worker on shutdown, and long tool calls no longer hold a worker slot ([changelog](https://everruns.com/docs/changelog/2026-10-29-graceful-rolling-deploys/), [long tool calls changelog](https://everruns.com/docs/changelog/2026-10-27-long-tool-calls-free-workers/), [#4954](https://github.com/everruns/everruns/pull/4954), [#5048](https://github.com/everruns/everruns/pull/5048)).
- **Interface languages** - The interface is available in Ukrainian, French, German, Spanish, Chinese and British English with regional formatting, and agents carry translated display names ([changelog](https://everruns.com/docs/changelog/2026-10-28-more-interface-languages/), [Ukrainian changelog](https://everruns.com/docs/changelog/2026-10-26-ukrainian-interface-agent-localization/), [#4961](https://github.com/everruns/everruns/pull/4961), [#4999](https://github.com/everruns/everruns/pull/4999)).
- **Agent tracing destinations** - Send traces to several Braintrust projects and OTLP collectors, with organization defaults and per-agent overrides ([changelog](https://everruns.com/docs/changelog/2026-10-28-agent-tracing-destinations/), [#4991](https://github.com/everruns/everruns/pull/4991)).

### Upgrade Notes

- Conversation APIs return only reviewed message annotations. Applications that store their own annotations on messages write them under `metadata.custom`; other unknown keys stay stored but are no longer returned ([changelog](https://everruns.com/docs/changelog/2026-10-28-public-message-metadata/), [#5018](https://github.com/everruns/everruns/pull/5018)).
- Custom embedding drivers must set the new `response_id` field on `EmbedResponse` (`None` when the provider gives no ID) ([changelog](https://everruns.com/docs/changelog/2026-10-28-knowledge-embedding-attribution/), [#5041](https://github.com/everruns/everruns/pull/5041)).

### What's Changed

- test(mcp): make tenant isolation independent of search ranking ([#5117](https://github.com/everruns/everruns/pull/5117)) by [@chaliy](https://github.com/chaliy)
- feat(chat): Work Chat shows the reply, the person, and the Agent ([#5093](https://github.com/everruns/everruns/pull/5093)) by [@chaliy](https://github.com/chaliy)
- test(drivers): isolate native response wire fixtures ([#5116](https://github.com/everruns/everruns/pull/5116)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): keep canonical operations in bounded discover results ([#5114](https://github.com/everruns/everruns/pull/5114)) by [@chaliy](https://github.com/chaliy)
- perf(chat): add capacity benchmarks and fix crash recovery ([#5046](https://github.com/everruns/everruns/pull/5046)) by [@chaliy](https://github.com/chaliy)
- ci: allow cold builds to finish full validation ([#5111](https://github.com/everruns/everruns/pull/5111)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): describe Yolop failure evidence fixes ([#5110](https://github.com/everruns/everruns/pull/5110)) by [@chaliy](https://github.com/chaliy)
- feat(ui): make personal access token names optional ([#5102](https://github.com/everruns/everruns/pull/5102)) by [@chaliy](https://github.com/chaliy)
- fix(serve): support standard OpenAI settings and forward proxies ([#5087](https://github.com/everruns/everruns/pull/5087)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): pause Fireworks live tests while the account is suspended ([#5108](https://github.com/everruns/everruns/pull/5108)) by [@chaliy](https://github.com/chaliy)
- feat(bench): local stress bench with per-turn costs and settings sweeps ([#5107](https://github.com/everruns/everruns/pull/5107)) by [@chaliy](https://github.com/chaliy)
- feat(models): discover decision models from OpenRouter and TypeSafe ([#5103](https://github.com/everruns/everruns/pull/5103)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch critical zip, undici, qs, fast-uri vulnerabilities ([#5105](https://github.com/everruns/everruns/pull/5105)) by [@chaliy](https://github.com/chaliy)
- feat(agents): sync agent source through personal or org GitHub ([#5099](https://github.com/everruns/everruns/pull/5099)) by [@chaliy](https://github.com/chaliy)
- fix(release): dispatch crate OIDC publishing from main ([#5104](https://github.com/everruns/everruns/pull/5104)) by [@chaliy](https://github.com/chaliy)
- feat(models): support Jev 1.14 typed decisions ([#5096](https://github.com/everruns/everruns/pull/5096)) by [@chaliy](https://github.com/chaliy)
- ci(release): use crates.io trusted publishing ([#5097](https://github.com/everruns/everruns/pull/5097)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): describe Yolop ACP settings update fix ([#5101](https://github.com/everruns/everruns/pull/5101)) by [@chaliy](https://github.com/chaliy)
- test(evals): expect batched masking in the ATIF dataset export test ([#5098](https://github.com/everruns/everruns/pull/5098)) by [@chaliy](https://github.com/chaliy)
- fix(server): repair model sync (false "No longer listed", no auto refresh) ([#5095](https://github.com/everruns/everruns/pull/5095)) by [@chaliy](https://github.com/chaliy)
- fix(ui): preserve page content during navigation ([#5100](https://github.com/everruns/everruns/pull/5100)) by [@chaliy](https://github.com/chaliy)
- feat(skills): add opt-in report-only artifact inspection ([#5086](https://github.com/everruns/everruns/pull/5086)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): negotiate OAuth client metadata documents ([#5085](https://github.com/everruns/everruns/pull/5085)) by [@chaliy](https://github.com/chaliy)
- fix(history): ignore derived model fields in snapshots and diffs ([#5094](https://github.com/everruns/everruns/pull/5094)) by [@chaliy](https://github.com/chaliy)
- test(codex): wiremock coverage for list_models OAuth bearer ([#5090](https://github.com/everruns/everruns/pull/5090)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): mask old tool results in batches to keep the prompt cache ([#5089](https://github.com/everruns/everruns/pull/5089)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): handle resource read input continuations ([#5084](https://github.com/everruns/everruns/pull/5084)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit from 0.20.1 to 0.20.2 ([#5091](https://github.com/everruns/everruns/pull/5091)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): note Claude judge sampling fix ([#5088](https://github.com/everruns/everruns/pull/5088)) by [@chaliy](https://github.com/chaliy)
- fix(mcp-oauth): honour one refresh replay inside a 60s grace window ([#5067](https://github.com/everruns/everruns/pull/5067)) by [@chaliy](https://github.com/chaliy)
- perf(server): write only the status when the worker reports it ([#5082](https://github.com/everruns/everruns/pull/5082)) by [@chaliy](https://github.com/chaliy)
- perf(server): drop two flushed commits per request and event write ([#5080](https://github.com/everruns/everruns/pull/5080)) by [@chaliy](https://github.com/chaliy)
- fix(integrations): refresh vendored Daytona OpenAPI spec ([#5081](https://github.com/everruns/everruns/pull/5081)) by [@chaliy](https://github.com/chaliy)
- fix(server): configure NATS event stream memory limit ([#5079](https://github.com/everruns/everruns/pull/5079)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): keep prompt cache across tool results ([#5078](https://github.com/everruns/everruns/pull/5078)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): mark directory fixes available on Cloud ([#5076](https://github.com/everruns/everruns/pull/5076)) by [@chaliy](https://github.com/chaliy)
- docs(sandboxes): remove redundant video copy ([#5075](https://github.com/everruns/everruns/pull/5075)) by [@chaliy](https://github.com/chaliy)
- docs(sandboxes): embed published snapshot builder walkthrough ([#5074](https://github.com/everruns/everruns/pull/5074)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): record Bashkit directory-content copies ([#5073](https://github.com/everruns/everruns/pull/5073)) by [@chaliy](https://github.com/chaliy)
- fix(files): support atomic workspace directory renames ([#5072](https://github.com/everruns/everruns/pull/5072)) by [@chaliy](https://github.com/chaliy)
- fix(docs): enable gallery search after initialization ([#5071](https://github.com/everruns/everruns/pull/5071)) by [@chaliy](https://github.com/chaliy)
- fix(deps): approve CopilotKit Runtime 1.83 Zod bridge ([#5070](https://github.com/everruns/everruns/pull/5070)) by [@chaliy](https://github.com/chaliy)
- docs: split the generative UI gallery into reference pages ([#5069](https://github.com/everruns/everruns/pull/5069)) by [@chaliy](https://github.com/chaliy)
- docs(readme): drop crate layout sentence from Contributing ([#5068](https://github.com/everruns/everruns/pull/5068)) by [@chaliy](https://github.com/chaliy)
- feat(workers): connect customer-hosted agents over HTTPS ([#5057](https://github.com/everruns/everruns/pull/5057)) by [@chaliy](https://github.com/chaliy)
- feat(docs): make the generative UI gallery interactive ([#5066](https://github.com/everruns/everruns/pull/5066)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump @astrojs/check from 0.9.11 to 0.9.12 in /apps/docs ([#5012](https://github.com/everruns/everruns/pull/5012)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump @astrojs/markdown-satteri from 0.4.4 to 0.4.5 in /apps/docs ([#5013](https://github.com/everruns/everruns/pull/5013)) by [@dependabot](https://github.com/dependabot)
- docs(changelog): capture outstanding entry screenshots ([#5003](https://github.com/everruns/everruns/pull/5003)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump astro from 7.4.1 to 7.4.2 in /apps/docs ([#5011](https://github.com/everruns/everruns/pull/5011)) by [@dependabot](https://github.com/dependabot)
- test(browserless): use postman-echo for private-redirect fixture ([#5052](https://github.com/everruns/everruns/pull/5052)) by [@chaliy](https://github.com/chaliy)
- feat(ui): share 69 generative UI components across chats ([#5064](https://github.com/everruns/everruns/pull/5064)) by [@chaliy](https://github.com/chaliy)
- feat(security): enforce assignment-bound worker journal access ([#5005](https://github.com/everruns/everruns/pull/5005)) by [@chaliy](https://github.com/chaliy)
- feat(ui): isolate local cost-planner Chat drafts ([#5063](https://github.com/everruns/everruns/pull/5063)) by [@chaliy](https://github.com/chaliy)
- fix(docs): preload fonts before stylesheet discovery ([#5065](https://github.com/everruns/everruns/pull/5065)) by [@chaliy](https://github.com/chaliy)
- test(server): isolate pool commit defaults ([#5061](https://github.com/everruns/everruns/pull/5061)) by [@chaliy](https://github.com/chaliy)
- fix(ui): expose channel drafts only for visible editors ([#5062](https://github.com/everruns/everruns/pull/5062)) by [@chaliy](https://github.com/chaliy)
- fix(worker): honor TLS settings for turn RPCs and blobs ([#5004](https://github.com/everruns/everruns/pull/5004)) by [@chaliy](https://github.com/chaliy)
- perf(worker): let a step's queued events share one commit ([#5059](https://github.com/everruns/everruns/pull/5059)) by [@chaliy](https://github.com/chaliy)
- docs: remove sandbox video binary pending YouTube handoff ([#5060](https://github.com/everruns/everruns/pull/5060)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch libz-sys build environment disclosure ([#5058](https://github.com/everruns/everruns/pull/5058)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep monthly resource rates independent of task volume ([#5056](https://github.com/everruns/everruns/pull/5056)) by [@chaliy](https://github.com/chaliy)
- perf(server): skip the WAL flush wait for reporting and lease writes ([#5054](https://github.com/everruns/everruns/pull/5054)) by [@chaliy](https://github.com/chaliy)
- docs(sandboxes): publish approved builder walkthrough ([#5055](https://github.com/everruns/everruns/pull/5055)) by [@chaliy](https://github.com/chaliy)
- fix(ci): allow cold server persistence tests to finish ([#5051](https://github.com/everruns/everruns/pull/5051)) by [@chaliy](https://github.com/chaliy)
- feat(ui): estimate agent operating costs and billing split ([#5050](https://github.com/everruns/everruns/pull/5050)) by [@chaliy](https://github.com/chaliy)
- feat(sandboxes): build reusable snapshots from install scripts ([#5040](https://github.com/everruns/everruns/pull/5040)) by [@chaliy](https://github.com/chaliy)
- fix(server,worker): drain on shutdown so rolling deploys keep running work ([#5048](https://github.com/everruns/everruns/pull/5048)) by [@chaliy](https://github.com/chaliy)
- feat(ui): show the Work Chat address on the channel page ([#5045](https://github.com/everruns/everruns/pull/5045)) by [@chaliy](https://github.com/chaliy)
- fix(server): allow title writes alongside session references ([#5049](https://github.com/everruns/everruns/pull/5049)) by [@chaliy](https://github.com/chaliy)
- feat(server): enforce executor-bound journal read grants ([#5002](https://github.com/everruns/everruns/pull/5002)) by [@chaliy](https://github.com/chaliy)
- docs(cloud): publish passkey enrollment and account hub ([#5047](https://github.com/everruns/everruns/pull/5047)) by [@chaliy](https://github.com/chaliy)
- fix(knowledge)!: preserve usage attribution and index receipts ([#5041](https://github.com/everruns/everruns/pull/5041)) by [@chaliy](https://github.com/chaliy)
- fix(server): require explicit worker authority across RPC and HTTP ([#5001](https://github.com/everruns/everruns/pull/5001)) by [@chaliy](https://github.com/chaliy)
- feat(ui): redesign screens to add and manage agent channels ([#5043](https://github.com/everruns/everruns/pull/5043)) by [@chaliy](https://github.com/chaliy)
- fix(docs): exclude redirected announcements from sitemap ([#5042](https://github.com/everruns/everruns/pull/5042)) by [@chaliy](https://github.com/chaliy)
- fix(server): deny scoped journal readers access to blob routes ([#4992](https://github.com/everruns/everruns/pull/4992)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): record shared controls Cloud availability ([#5039](https://github.com/everruns/everruns/pull/5039)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add smart agent cost projections ([#5036](https://github.com/everruns/everruns/pull/5036)) by [@chaliy](https://github.com/chaliy)
- refactor(browserless): one adoption flag, per-capability surfaces ([#4958](https://github.com/everruns/everruns/pull/4958)) by [@chaliy](https://github.com/chaliy)
- fix(server): poll PostgreSQL for live events when servers cannot share NATS ([#5038](https://github.com/everruns/everruns/pull/5038)) by [@chaliy](https://github.com/chaliy)
- feat(work-chat): render rich results and share conversations ([#5026](https://github.com/everruns/everruns/pull/5026)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep page dialog actions reachable ([#5037](https://github.com/everruns/everruns/pull/5037)) by [@chaliy](https://github.com/chaliy)
- feat(server): add scoped actor journal read admission ([#4990](https://github.com/everruns/everruns/pull/4990)) by [@chaliy](https://github.com/chaliy)
- feat(framework): add mistral fireworks and groq native batches ([8c7946b4f1](https://github.com/everruns/everruns/commit/8c7946b4f14b9af4727f0a1d3920faa569f91954)) by [@chaliy](https://github.com/chaliy)
- perf(runtime): avoid unused agent output streaming ([#5034](https://github.com/everruns/everruns/pull/5034)) by [@chaliy](https://github.com/chaliy)
- fix(api)!: hide internal message metadata ([#5018](https://github.com/everruns/everruns/pull/5018)) by [@chaliy](https://github.com/chaliy)
- perf(server): stop serializing event commits on the NOTIFY lock ([#5033](https://github.com/everruns/everruns/pull/5033)) by [@chaliy](https://github.com/chaliy)
- fix(perf): index single-message lookups across worker transports ([#5031](https://github.com/everruns/everruns/pull/5031)) by [@chaliy](https://github.com/chaliy)
- fix(framework): refresh YAML and bound turn-loop stack use ([8410ea97c4](https://github.com/everruns/everruns/commit/8410ea97c44139f769cfeeaa7d12c3cd95895e73)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add agent cost estimates ([#5032](https://github.com/everruns/everruns/pull/5032)) by [@chaliy](https://github.com/chaliy)
- feat(framework): add OpenAI and Gemini native batches ([#5027](https://github.com/everruns/everruns/pull/5027)) by [@chaliy](https://github.com/chaliy)
- docs(workers): explain custom agent code, invocation and Slack ([#5029](https://github.com/everruns/everruns/pull/5029)) by [@chaliy](https://github.com/chaliy)
- feat(chat): recover drafts and share session streams ([#5021](https://github.com/everruns/everruns/pull/5021)) by [@chaliy](https://github.com/chaliy)
- chore(ui): use tsrs for UI builds and type checks ([#5025](https://github.com/everruns/everruns/pull/5025)) by [@chaliy](https://github.com/chaliy)
- feat(workers): support agent-scoped custom execution ([#5022](https://github.com/everruns/everruns/pull/5022)) by [@chaliy](https://github.com/chaliy)
- feat(ui): unify resource controls and page patterns ([#5020](https://github.com/everruns/everruns/pull/5020)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): mark adopted features live on Cloud ([#5023](https://github.com/everruns/everruns/pull/5023)) by [@chaliy](https://github.com/chaliy)
- feat(ui): cover current Chat interfaces and guarded Undo ([#4996](https://github.com/everruns/everruns/pull/4996)) by [@chaliy](https://github.com/chaliy)
- docs(framework): pin unreleased batch installation ([#5019](https://github.com/everruns/everruns/pull/5019)) by [@chaliy](https://github.com/chaliy)
- feat(framework): submit batches from message lists ([#5009](https://github.com/everruns/everruns/pull/5009)) by [@chaliy](https://github.com/chaliy)
- fix(engine): keep the provider failure when durable retry time expires ([#4970](https://github.com/everruns/everruns/pull/4970)) by [@chaliy](https://github.com/chaliy)
- fix(server): replay turn latency from stored events ([#5017](https://github.com/everruns/everruns/pull/5017)) by [@chaliy](https://github.com/chaliy)
- fix(openai): report unfinished native searches as failed ([#5015](https://github.com/everruns/everruns/pull/5015)) by [@chaliy](https://github.com/chaliy)
- feat(drivers): typed Codex OAuth builder with model discovery ([#4974](https://github.com/everruns/everruns/pull/4974)) by [@chaliy](https://github.com/chaliy)
- fix(openai): preflight strict tool schema complexity ([#5014](https://github.com/everruns/everruns/pull/5014)) by [@chaliy](https://github.com/chaliy)
- perf(server): leave llm.generation out of the actor journal read ([#4975](https://github.com/everruns/everruns/pull/4975)) by [@chaliy](https://github.com/chaliy)
- fix(schedules): name columns so polls survive additive migrations ([#4972](https://github.com/everruns/everruns/pull/4972)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump lucide-react from 1.59.0 to 1.60.0 in /apps/ui ([#4981](https://github.com/everruns/everruns/pull/4981)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump cronstrue from 3.33.0 to 3.37.0 in /apps/ui ([#4980](https://github.com/everruns/everruns/pull/4980)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump the cargo group with 4 updates ([#4982](https://github.com/everruns/everruns/pull/4982)) by [@dependabot](https://github.com/dependabot)
- feat(llmsim): model-timed agent scenarios and long tool calls ([#5008](https://github.com/everruns/everruns/pull/5008)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): preserve verified identity on provider retries ([7f4dbfdf34](https://github.com/everruns/everruns/commit/7f4dbfdf34d50dd64e9543a367bf750e088991a5)) by [@chaliy](https://github.com/chaliy)
- feat(i18n): add five locales and regional formatting ([#4999](https://github.com/everruns/everruns/pull/4999)) by [@chaliy](https://github.com/chaliy)
- fix(bashkit): recognize empty workspace directories ([#4997](https://github.com/everruns/everruns/pull/4997)) by [@chaliy](https://github.com/chaliy)
- feat(tracing): add organization and agent destinations ([#4991](https://github.com/everruns/everruns/pull/4991)) by [@chaliy](https://github.com/chaliy)
- perf(worker-link): send JSON as bytes and balance calls over server replicas ([#4994](https://github.com/everruns/everruns/pull/4994)) by [@chaliy](https://github.com/chaliy)
- fix(ci): complete server checks on cold caches ([#4993](https://github.com/everruns/everruns/pull/4993)) by [@chaliy](https://github.com/chaliy)
- feat(ui): render session trace messages as Markdown ([#4995](https://github.com/everruns/everruns/pull/4995)) by [@chaliy](https://github.com/chaliy)
- feat(platform): expose native operations through shared discovery ([#4989](https://github.com/everruns/everruns/pull/4989)) by [@chaliy](https://github.com/chaliy)
- fix(server): keep refresh, hang-up and idle pause correct across server replicas ([#4988](https://github.com/everruns/everruns/pull/4988)) by [@chaliy](https://github.com/chaliy)
- perf(server): remove redundant NATS subscription lookup ([#4985](https://github.com/everruns/everruns/pull/4985)) by [@chaliy](https://github.com/chaliy)
- perf(worker): cache session history and read only new messages ([#4986](https://github.com/everruns/everruns/pull/4986)) by [@chaliy](https://github.com/chaliy)
- perf(worker-link): accept message and event JSON as bytes ([#4984](https://github.com/everruns/everruns/pull/4984)) by [@chaliy](https://github.com/chaliy)
- feat(ui): redesign Knowledge pages around the shared file browser ([#4983](https://github.com/everruns/everruns/pull/4983)) by [@chaliy](https://github.com/chaliy)
- docs(design-system): publish Slate design system pages ([#4979](https://github.com/everruns/everruns/pull/4979)) by [@chaliy](https://github.com/chaliy)
- feat(framework): add provider-native batch completions ([#4978](https://github.com/everruns/everruns/pull/4978)) by [@chaliy](https://github.com/chaliy)
- fix(server): reconnect Valkey client after the server restarts ([#4950](https://github.com/everruns/everruns/pull/4950)) by [@chaliy](https://github.com/chaliy)
- fix(i18n): localize built-in capability categories ([#4977](https://github.com/everruns/everruns/pull/4977)) by [@chaliy](https://github.com/chaliy)
- feat(serve): GET /v1/doctor in the system doctor report shape ([#4976](https://github.com/everruns/everruns/pull/4976)) by [@chaliy](https://github.com/chaliy)
- fix(worker): stop a turn too large to read instead of re-leasing it forever ([#4960](https://github.com/everruns/everruns/pull/4960)) by [@chaliy](https://github.com/chaliy)
- feat: host checks in the system doctor, and a system email check ([#4973](https://github.com/everruns/everruns/pull/4973)) by [@chaliy](https://github.com/chaliy)
- feat: System → Health page, server --doctor, doctor gauges ([#4971](https://github.com/everruns/everruns/pull/4971)) by [@chaliy](https://github.com/chaliy)
- fix(i18n): complete shared Ukrainian control labels ([#4969](https://github.com/everruns/everruns/pull/4969)) by [@chaliy](https://github.com/chaliy)
- feat(worker): upload generated images over HTTP instead of a gRPC message ([#4967](https://github.com/everruns/everruns/pull/4967)) by [@chaliy](https://github.com/chaliy)
- feat: server replicas heartbeat so the system doctor sees all of them ([#4968](https://github.com/everruns/everruns/pull/4968)) by [@chaliy](https://github.com/chaliy)
- feat(i18n): add Ukrainian UI and portable agent translations ([#4961](https://github.com/everruns/everruns/pull/4961)) by [@chaliy](https://github.com/chaliy)
- feat(sandbox): stream desktop recordings from Daytona into session files ([#4966](https://github.com/everruns/everruns/pull/4966)) by [@chaliy](https://github.com/chaliy)
- feat: workers report their version and own setup to the system doctor ([#4965](https://github.com/everruns/everruns/pull/4965)) by [@chaliy](https://github.com/chaliy)
- feat(server): system doctor checks the whole install ([#4963](https://github.com/everruns/everruns/pull/4963)) by [@chaliy](https://github.com/chaliy)
- feat(server): store tool screenshots as image references instead of inline base64 ([#4964](https://github.com/everruns/everruns/pull/4964)) by [@chaliy](https://github.com/chaliy)
- fix(api): mount page review metadata routes ([#4962](https://github.com/everruns/everruns/pull/4962)) by [@chaliy](https://github.com/chaliy)
- fix(ui): move max output tokens into More ([#4952](https://github.com/everruns/everruns/pull/4952)) by [@chaliy](https://github.com/chaliy)
- chore(deps): refresh UI, docs, DeepSec, and Cargo dependencies ([#4956](https://github.com/everruns/everruns/pull/4956)) by [@chaliy](https://github.com/chaliy)
- feat(worker): fetch image and file bytes over HTTP instead of inside gRPC messages ([#4959](https://github.com/everruns/everruns/pull/4959)) by [@chaliy](https://github.com/chaliy)
- test(history): cover baseline revisions before merge ([#4957](https://github.com/everruns/everruns/pull/4957)) by [@chaliy](https://github.com/chaliy)
- feat(worker): long tool calls park their turn and free the worker slot ([#4954](https://github.com/everruns/everruns/pull/4954)) by [@chaliy](https://github.com/chaliy)
- fix(ui): explain the agent GitHub choices in plain words ([#4955](https://github.com/everruns/everruns/pull/4955)) by [@chaliy](https://github.com/chaliy)
- fix(server): SSE catches up missed events; one shared egress HTTP client ([#4953](https://github.com/everruns/everruns/pull/4953)) by [@chaliy](https://github.com/chaliy)
- feat(chat): unify page review and independent subchats ([#4920](https://github.com/everruns/everruns/pull/4920)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): retitle the E2B egress proxy entry in plain words ([#4951](https://github.com/everruns/everruns/pull/4951)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): show files, key values, and deleted schedules ([766d3b89f0](https://github.com/everruns/everruns/commit/766d3b89f05a71aecc45ff3a740bef6811803840)) by [@chaliy](https://github.com/chaliy)
- fix(sandbox): route server-started E2B sandboxes through the egress proxy ([#4949](https://github.com/everruns/everruns/pull/4949)) by [@chaliy](https://github.com/chaliy)
- fix(worker): long sessions over 16 MiB of history no longer retry forever ([#4948](https://github.com/everruns/everruns/pull/4948)) by [@chaliy](https://github.com/chaliy)
- feat(storage): stream session files so they can hold videos and large media ([#4946](https://github.com/everruns/everruns/pull/4946)) by [@chaliy](https://github.com/chaliy)
- fix(ui): bound raw event preview rendering ([#4945](https://github.com/everruns/everruns/pull/4945)) by [@chaliy](https://github.com/chaliy)
- ci(release): compile release binaries natively per architecture ([#4938](https://github.com/everruns/everruns/pull/4938)) by [@chaliy](https://github.com/chaliy)
- feat(models): add Terra and independent Chat defaults ([#4944](https://github.com/everruns/everruns/pull/4944)) by [@chaliy](https://github.com/chaliy)
- feat(sandbox): record the Sandbox desktop and show the video in chat and Files ([#4943](https://github.com/everruns/everruns/pull/4943)) by [@chaliy](https://github.com/chaliy)
- fix(storage): settle a rejected COMMIT without a stray ROLLBACK ([#4941](https://github.com/everruns/everruns/pull/4941)) by [@chaliy](https://github.com/chaliy)
- ci: give OpenAPI freshness room for a cold cache build ([#4940](https://github.com/everruns/everruns/pull/4940)) by [@chaliy](https://github.com/chaliy)
- perf(server): fewer per-turn reads (executor file probes, provider rows, outbox batch) ([#4937](https://github.com/everruns/everruns/pull/4937)) by [@chaliy](https://github.com/chaliy)
- fix(everruns): admit schedule occurrences under stable identities ([#4936](https://github.com/everruns/everruns/pull/4936)) by [@chaliy](https://github.com/chaliy)
- fix(everruns): settle foreground subagents from native turn outcomes ([#4935](https://github.com/everruns/everruns/pull/4935)) by [@chaliy](https://github.com/chaliy)
- test(durable-object): stop qualification listeners taking reserved ports ([#4934](https://github.com/everruns/everruns/pull/4934)) by [@chaliy](https://github.com/chaliy)
- perf(server): cache agent and harness config, one budgets query, leaner event appends ([#4933](https://github.com/everruns/everruns/pull/4933)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): expose approved catalog discovery ([#4932](https://github.com/everruns/everruns/pull/4932)) by [@chaliy](https://github.com/chaliy)
- feat(sandbox): route E2B sandbox traffic through the tenant egress proxy ([#4931](https://github.com/everruns/everruns/pull/4931)) by [@chaliy](https://github.com/chaliy)
- feat(egress): threat-intelligence deny feeds and proxy abuse signals ([#4929](https://github.com/everruns/everruns/pull/4929)) by [@chaliy](https://github.com/chaliy)
- perf(server): flag cache, cached session identity, trace projected once per turn ([#4930](https://github.com/everruns/everruns/pull/4930)) by [@chaliy](https://github.com/chaliy)
- fix(docs): sync site chrome from everruns.com ([#4928](https://github.com/everruns/everruns/pull/4928)) by [@chaliy](https://github.com/chaliy)
- perf(worker): keep the turn context across status writes, skip unused credential lookups ([#4925](https://github.com/everruns/everruns/pull/4925)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.50.1. No crates were retired or absorbed this cycle.

## [0.49.0] - 2026-10-26

Changelog: https://everruns.com/docs/changelog/2026-10-26-everruns-0-49-0/

### Highlights

- **Thousands of MCP tools and MCP Tasks** - Agents work with MCP servers of 2,000+ tools: catalogs load across pages, tools are found by search and their schemas revealed within a fixed budget, through native calls, the CLI or both. Agents also accept MCP Tasks, checking on long tool calls until they finish instead of hitting the request timeout, and each MCP server can set its own tool call timeout ([changelog](https://everruns.com/docs/changelog/2026-10-21-large-mcp-catalogs/), [MCP Tasks changelog](https://everruns.com/docs/changelog/2026-10-23-mcp-tasks-client/), [#4870](https://github.com/everruns/everruns/pull/4870), [#4882](https://github.com/everruns/everruns/pull/4882), [#4887](https://github.com/everruns/everruns/pull/4887), [#4888](https://github.com/everruns/everruns/pull/4888), [#4889](https://github.com/everruns/everruns/pull/4889)).
- **Agent source synced with GitHub** - An Agent's source syncs continuously from a GitHub repository, and in two-way mode edits made in Everruns are committed back to the branch ([changelog](https://everruns.com/docs/changelog/2026-10-25-two-way-agent-github-sync/), [#4869](https://github.com/everruns/everruns/pull/4869), [#4919](https://github.com/everruns/everruns/pull/4919)).
- **Scoped credentials** - Write-only credentials bind to a user, agent, session or organization, agents get explicit access, and API tokens are captured with consent for the exact request ([changelog](https://everruns.com/docs/changelog/2026-10-19-scoped-credentials-secure-capture/), [#4828](https://github.com/everruns/everruns/pull/4828)).
- **Knowledge** - Notes, source trees and binary originals mount through one Knowledge feature, with text extraction and optional keyword or hybrid search ([changelog](https://everruns.com/docs/changelog/2026-10-23-unified-knowledge-files/), [#4886](https://github.com/everruns/everruns/pull/4886), [#4893](https://github.com/everruns/everruns/pull/4893), [#4894](https://github.com/everruns/everruns/pull/4894), [#4900](https://github.com/everruns/everruns/pull/4900)).
- **Automatic session titles** - Sessions get titles automatically from a dedicated small model, and titles set by hand are kept ([changelog](https://everruns.com/docs/changelog/2026-10-17-automatic-session-titles/), [#4802](https://github.com/everruns/everruns/pull/4802)).
- **Helm chart and `everruns docker up`** - `everruns docker up` runs the self-hosted Platform on your machine with Docker in one command and asks how people sign in; `upgrade`, `reset`, `status`, `logs` and `doctor` manage it. A Helm chart published to `oci://ghcr.io/everruns/charts/everruns` installs the Platform on Kubernetes ([changelog](https://everruns.com/docs/changelog/2026-10-25-everruns-docker-up/), [Helm changelog](https://everruns.com/docs/changelog/2026-10-25-helm-chart/), [#4895](https://github.com/everruns/everruns/pull/4895), [#4904](https://github.com/everruns/everruns/pull/4904), [#4906](https://github.com/everruns/everruns/pull/4906), [#4910](https://github.com/everruns/everruns/pull/4910)).
- **Sandbox network policy on Daytona and E2B** - Daytona and E2B Sandbox Templates can block the network or allow only listed domains, enforced by the provider together with the session's network access list ([changelog](https://everruns.com/docs/changelog/2026-10-25-daytona-network-rules/), [#4913](https://github.com/everruns/everruns/pull/4913), [#4914](https://github.com/everruns/everruns/pull/4914)).

### Upgrade Notes

- Session secrets are write-only to agents: `secret_store` sets, lists and deletes, but `get` no longer returns a value ([#4676](https://github.com/everruns/everruns/pull/4676)).
- Development mode (`DEV_MODE=true`) refuses to run as root; run it as a regular user or use external PostgreSQL ([#4722](https://github.com/everruns/everruns/pull/4722)).
- The experimental Deno Deploy sandbox provider and its `deno_*` tools are removed; use Daytona, E2B, Sprites, Modal or the container sandbox ([#4769](https://github.com/everruns/everruns/pull/4769)).

### What's Changed

- fix(bashkit): restore Windows CPython catalog builds ([e405378518](https://github.com/everruns/everruns/commit/e405378518b9e68ac03bfcef951c8c4237db9c0a)) by [@chaliy](https://github.com/chaliy)
- Fold automatic updates in chat ([#4927](https://github.com/everruns/everruns/pull/4927)) by [@chaliy](https://github.com/chaliy)
- fix(sandboxes): desktop e2e example, display up front, tool images reach the model ([#4923](https://github.com/everruns/everruns/pull/4923)) by [@chaliy](https://github.com/chaliy)
- feat(sandboxes): desktop as a Sandbox Template option ([#4921](https://github.com/everruns/everruns/pull/4921)) by [@chaliy](https://github.com/chaliy)
- fix(streaming): restore missing JetStream event streams ([#4918](https://github.com/everruns/everruns/pull/4918)) by [@chaliy](https://github.com/chaliy)
- feat(agents): sync local source edits to GitHub ([#4919](https://github.com/everruns/everruns/pull/4919)) by [@chaliy](https://github.com/chaliy)
- feat(sandboxes): disposable sandboxes, permanent records ([#4915](https://github.com/everruns/everruns/pull/4915)) by [@chaliy](https://github.com/chaliy)
- test: run every ignored test somewhere, and forbid #[ignore] ([#4916](https://github.com/everruns/everruns/pull/4916)) by [@chaliy](https://github.com/chaliy)
- docs: list every self-hosting path: your machine, Docker Compose, Kubernetes ([#4917](https://github.com/everruns/everruns/pull/4917)) by [@chaliy](https://github.com/chaliy)
- feat(bash): cpython follow-ups — warm-up, scripted-tools python, evals shell ([#4824](https://github.com/everruns/everruns/pull/4824)) by [@chaliy](https://github.com/chaliy)
- feat(e2b): enforce sandbox network policy on E2B sandboxes ([#4914](https://github.com/everruns/everruns/pull/4914)) by [@chaliy](https://github.com/chaliy)
- feat(daytona): enforce sandbox network policy on Daytona sandboxes ([#4913](https://github.com/everruns/everruns/pull/4913)) by [@chaliy](https://github.com/chaliy)
- feat(daytona): generate the Daytona client from its OpenAPI specs ([#4912](https://github.com/everruns/everruns/pull/4912)) by [@chaliy](https://github.com/chaliy)
- fix(ui): contrast, quieter labels, empty states and copy from the UI review ([#4908](https://github.com/everruns/everruns/pull/4908)) by [@chaliy](https://github.com/chaliy)
- test: remove low-value Rust unit tests (second pass) ([#4911](https://github.com/everruns/everruns/pull/4911)) by [@chaliy](https://github.com/chaliy)
- feat(deploy): Helm chart for the self-hosted Platform ([#4910](https://github.com/everruns/everruns/pull/4910)) by [@chaliy](https://github.com/chaliy)
- test(ui): remove low-value UI unit tests (second pass) ([#4909](https://github.com/everruns/everruns/pull/4909)) by [@chaliy](https://github.com/chaliy)
- test: remove low-value Rust unit tests (first pass) ([#4907](https://github.com/everruns/everruns/pull/4907)) by [@chaliy](https://github.com/chaliy)
- feat(cli): everruns docker upgrade and reset ([#4906](https://github.com/everruns/everruns/pull/4906)) by [@chaliy](https://github.com/chaliy)
- fix(chat): honest failure cards, folded tool errors, worker wait, scroll on send ([#4905](https://github.com/everruns/everruns/pull/4905)) by [@chaliy](https://github.com/chaliy)
- test(ui): remove low-value unit tests ([#4903](https://github.com/everruns/everruns/pull/4903)) by [@chaliy](https://github.com/chaliy)
- feat(cli): everruns docker up runs Everruns locally in one command ([#4904](https://github.com/everruns/everruns/pull/4904)) by [@chaliy](https://github.com/chaliy)
- fix(storage): make transaction COMMIT cancellation-safe ([#4902](https://github.com/everruns/everruns/pull/4902)) by [@chaliy](https://github.com/chaliy)
- fix(ui): invalidate draft bindings when forms reopen ([#4901](https://github.com/everruns/everruns/pull/4901)) by [@chaliy](https://github.com/chaliy)
- fix(knowledge): select persistent content storage independently ([#4900](https://github.com/everruns/everruns/pull/4900)) by [@chaliy](https://github.com/chaliy)
- feat(ui): bring page-aware Chat to every app page ([#4899](https://github.com/everruns/everruns/pull/4899)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep one playground action on agent pages ([#4898](https://github.com/everruns/everruns/pull/4898)) by [@chaliy](https://github.com/chaliy)
- test(ui): await playground navigation in source smoke test ([#4897](https://github.com/everruns/everruns/pull/4897)) by [@chaliy](https://github.com/chaliy)
- fix(ui): clarify agent actions and search playground selectors ([#4896](https://github.com/everruns/everruns/pull/4896)) by [@chaliy](https://github.com/chaliy)
- feat(compose): lean default stack with scale and metrics profiles ([#4895](https://github.com/everruns/everruns/pull/4895)) by [@chaliy](https://github.com/chaliy)
- feat(knowledge): promote to organization adoption ([#4894](https://github.com/everruns/everruns/pull/4894)) by [@chaliy](https://github.com/chaliy)
- fix(knowledge): preserve data mounts and session scope ([#4893](https://github.com/everruns/everruns/pull/4893)) by [@chaliy](https://github.com/chaliy)
- feat(work): report_done, work reports in Agent API session reads, docs and changelog ([#4892](https://github.com/everruns/everruns/pull/4892)) by [@chaliy](https://github.com/chaliy)
- feat(knowledge): unify files, sources and optional indexes ([#4886](https://github.com/everruns/everruns/pull/4886)) by [@chaliy](https://github.com/chaliy)
- feat(ui): show work reports in chat, the thread board and the sessions list ([#4891](https://github.com/everruns/everruns/pull/4891)) by [@chaliy](https://github.com/chaliy)
- feat(work): say what came out in shell and search steps, count progress ([#4890](https://github.com/everruns/everruns/pull/4890)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): show an MCP task's status message as tool progress ([#4889](https://github.com/everruns/everruns/pull/4889)) by [@chaliy](https://github.com/chaliy)
- feat(channels): add hosted Work Chat experience ([#4884](https://github.com/everruns/everruns/pull/4884)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): wait on MCP Tasks from attached servers ([#4888](https://github.com/everruns/everruns/pull/4888)) by [@chaliy](https://github.com/chaliy)
- feat(work): add work reports and GET /v1/sessions/{id}/work ([#4885](https://github.com/everruns/everruns/pull/4885)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): MCP Tasks as one task per agent turn ([#4887](https://github.com/everruns/everruns/pull/4887)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): configurable tool call timeout per MCP server ([#4882](https://github.com/everruns/everruns/pull/4882)) by [@chaliy](https://github.com/chaliy)
- fix(security): preserve legacy Zod APIs on patched packages ([#4881](https://github.com/everruns/everruns/pull/4881)) by [@chaliy](https://github.com/chaliy)
- feat(agents): sync Agent source continuously from GitHub ([#4869](https://github.com/everruns/everruns/pull/4869)) by [@chaliy](https://github.com/chaliy)
- fix(security): patch scanner collection and IPv6 validation ([#4883](https://github.com/everruns/everruns/pull/4883)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add Adoption-gated Chat beside Agent pages ([#4879](https://github.com/everruns/everruns/pull/4879)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): attribute OAuth sign-in egress to the org ([#4880](https://github.com/everruns/everruns/pull/4880)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump rust from 1.99.0-slim to 1.99.1-slim in /crates/server ([#4857](https://github.com/everruns/everruns/pull/4857)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump the cargo group (6 updates) and ctutils ([#4866](https://github.com/everruns/everruns/pull/4866)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump mermaid from 11.16.1 to 12.2.0 in /apps/docs ([#4861](https://github.com/everruns/everruns/pull/4861)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump rust from 1.99.0-slim-bookworm to 1.99.1-slim-bookworm in /docker ([#4859](https://github.com/everruns/everruns/pull/4859)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump zod from 4.6.5 to 4.6.7 in /apps/docs ([#4862](https://github.com/everruns/everruns/pull/4862)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump starlight-links-validator from 0.26.0 to 0.27.0 in /apps/docs ([#4863](https://github.com/everruns/everruns/pull/4863)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump marked from 18.1.0 to 18.1.1 in /apps/docs ([#4864](https://github.com/everruns/everruns/pull/4864)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump @astrojs/starlight from 0.42.4 to 0.42.6 in /apps/docs ([#4860](https://github.com/everruns/everruns/pull/4860)) by [@dependabot](https://github.com/apps/dependabot)
- fix(storage): make transaction BEGIN cancellation-safe ([#4877](https://github.com/everruns/everruns/pull/4877)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump rust from 1.99.0-slim to 1.99.1-slim in /crates/worker ([#4858](https://github.com/everruns/everruns/pull/4858)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump zod from 4.6.5 to 4.6.7 in /apps/ui ([#4865](https://github.com/everruns/everruns/pull/4865)) by [@dependabot](https://github.com/apps/dependabot)
- fix(security): patch docs dependencies and CI Node runtimes ([#4876](https://github.com/everruns/everruns/pull/4876)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch UI rendering and tooling security dependencies ([#4875](https://github.com/everruns/everruns/pull/4875)) by [@chaliy](https://github.com/chaliy)
- fix(ci): reuse any installed LLVM linker instead of only lld 18 ([#4874](https://github.com/everruns/everruns/pull/4874)) by [@chaliy](https://github.com/chaliy)
- fix(ci): give the unit-test shards 40 minutes for nightly/full extras ([#4873](https://github.com/everruns/everruns/pull/4873)) by [@chaliy](https://github.com/chaliy)
- test(llm): re-sample auto tool search when the model skips the tool ([#4872](https://github.com/everruns/everruns/pull/4872)) by [@chaliy](https://github.com/chaliy)
- fix(ci): give the Slack live job a 30-minute budget for cold caches ([#4871](https://github.com/everruns/everruns/pull/4871)) by [@chaliy](https://github.com/chaliy)
- fix(ci): poll the UI in the Compose smoke instead of checking once ([#4867](https://github.com/everruns/everruns/pull/4867)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): scale catalogs across native and CLI tool surfaces ([#4870](https://github.com/everruns/everruns/pull/4870)) by [@chaliy](https://github.com/chaliy)
- feat(framework): conversation branches and compaction lineage ([#4856](https://github.com/everruns/everruns/pull/4856)) by [@chaliy](https://github.com/chaliy)
- fix(examples): fail live examples on a failed turn ([#4854](https://github.com/everruns/everruns/pull/4854)) by [@chaliy](https://github.com/chaliy)
- fix(ci): point the Durable Object exclude at its real crate ([#4855](https://github.com/everruns/everruns/pull/4855)) by [@chaliy](https://github.com/chaliy)
- feat(memory): add adoption-gated Worker dreaming ([#4851](https://github.com/everruns/everruns/pull/4851)) by [@chaliy](https://github.com/chaliy)
- feat(framework): park retries for durable host hibernation ([#4840](https://github.com/everruns/everruns/pull/4840)) by [@chaliy](https://github.com/chaliy)
- feat(framework): preserve host LLM request metadata through Engine — Fixes EVE-1302 ([#4850](https://github.com/everruns/everruns/pull/4850)) by [@chaliy](https://github.com/chaliy)
- feat(serve): move legacy child sessions with their parent and under microVM ([#4853](https://github.com/everruns/everruns/pull/4853)) by [@chaliy](https://github.com/chaliy)
- fix(ci): reject incomplete durable isolation scans ([#4852](https://github.com/everruns/everruns/pull/4852)) by [@chaliy](https://github.com/chaliy)
- feat(framework): explicit tool-less completion requests on sessions — Fixes EVE-1303 ([#4848](https://github.com/everruns/everruns/pull/4848)) by [@chaliy](https://github.com/chaliy)
- chore(framework): deprecate the legacy facade lane, run recovery nightly on real Cloudflare, add a sessions overview ([#4846](https://github.com/everruns/everruns/pull/4846)) by [@chaliy](https://github.com/chaliy)
- fix(actors): retain approval wakeups while parking ([#4847](https://github.com/everruns/everruns/pull/4847)) by [@chaliy](https://github.com/chaliy)
- feat(serve): move pre-authority sessions to the native authority on first access ([#4849](https://github.com/everruns/everruns/pull/4849)) by [@chaliy](https://github.com/chaliy)
- feat(observability): retain causal links across durable execution ([#4843](https://github.com/everruns/everruns/pull/4843)) by [@chaliy](https://github.com/chaliy)
- feat(framework): AG-UI threads on coherent session hosting ([#4845](https://github.com/everruns/everruns/pull/4845)) by [@chaliy](https://github.com/chaliy)
- feat(framework): hosted session schedules fire from the SQLite authority ([#4844](https://github.com/everruns/everruns/pull/4844)) by [@chaliy](https://github.com/chaliy)
- feat(framework): tasks, child sessions and wakes in the SQLite authority — Refs EVE-1298 ([#4841](https://github.com/everruns/everruns/pull/4841)) by [@chaliy](https://github.com/chaliy)
- fix(gemini): preserve grounding across continuation hops ([#4842](https://github.com/everruns/everruns/pull/4842)) by [@chaliy](https://github.com/chaliy)
- fix(core): keep control-plane failures off the actor poison guard — Fixes EVE-1301 ([#4838](https://github.com/everruns/everruns/pull/4838)) by [@chaliy](https://github.com/chaliy)
- feat(framework): encrypted session secrets in the SQLite authority — Refs EVE-1298 ([#4839](https://github.com/everruns/everruns/pull/4839)) by [@chaliy](https://github.com/chaliy)
- docs(framework): clarify retained serve and object hosting ([#4827](https://github.com/everruns/everruns/pull/4827)) by [@chaliy](https://github.com/chaliy)
- feat(framework): rebuild JSONL as an export of the SQLite authority — Refs EVE-1298 ([#4837](https://github.com/everruns/everruns/pull/4837)) by [@chaliy](https://github.com/chaliy)
- feat(framework): lossless legacy session cutover into SQLite authority — Refs EVE-1298 ([#4836](https://github.com/everruns/everruns/pull/4836)) by [@chaliy](https://github.com/chaliy)
- fix(actors): deliver stored events after worker kills; stop lost leases on time ([#4834](https://github.com/everruns/everruns/pull/4834)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): preserve unattended user OAuth connection prompts ([#4835](https://github.com/everruns/everruns/pull/4835)) by [@chaliy](https://github.com/chaliy)
- feat(framework): expose Engine session commands, live capability controls and host queries — Fixes EVE-1297 ([#4833](https://github.com/everruns/everruns/pull/4833)) by [@chaliy](https://github.com/chaliy)
- feat(credentials): scoped access and secure HTTP capture ([#4828](https://github.com/everruns/everruns/pull/4828)) by [@chaliy](https://github.com/chaliy)
- fix(framework): wake turn waiters on local commits, not a 50 ms poll ([#4832](https://github.com/everruns/everruns/pull/4832)) by [@chaliy](https://github.com/chaliy)
- fix(framework): keep session capability overlays across Engine rebuilds — Fixes EVE-1299 ([#4831](https://github.com/everruns/everruns/pull/4831)) by [@chaliy](https://github.com/chaliy)
- feat(framework): compose host capability and provider services into Engine runtimes — Fixes EVE-1296 ([#4829](https://github.com/everruns/everruns/pull/4829)) by [@chaliy](https://github.com/chaliy)
- fix(server): fit oversize llm.generation events into NATS max_payload ([#4830](https://github.com/everruns/everruns/pull/4830)) by [@chaliy](https://github.com/chaliy)
- feat(core): observe scoped worker CPU during tool polls ([#4737](https://github.com/everruns/everruns/pull/4737)) by [@chaliy](https://github.com/chaliy)
- fix(capabilities): show metadata for flagged harness capabilities ([#4825](https://github.com/everruns/everruns/pull/4825)) by [@chaliy](https://github.com/chaliy)
- fix(server): record service MCP tool events before the agent has an identity ([#4620](https://github.com/everruns/everruns/pull/4620)) by [@chaliy](https://github.com/chaliy)
- fix(server): log a missing sandbox connection on auto-start at info ([#4339](https://github.com/everruns/everruns/pull/4339)) by [@chaliy](https://github.com/chaliy)
- fix(schedules): session cron weekday ranges ending at 7 keep their days ([#4618](https://github.com/everruns/everruns/pull/4618)) by [@chaliy](https://github.com/chaliy)
- fix(framework): resume retained builds within Worker size budget ([#4826](https://github.com/everruns/everruns/pull/4826)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): follow spec OAuth discovery fallbacks ([#4799](https://github.com/everruns/everruns/pull/4799)) by [@chaliy](https://github.com/chaliy)
- fix(core): resume a turn steered after its answering reason ([#4798](https://github.com/everruns/everruns/pull/4798)) by [@chaliy](https://github.com/chaliy)
- fix(ui): call the agent sandbox setting Sandbox ([93e72bca82](https://github.com/everruns/everruns/commit/93e72bca82230e6d85e20b869694bf272e075962)) by [@chaliy](https://github.com/chaliy)
- Hide the agent Files section when the filesystem is off ([#4812](https://github.com/everruns/everruns/pull/4812)) by [@chaliy](https://github.com/chaliy)
- refactor(runtime): share transactional session command rules ([#4821](https://github.com/everruns/everruns/pull/4821)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): stall watchdog on actor leases and deadlines on worker RPCs ([#4820](https://github.com/everruns/everruns/pull/4820)) by [@chaliy](https://github.com/chaliy)
- feat(cli): adopt agent examples and list provider accounts from the CLI ([#4819](https://github.com/everruns/everruns/pull/4819)) by [@chaliy](https://github.com/chaliy)
- feat(triggers): run a schedule trigger in a Slack conversation ([#4818](https://github.com/everruns/everruns/pull/4818)) by [@chaliy](https://github.com/chaliy)
- feat(server): tenant egress proxy in OSS (everruns-egress-proxy) ([#4816](https://github.com/everruns/everruns/pull/4816)) by [@chaliy](https://github.com/chaliy)
- feat(github): move person-held Everruns App installs to org links, people sign in as themselves ([#4815](https://github.com/everruns/everruns/pull/4815)) by [@chaliy](https://github.com/chaliy)
- fix(llm): retry within budget when a provider asks to wait longer ([#4817](https://github.com/everruns/everruns/pull/4817)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): Yolop searches the web with the shared web_search tool ([#4813](https://github.com/everruns/everruns/pull/4813)) by [@chaliy](https://github.com/chaliy)
- fix(web_fetch): send a JSON body passed as an encoded string as the object it encodes ([#4814](https://github.com/everruns/everruns/pull/4814)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): triggered sandbox accounts, blocked tool failures, clearer account picker ([#4691](https://github.com/everruns/everruns/pull/4691)) by [@chaliy](https://github.com/chaliy)
- fix(core): tool-call repair drops null placeholders on optional parameters ([#4674](https://github.com/everruns/everruns/pull/4674)) by [@chaliy](https://github.com/chaliy)
- fix(auth): allow MCP OAuth callback redirect chains ([#4811](https://github.com/everruns/everruns/pull/4811)) by [@chaliy](https://github.com/chaliy)
- feat(framework): expose vendor-neutral session hosting SPI ([#4810](https://github.com/everruns/everruns/pull/4810)) by [@chaliy](https://github.com/chaliy)
- docs(sessions): publish title settings screenshots ([#4809](https://github.com/everruns/everruns/pull/4809)) by [@chaliy](https://github.com/chaliy)
- ci(bench): log PostgreSQL stalls in the server turn latency job ([#4808](https://github.com/everruns/everruns/pull/4808)) by [@chaliy](https://github.com/chaliy)
- fix(server): run the PACT stand-in turn on its own input ([#4805](https://github.com/everruns/everruns/pull/4805)) by [@chaliy](https://github.com/chaliy)
- fix(everruns): remove tight timing from hosted session tests ([#4807](https://github.com/everruns/everruns/pull/4807)) by [@chaliy](https://github.com/chaliy)
- fix(llm-tests): ask live time-tool cases for an explicit call ([#4806](https://github.com/everruns/everruns/pull/4806)) by [@chaliy](https://github.com/chaliy)
- fix(durable): classify task heartbeat DB failures, stop double-logging ([#4804](https://github.com/everruns/everruns/pull/4804)) by [@chaliy](https://github.com/chaliy)
- fix(everruns): make SQLite lease-expiry fencing test robust ([#4803](https://github.com/everruns/everruns/pull/4803)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the npm_and_yarn group across 1 directory with 2 updates ([#4785](https://github.com/everruns/everruns/pull/4785)) by [@dependabot](https://github.com/apps/dependabot)
- feat(sessions): add automatic titles and a small model default ([#4802](https://github.com/everruns/everruns/pull/4802)) by [@chaliy](https://github.com/chaliy)
- fix(server): preserve cancellation ownership on backend errors ([#4801](https://github.com/everruns/everruns/pull/4801)) by [@chaliy](https://github.com/chaliy)
- fix(ci): validate the composed hosted capability catalog ([#4800](https://github.com/everruns/everruns/pull/4800)) by [@chaliy](https://github.com/chaliy)
- feat(framework): run durable sessions through Engine hosting ([#4796](https://github.com/everruns/everruns/pull/4796)) by [@chaliy](https://github.com/chaliy)
- feat(skills): share Everruns product and workflow guidance ([#4794](https://github.com/everruns/everruns/pull/4794)) by [@chaliy](https://github.com/chaliy)
- feat(drivers): customize ChatGPT login success page ([#4795](https://github.com/everruns/everruns/pull/4795)) by [@chaliy](https://github.com/chaliy)
- fix(deps): remove transitive vulnerable ZIP from PostgreSQL ([#4790](https://github.com/everruns/everruns/pull/4790)) by [@chaliy](https://github.com/chaliy)
- docs: render Mermaid and Durable Object diagrams ([#4793](https://github.com/everruns/everruns/pull/4793)) by [@chaliy](https://github.com/chaliy)
- feat(integrations): enable cpython for bash tool ([#4792](https://github.com/everruns/everruns/pull/4792)) by [@chaliy](https://github.com/chaliy)
- Yolop changelog: five new providers and native Gemini ([#4791](https://github.com/everruns/everruns/pull/4791)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove ChatGPT Plan sign-in from platform ([#4789](https://github.com/everruns/everruns/pull/4789)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): retract durable object announcement ([#4788](https://github.com/everruns/everruns/pull/4788)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): note Yolop Meta session fix ([#4787](https://github.com/everruns/everruns/pull/4787)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): finalize adopted cloud availability records ([#4784](https://github.com/everruns/everruns/pull/4784)) by [@chaliy](https://github.com/chaliy)
- chore(deps): adopt bashkit 0.19 and migrate ScriptedTool import ([#4776](https://github.com/everruns/everruns/pull/4776)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): drop paid-plan explanation from Deno Deploy removal entry ([#4781](https://github.com/everruns/everruns/pull/4781)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): show complete agent history and message metadata ([#4783](https://github.com/everruns/everruns/pull/4783)) by [@chaliy](https://github.com/chaliy)
- fix(chaos): capture shared actor execution boundaries ([#4786](https://github.com/everruns/everruns/pull/4786)) by [@chaliy](https://github.com/chaliy)
- feat(agents): investigate failed turns from activity counts ([#4780](https://github.com/everruns/everruns/pull/4780)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): share durable agent execution across object hosts ([#4774](https://github.com/everruns/everruns/pull/4774)) by [@chaliy](https://github.com/chaliy)
- fix(ui): simplify coding-agent setup with agent icons ([#4782](https://github.com/everruns/everruns/pull/4782)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): add Yolop continuation budget diagnostics ([#4779](https://github.com/everruns/everruns/pull/4779)) by [@chaliy](https://github.com/chaliy)
- feat(drivers): support host fetch transports on WASM ([#4772](https://github.com/everruns/everruns/pull/4772)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add a changelog link to the account menu ([1e91b29f0e](https://github.com/everruns/everruns/commit/1e91b29f0ef4f742260f35d22c81dc727a1e1616)) by [@chaliy](https://github.com/chaliy)
- refactor(sandbox): remove Deno Deploy integration ([#4769](https://github.com/everruns/everruns/pull/4769)) by [@chaliy](https://github.com/chaliy)
- fix(user-mcp): honor shared tool approval settings ([#4773](https://github.com/everruns/everruns/pull/4773)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump rust from 1.98.1-slim to 1.99.0-slim in /crates/server ([#4745](https://github.com/everruns/everruns/pull/4745)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump rust from 1.98.1-slim to 1.99.0-slim in /crates/worker ([#4744](https://github.com/everruns/everruns/pull/4744)) by [@dependabot](https://github.com/apps/dependabot)
- chore(docs): require meaningful impact for changelog entries ([#4775](https://github.com/everruns/everruns/pull/4775)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump @astrojs/markdown-satteri from 0.4.2 to 0.4.3 in /apps/docs ([#4743](https://github.com/everruns/everruns/pull/4743)) by [@dependabot](https://github.com/apps/dependabot)
- fix(server): retry the initial NATS connect before falling back ([#4765](https://github.com/everruns/everruns/pull/4765)) by [@chaliy](https://github.com/chaliy)
- chore(deps-dev): bump oxfmt from 0.70.0 to 0.72.0 in /apps/ui ([#4749](https://github.com/everruns/everruns/pull/4749)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump marked from 18.0.14 to 18.1.0 in /apps/docs ([#4746](https://github.com/everruns/everruns/pull/4746)) by [@dependabot](https://github.com/apps/dependabot)
- fix(daytona): treat a destroying sandbox as lost ([#4760](https://github.com/everruns/everruns/pull/4760)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump rust from 1.98.1-slim-bookworm to 1.99.0-slim-bookworm in /docker ([#4747](https://github.com/everruns/everruns/pull/4747)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump @rjsf/core from 6.10.0 to 6.10.1 in /apps/ui ([#4748](https://github.com/everruns/everruns/pull/4748)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump shiki from 4.4.3 to 4.5.0 in /apps/docs ([#4742](https://github.com/everruns/everruns/pull/4742)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump the cargo group across 1 directory with 16 updates ([#4750](https://github.com/everruns/everruns/pull/4750)) by [@dependabot](https://github.com/apps/dependabot)
- feat(ui): onboard existing coding agents with a setup prompt ([#4771](https://github.com/everruns/everruns/pull/4771)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): record verified Yolop MCP setup ([#4770](https://github.com/everruns/everruns/pull/4770)) by [@chaliy](https://github.com/chaliy)
- fix(slack): bind manager consent to its initiating browser ([#4767](https://github.com/everruns/everruns/pull/4767)) by [@chaliy](https://github.com/chaliy)
- fix(ci): pin transitive credentialed artifact producers ([#4766](https://github.com/everruns/everruns/pull/4766)) by [@chaliy](https://github.com/chaliy)
- fix(docs): gray unavailable badges without strikethroughs ([#4763](https://github.com/everruns/everruns/pull/4763)) by [@chaliy](https://github.com/chaliy)
- fix(ui): reconcile streamed sends before rendering ([#4762](https://github.com/everruns/everruns/pull/4762)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add optional idle session stream suspension ([#4761](https://github.com/everruns/everruns/pull/4761)) by [@chaliy](https://github.com/chaliy)
- perf(ci): accelerate database tests and fix chaos checks ([#4759](https://github.com/everruns/everruns/pull/4759)) by [@chaliy](https://github.com/chaliy)
- ci: speed binary builds and avoid redundant runner setup ([#4758](https://github.com/everruns/everruns/pull/4758)) by [@chaliy](https://github.com/chaliy)
- ci: protect main caches and benchmark remaining Rust costs ([#4756](https://github.com/everruns/everruns/pull/4756)) by [@chaliy](https://github.com/chaliy)
- fix(pact): discover delegated tools and publish walkthrough ([#4757](https://github.com/everruns/everruns/pull/4757)) by [@chaliy](https://github.com/chaliy)
- fix(docs): align Slack tabs and isolate component spacing ([#4755](https://github.com/everruns/everruns/pull/4755)) by [@chaliy](https://github.com/chaliy)
- docs(slack): move walkthrough video to bottom ([#4754](https://github.com/everruns/everruns/pull/4754)) by [@chaliy](https://github.com/chaliy)
- fix(observability): repair OTLP export and usage attribution ([#4753](https://github.com/everruns/everruns/pull/4753)) by [@chaliy](https://github.com/chaliy)
- ci: skip needless disk cleanup and benchmark workspace caches ([#4752](https://github.com/everruns/everruns/pull/4752)) by [@chaliy](https://github.com/chaliy)
- ci: compile main tests once and overlap workflow builds ([#4751](https://github.com/everruns/everruns/pull/4751)) by [@chaliy](https://github.com/chaliy)
- fix(docs): preserve Slack landing button contrast ([#4741](https://github.com/everruns/everruns/pull/4741)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): arbitrate concurrent default identity bindings ([#4739](https://github.com/everruns/everruns/pull/4739)) by [@chaliy](https://github.com/chaliy)
- feat(docs): add Slack integration landing page ([#4740](https://github.com/everruns/everruns/pull/4740)) by [@chaliy](https://github.com/chaliy)
- ci: compile selected server test artifacts once ([#4738](https://github.com/everruns/everruns/pull/4738)) by [@chaliy](https://github.com/chaliy)
- fix(load-test): stabilize simulated stress runs ([#4736](https://github.com/everruns/everruns/pull/4736)) by [@chaliy](https://github.com/chaliy)
- fix(server): run migrations without slow-statement warnings ([#4734](https://github.com/everruns/everruns/pull/4734)) by [@chaliy](https://github.com/chaliy)
- fix(monitoring): document API fields and enforce coverage ([#4735](https://github.com/everruns/everruns/pull/4735)) by [@chaliy](https://github.com/chaliy)
- feat(monitoring): visualize execution fleets and actor ownership ([#4732](https://github.com/everruns/everruns/pull/4732)) by [@chaliy](https://github.com/chaliy)
- fix(ci): isolate real-router database fixtures ([#4733](https://github.com/everruns/everruns/pull/4733)) by [@chaliy](https://github.com/chaliy)
- ci: focus PR checks and coalesce main validation ([#4729](https://github.com/everruns/everruns/pull/4729)) by [@chaliy](https://github.com/chaliy)
- docs(gemini): polish Argon changelog and provider guide ([#4731](https://github.com/everruns/everruns/pull/4731)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): describe Yolop model discovery and testing ([#4725](https://github.com/everruns/everruns/pull/4725)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): recover local tasks and preserve tool-call semantics ([6c192c91b3](https://github.com/everruns/everruns/commit/6c192c91b3c851ed2510c267a47256dc74c813f3)) by [@chaliy](https://github.com/chaliy)
- docs(slack): link walkthrough and production knowledge ([#4730](https://github.com/everruns/everruns/pull/4730)) by [@chaliy](https://github.com/chaliy)
- feat(gemini): default to Argon and add it to favourites ([#4728](https://github.com/everruns/everruns/pull/4728)) by [@chaliy](https://github.com/chaliy)
- fix(schedules): reject unavailable cron interval evidence ([#4726](https://github.com/everruns/everruns/pull/4726)) by [@chaliy](https://github.com/chaliy)
- feat(slack): connect a workspace by Slack manager app consent ([#4710](https://github.com/everruns/everruns/pull/4710)) by [@chaliy](https://github.com/chaliy)
- test(durable): give the start-delay conformance test room on slow runners ([#4718](https://github.com/everruns/everruns/pull/4718)) by [@chaliy](https://github.com/chaliy)
- fix(worker): run remote turns without encryption-backed checkpoints ([#4709](https://github.com/everruns/everruns/pull/4709)) by [@chaliy](https://github.com/chaliy)
- refactor(dev): delegate PostgreSQL lifecycle to the library ([#4722](https://github.com/everruns/everruns/pull/4722)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): describe complete Yolop hard approvals ([#4689](https://github.com/everruns/everruns/pull/4689)) by [@chaliy](https://github.com/chaliy)
- feat(web-search): add owned hosted search permits ([#4723](https://github.com/everruns/everruns/pull/4723)) by [@chaliy](https://github.com/chaliy)
- feat(docs): add Tuika to the shared product footer ([#4724](https://github.com/everruns/everruns/pull/4724)) by [@chaliy](https://github.com/chaliy)
- feat(docs): add Visti and Stend to the shared product footer ([#4721](https://github.com/everruns/everruns/pull/4721)) by [@chaliy](https://github.com/chaliy)
- feat(gemini): support Argon long decode continuation ([#4719](https://github.com/everruns/everruns/pull/4719)) by [@chaliy](https://github.com/chaliy)
- feat(framework): keep attachments in session files for Framework and serve ([#4720](https://github.com/everruns/everruns/pull/4720)) by [@chaliy](https://github.com/chaliy)
- fix(files): deliver stored attachments as inert downloads ([#4711](https://github.com/everruns/everruns/pull/4711)) by [@chaliy](https://github.com/chaliy)
- fix(schedules): align serve app crons and UI 7-field cron preview weekdays ([#4708](https://github.com/everruns/everruns/pull/4708)) by [@chaliy](https://github.com/chaliy)
- fix(server): attribute service MCP events to the invocation responder ([#4705](https://github.com/everruns/everruns/pull/4705)) by [@chaliy](https://github.com/chaliy)
- fix(ci): repair the weekly turn latency bench and live sweep ([#4704](https://github.com/everruns/everruns/pull/4704)) by [@chaliy](https://github.com/chaliy)
- fix(e2b): keep the desktop display from resetting between actions ([#4715](https://github.com/everruns/everruns/pull/4715)) by [@chaliy](https://github.com/chaliy)
- fix(llm-tests): skip OpenRouter shared-pool 429 in live matrix ([#4707](https://github.com/everruns/everruns/pull/4707)) by [@chaliy](https://github.com/chaliy)
- feat(channels): Public Chat file policy, embedded Slack file downloads ([#4717](https://github.com/everruns/everruns/pull/4717)) by [@chaliy](https://github.com/chaliy)
- feat(secrets): make session secrets write-only to agents ([#4676](https://github.com/everruns/everruns/pull/4676)) by [@chaliy](https://github.com/chaliy)
- feat(api): take files on the execution API and MCP message tools ([#4692](https://github.com/everruns/everruns/pull/4692)) by [@chaliy](https://github.com/chaliy)
- feat(github): org-linked Everruns GitHub App and explicit agent choice ([#4669](https://github.com/everruns/everruns/pull/4669)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): record Yolop Linux network policy repair ([#4716](https://github.com/everruns/everruns/pull/4716)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): retire workspace attach and standalone workspace create ([#4673](https://github.com/everruns/everruns/pull/4673)) by [@chaliy](https://github.com/chaliy)
- feat(web-search): let a deployment offer its own search provider ([#4688](https://github.com/everruns/everruns/pull/4688)) by [@chaliy](https://github.com/chaliy)
- test(bench): report runner CPU and slowest turns in turn_latency ([#4713](https://github.com/everruns/everruns/pull/4713)) by [@chaliy](https://github.com/chaliy)
- fix(docs): short API and changelog page titles, retire Pages leftovers ([#4712](https://github.com/everruns/everruns/pull/4712)) by [@chaliy](https://github.com/chaliy)
- docs(poppy): Personal Agent Protocol page and Framework changelog entry ([#4679](https://github.com/everruns/everruns/pull/4679)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): retain conversation scope in resource tools ([#4699](https://github.com/everruns/everruns/pull/4699)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): accept 404 from CDP verify probe ([#4706](https://github.com/everruns/everruns/pull/4706)) by [@chaliy](https://github.com/chaliy)
- fix(schedules): read 5-field trigger cron weekdays from Sunday=0 ([#4703](https://github.com/everruns/everruns/pull/4703)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): retry a model stream cut off after answer text ([#4702](https://github.com/everruns/everruns/pull/4702)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): send each tool call a stable idempotency key ([#4700](https://github.com/everruns/everruns/pull/4700)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): Yank Crate needs a token with the yank scope ([#4701](https://github.com/everruns/everruns/pull/4701)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): rerun hinted-safe tools after a crash, survive short renew outages ([#4698](https://github.com/everruns/everruns/pull/4698)) by [@chaliy](https://github.com/chaliy)
- fix(tests): gate Gemini removal on owned contracts ([#4696](https://github.com/everruns/everruns/pull/4696)) by [@chaliy](https://github.com/chaliy)
- feat(docs): rebuild the API reference around grouped OpenAPI ([#4695](https://github.com/everruns/everruns/pull/4695)) by [@chaliy](https://github.com/chaliy)
- chore(changelog): list #4694 in the 0.48.0 notes ([#4697](https://github.com/everruns/everruns/pull/4697)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.49.0.

## [0.48.0] - 2026-10-13

Changelog: https://everruns.com/docs/changelog/2026-10-13-everruns-0-48-0/

### Highlights

- **Durable actor model replaces the workflow model** - Each session runs as a durable actor: a worker leases the session and runs the whole turn from its journal instead of per-step durable workflows, so turns survive worker and control-plane failures and a cancel ends only its own turn ([changelog](https://everruns.com/docs/changelog/2026-10-12-sessions-run-as-actors/), [#4608](https://github.com/everruns/everruns/pull/4608), [#4629](https://github.com/everruns/everruns/pull/4629), [#4642](https://github.com/everruns/everruns/pull/4642), [#4663](https://github.com/everruns/everruns/pull/4663)).
- **Stable Agent API** - Call one agent from code with an Agent API key: create sessions, stream replies, answer its questions and approve its tools, with end users, browser origins and per-caller daily spending limits ([changelog](https://everruns.com/docs/changelog/2026-10-11-agent-api-channel/), [#4490](https://github.com/everruns/everruns/pull/4490), [#4508](https://github.com/everruns/everruns/pull/4508), [#4511](https://github.com/everruns/everruns/pull/4511), [#4514](https://github.com/everruns/everruns/pull/4514), [#4516](https://github.com/everruns/everruns/pull/4516), [#4527](https://github.com/everruns/everruns/pull/4527)).
- **Web search tools** - One `web_search` tool backed by free search, Brave, Parallel, Cloudflare Web Search or the model provider's native search, with organization search accounts and defaults and sentence-level citations ([changelog](https://everruns.com/docs/changelog/2026-10-12-one-web-search-tool/), [#4551](https://github.com/everruns/everruns/pull/4551), [#4605](https://github.com/everruns/everruns/pull/4605), [#4611](https://github.com/everruns/everruns/pull/4611), [#4614](https://github.com/everruns/everruns/pull/4614), [#4621](https://github.com/everruns/everruns/pull/4621), [#4625](https://github.com/everruns/everruns/pull/4625), [#4635](https://github.com/everruns/everruns/pull/4635), [#4643](https://github.com/everruns/everruns/pull/4643)).
- **Agents in Slack** - One-click Slack apps take direct messages and answer them in the DM, store files sent with a message in the session, post scheduled turns to the conversation and use the agent's avatar as the app icon ([changelog](https://everruns.com/docs/changelog/2026-10-13-slack-agents-dms-and-files/), [#4545](https://github.com/everruns/everruns/pull/4545), [#4597](https://github.com/everruns/everruns/pull/4597), [#4603](https://github.com/everruns/everruns/pull/4603), [#4641](https://github.com/everruns/everruns/pull/4641), [#4677](https://github.com/everruns/everruns/pull/4677)).

### Upgrade Notes

- `api_endpoint` channels convert to Agent API channels at startup with the same keys. Old request shapes return `400 api_endpoint_retired` and `/v1/apps/{app}/api/{channel}` routes return `410`; move clients to `/v1/channels/{channel_id}` ([#4527](https://github.com/everruns/everruns/pull/4527)).
- Agents must give a reason for every change by default; an organization can turn the **Require reasons from agents** flag off to let such changes through with a warning ([#4552](https://github.com/everruns/everruns/pull/4552)).

### What's Changed

- feat(runtime): rerun an unsafe tool call that provably never started ([#4694](https://github.com/everruns/everruns/pull/4694)) by [@chaliy](https://github.com/chaliy)
- fix(server): drain unread request bodies so proxies keep the response ([#4687](https://github.com/everruns/everruns/pull/4687)) by [@chaliy](https://github.com/chaliy)
- feat(docs): load the everruns.com Google tag on docs pages ([#4683](https://github.com/everruns/everruns/pull/4683)) by [@chaliy](https://github.com/chaliy)
- fix(github): verify credential scope before sandbox checkout ([#4684](https://github.com/everruns/everruns/pull/4684)) by [@chaliy](https://github.com/chaliy)
- feat(core): experimental tool_search mode that keeps found tools' schemas in the result ([#4690](https://github.com/everruns/everruns/pull/4690)) by [@chaliy](https://github.com/chaliy)
- feat(agents): per-agent max output tokens ([#4672](https://github.com/everruns/everruns/pull/4672)) by [@chaliy](https://github.com/chaliy)
- feat(core): hold tool removals until the prompt cache is cold on fallback models ([#4685](https://github.com/everruns/everruns/pull/4685)) by [@chaliy](https://github.com/chaliy)
- feat(channels): take AG-UI media parts and A2A file parts as attachments ([#4686](https://github.com/everruns/everruns/pull/4686)) by [@chaliy](https://github.com/chaliy)
- docs(agent-api): add a dedicated Agent API reference page ([#4681](https://github.com/everruns/everruns/pull/4681)) by [@chaliy](https://github.com/chaliy)
- docs: one changelog entry for sessions running as actors; record the retired turn model ([#4675](https://github.com/everruns/everruns/pull/4675)) by [@chaliy](https://github.com/chaliy)
- feat(core): send capability prompt text added mid-session with the tool change ([#4682](https://github.com/everruns/everruns/pull/4682)) by [@chaliy](https://github.com/chaliy)
- feat(channels): download and store files channels receive, starting with Slack ([#4677](https://github.com/everruns/everruns/pull/4677)) by [@chaliy](https://github.com/chaliy)
- feat(evals): web search providers study; fix entity decoder panic ([#4678](https://github.com/everruns/everruns/pull/4678)) by [@chaliy](https://github.com/chaliy)
- chore(test-cases): refresh functional, auth, and visual coverage ([#4680](https://github.com/everruns/everruns/pull/4680)) by [@chaliy](https://github.com/chaliy)
- fix(worker): pass bound secrets through the reveal-aware storage wrapper ([#4671](https://github.com/everruns/everruns/pull/4671)) by [@chaliy](https://github.com/chaliy)
- feat(github): check out pull requests into the managed sandbox ([#4670](https://github.com/everruns/everruns/pull/4670)) by [@chaliy](https://github.com/chaliy)
- fix(sandbox): managed sandbox owns every file tool ([#4667](https://github.com/everruns/everruns/pull/4667)) by [@chaliy](https://github.com/chaliy)
- docs(changelog): show the read-only token request instead of a pending screenshot ([#4668](https://github.com/everruns/everruns/pull/4668)) by [@chaliy](https://github.com/chaliy)
- feat(server): keep an MCP server's last listed tools when tools/list fails ([#4666](https://github.com/everruns/everruns/pull/4666)) by [@chaliy](https://github.com/chaliy)
- fix(actors): turns survive control-plane failures (chaos follow-ups) ([#4663](https://github.com/everruns/everruns/pull/4663)) by [@chaliy](https://github.com/chaliy)
- feat(ui): explain when to use each harness and link the docs ([#4664](https://github.com/everruns/everruns/pull/4664)) by [@chaliy](https://github.com/chaliy)
- feat(github): GitHub section on the agent page, agent-named Apps, avatar step ([#4665](https://github.com/everruns/everruns/pull/4665)) by [@chaliy](https://github.com/chaliy)
- feat(harnesses): web search on Workers only, not Conversation ([#4662](https://github.com/everruns/everruns/pull/4662)) by [@chaliy](https://github.com/chaliy)
- feat(openai): inline tool changes on gpt-5.6, add-only on gpt-5.5 and 5.4 ([#4660](https://github.com/everruns/everruns/pull/4660)) by [@chaliy](https://github.com/chaliy)
- feat(server): refuse write commands for read-only callers in Command::run ([#4659](https://github.com/everruns/everruns/pull/4659)) by [@chaliy](https://github.com/chaliy)
- feat(server): zip attachments open as a read-only folder ([#4661](https://github.com/everruns/everruns/pull/4661)) by [@chaliy](https://github.com/chaliy)
- fix(server): drop api_endpoint from the channel_type CHECK ([#4656](https://github.com/everruns/everruns/pull/4656)) by [@chaliy](https://github.com/chaliy)
- feat(core): read_file returns PDFs to the model as native documents ([#4654](https://github.com/everruns/everruns/pull/4654)) by [@chaliy](https://github.com/chaliy)
- feat(github): mint each GitHub token with the App its connection kind names ([#4655](https://github.com/everruns/everruns/pull/4655)) by [@chaliy](https://github.com/chaliy)
- refactor: run platform turns only as session actors, retire durable-engine (actor step 7) ([#4629](https://github.com/everruns/everruns/pull/4629)) by [@chaliy](https://github.com/chaliy)
- feat(ui): group Models defaults into Chat, Decisions and Other services ([#4658](https://github.com/everruns/everruns/pull/4658)) by [@chaliy](https://github.com/chaliy)
- fix(docs): smaller heading anchor icon; changelog filters as wrapping chips ([#4657](https://github.com/everruns/everruns/pull/4657)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): recover from provider limits instead of stalling ([#4649](https://github.com/everruns/everruns/pull/4649)) by [@chaliy](https://github.com/chaliy)
- feat(core): read tool_search reveals from the conversation ([#4652](https://github.com/everruns/everruns/pull/4652)) by [@chaliy](https://github.com/chaliy)
- feat(ui): Sandboxes page with tabs, path URLs for Models, Web search and Sandboxes tabs ([#4653](https://github.com/everruns/everruns/pull/4653)) by [@chaliy](https://github.com/chaliy)
- fix(docs): search metadata fixes, changelog filter row, sidebar scroll ([#4646](https://github.com/everruns/everruns/pull/4646)) by [@chaliy](https://github.com/chaliy)
- feat(github): move repo sync, Daytona and Modal onto the GitHub token request ([#4651](https://github.com/everruns/everruns/pull/4651)) by [@chaliy](https://github.com/chaliy)
- fix(serve): advertise auth on the A2A card, send a credential from eval, and add it to console hints ([#4648](https://github.com/everruns/everruns/pull/4648)) by [@chaliy](https://github.com/chaliy)
- feat(server): keep message attachments in session files under /attachments ([#4650](https://github.com/everruns/everruns/pull/4650)) by [@chaliy](https://github.com/chaliy)
- feat(models): model card links in profiles and the Models page ([#4645](https://github.com/everruns/everruns/pull/4645)) by [@chaliy](https://github.com/chaliy)
- feat(openai): send tool changes as additional_tools on GPT-6 ([#4647](https://github.com/everruns/everruns/pull/4647)) by [@chaliy](https://github.com/chaliy)
- feat(web-search): Cloudflare Web Search accounts ([#4643](https://github.com/everruns/everruns/pull/4643)) by [@chaliy](https://github.com/chaliy)
- fix(actors): a cancel ends only its own turn; never drop a failed event batch ([#4642](https://github.com/everruns/everruns/pull/4642)) by [@chaliy](https://github.com/chaliy)
- fix(web-search): count OpenRouter searches reported as its own server tool ([#4644](https://github.com/everruns/everruns/pull/4644)) by [@chaliy](https://github.com/chaliy)
- fix(core): keep attachments visible through compaction and resolve files one by one ([#4636](https://github.com/everruns/everruns/pull/4636)) by [@chaliy](https://github.com/chaliy)
- fix(slack): let scheduled turns in a Slack conversation post to it ([#4641](https://github.com/everruns/everruns/pull/4641)) by [@chaliy](https://github.com/chaliy)
- fix(egress): attribute MCP presentation fetches and event callbacks to the org ([#4638](https://github.com/everruns/everruns/pull/4638)) by [@chaliy](https://github.com/chaliy)
- feat(web-search): let external drivers declare native search ([#4639](https://github.com/everruns/everruns/pull/4639)) by [@chaliy](https://github.com/chaliy)
- feat(models): add Muse Wonder and reasoning effort levels for Muse models ([#4637](https://github.com/everruns/everruns/pull/4637)) by [@chaliy](https://github.com/chaliy)
- docs(providers): explain using Claude Max and Team API credits ([#4640](https://github.com/everruns/everruns/pull/4640)) by [@chaliy](https://github.com/chaliy)
- feat(web-search): Parallel Search API driver ([#4635](https://github.com/everruns/everruns/pull/4635)) by [@chaliy](https://github.com/chaliy)
- feat(docs): docs 404 page and pretty-printed changelog JSON ([#4634](https://github.com/everruns/everruns/pull/4634)) by [@chaliy](https://github.com/chaliy)
- feat(secrets): bound secrets a Bashkit agent uses but never sees ([#4609](https://github.com/everruns/everruns/pull/4609)) by [@chaliy](https://github.com/chaliy)
- feat(cli): show token access and explain read-only refusals ([#4626](https://github.com/everruns/everruns/pull/4626)) by [@chaliy](https://github.com/chaliy)
- feat(docs): changelog examples and inline docs links, Geist social cards ([#4633](https://github.com/everruns/everruns/pull/4633)) by [@chaliy](https://github.com/chaliy)
- fix(docs): point Edit on GitHub at the real file ([#4632](https://github.com/everruns/everruns/pull/4632)) by [@chaliy](https://github.com/chaliy)
- feat(docs): everruns.com/docs redesign ([#4630](https://github.com/everruns/everruns/pull/4630)) by [@chaliy](https://github.com/chaliy)
- feat(trace): show tool changes in Session Trace and live-verify inline tool changes ([#4628](https://github.com/everruns/everruns/pull/4628)) by [@chaliy](https://github.com/chaliy)
- feat(docs): redirect docs.everruns.com and guard against old docs links ([#4627](https://github.com/everruns/everruns/pull/4627)) by [@chaliy](https://github.com/chaliy)
- feat(web-search): citation_web citations for web search results ([#4625](https://github.com/everruns/everruns/pull/4625)) by [@chaliy](https://github.com/chaliy)
- feat(auth): create read-only personal access tokens ([#4623](https://github.com/everruns/everruns/pull/4623)) by [@chaliy](https://github.com/chaliy)
- feat(anthropic): send tool changes inline on Opus 5.5 and Sonnet 5.5 ([#4622](https://github.com/everruns/everruns/pull/4622)) by [@chaliy](https://github.com/chaliy)
- feat(events): show recovered tool failures as issues, not errors ([#4410](https://github.com/everruns/everruns/pull/4410)) by [@chaliy](https://github.com/chaliy)
- feat(web-search): native search on Anthropic and Gemini ([#4621](https://github.com/everruns/everruns/pull/4621)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): record tool changes on assistant messages ([#4619](https://github.com/everruns/everruns/pull/4619)) by [@chaliy](https://github.com/chaliy)
- fix(events): stop turns quietly when their session is deleted ([#4412](https://github.com/everruns/everruns/pull/4412)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): keep tool lists stable when deferral, MCP order or AG-UI tool order changes ([#4610](https://github.com/everruns/everruns/pull/4610)) by [@chaliy](https://github.com/chaliy)
- feat(auth): enforce personal access token scopes on MCP and the execution API ([#4613](https://github.com/everruns/everruns/pull/4613)) by [@chaliy](https://github.com/chaliy)
- fix(schedules): report invalid cron to the agent; close interval bypass ([#4615](https://github.com/everruns/everruns/pull/4615)) by [@chaliy](https://github.com/chaliy)
- feat(web-search): native search on OpenAI and OpenRouter ([#4614](https://github.com/everruns/everruns/pull/4614)) by [@chaliy](https://github.com/chaliy)
- feat(agents): set an agent's avatar from the CLI and MCP ([#4612](https://github.com/everruns/everruns/pull/4612)) by [@chaliy](https://github.com/chaliy)
- fix(chaos,worker): stop the chaos check flaking on parked sessions and lost fresh input ([#4616](https://github.com/everruns/everruns/pull/4616)) by [@chaliy](https://github.com/chaliy)
- fix(server): wire provider services into worker command contexts ([#4405](https://github.com/everruns/everruns/pull/4405)) by [@chaliy](https://github.com/chaliy)
- feat(ui): web search page, agent editor and search row ([#4611](https://github.com/everruns/everruns/pull/4611)) by [@chaliy](https://github.com/chaliy)
- feat(web-search): organization search accounts and defaults ([#4605](https://github.com/everruns/everruns/pull/4605)) by [@chaliy](https://github.com/chaliy)
- feat: run platform turns as leased session actors ([#4608](https://github.com/everruns/everruns/pull/4608)) by [@chaliy](https://github.com/chaliy)
- feat(auth): enforce personal access token scopes on REST and commands ([#4598](https://github.com/everruns/everruns/pull/4598)) by [@chaliy](https://github.com/chaliy)
- feat(agents): branch, workflow and shared session options for GitHub triggers ([#4607](https://github.com/everruns/everruns/pull/4607)) by [@chaliy](https://github.com/chaliy)
- test(drivers): pin append-only request prefixes across drivers ([#4606](https://github.com/everruns/everruns/pull/4606)) by [@chaliy](https://github.com/chaliy)
- feat(github): one token request per use with acts-as and cut-down tokens ([#4604](https://github.com/everruns/everruns/pull/4604)) by [@chaliy](https://github.com/chaliy)
- feat(prompt-caching): cache on Bedrock Claude and Nova, OpenRouter Claude, and Mistral ([#4599](https://github.com/everruns/everruns/pull/4599)) by [@chaliy](https://github.com/chaliy)
- feat(docs): serve the docs at everruns.com/docs ([#4596](https://github.com/everruns/everruns/pull/4596)) by [@chaliy](https://github.com/chaliy)
- feat(agents): choose where an agent's GitHub App is created from Connect GitHub ([#4602](https://github.com/everruns/everruns/pull/4602)) by [@chaliy](https://github.com/chaliy)
- fix(slack): answer a top-level DM in the DM instead of a thread ([#4603](https://github.com/everruns/everruns/pull/4603)) by [@chaliy](https://github.com/chaliy)
- fix(auth): align PAT route tables with command metadata ([#4601](https://github.com/everruns/everruns/pull/4601)) by [@chaliy](https://github.com/chaliy)
- feat(docs): drop the On main label from changelog entries ([#4600](https://github.com/everruns/everruns/pull/4600)) by [@chaliy](https://github.com/chaliy)
- fix(slack, memory): DMable one-click Slack apps, readable install errors, replies in the steering thread, /memory listing ([#4597](https://github.com/everruns/everruns/pull/4597)) by [@chaliy](https://github.com/chaliy)
- feat(session-trace): name prompt-cache resets and their likely cause ([#4595](https://github.com/everruns/everruns/pull/4595)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): serve platform workflow skills ([#4578](https://github.com/everruns/everruns/pull/4578)) by [@chaliy](https://github.com/chaliy)
- feat(auth): classify routes for personal access token scopes ([#4583](https://github.com/everruns/everruns/pull/4583)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): GitHub connection model design ([#4594](https://github.com/everruns/everruns/pull/4594)) by [@chaliy](https://github.com/chaliy)
- feat(prompt-caching): cache retention setting and stable-prefix mode on Anthropic ([#4593](https://github.com/everruns/everruns/pull/4593)) by [@chaliy](https://github.com/chaliy)
- feat(cli): manage an agent's GitHub App with everruns agents github ([#4592](https://github.com/everruns/everruns/pull/4592)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): cache-stable tool changes design ([#4591](https://github.com/everruns/everruns/pull/4591)) by [@chaliy](https://github.com/chaliy)
- fix(browserless, decisions): browser agents see screenshots and keep their page; Jev works through OpenRouter ([#4587](https://github.com/everruns/everruns/pull/4587)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): keep the agent's shell HTTP opt-in on a pinned Bashkit sandbox ([#4586](https://github.com/everruns/everruns/pull/4586)) by [@chaliy](https://github.com/chaliy)
- chore: make the changelog entry part of done in AGENTS.md ([#4590](https://github.com/everruns/everruns/pull/4590)) by [@chaliy](https://github.com/chaliy)
- feat(docs): changelog redesign, release highlights, integration cards ([#4588](https://github.com/everruns/everruns/pull/4588)) by [@chaliy](https://github.com/chaliy)
- fix: session schedules accept 5-field cron in their timezone; no_reply ends an explicit turn ([#4585](https://github.com/everruns/everruns/pull/4585)) by [@chaliy](https://github.com/chaliy)
- feat(agents): builder drafts a GitHub trigger, catalog MCP servers and the model ([#4580](https://github.com/everruns/everruns/pull/4580)) by [@chaliy](https://github.com/chaliy)
- chore(migrations): squash 001..222 into one baseline, adopt existing databases ([#4581](https://github.com/everruns/everruns/pull/4581)) by [@chaliy](https://github.com/chaliy)
- feat(agent-checks): warn when an agent has more than one web search ([#4584](https://github.com/everruns/everruns/pull/4584)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): show the title and icon a server publishes ([#4488](https://github.com/everruns/everruns/pull/4488)) by [@chaliy](https://github.com/chaliy)
- fix(github): let an agent start over when its GitHub App was never installed ([#4579](https://github.com/everruns/everruns/pull/4579)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep thread titles from painting over chat ([#4582](https://github.com/everruns/everruns/pull/4582)) by [@chaliy](https://github.com/chaliy)
- feat(poppy): Framework apps as Poppy personal agents ([#4577](https://github.com/everruns/everruns/pull/4577)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): dry run capability and agent Test run button ([#4570](https://github.com/everruns/everruns/pull/4570)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): treat an already-stopped sandbox as paused ([#4576](https://github.com/everruns/everruns/pull/4576)) by [@chaliy](https://github.com/chaliy)
- feat(docs): public changelog on docs.everruns.com ([#4563](https://github.com/everruns/everruns/pull/4563)) by [@chaliy](https://github.com/chaliy)
- chore(migrations): name new server migrations by UTC timestamp ([#4565](https://github.com/everruns/everruns/pull/4565)) by [@chaliy](https://github.com/chaliy)
- feat(voice): cascaded mode with speech-to-text and text-to-speech ([#4575](https://github.com/everruns/everruns/pull/4575)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): design personal access token scope enforcement ([#4574](https://github.com/everruns/everruns/pull/4574)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): tool risk labels on inline and personal MCP servers ([#4543](https://github.com/everruns/everruns/pull/4543)) by [@chaliy](https://github.com/chaliy)
- fix(server): unbind ambiguous App-era threads fanned out by migration 212 ([#4573](https://github.com/everruns/everruns/pull/4573)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): agents read MCP server resources (spec 2025-11-25) ([#4568](https://github.com/everruns/everruns/pull/4568)) by [@chaliy](https://github.com/chaliy)
- docs: serve an agent and call it from code with the SDK ([#4571](https://github.com/everruns/everruns/pull/4571)) by [@chaliy](https://github.com/chaliy)
- feat(llmsim): play llmsim 0.6 load-test scenarios from message markers ([#4550](https://github.com/everruns/everruns/pull/4550)) by [@chaliy](https://github.com/chaliy)
- fix(container-sandbox): honor auto_stop_minutes and reuse an existing container on name conflict ([#4569](https://github.com/everruns/everruns/pull/4569)) by [@chaliy](https://github.com/chaliy)
- feat(web-search): one web_search capability with free and Brave search ([#4551](https://github.com/everruns/everruns/pull/4551)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): record thread harness, conversation grouping and native compaction marker rules ([#4572](https://github.com/everruns/everruns/pull/4572)) by [@chaliy](https://github.com/chaliy)
- feat(server): scan providers for orphaned managed sandboxes ([#4567](https://github.com/everruns/everruns/pull/4567)) by [@chaliy](https://github.com/chaliy)
- test(poppy): real model drives the personal agent against pi-poppy's company ([#4566](https://github.com/everruns/everruns/pull/4566)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): record the native provider request and show it in Session Trace ([#4564](https://github.com/everruns/everruns/pull/4564)) by [@chaliy](https://github.com/chaliy)
- fix(core): an interrupted tool call's outcome is unknown, not cancelled ([#4562](https://github.com/everruns/everruns/pull/4562)) by [@chaliy](https://github.com/chaliy)
- ci: require sequential migration validation on PRs and main ([#4561](https://github.com/everruns/everruns/pull/4561)) by [@chaliy](https://github.com/chaliy)
- fix(server): unbreak main migrations; feat(mcp): catalog hosts pass the allowlist ([#4560](https://github.com/everruns/everruns/pull/4560)) by [@chaliy](https://github.com/chaliy)
- feat(server): Poppy conversations reach sessions through the channel port ([#4558](https://github.com/everruns/everruns/pull/4558)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): parse tool-result content blocks per the 2025-11-25 spec ([#4557](https://github.com/everruns/everruns/pull/4557)) by [@chaliy](https://github.com/chaliy)
- docs: call your agent from code ([#4559](https://github.com/everruns/everruns/pull/4559)) by [@chaliy](https://github.com/chaliy)
- feat(ui): clearer model requests in Session Trace ([#4556](https://github.com/everruns/everruns/pull/4556)) by [@chaliy](https://github.com/chaliy)
- fix(session-sqldb): persist session SQL databases to Postgres via page diff ([#4553](https://github.com/everruns/everruns/pull/4553)) by [@chaliy](https://github.com/chaliy)
- feat(triggers): wake only when a value changes ([#4546](https://github.com/everruns/everruns/pull/4546)) by [@chaliy](https://github.com/chaliy)
- feat(api): convert api_endpoint channels to api channels and drop the frozen handler ([#4527](https://github.com/everruns/everruns/pull/4527)) by [@chaliy](https://github.com/chaliy)
- feat(poppy): Everruns agents as Poppy personal agents ([#4549](https://github.com/everruns/everruns/pull/4549)) by [@chaliy](https://github.com/chaliy)
- fix(sandboxes): pause managed sandboxes whose idle timer was lost ([#4555](https://github.com/everruns/everruns/pull/4555)) by [@chaliy](https://github.com/chaliy)
- feat(change-history): built-in tools give reasons; require reasons by default ([#4552](https://github.com/everruns/everruns/pull/4552)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): MCP resources adoption design ([#4554](https://github.com/everruns/everruns/pull/4554)) by [@chaliy](https://github.com/chaliy)
- fix(cli): accept JSON arrays as tag lists ([#4521](https://github.com/everruns/everruns/pull/4521)) by [@chaliy](https://github.com/chaliy)
- feat(server): Slack channels run on the channel host ([#4545](https://github.com/everruns/everruns/pull/4545)) by [@chaliy](https://github.com/chaliy)
- feat(providers): drop the chatgpt_plan feature flag ([#4547](https://github.com/everruns/everruns/pull/4547)) by [@chaliy](https://github.com/chaliy)
- fix(ui): let Connect GitHub create the agent's App in a GitHub organization ([#4548](https://github.com/everruns/everruns/pull/4548)) by [@chaliy](https://github.com/chaliy)
- fix(migrations): renumber org egress open migration to 216 ([#4544](https://github.com/everruns/everruns/pull/4544)) by [@chaliy](https://github.com/chaliy)
- feat(triggers): CI results on the GitHub trigger ([#4541](https://github.com/everruns/everruns/pull/4541)) by [@chaliy](https://github.com/chaliy)
- feat(guardrails): run llm_judge and mcp checks on the output stage (EVE-572) ([#4542](https://github.com/everruns/everruns/pull/4542)) by [@chaliy](https://github.com/chaliy)
- feat(feature-flags): drop agent delegation, WebMCP and Jev decisions flags ([#4539](https://github.com/everruns/everruns/pull/4539)) by [@chaliy](https://github.com/chaliy)
- feat(egress): per-org open egress grant and tenant egress proxy ([#4534](https://github.com/everruns/everruns/pull/4534)) by [@chaliy](https://github.com/chaliy)
- fix(core): cap tool calls run from one model response ([#4540](https://github.com/everruns/everruns/pull/4540)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): design one web search capability with search providers ([#4532](https://github.com/everruns/everruns/pull/4532)) by [@chaliy](https://github.com/chaliy)
- feat(server): add the session actor runnable index and lease RPCs ([#4537](https://github.com/everruns/everruns/pull/4537)) by [@chaliy](https://github.com/chaliy)
- feat(examples): run every agent example against a real model ([#4538](https://github.com/everruns/everruns/pull/4538)) by [@chaliy](https://github.com/chaliy)
- fix: MCP tool output schemas, JSON list flags, masking loop and cut sandbox output ([#4526](https://github.com/everruns/everruns/pull/4526)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): design proactive agents in minutes ([#4535](https://github.com/everruns/everruns/pull/4535)) by [@chaliy](https://github.com/chaliy)
- test(channels): Poppy interop with pi-poppy and Datalayer's PAP library ([#4531](https://github.com/everruns/everruns/pull/4531)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): add load testing baselines and method ([#4536](https://github.com/everruns/everruns/pull/4536)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): mark shipped follow-ups as done in specs ([#4533](https://github.com/everruns/everruns/pull/4533)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): label suggestions use the org's own decision model when it selects one ([#4528](https://github.com/everruns/everruns/pull/4528)) by [@chaliy](https://github.com/chaliy)
- fix(payments): enforce per-turn and per-day policy limits ([#4529](https://github.com/everruns/everruns/pull/4529)) by [@chaliy](https://github.com/chaliy)
- refactor(core): make the turn loop host-generic and resume a log fold ([#4530](https://github.com/everruns/everruns/pull/4530)) by [@chaliy](https://github.com/chaliy)
- chore: maintenance pass and live example runs ([#4524](https://github.com/everruns/everruns/pull/4524)) by [@chaliy](https://github.com/chaliy)
- feat(server): run webhook, AG-UI, Public Chat, FCP and A2A channels on the channel host ([#4522](https://github.com/everruns/everruns/pull/4522)) by [@chaliy](https://github.com/chaliy)
- fix(platform-chat): say the everruns command already prints JSON ([#4525](https://github.com/everruns/everruns/pull/4525)) by [@chaliy](https://github.com/chaliy)
- fix(server): record service MCP tool events in sessions a person starts ([#4523](https://github.com/everruns/everruns/pull/4523)) by [@chaliy](https://github.com/chaliy)
- chore(examples): run demos on gpt-6.1-sol and gpt-6-luna instead of gpt-5 ([#4520](https://github.com/everruns/everruns/pull/4520)) by [@chaliy](https://github.com/chaliy)
- fix(slack): push avatar changes to the Slack app icon by [@chaliy](https://github.com/chaliy)
- feat(ui): link a channel to its agent and split publish from enable by [@chaliy](https://github.com/chaliy)
- fix(ui): call agent MCP attachments "Agent MCP servers" and explain sign-in tools ([#4519](https://github.com/everruns/everruns/pull/4519)) by [@chaliy](https://github.com/chaliy)
- fix(ui): align Chat sidebar hover with other nav items by [@chaliy](https://github.com/chaliy)
- feat(serve): auth hook on agent routes with the channel verifier moved into core ([#4518](https://github.com/everruns/everruns/pull/4518)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): design server channels on the shared channel host ([#4506](https://github.com/everruns/everruns/pull/4506)) by [@chaliy](https://github.com/chaliy)
- refactor(durable): remove the unused workflow engine and DurableBackend ([#4517](https://github.com/everruns/everruns/pull/4517)) by [@chaliy](https://github.com/chaliy)
- feat(api): per-caller daily spending limit and org members on Agent API channels ([#4516](https://github.com/everruns/everruns/pull/4516)) by [@chaliy](https://github.com/chaliy)
- feat(serve): keep a daemon's data in a bucket with start --store s3:// ([#4515](https://github.com/everruns/everruns/pull/4515)) by [@chaliy](https://github.com/chaliy)
- feat(api): browser origins and safe retries on Agent API channels ([#4514](https://github.com/everruns/everruns/pull/4514)) by [@chaliy](https://github.com/chaliy)
- feat(framework): sessions run as leased actors; retire the facade durable feature ([#4512](https://github.com/everruns/everruns/pull/4512)) by [@chaliy](https://github.com/chaliy)
- fix(evals): group --help prints help in the offline shell; describe the trace groups ([#4513](https://github.com/everruns/everruns/pull/4513)) by [@chaliy](https://github.com/chaliy)
- feat(api): end users on Agent API channels ([#4511](https://github.com/everruns/everruns/pull/4511)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): timers in the session log; local schedules rebuilt from it, serve cron catches up ([#4510](https://github.com/everruns/everruns/pull/4510)) by [@chaliy](https://github.com/chaliy)
- docs(examples): run explicit_communication against a real model ([#4509](https://github.com/everruns/everruns/pull/4509)) by [@chaliy](https://github.com/chaliy)
- perf(durable): index task listings and scope worker stats to live workers ([#4499](https://github.com/everruns/everruns/pull/4499)) by [@chaliy](https://github.com/chaliy)
- feat(ui): agent keys and Agent API channel in the console ([#4508](https://github.com/everruns/everruns/pull/4508)) by [@chaliy](https://github.com/chaliy)
- fix(providers): return 422 for provider-side model sync failures ([#4495](https://github.com/everruns/everruns/pull/4495)) by [@chaliy](https://github.com/chaliy)
- test(workflow): make the thinking+tools case require the time tool ([#4497](https://github.com/everruns/everruns/pull/4497)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): delete the retired Timeline view and Transcript page copy ([#4507](https://github.com/everruns/everruns/pull/4507)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): check OAuth catalog servers when they are added ([#4505](https://github.com/everruns/everruns/pull/4505)) by [@chaliy](https://github.com/chaliy)
- feat(ui): open sessions on Trace and redirect Transcript and Timeline to it ([#4504](https://github.com/everruns/everruns/pull/4504)) by [@chaliy](https://github.com/chaliy)
- feat(chat): message feedback and branch from a message ([#4502](https://github.com/everruns/everruns/pull/4502)) by [@chaliy](https://github.com/chaliy)
- feat(tools-in-shell): per-agent setting to rate unlabeled tools ([#4501](https://github.com/everruns/everruns/pull/4501)) by [@chaliy](https://github.com/chaliy)
- feat(ui): expand batches and sub-agents, search, lifecycle and j/k in the Trace tab ([#4503](https://github.com/everruns/everruns/pull/4503)) by [@chaliy](https://github.com/chaliy)
- feat(ui): session Trace tab beside Transcript and Timeline ([#4500](https://github.com/everruns/everruns/pull/4500)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): trace API for the session Trace view ([#4481](https://github.com/everruns/everruns/pull/4481)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): suggest tool risk labels and set them on the connection page ([#4498](https://github.com/everruns/everruns/pull/4498)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): a personal connect adds the catalog server to My MCP servers ([#4496](https://github.com/everruns/everruns/pull/4496)) by [@chaliy](https://github.com/chaliy)
- feat(ui): chat turn status row and calm chat look ([#4494](https://github.com/everruns/everruns/pull/4494)) by [@chaliy](https://github.com/chaliy)
- feat(budgets): enforce agent budgets in the native loop and emit budget events ([#4477](https://github.com/everruns/everruns/pull/4477)) by [@chaliy](https://github.com/chaliy)
- feat(server): idempotent chat sends, delivery outcome, real cancel turn id ([#4480](https://github.com/everruns/everruns/pull/4480)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): saved per-tool risk labels a person sets ([#4475](https://github.com/everruns/everruns/pull/4475)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): attach OAuth servers before first sign-in, readable connect errors ([#4492](https://github.com/everruns/everruns/pull/4492)) by [@chaliy](https://github.com/chaliy)
- refactor(worker-link): serve connection and secret worker operations as internal commands ([#4489](https://github.com/everruns/everruns/pull/4489)) by [@chaliy](https://github.com/chaliy)
- feat(core): streaming channels on the shared channel host ([#4491](https://github.com/everruns/everruns/pull/4491)) by [@chaliy](https://github.com/chaliy)
- feat(agent-api): stream, answer questions and approve tools on api channels ([#4490](https://github.com/everruns/everruns/pull/4490)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): resume cut-off turns by what each tool declares, and on serve boot ([#4485](https://github.com/everruns/everruns/pull/4485)) by [@chaliy](https://github.com/chaliy)
- feat(harnesses): organize built-in harnesses as a tree by use case ([#4484](https://github.com/everruns/everruns/pull/4484)) by [@chaliy](https://github.com/chaliy)
- feat(evals): count CLI friction per run and measure tool discovery through the shell ([#4487](https://github.com/everruns/everruns/pull/4487)) by [@chaliy](https://github.com/chaliy)
- feat(channels): Poppy (Personal Agent Protocol) channel, core ([#4479](https://github.com/everruns/everruns/pull/4479)) by [@chaliy](https://github.com/chaliy)
- feat(core): conditional append on the session event log ([#4483](https://github.com/everruns/everruns/pull/4483)) by [@chaliy](https://github.com/chaliy)
- feat(cli): worked examples for every command and a generated CLI reference ([#4433](https://github.com/everruns/everruns/pull/4433)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): explicit communication for agents ([#4447](https://github.com/everruns/everruns/pull/4447)) by [@chaliy](https://github.com/chaliy)
- feat(egress): broaden the system allowlist and index its matcher ([#4476](https://github.com/everruns/everruns/pull/4476)) by [@chaliy](https://github.com/chaliy)
- refactor(feature-flags): drop flags that gate an existing opt-in, and the notifications flag ([#4470](https://github.com/everruns/everruns/pull/4470)) by [@chaliy](https://github.com/chaliy)
- fix(ui): stop repeating Chat in the browser tab title ([#4469](https://github.com/everruns/everruns/pull/4469)) by [@chaliy](https://github.com/chaliy)
- fix(migrations): move session trace migration to 202 ([#4478](https://github.com/everruns/everruns/pull/4478)) by [@chaliy](https://github.com/chaliy)
- feat(usage): record which provider served each generation and whether it is managed ([#4474](https://github.com/everruns/everruns/pull/4474)) by [@chaliy](https://github.com/chaliy)
- fix(chat): thread start harness, archived threads in Working, native compaction marker ([#4468](https://github.com/everruns/everruns/pull/4468)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): trace index of turns and steps projected from events ([#4467](https://github.com/everruns/everruns/pull/4467)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.48.0.

Retired (deleted, no new home):

- `everruns-durable-engine`. Platform turns run only on leased session actors in the Everruns worker, so the per-step durable turn path this crate held is removed. Yank it with the Yank Crate workflow at release.

## [0.47.0] - 2026-10-09

### Highlights

- **Codex session reliability** - Legacy Codex sessions keep host observability metadata and the session HTTP header while omitting unsupported request-body metadata, fixing ChatGPT sessions that failed with HTTP 400 ([#4464](https://github.com/everruns/everruns/pull/4464)).

### What's Changed

- feat(ui): models and providers in one registry page ([#4458](https://github.com/everruns/everruns/pull/4458)) by [@chaliy](https://github.com/chaliy)
- perf(server): skip unused session hydration on worker reads ([#4465](https://github.com/everruns/everruns/pull/4465)) by [@chaliy](https://github.com/chaliy)
- fix(codex): omit unsupported Responses body metadata ([#4464](https://github.com/everruns/everruns/pull/4464)) by [@chaliy](https://github.com/chaliy)
- refactor(worker-link): drop the unused image artifact info worker operation ([#4463](https://github.com/everruns/everruns/pull/4463)) by [@chaliy](https://github.com/chaliy)
- feat: Connected AI clients, phase 1 (list, revoke, last used) ([#4461](https://github.com/everruns/everruns/pull/4461)) by [@chaliy](https://github.com/chaliy)
- feat(ui): let authors pick and configure guardrail checks ([#4459](https://github.com/everruns/everruns/pull/4459)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): session trace design ([#4462](https://github.com/everruns/everruns/pull/4462)) by [@chaliy](https://github.com/chaliy)
- feat(providers): preset the OpenRouter key label to the org name ([#4460](https://github.com/everruns/everruns/pull/4460)) by [@chaliy](https://github.com/chaliy)
- feat(ui): graduate Agents home and remove the agents_home flag ([#4457](https://github.com/everruns/everruns/pull/4457)) by [@chaliy](https://github.com/chaliy)
- feat(tools_in_shell): approvals raised by a rating say so on the card and in tools plan ([#4454](https://github.com/everruns/everruns/pull/4454)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove the capabilities coming soon note ([#4455](https://github.com/everruns/everruns/pull/4455)) by [@chaliy](https://github.com/chaliy)
- refactor(worker-link): serve session task worker operations as internal commands ([#4453](https://github.com/everruns/everruns/pull/4453)) by [@chaliy](https://github.com/chaliy)
- feat(egress): per-org allowlist extension granted by platform users ([#4452](https://github.com/everruns/everruns/pull/4452)) by [@chaliy](https://github.com/chaliy)
- feat(ui): New agent page with agent builder, and channel audience stats on the agents home ([#4448](https://github.com/everruns/everruns/pull/4448)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): Connected AI clients design (list, revoke, attribution, permissions) ([#4431](https://github.com/everruns/everruns/pull/4431)) by [@chaliy](https://github.com/chaliy)
- feat(decisions): let a deployment answer jev checks with Microsoft-Decision-1 ([#4451](https://github.com/everruns/everruns/pull/4451)) by [@chaliy](https://github.com/chaliy)
- refactor(worker-link): serve session storage worker operations as internal commands ([#4450](https://github.com/everruns/everruns/pull/4450)) by [@chaliy](https://github.com/chaliy)
- refactor(integrations): share the Slack Web API envelope with the server ([#4449](https://github.com/everruns/everruns/pull/4449)) by [@chaliy](https://github.com/chaliy)
- feat(decisions): serve Microsoft-Decision-1 through the Microsoft Foundry provider ([#4441](https://github.com/everruns/everruns/pull/4441)) by [@chaliy](https://github.com/chaliy)
- feat(server): api channel with agent keys and per-agent session routes ([#4438](https://github.com/everruns/everruns/pull/4438)) by [@chaliy](https://github.com/chaliy)
- refactor(worker-link): serve leased resource worker operations as internal commands ([#4440](https://github.com/everruns/everruns/pull/4440)) by [@chaliy](https://github.com/chaliy)
- feat(server): list the Everruns coding-agent plugin in llms.txt ([#4442](https://github.com/everruns/everruns/pull/4442)) by [@chaliy](https://github.com/chaliy)
- perf(worker): free the execution slot while a turn waits on the model ([#4444](https://github.com/everruns/everruns/pull/4444)) by [@chaliy](https://github.com/chaliy)
- feat(ui): adopt Facet icons and original Intent agent mark ([#4445](https://github.com/everruns/everruns/pull/4445)) by [@chaliy](https://github.com/chaliy)
- refactor(server): Slack delivery on the shared channel runtime ([#4446](https://github.com/everruns/everruns/pull/4446)) by [@chaliy](https://github.com/chaliy)
- feat(plugins): move the everruns coding-agent plugin to everruns/plugins ([#4434](https://github.com/everruns/everruns/pull/4434)) by [@chaliy](https://github.com/chaliy)
- feat(tools_in_shell): rate tools with no risk hints once, so changing ones ask before they run ([#4443](https://github.com/everruns/everruns/pull/4443)) by [@chaliy](https://github.com/chaliy)
- feat(core): channel delivery guards, approval prompts and task progress ([#4436](https://github.com/everruns/everruns/pull/4436)) by [@chaliy](https://github.com/chaliy)
- feat(tools_in_shell): each tool a script calls shows in the session timeline under its shell call ([#4439](https://github.com/everruns/everruns/pull/4439)) by [@chaliy](https://github.com/chaliy)
- feat(egress): curated-writes mode, deny list, and domain reputation for open reads ([#4437](https://github.com/everruns/everruns/pull/4437)) by [@chaliy](https://github.com/chaliy)
- feat(tools_in_shell): tools plan lists a script's calls and their risk without running anything ([#4435](https://github.com/everruns/everruns/pull/4435)) by [@chaliy](https://github.com/chaliy)
- refactor(core): one shared reader for what the agent said ([#4424](https://github.com/everruns/everruns/pull/4424)) by [@chaliy](https://github.com/chaliy)
- feat(egress): outbound audit log with org and session attribution ([#4432](https://github.com/everruns/everruns/pull/4432)) by [@chaliy](https://github.com/chaliy)
- feat(serve): run serve channels on the shared channel host ([#4430](https://github.com/everruns/everruns/pull/4430)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): keep discover output_shape inside its declared enum ([#4426](https://github.com/everruns/everruns/pull/4426)) by [@chaliy](https://github.com/chaliy)
- fix(server): let the MCP OAuth consent redirect hop across https hosts ([#4429](https://github.com/everruns/everruns/pull/4429)) by [@chaliy](https://github.com/chaliy)
- feat(egress): allow Visti and Stend MCP hosts on the system allowlist ([#4428](https://github.com/everruns/everruns/pull/4428)) by [@chaliy](https://github.com/chaliy)
- refactor(worker-link): serve session resource worker operations as internal commands ([#4427](https://github.com/everruns/everruns/pull/4427)) by [@chaliy](https://github.com/chaliy)
- feat(server): agent-facing discovery documents and MCP server icon ([#4425](https://github.com/everruns/everruns/pull/4425)) by [@chaliy](https://github.com/chaliy)
- feat(triggers): script input strings are templates over the event, so a webhook payload reaches the script ([#4423](https://github.com/everruns/everruns/pull/4423)) by [@chaliy](https://github.com/chaliy)
- feat(core): one channel runtime for every host, and Framework channels ([#4422](https://github.com/everruns/everruns/pull/4422)) by [@chaliy](https://github.com/chaliy)
- refactor(worker-link): serve session schedule worker operations as internal commands ([#4421](https://github.com/everruns/everruns/pull/4421)) by [@chaliy](https://github.com/chaliy)
- fix(server): let cross-origin browsers send org, idempotency and change-intent headers ([#4420](https://github.com/everruns/everruns/pull/4420)) by [@chaliy](https://github.com/chaliy)
- feat(serve): per-agent execution API with shared contract types ([#4419](https://github.com/everruns/everruns/pull/4419)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): propose explicit communication mode for agents ([#4418](https://github.com/everruns/everruns/pull/4418)) by [@chaliy](https://github.com/chaliy)
- refactor(server): move records into their owning domains ([#4417](https://github.com/everruns/everruns/pull/4417)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): propose agent execution API ([#4366](https://github.com/everruns/everruns/pull/4366)) by [@chaliy](https://github.com/chaliy)
- refactor(server): move the remaining rows next to their repositories ([#4416](https://github.com/everruns/everruns/pull/4416)) by [@chaliy](https://github.com/chaliy)
- refactor(server): rows next to repositories and runtime stores under storage/runtime ([#4415](https://github.com/everruns/everruns/pull/4415)) by [@chaliy](https://github.com/chaliy)
- refactor(server): move services into their owning domains ([#4414](https://github.com/everruns/everruns/pull/4414)) by [@chaliy](https://github.com/chaliy)
- refactor(server): group root modules into background, live_updates, setup and worker_link ([#4413](https://github.com/everruns/everruns/pull/4413)) by [@chaliy](https://github.com/chaliy)
- refactor(server): move A2A, AG-UI, FCP, voice and public chat into channels/ ([#4411](https://github.com/everruns/everruns/pull/4411)) by [@chaliy](https://github.com/chaliy)
- ci(docker): recover immutable release images from trusted main ([#4408](https://github.com/everruns/everruns/pull/4408)) by [@chaliy](https://github.com/chaliy)
- refactor(server): apply the folder-module layout rule and guard it ([#4409](https://github.com/everruns/everruns/pull/4409)) by [@chaliy](https://github.com/chaliy)
- refactor(server): move all Slack code into channels/slack ([#4407](https://github.com/everruns/everruns/pull/4407)) by [@chaliy](https://github.com/chaliy)
- feat(voice): voice channels in the Framework and serve ([#4406](https://github.com/everruns/everruns/pull/4406)) by [@chaliy](https://github.com/chaliy)
- refactor(server): stop domains, storage, services and records importing the api layer ([#4404](https://github.com/everruns/everruns/pull/4404)) by [@chaliy](https://github.com/chaliy)
- feat(triggers): schedule and webhook triggers can run a saved script without the model ([#4403](https://github.com/everruns/everruns/pull/4403)) by [@chaliy](https://github.com/chaliy)
- feat(voice): voice channels on the platform server ([#4402](https://github.com/everruns/everruns/pull/4402)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.47.0.

## [0.46.0] - 2026-10-09

### Highlights

- **Agents home** - Enable the Agents home feature for run activity, setup alerts and a shared Channels view ([#4399](https://github.com/everruns/everruns/pull/4399)).
- **Agent scripts** - Save and manage reusable shell scripts on agents through the API, CLI and MCP, then run them with `tools scripts` using the caller's tools and identity ([#4390](https://github.com/everruns/everruns/pull/4390), [#4400](https://github.com/everruns/everruns/pull/4400)).

### What's Changed

- feat(tools_in_shell): run and save an agent's saved scripts from the shell ([#4400](https://github.com/everruns/everruns/pull/4400)) by [@chaliy](https://github.com/chaliy)
- feat(ui): agents home with run activity and a channels view ([#4399](https://github.com/everruns/everruns/pull/4399)) by [@chaliy](https://github.com/chaliy)
- Retire the deprecated integration-catalog forwarding crate after its verified 0.45.0 release; keep hosted registration in capabilities ([220b43c24](https://github.com/everruns/everruns/commit/220b43c2455e837b1f3792d287e79d62e39bf261)) by [@chaliy](https://github.com/chaliy).
- Fix Rust Docker builds after integration consolidation by removing the obsolete top-level integrations directory copy ([220b43c24](https://github.com/everruns/everruns/commit/220b43c2455e837b1f3792d287e79d62e39bf261)) by [@chaliy](https://github.com/chaliy).
- feat(server): agent scripts resource for saved shell scripts ([#4390](https://github.com/everruns/everruns/pull/4390)) by [@chaliy](https://github.com/chaliy)
- refactor(server): split app_builder into one file per startup phase ([#4398](https://github.com/everruns/everruns/pull/4398)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All 21 published crates ship at the platform version 0.46.0.

Retired (absorbed — consumers migrate):

- `everruns-integrations-catalog` → `everruns-capabilities::integrations_catalog` with the `hosted-integration-catalog` feature. The old package published its final deprecated forwarding release at 0.45.0 before source removal. Previously published versions remain usable and are not yanked. The registration API, integration set, registration order and deployment-grade gates are preserved.


## [0.45.0] - 2026-10-09

### Highlights

- **Tools in Shell** - Call visible tools from a Bashkit script, load deferred MCP servers, and pause for approvals before the script starts ([#4385](https://github.com/everruns/everruns/pull/4385), [#4386](https://github.com/everruns/everruns/pull/4386), [#4388](https://github.com/everruns/everruns/pull/4388)).
- **Browser tools** - Provider-neutral Browserless browser tools and a native Claude browser toolset adapter ([#4375](https://github.com/everruns/everruns/pull/4375), [#4376](https://github.com/everruns/everruns/pull/4376)).
- **Coordinator threads** - Coordinate child threads in Framework applications and Platform Chat ([#4377](https://github.com/everruns/everruns/pull/4377), [#4372](https://github.com/everruns/everruns/pull/4372)).

### What's Changed

- feat(models): seed Gemini 3.8, 3.7, 3.6 Flash and 3.5 Flash Lite ([#4397](https://github.com/everruns/everruns/pull/4397)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): move crates/server/specs into the knowledge bundle ([#4393](https://github.com/everruns/everruns/pull/4393)) by [@chaliy](https://github.com/chaliy)
- feat(voice): realtime driver contract, OpenAI Realtime driver and shared voice loop ([#4394](https://github.com/everruns/everruns/pull/4394)) by [@chaliy](https://github.com/chaliy)
- refactor(capabilities): absorb the hosted integration catalog ([#4395](https://github.com/everruns/everruns/pull/4395)) by [@chaliy](https://github.com/chaliy)
- refactor(server): drop the storage backend's forwarding methods ([#4391](https://github.com/everruns/everruns/pull/4391)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): voice agents design ([#4389](https://github.com/everruns/everruns/pull/4389)) by [@chaliy](https://github.com/chaliy)
- feat(tools_in_shell): hold a script before it starts when a visible call needs approval ([#4388](https://github.com/everruns/everruns/pull/4388)) by [@chaliy](https://github.com/chaliy)
- feat(bashkit): a tools call that needs approval stops the script ([#4387](https://github.com/everruns/everruns/pull/4387)) by [@chaliy](https://github.com/chaliy)
- feat(bashkit): load deferred MCP servers inside a tools shell call ([#4386](https://github.com/everruns/everruns/pull/4386)) by [@chaliy](https://github.com/chaliy)
- feat(bashkit): tools command and tools_in_shell capability ([#4385](https://github.com/everruns/everruns/pull/4385)) by [@chaliy](https://github.com/chaliy)
- feat(ui): compact token expiration picker with custom days ([#4384](https://github.com/everruns/everruns/pull/4384)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): let a person turn off load-on-demand for their own MCP server ([#4383](https://github.com/everruns/everruns/pull/4383)) by [@chaliy](https://github.com/chaliy)
- feat(llmsim): add a realistic workload model for load tests ([#4382](https://github.com/everruns/everruns/pull/4382)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): Tools in Shell capability design ([#4380](https://github.com/everruns/everruns/pull/4380)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): show and remove chat-only MCP servers in Chat ([#4381](https://github.com/everruns/everruns/pull/4381)) by [@chaliy](https://github.com/chaliy)
- fix(chat): readable thread updates and steadier coordinator routing ([#4379](https://github.com/everruns/everruns/pull/4379)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): resolve connection-backed presets for MCP event triggers ([#4378](https://github.com/everruns/everruns/pull/4378)) by [@chaliy](https://github.com/chaliy)
- feat(framework): coordinator threads in the everruns framework ([#4377](https://github.com/everruns/everruns/pull/4377)) by [@chaliy](https://github.com/chaliy)
- feat(browser-use): native Claude browser toolset adapter ([#4376](https://github.com/everruns/everruns/pull/4376)) by [@chaliy](https://github.com/chaliy)
- feat(browser-use): provider-neutral browser tool on Browserless ([#4375](https://github.com/everruns/everruns/pull/4375)) by [@chaliy](https://github.com/chaliy)
- feat(computer-use): full Claude computer toolset with zoom, cursor, button and hold-key actions ([#4367](https://github.com/everruns/everruns/pull/4367)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): lock event_sequences before deleting a session ([#4374](https://github.com/everruns/everruns/pull/4374)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): wire provider services into MCP command contexts ([#4373](https://github.com/everruns/everruns/pull/4373)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump starlight-links-validator from 0.25.3 to 0.26.0 in /apps/docs ([#4276](https://github.com/everruns/everruns/pull/4276)) by [@app/dependabot](https://github.com/app/dependabot)
- chore(deps-dev): bump @testing-library/jest-dom from 6.9.1 to 7.0.1 in /apps/ui ([#4279](https://github.com/everruns/everruns/pull/4279)) by [@app/dependabot](https://github.com/app/dependabot)
- chore(deps): bump starlight-sidebar-topics from 0.8.0 to 0.9.0 in /apps/docs ([#4277](https://github.com/everruns/everruns/pull/4277)) by [@app/dependabot](https://github.com/app/dependabot)
- chore(deps-dev): bump oxlint from 1.82.0 to 1.86.0 in /apps/ui ([#4280](https://github.com/everruns/everruns/pull/4280)) by [@app/dependabot](https://github.com/app/dependabot)
- chore(deps): bump the cargo group across 1 directory with 5 updates ([#4281](https://github.com/everruns/everruns/pull/4281)) by [@app/dependabot](https://github.com/app/dependabot)
- chore(deps): bump the npm_and_yarn group across 2 directories with 2 updates ([#4371](https://github.com/everruns/everruns/pull/4371)) by [@app/dependabot](https://github.com/app/dependabot)
- feat(chat): coordinator threads for Platform Chat and custom agents ([#4372](https://github.com/everruns/everruns/pull/4372)) by [@chaliy](https://github.com/chaliy)
- fix(sandbox): authorize managed provider credential bindings ([#4370](https://github.com/everruns/everruns/pull/4370)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All 22 published crates ship at the platform version 0.45.0.

Deprecated for this final compatibility release:

- `everruns-integrations-catalog` → `everruns-capabilities::integrations_catalog` with the `hosted-integration-catalog` feature. The old package forwards its API without removing integrations and will be removed from the following platform release. Published versions remain usable.


## [0.44.0] - 2026-10-08

### Highlights

- **A2A 1.0 HTTP+JSON and PACT** - A2A channels serve the HTTP+JSON binding, the PACT Identity profile, and PACT Delegated sign-in, step-up and receipts ([#4322](https://github.com/everruns/everruns/pull/4322), [#4328](https://github.com/everruns/everruns/pull/4328), [#4350](https://github.com/everruns/everruns/pull/4350), [#4352](https://github.com/everruns/everruns/pull/4352))
- **AgentID sign-in** - Public chat and channels accept AgentID, and agents sign in with their AgentMail inbox ([#4334](https://github.com/everruns/everruns/pull/4334), [#4326](https://github.com/everruns/everruns/pull/4326), [#4337](https://github.com/everruns/everruns/pull/4337))
- **MCP in conversations** - Users manage their own MCP servers, connect them mid-conversation, and deferred servers load tools on demand ([#4315](https://github.com/everruns/everruns/pull/4315), [#4343](https://github.com/everruns/everruns/pull/4343), [#4345](https://github.com/everruns/everruns/pull/4345), [#4349](https://github.com/everruns/everruns/pull/4349))
- **Claude Haiku 5.5** and Daytona desktop computer use ([#4359](https://github.com/everruns/everruns/pull/4359), [#4365](https://github.com/everruns/everruns/pull/4365))

### What's Changed

- feat(daytona): desktop computer use through Daytona's Computer Use API ([#4365](https://github.com/everruns/everruns/pull/4365)) by [@chaliy](https://github.com/chaliy)
- feat(health): show the active turn limit in Settings → Health ([#4364](https://github.com/everruns/everruns/pull/4364)) by [@chaliy](https://github.com/chaliy)
- perf(worker): store a reason phase's closing events in one batch ([#4363](https://github.com/everruns/everruns/pull/4363)) by [@chaliy](https://github.com/chaliy)
- perf(events): take session counters off the event insert path ([#4362](https://github.com/everruns/everruns/pull/4362)) by [@chaliy](https://github.com/chaliy)
- feat(core): raise auto success budget to 1KiB with per-agent override ([#4149](https://github.com/everruns/everruns/pull/4149)) by [@chaliy](https://github.com/chaliy)
- feat(providers): show Meta as "Meta", Meta/Mistral docs icons, recent model profiles ([#4360](https://github.com/everruns/everruns/pull/4360)) by [@chaliy](https://github.com/chaliy)
- feat(models): add Claude Haiku 5.5 ([#4359](https://github.com/everruns/everruns/pull/4359)) by [@chaliy](https://github.com/chaliy)
- fix(migrations): renumber duplicate migration 188 to 190 ([#4361](https://github.com/everruns/everruns/pull/4361)) by [@chaliy](https://github.com/chaliy)
- feat(web_fetch): API requests for agent sign-up flows, allow sign-up services ([#4356](https://github.com/everruns/everruns/pull/4356)) by [@chaliy](https://github.com/chaliy)
- feat(ui): move the MCP catalog to Settings > Organization ([#4357](https://github.com/everruns/everruns/pull/4357)) by [@chaliy](https://github.com/chaliy)
- perf(events): keep sessions counters with one insert trigger ([#4335](https://github.com/everruns/everruns/pull/4335)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): one session record for MCP servers added mid-conversation ([#4349](https://github.com/everruns/everruns/pull/4349)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): defer Mistral Large 4 API cases until GA ([#4354](https://github.com/everruns/everruns/pull/4354)) by [@chaliy](https://github.com/chaliy)
- fix(modal): pin live sandbox credentials ([#4353](https://github.com/everruns/everruns/pull/4353)) by [@chaliy](https://github.com/chaliy)
- feat(a2a): PACT Delegated messages, step-up and receipts ([#4352](https://github.com/everruns/everruns/pull/4352)) by [@chaliy](https://github.com/chaliy)
- fix(auth): match loopback MCP OAuth redirects across port and host alias ([#4351](https://github.com/everruns/everruns/pull/4351)) by [@chaliy](https://github.com/chaliy)
- feat(sandboxes): add scoped provider accounts and E2B sessions ([#4332](https://github.com/everruns/everruns/pull/4332)) by [@chaliy](https://github.com/chaliy)
- feat(a2a): PACT Delegated sign-in and token service ([#4350](https://github.com/everruns/everruns/pull/4350)) by [@chaliy](https://github.com/chaliy)
- refactor(server): aliased column lists in sql! ([#4348](https://github.com/everruns/everruns/pull/4348)) by [@chaliy](https://github.com/chaliy)
- fix(connections): resolve CLI grants through virtual users ([#4347](https://github.com/everruns/everruns/pull/4347)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): skip retired models in skip_if_quota cells ([#4346](https://github.com/everruns/everruns/pull/4346)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): deferred MCP servers load their tools on demand ([#4345](https://github.com/everruns/everruns/pull/4345)) by [@chaliy](https://github.com/chaliy)
- refactor(server): serve evals from the generic command handler ([#4344](https://github.com/everruns/everruns/pull/4344)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): connectInChat per agent MCP attachment ([#4343](https://github.com/everruns/everruns/pull/4343)) by [@chaliy](https://github.com/chaliy)
- refactor(server): serve permanent deletes from the generic command handler ([#4342](https://github.com/everruns/everruns/pull/4342)) by [@chaliy](https://github.com/chaliy)
- refactor(server): serve notifications from the generic command handler ([#4341](https://github.com/everruns/everruns/pull/4341)) by [@chaliy](https://github.com/chaliy)
- refactor(server): serve audit logs from the generic command handler ([#4340](https://github.com/everruns/everruns/pull/4340)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): user_or_service acts-as and connection-backed presets ([#4338](https://github.com/everruns/everruns/pull/4338)) by [@chaliy](https://github.com/chaliy)
- feat(integrations): agentid_authorize signs an agent in with its AgentMail inbox ([#4337](https://github.com/everruns/everruns/pull/4337)) by [@chaliy](https://github.com/chaliy)
- fix(server): renumber the AgentID sign-in migration to 187 ([#4336](https://github.com/everruns/everruns/pull/4336)) by [@chaliy](https://github.com/chaliy)
- refactor(server): serve observers from the generic command handler ([#4327](https://github.com/everruns/everruns/pull/4327)) by [@chaliy](https://github.com/chaliy)
- feat(public-chat): sign in with AgentID ([#4334](https://github.com/everruns/everruns/pull/4334)) by [@chaliy](https://github.com/chaliy)
- feat(notifications): useful long-running chat notifications with a sender ([#4333](https://github.com/everruns/everruns/pull/4333)) by [@chaliy](https://github.com/chaliy)
- feat(cli): --reason on every mutating CLI command and example ([#4330](https://github.com/everruns/everruns/pull/4330)) by [@chaliy](https://github.com/chaliy)
- fix(server): drop duplicate aws-lc-rs dev-dependency ([#4331](https://github.com/everruns/everruns/pull/4331)) by [@chaliy](https://github.com/chaliy)
- feat(providers): offer ChatGPT plan connections as an org opt-in ([#4329](https://github.com/everruns/everruns/pull/4329)) by [@chaliy](https://github.com/chaliy)
- feat(channels): AgentID channel auth preset ([#4326](https://github.com/everruns/everruns/pull/4326)) by [@chaliy](https://github.com/chaliy)
- feat(a2a): serve the PACT Identity profile on A2A channels ([#4328](https://github.com/everruns/everruns/pull/4328)) by [@chaliy](https://github.com/chaliy)
- perf(bench): report DB statements and time per turn in turn_latency ([#4313](https://github.com/everruns/everruns/pull/4313)) by [@chaliy](https://github.com/chaliy)
- feat(decisions): let an organization answer its own system decisions ([#4316](https://github.com/everruns/everruns/pull/4316)) by [@chaliy](https://github.com/chaliy)
- fix(ui): animate drawer slides and respect reduced motion ([#4325](https://github.com/everruns/everruns/pull/4325)) by [@chaliy](https://github.com/chaliy)
- feat(a2a): serve the A2A 1.0 HTTP+JSON binding on A2A channels ([#4322](https://github.com/everruns/everruns/pull/4322)) by [@chaliy](https://github.com/chaliy)
- feat(ui): edit harnesses in the agent workspace ([#4318](https://github.com/everruns/everruns/pull/4318)) by [@chaliy](https://github.com/chaliy)
- fix(ui): shorten the agent config column ([#4323](https://github.com/everruns/everruns/pull/4323)) by [@chaliy](https://github.com/chaliy)
- feat: user_mcp manage tools and connect_mcp_server ([#4315](https://github.com/everruns/everruns/pull/4315)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All 22 published crates ship at the platform version 0.44.0.

## [0.43.0] - 2026-10-07

### What's Changed

- Remove 18 deprecated integration shim crates after their 0.42.0 forwarding release; integration capabilities remain available from `everruns-integrations` and `everruns-integrations-experimental`.

### Crate Releases

All 22 published crates ship at platform version 0.43.0. The 18 retired package names are no longer in the workspace or publish set.

## [0.42.0] - 2026-10-06

### What's Changed

- Consolidate maintained vendor integrations in feature-gated `everruns-integrations` and experimental Deno and Sprites in `everruns-integrations-experimental`; retain deprecated forwarding shims for published vendor packages for this release ([#4251](https://github.com/everruns/everruns/pull/4251)).
- Add Modal as a managed Sandbox Template target, with network policy and keyless GitHub access ([#4230](https://github.com/everruns/everruns/pull/4230), [#4233](https://github.com/everruns/everruns/pull/4233), [#4241](https://github.com/everruns/everruns/pull/4241)).
- Add recoverable Sandbox Templates and a fleet view for managing sandboxes ([#4199](https://github.com/everruns/everruns/pull/4199), [#4246](https://github.com/everruns/everruns/pull/4246)).
- Add durable execution backends for framework hosts, including resume support for parked and interrupted turns ([#4202](https://github.com/everruns/everruns/pull/4202), [#4207](https://github.com/everruns/everruns/pull/4207), [#4210](https://github.com/everruns/everruns/pull/4210)).
- Add Mistral Large 4 and a first-party Mistral driver ([#4274](https://github.com/everruns/everruns/pull/4274)).
- Drain workers gracefully on SIGTERM and operator-requested shutdown ([#4273](https://github.com/everruns/everruns/pull/4273)).
- Require organization-configured mutation reasons and add History and Manager notes to entity actions ([#4271](https://github.com/everruns/everruns/pull/4271), [#4272](https://github.com/everruns/everruns/pull/4272)).
- Improve turn and tool-call observability, including finish reasons, dropped calls, overflow, and retry guidance ([#4267](https://github.com/everruns/everruns/pull/4267)).
- Recover stranded durable turns through atomic step handoff and recovery ([#4282](https://github.com/everruns/everruns/pull/4282)).
- Grade experimental integration features and remove the in-memory storage backend ([#4268](https://github.com/everruns/everruns/pull/4268), [#4269](https://github.com/everruns/everruns/pull/4269)).
- Keep embedded SQLite available to local hosts through the `everruns` facade while preserving `UpdateField` in `everruns-durable` ([#4275](https://github.com/everruns/everruns/pull/4275), [#4285](https://github.com/everruns/everruns/pull/4285)).
- Add E2B desktop computer use and improve browser egress controls ([#4169](https://github.com/everruns/everruns/pull/4169), [#4244](https://github.com/everruns/everruns/pull/4244)).
- Record mutation reasons and expose manager context for managed entities ([#4228](https://github.com/everruns/everruns/pull/4228), [#4260](https://github.com/everruns/everruns/pull/4260)).

### Crate Releases

All 40 published crates ship at the platform version 0.42.0.

`everruns-durable-engine`, `everruns-integrations`, and `everruns-integrations-experimental` ship their first published releases at this version. The integrations crates are the canonical homes for maintained and experimental integrations.

The 18 previously published vendor integration crates ship their first deprecated forwarding release. Move imports and feature selection to `everruns-integrations`, except Deno and Sprites, which move to `everruns-integrations-experimental`:

- `everruns-integrations-bashkit` → `everruns-integrations` (`bashkit`)
- `everruns-integrations-brave-search` → `everruns-integrations` (`brave-search`)
- `everruns-integrations-browserless` → `everruns-integrations` (`browserless`)
- `everruns-integrations-cursor` → `everruns-integrations` (`cursor`)
- `everruns-integrations-daytona` → `everruns-integrations` (`daytona`)
- `everruns-integrations-deno` → `everruns-integrations-experimental` (`deno`)
- `everruns-integrations-docker` → `everruns-integrations` (`docker`)
- `everruns-integrations-duckduckgo` → `everruns-integrations` (`duckduckgo`)
- `everruns-integrations-e2b` → `everruns-integrations` (`e2b`)
- `everruns-integrations-filesystem` → `everruns-integrations` (`filesystem`)
- `everruns-integrations-github` → `everruns-integrations` (`github`)
- `everruns-integrations-lua` → `everruns-integrations` (`lua`)
- `everruns-integrations-openai-image` → `everruns-integrations` (`openai-image`)
- `everruns-integrations-openrouter` → `everruns-integrations` (`openrouter`)
- `everruns-integrations-parallel` → `everruns-integrations` (`parallel`)
- `everruns-integrations-sprites` → `everruns-integrations-experimental` (`sprites`)
- `everruns-integrations-typesafe` → `everruns-integrations` (`typesafe`)
- `everruns-integrations-web-fetch` → `everruns-integrations` (`web-fetch`)

No integration capability is removed. Delete the deprecated shims in the next platform release after this release is published and the consolidated crates and shims are verified on crates.io and docs.rs.

### Changed

- Move the embedded SQLite wrapper out of `everruns-durable` into the `everruns` facade as `everruns::sqlite` (behind `local`), so the `local` feature no longer compiles the durable engine. `everruns-durable` drops its `sqlite` feature and its `sqlite` and `update_field` modules; `everruns_durable::UpdateField` remains.

### Fixed

- Requeuing a durable dead letter keeps the task's queue, priority, retry policy and timeouts instead of resetting them to defaults, so a framework step no longer lands on a queue nothing claims.
- Stop a reason step that a dead worker held from being announced twice. The retry finds the stream the lost attempt left open, emits no second `reason.started` or `output.message.started`, and completes the message under the lost attempt's id, so every started message gets its completion. The in-process runtime (and durable turns driven on it) detects that stream from its own event log; platform workers ask the control plane through a new `GetPartialStream` worker RPC, and the in-process server worker reads the events table directly. A worker on an older control plane without the RPC keeps the previous behavior.
### Removed

- Retire Agent Versions. Entity history and `everruns history restore` replace saved, published and default versions; channels, triggers and session participants no longer pin a version and run the agent's current configuration, and each session records the `agent_revision` it started on. A migration copies existing versions into agent history. `everruns-contracts` drops `AgentVersionId`.

## [0.41.0] - 2026-10-04

### Changed

- Reduce the published crate set to **37**. Remove the five deprecated engine, host, builtins, MCP and AG-UI shim crates after their single 0.40.0 forwarding release. Their implementations remain available through `everruns-core` features and the `everruns` facade. [#4084](https://github.com/everruns/everruns/pull/4084)
- Keep database connection creation in the server and `everruns-durable`. Embedded SQLite hosts retain their query callbacks and runtime projections while durable owns connection opening, consistent backups and VFS selection.
- Move durable worker execution into the private `everruns-durable-engine` crate. The worker composes execution and gRPC adapters without exposing control-plane records to library hosts.
- Enforce database ownership in CI and pre-push checks, including aliased drivers and connection constructors. The contracts crate retains its optional typed-ID PostgreSQL codecs.

### Fixed

- Prepare auth identities and the default runtime owner before serving startup requests. Authenticated modes revoke anonymous tokens before traffic, while catalog seeding stays asynchronous. [#4167](https://github.com/everruns/everruns/pull/4167)

### Migration

- Replace the five retired crate names with their matching `everruns-core` module features. Use `everruns` for driver and integration composition and `everruns-contracts` for portable contracts. See the [upgrade notes](https://everruns.com/docs/framework/upgrade-notes/).
- No capabilities are removed. Published legacy versions remain available and are not yanked.

## [0.40.0] - 2026-10-04

### What's Changed

- Fold engine, host, builtins, MCP and AG-UI into `everruns-core` features, move the A2A protocol client into core, and compose drivers and integrations through the `everruns` facade ([#4083](https://github.com/everruns/everruns/pull/4083)). Core remains wasm-safe by default, and existing runtime capabilities remain available.
- Allow platform operators to enroll and revoke adoption features through the existing organization feature route, while retaining tenant administration and platform-only internal enrollment ([#4154](https://github.com/everruns/everruns/pull/4154)).
- Advertise the running platform version consistently on the MCP server card, initialize response and server discovery response ([#4155](https://github.com/everruns/everruns/pull/4155)).
- Support Rust 1.97 strict Clippy checks with equivalent AG-UI error lookup, evaluation scoring and capability-count iteration ([#4159](https://github.com/everruns/everruns/pull/4159)).

### Crate Releases

All 42 published crates ship at the platform version 0.40.0.

The five runtime crate names ship their first deprecated forwarding release:

- `everruns-engine` → `everruns-core::engine`
- `everruns-host` → `everruns-core::host`; integration and driver composition uses `everruns`.
- `everruns-builtins` → `everruns-core::builtins`
- `everruns-mcp` → `everruns-core::mcp`
- `everruns-ag-ui` → `everruns-core::ag_ui`

Enable the matching core features when migrating imports. The A2A client is available through core's `a2a` feature; the hosted delegation capability remains in `everruns-capabilities`. Effectful integrations remain opt-in and no capability is removed.

`everruns-platform` leaves the workspace after its verified deprecated 0.39.0 release; hosted execution services use `everruns-capabilities`. The five runtime shims leave the workspace in the following release after this publication is verified. Their last published versions remain available and are not yanked.

## [0.39.0] - 2026-10-04

### What's Changed

- Scope private user memory to the session whose runtime is executing, while preserving owner access ([#4120](https://github.com/everruns/everruns/pull/4120)).
- Prefetch phase reads and preserve startup-event ordering, with events flushed before the phase completes ([#4143](https://github.com/everruns/everruns/pull/4143)).
- Show pending Slack installation issues with permission recovery guidance, fresh checks, and personal reminder snoozing ([#4134](https://github.com/everruns/everruns/pull/4134)). Health visibility follows current membership and agent-access policy.
- Resolve the turn's model and session-specific provider configuration while history loads, sharing concurrent setup reads ([#4145](https://github.com/everruns/everruns/pull/4145)).
- Add an optional Threads workspace beside permanent Chat, including conversation search, ongoing work, resolve/reopen, and a mobile drawer ([#4146](https://github.com/everruns/everruns/pull/4146)). Organization owners/admins opt in through Settings → Features; disabling it preserves conversations and URLs.
- Reduce the durable worker phase hand-off from five round trips to three, preserving completion and signal-drain fallbacks ([#4147](https://github.com/everruns/everruns/pull/4147)).
- Apply pre-tool hooks to client-side tools before they are dispatched, preserving approval and policy checks ([#4148](https://github.com/everruns/everruns/pull/4148)).
- Remove the misleading Chat share button and simplify permanent Chat navigation ([#4150](https://github.com/everruns/everruns/pull/4150), [#4153](https://github.com/everruns/everruns/pull/4153)).
- refactor(server): own control-plane records and hosted capabilities ([#4081](https://github.com/everruns/everruns/pull/4081)) by [@chaliy](https://github.com/chaliy)
- Distinguish side conversations beneath permanent Chat with a Side chats group, a clearer selected state, and visible keyboard focus ([#4157](https://github.com/everruns/everruns/pull/4157)).

Hosted capabilities now have a canonical SDK crate, `everruns-capabilities`. Persisted control-plane records and their lifecycle types live in `crates/server/`; library hosts use portable runtime definitions. HTTP API shapes and existing authorization and execution behavior are preserved.

### Upgrade notes

- Deploy the server and worker together. The worker now declares the runtime session through the private protocol's `acting_for_session_id`. A new server paired with an older worker denies that runtime access to private `/memory/user` until the worker is updated; this restriction fails closed and does not change the caller's identity.
- Run the standard server migration process before serving the new health endpoints. Migration 167 adds health issues and per-user reminders. Health remains available independently of notification delivery.
- Chat threads remain disabled until an organization opts in through Settings → Features.

### Crate Releases

All 43 published crates ship at the platform version 0.39.0.

`everruns-capabilities` is the canonical owner of hosted execution services and sandbox orchestration. `everruns-platform` ships its first deprecated forwarding release:

- `everruns-platform` → `everruns-capabilities`

Move hosted dependencies and imports to `everruns-capabilities`. Library hosts use portable `AgentDefinition`, `HarnessDefinition` and `ExecutionSession`; persisted management records remain server-owned. HTTP clients keep their existing API shapes. See the [SDK upgrade notes](https://github.com/everruns/everruns/blob/main/docs/framework/upgrade-notes.md).

The platform shim leaves the workspace in 0.40.0 after this release is verified. Its published 0.39.0 version remains available. No capability is removed and no shim version is yanked.

## [0.38.0] - 2026-10-03

### Highlights

- **Personal ChatGPT plan connections** - Self-hosted deployments can enable personal account sign-in and discover its available models; connections stay scoped to the signed-in user ([#4136](https://github.com/everruns/everruns/pull/4136)).
- **Stock subagents for custom hosts** - Library hosts can run the stock subagent and handoff tools through a store of portable runtime definitions, without constructing control-plane records ([#4078](https://github.com/everruns/everruns/pull/4078)).

### What's Changed

- feat(harness): add progressive foundation presets ([#4133](https://github.com/everruns/everruns/pull/4133)) by [@chaliy](https://github.com/chaliy)
- perf(worker): stop serializing every control-plane RPC behind one lock ([#4140](https://github.com/everruns/everruns/pull/4140)) by [@chaliy](https://github.com/chaliy)
- fix(ui): make permanent Chat a clear navigation entry ([#4141](https://github.com/everruns/everruns/pull/4141)) by [@chaliy](https://github.com/chaliy)
- feat(flags): name internal rollout and preserve SaaS opt-in ([#4137](https://github.com/everruns/everruns/pull/4137)) by [@chaliy](https://github.com/chaliy)
- test(server): enable wait workflow model ([#4139](https://github.com/everruns/everruns/pull/4139)) by [@chaliy](https://github.com/chaliy)
- feat(channels): add agent-controlled conversation messages ([#4126](https://github.com/everruns/everruns/pull/4126)) by [@chaliy](https://github.com/chaliy)

- feat(chatgpt): add personal plan connections and shared drivers ([#4136](https://github.com/everruns/everruns/pull/4136)) by [@chaliy](https://github.com/chaliy)
- perf(worker): skip history and model load in the phase setup turn context ([#4135](https://github.com/everruns/everruns/pull/4135)) by [@chaliy](https://github.com/chaliy)
- fix(chat): preserve history identity and enable wait simulator ([#4127](https://github.com/everruns/everruns/pull/4127)) by [@chaliy](https://github.com/chaliy)
- fix(chat): route agent testing through Playground ([#4129](https://github.com/everruns/everruns/pull/4129)) by [@chaliy](https://github.com/chaliy)
- refactor(channels): rename agent endpoints to channels ([#4118](https://github.com/everruns/everruns/pull/4118)) by [@chaliy](https://github.com/chaliy)
- feat(ui): show each harness purpose in the picker ([#4125](https://github.com/everruns/everruns/pull/4125)) by [@chaliy](https://github.com/chaliy)
- test(workflow): bind wait-response fixture to llmsim ([#4128](https://github.com/everruns/everruns/pull/4128)) by [@chaliy](https://github.com/chaliy)
- feat(ui): show Playground chats as dense grouped rows ([#4130](https://github.com/everruns/everruns/pull/4130)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): phrase hosted stores in runtime values ([#4078](https://github.com/everruns/everruns/pull/4078)) by [@chaliy](https://github.com/chaliy)
- feat(chat): manage platform conversations with a built-in Agent ([#4121](https://github.com/everruns/everruns/pull/4121)) by [@chaliy](https://github.com/chaliy)
- feat(flags): add rollout grades and org defaults ([#4115](https://github.com/everruns/everruns/pull/4115)) by [@chaliy](https://github.com/chaliy)
- feat(slack): filter unmentioned messages by agent purpose ([#4116](https://github.com/everruns/everruns/pull/4116)) by [@chaliy](https://github.com/chaliy)
- perf(worker): memoize session, harness, and agent reads during phase setup ([#4124](https://github.com/everruns/everruns/pull/4124)) by [@chaliy](https://github.com/chaliy)
- fix(playground): shorten list creation button label ([#4123](https://github.com/everruns/everruns/pull/4123)) by [@chaliy](https://github.com/chaliy)
- ci: run paid provider tests nightly or on relevant changes ([#4122](https://github.com/everruns/everruns/pull/4122)) by [@chaliy](https://github.com/chaliy)

### Upgrade notes

- Feature values `FEATURE_*=preview` must become `internal`; old feature values fail closed. The separate deployment grade `preview` remains valid. Existing SaaS boolean overrides need the documented adoption/off migration when adopting the grade engine.
- Agent-controlled channel messages use `channel_post_message`. Stored `report_progress_only` settings normalize to `tool_only`; external hosts using the previous reporting adapter must implement the channel sender contract.
- Conversation is the new platform harness default. Existing agents inheriting Generic are pinned to their prior harness; Generic remains available. Custom harnesses colliding with new built-in names retain their definitions and move to documented custom slugs.

See the [SDK and platform upgrade notes](https://github.com/everruns/everruns/blob/v0.38.0/docs/framework/upgrade-notes.md).

### Crate Releases

All 42 published crates ship at the platform version 0.38.0.

Retired after their deprecated 0.37.0 forwarding release:

- `everruns-provider` → `everruns-contracts`
- `everruns-capability` → `everruns-contracts::capability`
- `everruns-model-profiles` → `everruns-contracts::model_profile_data`

Published 0.37.0 shims remain available; no capability is removed. Custom `PlatformStore` implementations now return `AgentDefinition`, an inheritance-resolved `HarnessDefinition`, and `ExecutionSession`. See the [SDK upgrade notes](https://github.com/everruns/everruns/blob/main/docs/framework/upgrade-notes.md).

## [0.37.0] - 2026-10-03

### Highlights

- **Approval history in context** - Chats show approval requests and recorded consent; organization admins and owners can filter existing spoken-consent audit history ([#4110](https://github.com/everruns/everruns/pull/4110)).
- **Agent channels at a glance** - Compact agent cards show transport and live, draft or disabled status, with links to Integrations ([#4109](https://github.com/everruns/everruns/pull/4109)).
- **Navigation keeps your place** - Sidebar selection updates as navigation starts, and agent tabs survive refresh through their URL ([#4108](https://github.com/everruns/everruns/pull/4108), [#4111](https://github.com/everruns/everruns/pull/4111)).
- **Slack installation returns to setup** - Valid OAuth callbacks return to the owning agent's endpoint editor; invalid callbacks use the agents page ([#4107](https://github.com/everruns/everruns/pull/4107)).

### What's Changed

- feat(ui): combine Slack setup and inline configuration ([#4114](https://github.com/everruns/everruns/pull/4114)) by [@chaliy](https://github.com/chaliy)
- fix(slack): restore reactions with exact message references ([#4119](https://github.com/everruns/everruns/pull/4119)) by [@chaliy](https://github.com/chaliy)
- fix(playground): align chat navigation and remove feature gating ([#4117](https://github.com/everruns/everruns/pull/4117)) by [@chaliy](https://github.com/chaliy)

- style(ui): refine shared entity overview hierarchy ([#4112](https://github.com/everruns/everruns/pull/4112)) by [@chaliy](https://github.com/chaliy)
- feat(ui): surface approval history in chat and audit views ([#4110](https://github.com/everruns/everruns/pull/4110)) by [@chaliy](https://github.com/chaliy)
- fix(slack): return OAuth callbacks to the agent endpoint editor ([#4107](https://github.com/everruns/everruns/pull/4107)) by [@chaliy](https://github.com/chaliy)
- fix(ui): update the sidebar as soon as navigation starts ([#4108](https://github.com/everruns/everruns/pull/4108)) by [@chaliy](https://github.com/chaliy)
- feat(ui): show channels on compact agent cards ([#4109](https://github.com/everruns/everruns/pull/4109)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep the selected agent tab in the URL ([#4111](https://github.com/everruns/everruns/pull/4111)) by [@chaliy](https://github.com/chaliy)
- refactor(contracts): centralize shared runtime contracts ([#4077](https://github.com/everruns/everruns/pull/4077)) by [@chaliy](https://github.com/chaliy)

[Approval history view](https://github.com/user-attachments/assets/6db44b0c-00c7-4317-a5c1-e9f8431a5b62)

![Agent cards show channels](https://github.com/user-attachments/assets/f04d406b-87c7-48a8-8bf6-e0a404e2d60b)

[Navigation loading state](https://github.com/user-attachments/assets/de32617c-995d-40ca-a1d5-2b18652fe1cd) · [Agent tab after refresh](https://github.com/user-attachments/assets/fb561c42-dbc1-46dc-b7e8-3b98304b2b0b) · [Slack callback opens setup](https://github.com/user-attachments/assets/5bf41078-f4f6-4977-8c4b-23c8484ebed8)

Existing Slack installations must reconnect and approve `reactions:write` to use reaction tools.

### Crate Releases

All 45 published crates ship at the platform version 0.37.0.

Provider, capability and model-profile APIs now share `everruns-contracts`, giving custom hosts one contract crate. The following packages ship their first deprecated forwarding release:

- `everruns-provider` → `everruns-contracts`
- `everruns-capability` → `everruns-contracts::capability`
- `everruns-model-profiles` → `everruns-contracts::model_profile_data`

Migrate dependencies and imports to the canonical crate. The three shims leave the workspace in 0.38.0; their published 0.37.0 versions remain available. No provider, tool, capability or model profile is removed.

## [0.36.0] - 2026-10-03

### Highlights

- **Choose an Agent Environment** - Author named Bashkit or Daytona profiles and select the profile when starting a Chat or Playground session.
- **Slack installation repair** - Add to Slack works for draft endpoints, requests declared bot scopes, and shows compact errors with retry.
- **Session storage permissions** - Listing stored values or secret names requires session view; denied callers receive no private data.

### What's Changed

- fix(sessions): require session view to list storage ([#4099](https://github.com/everruns/everruns/pull/4099)) by [@chaliy](https://github.com/chaliy)

- chore(models): prefer GPT-6.1 Sol over GPT-6 Sol ([#4100](https://github.com/everruns/everruns/pull/4100)) by [@chaliy](https://github.com/chaliy)
- perf(release): poll exact sparse-index artifact visibility ([#4101](https://github.com/everruns/everruns/pull/4101)) by [@chaliy](https://github.com/chaliy)
- feat(ui): manage and select agent environments ([#4098](https://github.com/everruns/everruns/pull/4098)) by [@chaliy](https://github.com/chaliy)
- fix(slack): repair app installation and compact error handling ([#4075](https://github.com/everruns/everruns/pull/4075)) by [@chaliy](https://github.com/chaliy)
- refactor(drivers): retire vendor shim crates ([#4072](https://github.com/everruns/everruns/pull/4072)) by [@chaliy](https://github.com/chaliy)

![Compact Slack installation errors](https://github.com/user-attachments/assets/115d69b1-e0d3-4596-928b-bab3dff71d10)

### Crate Releases

All 44 published crates ship at the platform version 0.36.0.

Retired after their deprecated 0.35.0 forwarding release:

- `everruns-anthropic` → `everruns-drivers` (`anthropic`)
- `everruns-bedrock` → `everruns-drivers` (`bedrock`)
- `everruns-fireworks` → `everruns-drivers` (`fireworks`)
- `everruns-gemini` → `everruns-drivers` (`gemini`)
- `everruns-mai` → `everruns-drivers` (`mai`)
- `everruns-meta` → `everruns-drivers` (`meta`)
- `everruns-openai` → `everruns-drivers` (`openai`)
- `everruns-openrouter` → `everruns-drivers` (`openrouter`)

Published 0.35.0 shims remain available; no capability is removed.

## [0.35.0] - 2026-10-03

### Highlights

- **Safer sandbox tools** - HTTP egress fails closed on empty DNS pins, and forged session secrets cannot redirect Docker tools ([#4058](https://github.com/everruns/everruns/pull/4058), [#4061](https://github.com/everruns/everruns/pull/4061)).
- **Interactive questions in chat** - AskUser runs through interactive turns so agents can ask for input while working ([#4044](https://github.com/everruns/everruns/pull/4044)).
- **Platform Chat for every organization** - the shell-powered Platform Chat harness becomes the default for every organization ([#4060](https://github.com/everruns/everruns/pull/4060)).

### What's Changed

- test(docs): check docs catalogs and code snippets against the code ([#4028](https://github.com/everruns/everruns/pull/4028)) by [@chaliy](https://github.com/chaliy)
- docs: consolidate duplicate pages (194 → 170) ([#4029](https://github.com/everruns/everruns/pull/4029)) by [@chaliy](https://github.com/chaliy)
- ci(release): retry crates.io network failures in crate publishing ([#4031](https://github.com/everruns/everruns/pull/4031)) by [@chaliy](https://github.com/chaliy)
- fix(provider): send the output cap under the field name the endpoint accepts ([#4032](https://github.com/everruns/everruns/pull/4032)) by [@chaliy](https://github.com/chaliy)
- docs: add missing capability and Framework pages, and six new diagrams ([#4033](https://github.com/everruns/everruns/pull/4033)) by [@chaliy](https://github.com/chaliy)
- fix(scripts): exclude commits already on main from pre-push range ([#4004](https://github.com/everruns/everruns/pull/4004)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): record passing Agents API live conformance ([#4005](https://github.com/everruns/everruns/pull/4005)) by [@chaliy](https://github.com/chaliy)
- fix(harnesses): point Data Analyst and memory seed agents at /memory/agent ([#4034](https://github.com/everruns/everruns/pull/4034)) by [@chaliy](https://github.com/chaliy)
- feat(host): seed a fresh Agents API session from the Everruns record ([#4007](https://github.com/everruns/everruns/pull/4007)) by [@chaliy](https://github.com/chaliy)
- ci(release): check the version and publish set before a release spends them ([#4030](https://github.com/everruns/everruns/pull/4030)) by [@chaliy](https://github.com/chaliy)
- docs: wrap long code lines and tighten code block styling ([#4036](https://github.com/everruns/everruns/pull/4036)) by [@chaliy](https://github.com/chaliy)
- refactor(drivers): fold vendor driver crates into everruns-drivers ([#4035](https://github.com/everruns/everruns/pull/4035)) by [@chaliy](https://github.com/chaliy)
- ci(release): audit release provenance and retry a failed publish once ([#4037](https://github.com/everruns/everruns/pull/4037)) by [@chaliy](https://github.com/chaliy)
- feat(ui): keep the chat work log folded while the agent works ([#4039](https://github.com/everruns/everruns/pull/4039)) by [@chaliy](https://github.com/chaliy)
- fix(slack): send tooling.tokens.rotate arguments as a form body ([#4038](https://github.com/everruns/everruns/pull/4038)) by [@chaliy](https://github.com/chaliy)
- perf(ui): keep chat work logs cheap with thousands of tool calls ([#4040](https://github.com/everruns/everruns/pull/4040)) by [@chaliy](https://github.com/chaliy)
- test(slack): live contract check that Slack reads the config refresh token ([#4041](https://github.com/everruns/everruns/pull/4041)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): specify the target crate layout and migration order ([#4042](https://github.com/everruns/everruns/pull/4042)) by [@chaliy](https://github.com/chaliy)
- fix(ui): balance toolbar control heights across action rows ([#4045](https://github.com/everruns/everruns/pull/4045)) by [@chaliy](https://github.com/chaliy)
- perf(worker): wake idle workers on new tasks and log per-turn latency ([#4046](https://github.com/everruns/everruns/pull/4046)) by [@chaliy](https://github.com/chaliy)
- fix(chat): wire AskUser through interactive turns ([#4044](https://github.com/everruns/everruns/pull/4044)) by [@chaliy](https://github.com/chaliy)
- chore(ag-ui): complete protocol migration guidance ([#4047](https://github.com/everruns/everruns/pull/4047)) by [@chaliy](https://github.com/chaliy)
- fix(builtins): strip degenerate time and facts echoes from work logs ([#4043](https://github.com/everruns/everruns/pull/4043)) by [@chaliy](https://github.com/chaliy)
- fix(provider): force sequential tool use for Anthropic computer toolset ([#4048](https://github.com/everruns/everruns/pull/4048)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump astro from 7.3.2 to 7.3.5 in /apps/docs ([#4050](https://github.com/everruns/everruns/pull/4050)) by [@dependabot](https://github.com/dependabot)
- chore(deps-dev): bump jest from 30.5.1 to 30.5.2 in /apps/ui ([#4056](https://github.com/everruns/everruns/pull/4056)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump @tanstack/react-query from 5.102.8 to 5.104.0 in /apps/ui ([#4054](https://github.com/everruns/everruns/pull/4054)) by [@dependabot](https://github.com/dependabot)
- fix(host): identify provider MCP calls as hosted work ([#4059](https://github.com/everruns/everruns/pull/4059)) by [@chaliy](https://github.com/chaliy)
- chore(deps-dev): bump @types/node from 25.9.4 to 26.6.3 in /apps/ui ([#4053](https://github.com/everruns/everruns/pull/4053)) by [@dependabot](https://github.com/dependabot)
- fix(sandbox): block forged session secrets from redirecting Docker tools ([#4061](https://github.com/everruns/everruns/pull/4061)) by [@chaliy](https://github.com/chaliy)
- fix(bashkit): fail closed on empty HTTP egress DNS pins ([#4058](https://github.com/everruns/everruns/pull/4058)) by [@chaliy](https://github.com/chaliy)
- fix(preview): include inherited harness tools and session features ([#4055](https://github.com/everruns/everruns/pull/4055)) by [@chaliy](https://github.com/chaliy)
- fix(openai): normalize hosted tool-search namespaces — Fixes EVE-1164 ([#4052](https://github.com/everruns/everruns/pull/4052)) by [@chaliy](https://github.com/chaliy)
- feat(chat): reveal AskUser shortcuts while holding Command ([#4062](https://github.com/everruns/everruns/pull/4062)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump pinned transitive deps to patched versions ([#4063](https://github.com/everruns/everruns/pull/4063)) by [@chaliy](https://github.com/chaliy)
- fix(computer-use): drop hard per-call approval gate, soft approvals only ([#4064](https://github.com/everruns/everruns/pull/4064)) by [@chaliy](https://github.com/chaliy)
- feat(ui): start test chat from agent page masthead ([#4049](https://github.com/everruns/everruns/pull/4049)) by [@chaliy](https://github.com/chaliy)
- chore(deepsec): upgrade and configure Codex scanning ([#4071](https://github.com/everruns/everruns/pull/4071)) by [@chaliy](https://github.com/chaliy)
- feat(chat): promote shell-based Platform Chat for every organization ([#4060](https://github.com/everruns/everruns/pull/4060)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): retarget flaky GPT-5.4 tool_search cases to Terra ([#4070](https://github.com/everruns/everruns/pull/4070)) by [@chaliy](https://github.com/chaliy)
- fix(host): enforce Agents API provider tool policy ([#4067](https://github.com/everruns/everruns/pull/4067)) by [@chaliy](https://github.com/chaliy)
- fix(platform): enforce runtime network policy for A2A delegation ([#4068](https://github.com/everruns/everruns/pull/4068)) by [@chaliy](https://github.com/chaliy)

- test(host): verify Agents API provider tool boundary ([#4074](https://github.com/everruns/everruns/pull/4074)) by [@chaliy](https://github.com/chaliy)
- fix(provider): describe deferred tool search namespaces ([#4073](https://github.com/everruns/everruns/pull/4073)) by [@chaliy](https://github.com/chaliy)

- chore(deps): bump @astrojs/starlight from 0.41.7 to 0.42.4 in /apps/docs ([#4051](https://github.com/everruns/everruns/pull/4051)) by [@dependabot](https://github.com/dependabot)
- feat(playground): add shared agent testing conversations ([#4076](https://github.com/everruns/everruns/pull/4076)) by [@chaliy](https://github.com/chaliy)

- feat(environments): persist physical sandbox incarnations ([#4079](https://github.com/everruns/everruns/pull/4079)) by [@chaliy](https://github.com/chaliy)

- fix(ci): stabilize live-model tests and pin cargo-binstall ([#4080](https://github.com/everruns/everruns/pull/4080)) by [@chaliy](https://github.com/chaliy)
- fix(auth): bind runtime identities to verifier authority ([#4017](https://github.com/everruns/everruns/pull/4017)) by [@chaliy](https://github.com/chaliy)

- chore(deps): bump gloo-timers from 0.3.0 to 0.4.0 in the cargo group ([#4057](https://github.com/everruns/everruns/pull/4057)) by [@dependabot](https://github.com/dependabot)
- test(voice): prove cross-org session ids are rejected before writes ([#4082](https://github.com/everruns/everruns/pull/4082)) by [@chaliy](https://github.com/chaliy)
- fix(auth): revoke anonymous PATs when leaving AUTH_MODE=none ([#4066](https://github.com/everruns/everruns/pull/4066)) by [@chaliy](https://github.com/chaliy)
- fix(workspaces): protect private user memory on workspace file routes ([#4085](https://github.com/everruns/everruns/pull/4085)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): scroll off-screen elements into view before clicking ([#4087](https://github.com/everruns/everruns/pull/4087)) by [@chaliy](https://github.com/chaliy)
- fix(host): gate executable read-only shell options ([cbd8e2aa](https://github.com/everruns/everruns/commit/cbd8e2aaf60085bcaad51700de39861540a27970)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): authorize URL consent against session owner and policy ([#4088](https://github.com/everruns/everruns/pull/4088)) by [@chaliy](https://github.com/chaliy)
- fix(image): route image-provider requests through guarded egress ([#4089](https://github.com/everruns/everruns/pull/4089)) by [@chaliy](https://github.com/chaliy)
- feat(environments): add versioned execution profiles ([#4086](https://github.com/everruns/everruns/pull/4086)) by [@chaliy](https://github.com/chaliy)
- fix(ag-ui): apply anonymous lock and token to inline anonymous auth ([#4091](https://github.com/everruns/everruns/pull/4091)) by [@chaliy](https://github.com/chaliy)
- fix(endpoints): require dangerous permission to alter live endpoint exposure ([#4092](https://github.com/everruns/everruns/pull/4092)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): retry transient transport errors in tool_search live cases ([#4093](https://github.com/everruns/everruns/pull/4093)) by [@chaliy](https://github.com/chaliy)
- fix(memory): validate and pin DNS at Git fetch time ([#4094](https://github.com/everruns/everruns/pull/4094)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): apply session permission policy to schedule routes ([#4095](https://github.com/everruns/everruns/pull/4095)) by [@chaliy](https://github.com/chaliy)
- test(drivers): close mock connections in wire tests to stop cross-test reuse ([#4096](https://github.com/everruns/everruns/pull/4096)) by [@chaliy](https://github.com/chaliy)
- feat(environments): unify sandbox tools and recovery ([#4090](https://github.com/everruns/everruns/pull/4090)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All 52 published crates ship at the platform version 0.35.0.

- **One crate for all LLM drivers.** `everruns-anthropic`, `everruns-bedrock`,
  `everruns-fireworks`, `everruns-gemini`, `everruns-mai`, `everruns-meta`,
  `everruns-openai`, and `everruns-openrouter` moved into `everruns-drivers` as
  modules, one feature per vendor. This release publishes each old crate once
  more as a deprecated shim that re-exports its module; the next release removes
  them. To migrate, replace the dependency with
  `everruns-drivers = { version = "...", features = ["openai"] }` and
  `everruns_openai::X` with `everruns_drivers::openai::X`. Bedrock's
  `default-credentials` feature is now `bedrock-default-credentials`. The
  `everruns` facade keeps its vendor features and re-exports the crate as
  `everruns::drivers`.

## [0.34.2] - 2026-10-02

### Highlights

- **Execution kernel in a JavaScript isolate** - the engine's execution kernel runs inside a JavaScript isolate, with a celld engine cell ([#4024](https://github.com/everruns/everruns/pull/4024))
- **Durable serve apps on celld** - new `everruns-serve-celld` hosting target snapshots and restores a serve app across process and node loss ([#4019](https://github.com/everruns/everruns/pull/4019))
- **Workers AI model discovery** - the Cloudflare driver lists Workers AI models, and Chat Completions streams keep tokens sent as JSON numbers ([#4021](https://github.com/everruns/everruns/pull/4021))

### What's Changed

- fix(release): create every crate tag up front in one atomic push, and never finish a platform version from a commit other than the one its tags name ([#4027](https://github.com/everruns/everruns/pull/4027)) by [@chaliy](https://github.com/chaliy)
- docs: organize around Framework, self-hosted and Everruns Cloud ([#4026](https://github.com/everruns/everruns/pull/4026)) by [@chaliy](https://github.com/chaliy)
- feat(engine): run the execution kernel in a JavaScript isolate, with a celld engine cell ([#4024](https://github.com/everruns/everruns/pull/4024)) by [@chaliy](https://github.com/chaliy)
- fix(compose): working server healthcheck and a quickstart smoke job ([#4025](https://github.com/everruns/everruns/pull/4025)) by [@chaliy](https://github.com/chaliy)
- feat(drivers): Workers AI model discovery on Cloudflare, and a dropped numeric stream token ([#4021](https://github.com/everruns/everruns/pull/4021)) by [@chaliy](https://github.com/chaliy)
- feat(a2a): framework delegation without the hosted flag, plus A2A docs ([#4023](https://github.com/everruns/everruns/pull/4023)) by [@chaliy](https://github.com/chaliy)
- feat(serve-celld): run a serve app durably on celld ([#4019](https://github.com/everruns/everruns/pull/4019)) by [@chaliy](https://github.com/chaliy)
- fix(docs): correct onboarding, reference, and guide pages that drifted from the code ([#4022](https://github.com/everruns/everruns/pull/4022)) by [@chaliy](https://github.com/chaliy)
- fix(everruns): AG-UI threads keep a parked turn alive between runs ([#4020](https://github.com/everruns/everruns/pull/4020)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.34.2. First published this release: `everruns-serve-agentcore`, `everruns-serve-celld`.

The 0.34.1 cascade did not finish from one commit. Two pushes that changed `.github/workflows/` landed mid-cascade, after which GitHub refused the controller's next tag push, and Crate Release runs triggered by later pushes to `main` published the rest from their own commits: 30 crates are from the 0.34.1 commit, 16 from #4019's, and `everruns` from #4024's. `everruns-integrations-catalog`, `everruns-turbopuffer` and `everruns-serve` never reached 0.34.1. 0.34.2 republishes every crate from one commit.

## [0.34.1] - 2026-10-02

### What's Changed

- fix(release): order versioned dev-dependencies in the crate publish cascade, and check the order against packaged manifests in CI and before tagging ([#4018](https://github.com/everruns/everruns/pull/4018)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.34.1.

The 0.34.0 crate cascade halted after `everruns-capability` and `everruns-cli-contract`: `everruns-durable` was ordered ahead of `everruns-core`, which it dev-depends on, and could not package. 0.34.1 carries the same source as 0.34.0 plus the ordering fix, and publishes every crate. First published this release: `everruns-ag-ui`, `everruns-drivers`, `everruns-durable`, `everruns-serve-agentcore`.

## [0.34.0] - 2026-10-02

### Highlights

- **AG-UI 1.0** - A new `everruns-ag-ui` crate carries the AG-UI 1.0 wire types ([#3964](https://github.com/everruns/everruns/pull/3964)), and the AG-UI endpoint moves to protocol 1.0 with interrupts, resume, token usage, frontend tools, subagents and run metadata ([#3965](https://github.com/everruns/everruns/pull/3965), [#3967](https://github.com/everruns/everruns/pull/3967), [#3972](https://github.com/everruns/everruns/pull/3972), [#3979](https://github.com/everruns/everruns/pull/3979)). Any framework session serves AG-UI behind the `ag-ui` feature, with a durable thread store and a ready-made axum handler ([#3976](https://github.com/everruns/everruns/pull/3976), [#3998](https://github.com/everruns/everruns/pull/3998), [#4000](https://github.com/everruns/everruns/pull/4000)), `everruns-serve` exposes an AG-UI channel ([#3978](https://github.com/everruns/everruns/pull/3978)), and a consumer pipeline and SSE client ship with an upstream conformance corpus ([#3982](https://github.com/everruns/everruns/pull/3982)).
- **A2A 1.0** - The A2A endpoint speaks A2A 1.0 and returns task results ([#3999](https://github.com/everruns/everruns/pull/3999)), with ListTasks, SubscribeToTask ([#4010](https://github.com/everruns/everruns/pull/4010)) and push notifications ([#4013](https://github.com/everruns/everruns/pull/4013)); `everruns-serve` serves every agent over A2A behind an `a2a` feature ([#4014](https://github.com/everruns/everruns/pull/4014)).
- **Amazon Bedrock AgentCore hosting** - The new `everruns-serve-agentcore` crate hosts agents on AgentCore Runtime, with Bedrock through the execution role, WebSocket transport and durable approvals ([#3990](https://github.com/everruns/everruns/pull/3990), [#4012](https://github.com/everruns/everruns/pull/4012)).
- **OpenAI Agents API backend** - An opt-in durable OpenAI Agents API backend ([#3957](https://github.com/everruns/everruns/pull/3957)) projects events, usage and cost ([#3961](https://github.com/everruns/everruns/pull/3961)), supports session lifecycle and portability ([#3963](https://github.com/everruns/everruns/pull/3963)), and enforces Everruns policy at tool boundaries ([#3959](https://github.com/everruns/everruns/pull/3959)).
- **Native computer use with hard approval** - Native OpenAI and Anthropic computer tools run behind a hard tool-approval gate ([#3968](https://github.com/everruns/everruns/pull/3968), [#3956](https://github.com/everruns/everruns/pull/3956)).
- **Slack workspaces per organization** - Organizations connect Slack workspaces and pick one per agent ([#3977](https://github.com/everruns/everruns/pull/3977)).
- **Agent version pinning** - Endpoints and triggers can pin a specific agent version ([#3975](https://github.com/everruns/everruns/pull/3975)).
- **More ways to reach models** - Cloudflare and Vercel AI Gateway drivers ([#3996](https://github.com/everruns/everruns/pull/3996)), an opt-in Responses WebSocket transport for OpenAI ([#3981](https://github.com/everruns/everruns/pull/3981)), and OpenAI background responses that re-attach after a worker restart ([#3969](https://github.com/everruns/everruns/pull/3969)).
- **GitHub and MCP triggers** - PR reviewer and security scanner templates on the GitHub App ([#3980](https://github.com/everruns/everruns/pull/3980)), and agents that wake on inbound MCP events ([#3970](https://github.com/everruns/everruns/pull/3970)).
- **`everruns-durable` on crates.io** - The durable workflow engine fires timers, runs child workflows and ships with a bundled PostgreSQL schema ([#3994](https://github.com/everruns/everruns/pull/3994), [#4008](https://github.com/everruns/everruns/pull/4008)).

### What's Changed

- feat(drivers): Cloudflare and Vercel AI Gateway drivers ([#3996](https://github.com/everruns/everruns/pull/3996)) by [@chaliy](https://github.com/chaliy)
- docs(serve-agentcore): SigV4-signed /ws client, verified against a live runtime ([#4015](https://github.com/everruns/everruns/pull/4015)) by [@chaliy](https://github.com/chaliy)
- feat(serve): serve every agent over A2A 1.0 behind an a2a feature ([#4014](https://github.com/everruns/everruns/pull/4014)) by [@chaliy](https://github.com/chaliy)
- feat(serve-agentcore): Bedrock via execution role, /ws, durable approvals, live-tested on AgentCore ([#4012](https://github.com/everruns/everruns/pull/4012)) by [@chaliy](https://github.com/chaliy)
- feat(a2a): push notifications on the A2A endpoint ([#4013](https://github.com/everruns/everruns/pull/4013)) by [@chaliy](https://github.com/chaliy)
- refactor(durable): remove agent-turn semantics from the generic engine ([#4011](https://github.com/everruns/everruns/pull/4011)) by [@chaliy](https://github.com/chaliy)
- feat(a2a): ListTasks, SubscribeToTask, and TaskNotCancelable on the A2A endpoint ([#4010](https://github.com/everruns/everruns/pull/4010)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump A2A SDK crates to a2a-lf 0.4, a2a-client-lf 0.2, a2a-server-lf 0.5 ([#4009](https://github.com/everruns/everruns/pull/4009)) by [@chaliy](https://github.com/chaliy)
- feat(durable): prepare everruns-durable for crates.io ([#4008](https://github.com/everruns/everruns/pull/4008)) by [@chaliy](https://github.com/chaliy)
- refactor(server): move endpoint runtime to agent_endpoints domain ([#4006](https://github.com/everruns/everruns/pull/4006)) by [@chaliy](https://github.com/chaliy)
- refactor(server): endpoint names for agent_endpoints storage layer ([#4003](https://github.com/everruns/everruns/pull/4003)) by [@chaliy](https://github.com/chaliy)
- refactor(durable): split WorkflowEventStore into focused traits ([#4002](https://github.com/everruns/everruns/pull/4002)) by [@chaliy](https://github.com/chaliy)
- feat(everruns): ready-made axum AG-UI handler behind ag-ui-axum ([#4000](https://github.com/everruns/everruns/pull/4000)) by [@chaliy](https://github.com/chaliy)
- feat(server): speak A2A 1.0 on the A2A endpoint and return task results ([#3999](https://github.com/everruns/everruns/pull/3999)) by [@chaliy](https://github.com/chaliy)
- feat(everruns): durable AG-UI thread store and history seeding ([#3998](https://github.com/everruns/everruns/pull/3998)) by [@chaliy](https://github.com/chaliy)
- fix(server): serve A2A and other canonical endpoint routes for API-created endpoints ([#3993](https://github.com/everruns/everruns/pull/3993)) by [@chaliy](https://github.com/chaliy)
- chore(durable): record the first CI bench baseline ([#3997](https://github.com/everruns/everruns/pull/3997)) by [@chaliy](https://github.com/chaliy)
- feat(everruns): frontend tools on Session::ag_ui ([#3995](https://github.com/everruns/everruns/pull/3995)) by [@chaliy](https://github.com/chaliy)
- feat(durable): fire timers and run child workflows ([#3994](https://github.com/everruns/everruns/pull/3994)) by [@chaliy](https://github.com/chaliy)
- feat(serve): everruns-serve-agentcore hosting target for AgentCore Runtime ([#3990](https://github.com/everruns/everruns/pull/3990)) by [@chaliy](https://github.com/chaliy)
- refactor(server): endpoint/trigger names for App-era columns ([#3992](https://github.com/everruns/everruns/pull/3992)) by [@chaliy](https://github.com/chaliy)
- fix(provider): retry expired response continuations ([#3991](https://github.com/everruns/everruns/pull/3991)) by [@chaliy](https://github.com/chaliy)
- ci(durable): run benches weekly against a baseline and smoke them on every PR ([#3988](https://github.com/everruns/everruns/pull/3988)) by [@chaliy](https://github.com/chaliy)
- feat(everruns): trusted per-run instructions for Session::ag_ui ([#3989](https://github.com/everruns/everruns/pull/3989)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): endpoint-oriented names for App-era endpoint types ([#3987](https://github.com/everruns/everruns/pull/3987)) by [@chaliy](https://github.com/chaliy)
- refactor(server): endpoint_ingress, endpoint_auth; drop App-era aliases ([#3986](https://github.com/everruns/everruns/pull/3986)) by [@chaliy](https://github.com/chaliy)
- fix(durable): make the in-memory store behave like PostgreSQL ([#3983](https://github.com/everruns/everruns/pull/3983)) by [@chaliy](https://github.com/chaliy)
- feat(everruns): Anthropic and Gemini provider features on the facade ([#3985](https://github.com/everruns/everruns/pull/3985)) by [@chaliy](https://github.com/chaliy)
- feat(platform): ag_ui_delegation capability ([#3984](https://github.com/everruns/everruns/pull/3984)) by [@chaliy](https://github.com/chaliy)
- feat(provider): opt-in Responses WebSocket transport for OpenAI ([#3981](https://github.com/everruns/everruns/pull/3981)) by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): consumer pipeline, SSE client and upstream conformance corpus ([#3982](https://github.com/everruns/everruns/pull/3982)) by [@chaliy](https://github.com/chaliy)
- feat(agents): PR reviewer and security scanner templates on the GitHub App ([#3980](https://github.com/everruns/everruns/pull/3980)) by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): subagents, run metadata and capabilities on the AG-UI endpoint ([#3979](https://github.com/everruns/everruns/pull/3979)) by [@chaliy](https://github.com/chaliy)
- feat(serve): AG-UI channel at /v1/e/{agent}/ag-ui behind the ag-ui feature ([#3978](https://github.com/everruns/everruns/pull/3978)) by [@chaliy](https://github.com/chaliy)
- feat(slack): connect Slack workspaces per org, pick one per agent ([#3977](https://github.com/everruns/everruns/pull/3977)) by [@chaliy](https://github.com/chaliy)
- feat(everruns): serve AG-UI 1.0 from any session behind the ag-ui feature ([#3976](https://github.com/everruns/everruns/pull/3976)) by [@chaliy](https://github.com/chaliy)
- feat(agent-versions): pin an agent version per endpoint and trigger ([#3975](https://github.com/everruns/everruns/pull/3975)) by [@chaliy](https://github.com/chaliy)
- fix(durable): replay applies follow-up actions; README, runnable docs, tests, working benches ([#3974](https://github.com/everruns/everruns/pull/3974)) by [@chaliy](https://github.com/chaliy)
- test(browserless): scrape example.com title now that its h1 is gone ([#3973](https://github.com/everruns/everruns/pull/3973)) by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): frontend tools on the AG-UI endpoint ([#3972](https://github.com/everruns/everruns/pull/3972)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): reconcile late Agents API turn usage (EVE-1145) ([#3971](https://github.com/everruns/everruns/pull/3971)) by [@chaliy](https://github.com/chaliy)
- feat(triggers): wake agents on inbound MCP events (EVE-1121) ([#3970](https://github.com/everruns/everruns/pull/3970)) by [@chaliy](https://github.com/chaliy)
- feat(computer-use): native OpenAI and Anthropic computer tools with hard approval (EVE-1133) ([#3968](https://github.com/everruns/everruns/pull/3968)) by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): interrupts, resume and token usage on the AG-UI endpoint ([#3967](https://github.com/everruns/everruns/pull/3967)) by [@chaliy](https://github.com/chaliy)
- feat(provider): re-attach OpenAI background responses after a worker restart (EVE-1134) ([#3969](https://github.com/everruns/everruns/pull/3969)) by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): move the AG-UI endpoint to protocol 1.0 ([#3965](https://github.com/everruns/everruns/pull/3965)) by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): add everruns-ag-ui crate with AG-UI 1.0 wire types ([#3964](https://github.com/everruns/everruns/pull/3964)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): Agents API session lifecycle and portability ([#3963](https://github.com/everruns/everruns/pull/3963)) by [@chaliy](https://github.com/chaliy)
- chore(sprites): mark the Sprites integration experimental ([#3951](https://github.com/everruns/everruns/pull/3951)) by [@chaliy](https://github.com/chaliy)
- refactor(server): endpoint names for api, a2a and webhook modules ([#3962](https://github.com/everruns/everruns/pull/3962)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): project Agents API events, usage and cost ([#3961](https://github.com/everruns/everruns/pull/3961)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): endpoint-oriented names for App-era endpoint types ([#3960](https://github.com/everruns/everruns/pull/3960)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): enforce Everruns policy at Agents API tool boundaries ([#3959](https://github.com/everruns/everruns/pull/3959)) by [@chaliy](https://github.com/chaliy)
- fix(session-storage): reserve MCP elicitation keys from kv_store ([#3958](https://github.com/everruns/everruns/pull/3958)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): durable opt-in OpenAI Agents API backend ([#3957](https://github.com/everruns/everruns/pull/3957)) by [@chaliy](https://github.com/chaliy)
- feat(approvals): hard tool-approval gate for hosted sessions ([#3956](https://github.com/everruns/everruns/pull/3956)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): log expected Platform Chat starter conflict at debug ([#3955](https://github.com/everruns/everruns/pull/3955)) by [@chaliy](https://github.com/chaliy)
- fix(tests): pin live thinking model to served Sonnet 4.6 id ([#3954](https://github.com/everruns/everruns/pull/3954)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.34.0.

First published this release: `everruns-ag-ui`, `everruns-drivers`, `everruns-durable`, `everruns-serve-agentcore`.

## [0.33.0] - 2026-10-01

### Highlights

- **GitHub pull request triggers and per-agent GitHub Apps** - Agents connect their own GitHub App by clicks and act on pull requests, with PR triggers, a Connect GitHub card, PR tools, and a PR summarizer guide ([#3935](https://github.com/everruns/everruns/pull/3935), [#3943](https://github.com/everruns/everruns/pull/3943)).
- **OpenAI Responses hosted tools and remote MCP** - The OpenAI Responses driver gains hosted web search ([#3918](https://github.com/everruns/everruns/pull/3918), [#3923](https://github.com/everruns/everruns/pull/3923)), hosted code interpreter, shell and file search ([#3928](https://github.com/everruns/everruns/pull/3928)), remote MCP with approval and registered-server credentials ([#3930](https://github.com/everruns/everruns/pull/3930)), and structured output with background mode ([#3932](https://github.com/everruns/everruns/pull/3932)).
- **Agent trigger event pipeline** - A new event pipeline with filters, dedupe, and per-subject sessions ([#3915](https://github.com/everruns/everruns/pull/3915)), plus outbound MCP Events for session webhooks ([#3931](https://github.com/everruns/everruns/pull/3931)).
- **MCP Apps for ChatGPT and Codex** - Everruns serves MCP Apps views for ChatGPT and Codex ([#3927](https://github.com/everruns/everruns/pull/3927)), answering form-mode elicitation through ask_user ([#3929](https://github.com/everruns/everruns/pull/3929)).
- **Pluggable decision drivers** - Decision drivers route behind one router ([#3921](https://github.com/everruns/everruns/pull/3921)), with the OpenAI Decisions API available as a preview driver ([#3924](https://github.com/everruns/everruns/pull/3924)).
- **Provider-neutral computer use** - A provider-neutral computer tool runs on Browserless ([#3922](https://github.com/everruns/everruns/pull/3922)).
- **New models** - Claude Sonnet 5.5 joins as the favorite Sonnet ([#3902](https://github.com/everruns/everruns/pull/3902)) and GPT-6.1 Sol arrives with fast and ultrafast speed tiers ([#3925](https://github.com/everruns/everruns/pull/3925)); the sunset Claude Sonnet 4.5 profile is dropped ([#3952](https://github.com/everruns/everruns/pull/3952)).
- **Rebuilt agent workspace** - The agent page is rebuilt as a single view-and-edit workspace ([#3917](https://github.com/everruns/everruns/pull/3917)).

### What's Changed

- feat(identity): separate runtime users from management accounts ([#3933](https://github.com/everruns/everruns/pull/3933)) by [@chaliy](https://github.com/chaliy)
- feat(models): drop sunset Claude Sonnet 4.5 ([#3952](https://github.com/everruns/everruns/pull/3952)) by [@chaliy](https://github.com/chaliy)
- feat(budgets): give trigger ingress a structural budget subject ([#3950](https://github.com/everruns/everruns/pull/3950)) by [@chaliy](https://github.com/chaliy)
- fix(provider): carry tool-result images on a user message for chat completions ([#3949](https://github.com/everruns/everruns/pull/3949)) by [@chaliy](https://github.com/chaliy)
- refactor(budgets): drop the retired App variant from BudgetSubjectType ([#3947](https://github.com/everruns/everruns/pull/3947)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): stop presenting App as a live entity ([#3948](https://github.com/everruns/everruns/pull/3948)) by [@chaliy](https://github.com/chaliy)
- fix(payments): retire the app policy subject for agent_endpoint ([#3946](https://github.com/everruns/everruns/pull/3946)) by [@chaliy](https://github.com/chaliy)
- fix(budgets): retire the app budget level onto the agent ([#3945](https://github.com/everruns/everruns/pull/3945)) by [@chaliy](https://github.com/chaliy)
- fix(budgets): key the agent subject by public_id ([#3942](https://github.com/everruns/everruns/pull/3942)) by [@chaliy](https://github.com/chaliy)
- feat(agent-triggers): GitHub pull request triggers, Connect GitHub card, and PR summarizer guide ([#3943](https://github.com/everruns/everruns/pull/3943)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump next from 16.3.4 to 16.3.6 in /apps/ui ([#3941](https://github.com/everruns/everruns/pull/3941)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump cronstrue from 3.26.0 to 3.27.0 in /apps/ui ([#3940](https://github.com/everruns/everruns/pull/3940)) by [@dependabot](https://github.com/dependabot)
- chore(deps-dev): bump jest-environment-jsdom from 30.5.1 to 30.5.2 in /apps/ui ([#3939](https://github.com/everruns/everruns/pull/3939)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump @rjsf/utils from 6.10.0 to 6.10.1 in /apps/ui ([#3938](https://github.com/everruns/everruns/pull/3938)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump @astrojs/markdown-satteri from 0.4.1 to 0.4.2 in /apps/docs ([#3937](https://github.com/everruns/everruns/pull/3937)) by [@dependabot](https://github.com/dependabot)
- fix(mcp): return 400 for scoped MCP validation rejections ([#3936](https://github.com/everruns/everruns/pull/3936)) by [@chaliy](https://github.com/chaliy)
- feat(github-apps): per-agent GitHub Apps connected by clicks, plus pull request tools ([#3935](https://github.com/everruns/everruns/pull/3935)) by [@chaliy](https://github.com/chaliy)
- chore(deps): hold @ag-ui/core on 0.0.x until the AG-UI 1.0 migration ([#3934](https://github.com/everruns/everruns/pull/3934)) by [@chaliy](https://github.com/chaliy)
- feat(agent-triggers): event pipeline with filters, dedupe and per-subject sessions ([#3915](https://github.com/everruns/everruns/pull/3915)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): answer form mode elicitation through ask_user ([#3929](https://github.com/everruns/everruns/pull/3929)) by [@chaliy](https://github.com/chaliy)
- feat(provider): structured output and background mode for OpenAI Responses ([#3932](https://github.com/everruns/everruns/pull/3932)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): outbound MCP Events for session webhooks (EVE-1121) ([#3931](https://github.com/everruns/everruns/pull/3931)) by [@chaliy](https://github.com/chaliy)
- feat(models): add GPT-6.1 Sol and the fast and ultrafast speed tiers ([#3925](https://github.com/everruns/everruns/pull/3925)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump utoipa to 6 and jsonschema to 0.58 ([#3909](https://github.com/everruns/everruns/pull/3909)) by [@dependabot](https://github.com/dependabot)
- feat(openai): remote MCP through OpenAI with approval and registered-server credentials (EVE-1115) ([#3930](https://github.com/everruns/everruns/pull/3930)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): serve MCP Apps views for ChatGPT and Codex (EVE-1122) ([#3927](https://github.com/everruns/everruns/pull/3927)) by [@chaliy](https://github.com/chaliy)
- feat(decisions): OpenAI Decisions API as a preview decision driver ([#3924](https://github.com/everruns/everruns/pull/3924)) by [@chaliy](https://github.com/chaliy)
- feat(openai): hosted code interpreter, shell and file search (EVE-1115) ([#3928](https://github.com/everruns/everruns/pull/3928)) by [@chaliy](https://github.com/chaliy)
- feat(computer-use): provider-neutral computer tool on Browserless (EVE-1119) ([#3922](https://github.com/everruns/everruns/pull/3922)) by [@chaliy](https://github.com/chaliy)
- feat(openai): show hosted web search activity and price it (EVE-1115) ([#3923](https://github.com/everruns/everruns/pull/3923)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump react and @types/react in /apps/ui ([#3908](https://github.com/everruns/everruns/pull/3908)) by [@dependabot](https://github.com/dependabot)
- chore(deps-dev): bump oxfmt from 0.51.0 to 0.70.0 in /apps/ui ([#3907](https://github.com/everruns/everruns/pull/3907)) by [@dependabot](https://github.com/dependabot)
- fix(server): serialize Slack token rotation ([#3895](https://github.com/everruns/everruns/pull/3895)) by [@chaliy](https://github.com/chaliy)
- fix(files): bound inline PDF resolution ([#3869](https://github.com/everruns/everruns/pull/3869)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump tailwind-merge from 3.6.0 to 3.7.0 in /apps/ui ([#3905](https://github.com/everruns/everruns/pull/3905)) by [@dependabot](https://github.com/dependabot)
- revert: bind wait test to LlmSim model ([#3926](https://github.com/everruns/everruns/pull/3926)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): prototype OpenAI Agents API as a runtime backend ([#3920](https://github.com/everruns/everruns/pull/3920)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump marked from 18.0.13 to 18.0.14 in /apps/docs ([#3904](https://github.com/everruns/everruns/pull/3904)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump the npm_and_yarn group across 1 directory with 2 updates ([#3913](https://github.com/everruns/everruns/pull/3913)) by [@dependabot](https://github.com/dependabot)
- fix(foreman): isolate external worker environment ([#3872](https://github.com/everruns/everruns/pull/3872)) by [@chaliy](https://github.com/chaliy)
- fix(openrouter): allow model scout overrides ([#3880](https://github.com/everruns/everruns/pull/3880)) by [@chaliy](https://github.com/chaliy)
- fix(sprites): name the sprite's checkpoints when a restore fails ([#3916](https://github.com/everruns/everruns/pull/3916)) by [@chaliy](https://github.com/chaliy)
- fix(builtins): enforce ask_user timeout for in-process responders ([#3900](https://github.com/everruns/everruns/pull/3900)) by [@chaliy](https://github.com/chaliy)
- fix(anthropic): preserve message role provenance ([#3897](https://github.com/everruns/everruns/pull/3897)) by [@chaliy](https://github.com/chaliy)
- fix(server): redact NATS credentials from logs ([#3894](https://github.com/everruns/everruns/pull/3894)) by [@chaliy](https://github.com/chaliy)
- fix(examples): bound research agent requests ([#3893](https://github.com/everruns/everruns/pull/3893)) by [@chaliy](https://github.com/chaliy)
- fix(server): remove exposed NATS credential fixture ([#3891](https://github.com/everruns/everruns/pull/3891)) by [@chaliy](https://github.com/chaliy)
- fix(provider): restore reasoning include on recovery ([#3885](https://github.com/everruns/everruns/pull/3885)) by [@chaliy](https://github.com/chaliy)
- fix(slack): reject unsupported session bindings ([#3882](https://github.com/everruns/everruns/pull/3882)) by [@chaliy](https://github.com/chaliy)
- fix(observability): gate tool descriptions on content-capture ([#3877](https://github.com/everruns/everruns/pull/3877)) by [@chaliy](https://github.com/chaliy)
- fix(provider): sanitize attestation type labels ([#3876](https://github.com/everruns/everruns/pull/3876)) by [@chaliy](https://github.com/chaliy)
- fix(slack): bound cancellation replay to current turn ([#3875](https://github.com/everruns/everruns/pull/3875)) by [@chaliy](https://github.com/chaliy)
- fix(examples): reject symlinked fixture paths ([#3873](https://github.com/everruns/everruns/pull/3873)) by [@chaliy](https://github.com/chaliy)
- fix(provider): reject incomplete response tool calls ([#3870](https://github.com/everruns/everruns/pull/3870)) by [@chaliy](https://github.com/chaliy)
- fix(slack): isolate delivery retries by session ([#3867](https://github.com/everruns/everruns/pull/3867)) by [@chaliy](https://github.com/chaliy)
- fix(slack): bound markdown reply splitting ([#3866](https://github.com/everruns/everruns/pull/3866)) by [@chaliy](https://github.com/chaliy)
- fix(slack): replace guardrail-retracted streams ([#3865](https://github.com/everruns/everruns/pull/3865)) by [@chaliy](https://github.com/chaliy)
- fix(files): exclude private /memory/user from search accounting ([#3863](https://github.com/everruns/everruns/pull/3863)) by [@chaliy](https://github.com/chaliy)
- feat(decisions): pluggable decision drivers behind one router ([#3921](https://github.com/everruns/everruns/pull/3921)) by [@chaliy](https://github.com/chaliy)
- feat(openai): hosted web search through the Responses driver (EVE-1115) ([#3918](https://github.com/everruns/everruns/pull/3918)) by [@chaliy](https://github.com/chaliy)
- fix(slack): correlate task lifecycle events to originating turn ([#3901](https://github.com/everruns/everruns/pull/3901)) by [@chaliy](https://github.com/chaliy)
- fix(host): preserve ask_user facts in durable turns ([#3899](https://github.com/everruns/everruns/pull/3899)) by [@chaliy](https://github.com/chaliy)
- fix(server): propagate capability hydration failures ([#3898](https://github.com/everruns/everruns/pull/3898)) by [@chaliy](https://github.com/chaliy)
- fix(ci): detect undeclared directory test modules ([#3896](https://github.com/everruns/everruns/pull/3896)) by [@chaliy](https://github.com/chaliy)
- fix(examples): sanitize terminal event labels ([#3892](https://github.com/everruns/everruns/pull/3892)) by [@chaliy](https://github.com/chaliy)
- fix(examples): sanitize untrusted terminal output in demo-support ([#3890](https://github.com/everruns/everruns/pull/3890)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep model edit dialog open on failure ([#3889](https://github.com/everruns/everruns/pull/3889)) by [@chaliy](https://github.com/chaliy)
- fix(providers): require HTTPS base URLs ([#3888](https://github.com/everruns/everruns/pull/3888)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep failed logout sessions visible ([#3887](https://github.com/everruns/everruns/pull/3887)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): emit one fallback terminal event ([#3886](https://github.com/everruns/everruns/pull/3886)) by [@chaliy](https://github.com/chaliy)
- fix(server): preserve chat fields in name upserts ([#3884](https://github.com/everruns/everruns/pull/3884)) by [@chaliy](https://github.com/chaliy)
- fix(tests): bind wait test to LlmSim model ([#3883](https://github.com/everruns/everruns/pull/3883)) by [@chaliy](https://github.com/chaliy)
- fix(docs): include harness IDs in foreman handoff example ([#3881](https://github.com/everruns/everruns/pull/3881)) by [@chaliy](https://github.com/chaliy)
- fix(ci): validate workflow secret masks ([#3879](https://github.com/everruns/everruns/pull/3879)) by [@chaliy](https://github.com/chaliy)
- fix(ui): classify anonymous FCP exposures ([#3874](https://github.com/everruns/everruns/pull/3874)) by [@chaliy](https://github.com/chaliy)
- fix(ask-user): preserve timeout provenance for expired secret questions ([#3871](https://github.com/everruns/everruns/pull/3871)) by [@chaliy](https://github.com/chaliy)
- fix(server): limit synchronous message waits ([#3868](https://github.com/everruns/everruns/pull/3868)) by [@chaliy](https://github.com/chaliy)
- fix(guardrails): enforce Jev checks after utility cap ([#3864](https://github.com/everruns/everruns/pull/3864)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): enforce task question ownership ([#3862](https://github.com/everruns/everruns/pull/3862)) by [@chaliy](https://github.com/chaliy)
- fix(ui): attach the agent tab row to the workspace ([#3919](https://github.com/everruns/everruns/pull/3919)) by [@chaliy](https://github.com/chaliy)
- feat(ui): rebuild the agent page as one view-and-edit workspace ([#3917](https://github.com/everruns/everruns/pull/3917)) by [@chaliy](https://github.com/chaliy)
- feat(ui): put Reports behind a default-off experimental flag ([#3914](https://github.com/everruns/everruns/pull/3914)) by [@chaliy](https://github.com/chaliy)
- feat(model-profiles): enumerate registry and selection ([#3912](https://github.com/everruns/everruns/pull/3912)) by [@chaliy](https://github.com/chaliy)
- fix(ci): wait out an in-flight run before failing the label gate ([#3903](https://github.com/everruns/everruns/pull/3903)) by [@chaliy](https://github.com/chaliy)
- feat(anthropic): add Claude Sonnet 5.5 profile as favorite Sonnet ([#3902](https://github.com/everruns/everruns/pull/3902)) by [@chaliy](https://github.com/chaliy)
- fix(observability): keep a standing Braintrust rejection visible ([#3861](https://github.com/everruns/everruns/pull/3861)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): specify inbound MCP form mode elicitation ([#3860](https://github.com/everruns/everruns/pull/3860)) by [@chaliy](https://github.com/chaliy)
- test(server): pin the worker file ctx's registry-aware store behaviorally ([#3859](https://github.com/everruns/everruns/pull/3859)) by [@chaliy](https://github.com/chaliy)
- test(server): close org, oauth, slack, and event-delivery test gaps ([#3858](https://github.com/everruns/everruns/pull/3858)) by [@chaliy](https://github.com/chaliy)
- test(integrations): drive daytona/browserless tool paths, not doubles ([#3857](https://github.com/everruns/everruns/pull/3857)) by [@chaliy](https://github.com/chaliy)
- test(support,platform): assert llmsim migration bridge, fix capability_boundary ([#3856](https://github.com/everruns/everruns/pull/3856)) by [@chaliy](https://github.com/chaliy)
- test(durable,cli): exercise max_concurrent skip; unit-test scan_local gitignore ([#3855](https://github.com/everruns/everruns/pull/3855)) by [@chaliy](https://github.com/chaliy)
- test(ui): cover schedules status filter; stop ledger counting Playwright hooks ([#3854](https://github.com/everruns/everruns/pull/3854)) by [@chaliy](https://github.com/chaliy)
- perf(framework): clone the core event only when a host listener wants it ([#3836](https://github.com/everruns/everruns/pull/3836)) by [@chaliy](https://github.com/chaliy)
- fix(llm-tests): stop vendor model de-listings from redding main ([#3853](https://github.com/everruns/everruns/pull/3853)) by [@chaliy](https://github.com/chaliy)
- test(core): review builtins, core, host, provider and support crate tests ([#3851](https://github.com/everruns/everruns/pull/3851)) by [@chaliy](https://github.com/chaliy)
- test(server): review every server test and drop waste ([#3849](https://github.com/everruns/everruns/pull/3849)) by [@chaliy](https://github.com/chaliy)
- test(cli,worker,durable): review every test and drop waste ([#3850](https://github.com/everruns/everruns/pull/3850)) by [@chaliy](https://github.com/chaliy)
- test(integrations): review every integration test and drop waste ([#3852](https://github.com/everruns/everruns/pull/3852)) by [@chaliy](https://github.com/chaliy)
- test(ui): review every UI unit test and drop waste ([#3848](https://github.com/everruns/everruns/pull/3848)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.33.0.

## [0.32.0] - 2026-09-26

### Highlights

- **Per-organization Slack app provisioning** - Each organization can provision its own Slack app rather than sharing one deployment-wide install ([#3830](https://github.com/everruns/everruns/pull/3830)), with concurrent installs for one endpoint serialized so a race can no longer create orphan apps or exhaust the config token ([#3843](https://github.com/everruns/everruns/pull/3843)).
- **Agent app framework over Engine** - An experimental framework for building agent apps directly on the Engine ([#3802](https://github.com/everruns/everruns/pull/3802)), with engine-level event listeners ([#3804](https://github.com/everruns/everruns/pull/3804)) and pluggable observability integrations ([#3806](https://github.com/everruns/everruns/pull/3806)).
- **Server-side context compaction** - Anthropic conversations compact context server-side, keeping long agent runs within budget ([#3831](https://github.com/everruns/everruns/pull/3831)).
- **Ask User through tasks** - The Ask User capability surfaces through the tasks channel, extending it beyond Platform Chat and MCP ([#3828](https://github.com/everruns/everruns/pull/3828)).
- **Server hardening** - Platform Chat question-answers and tool-results now require the session owner ([#3842](https://github.com/everruns/everruns/pull/3842)), unrequested reasoning summaries stay hidden from responses ([#3840](https://github.com/everruns/everruns/pull/3840)), feature-flag revocations take effect immediately ([#3820](https://github.com/everruns/everruns/pull/3820)), retained observer event memory is bounded ([#3837](https://github.com/everruns/everruns/pull/3837)), and native endpoint sessions are reused rather than rebuilt ([#3814](https://github.com/everruns/everruns/pull/3814)).

### What's Changed

- fix(slack): serialize one-click Slack app provisioning ([#3843](https://github.com/everruns/everruns/pull/3843)) by [@chaliy](https://github.com/chaliy)
- fix(observers): bound retained event memory ([#3837](https://github.com/everruns/everruns/pull/3837)) by [@chaliy](https://github.com/chaliy)
- fix(anthropic): preserve explicit token caps ([#3839](https://github.com/everruns/everruns/pull/3839)) by [@chaliy](https://github.com/chaliy)
- fix(ci): preserve secret detection at log boundaries ([#3841](https://github.com/everruns/everruns/pull/3841)) by [@chaliy](https://github.com/chaliy)
- fix(security): hide unrequested reasoning summaries ([#3840](https://github.com/everruns/everruns/pull/3840)) by [@chaliy](https://github.com/chaliy)
- fix(server): require Platform Chat session owner for question-answers and tool-results ([#3842](https://github.com/everruns/everruns/pull/3842)) by [@chaliy](https://github.com/chaliy)
- fix(server): make feature flag revocations immediate ([#3820](https://github.com/everruns/everruns/pull/3820)) by [@chaliy](https://github.com/chaliy)
- docs(sre): runbook for migration 144's duplicate starter collision ([#3846](https://github.com/everruns/everruns/pull/3846)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): give the three TM-DOS-037 threats distinct ids ([#3845](https://github.com/everruns/everruns/pull/3845)) by [@chaliy](https://github.com/chaliy)
- feat(provider): honest streaming contract for host integrations ([#3844](https://github.com/everruns/everruns/pull/3844)) by [@chaliy](https://github.com/chaliy)
- fix(ci): let a gated-off Build Check defer to the real run ([#3826](https://github.com/everruns/everruns/pull/3826)) by [@chaliy](https://github.com/chaliy)
- test(anthropic): tolerate a reconnect in the clear_at wire test ([#3835](https://github.com/everruns/everruns/pull/3835)) by [@chaliy](https://github.com/chaliy)
- fix(foreman): stop the test runtime racing its own write ([#3834](https://github.com/everruns/everruns/pull/3834)) by [@chaliy](https://github.com/chaliy)
- feat(anthropic): add server-side context compaction ([#3831](https://github.com/everruns/everruns/pull/3831)) by [@warp-factories](https://github.com/warp-factories)
- fix(foreman): isolate supervisor test execution ([#3813](https://github.com/everruns/everruns/pull/3813)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): enforce session policies for form elicitation ([#3807](https://github.com/everruns/everruns/pull/3807)) by [@chaliy](https://github.com/chaliy)
- fix(server): reuse native endpoint sessions ([#3814](https://github.com/everruns/everruns/pull/3814)) by [@chaliy](https://github.com/chaliy)
- fix(environments): report effective network access ([#3817](https://github.com/everruns/everruns/pull/3817)) by [@chaliy](https://github.com/chaliy)
- fix(slack): bind actions to session conversation ([#3815](https://github.com/everruns/everruns/pull/3815)) by [@chaliy](https://github.com/chaliy)
- fix(audit): resolve approvals from correlated messages ([#3816](https://github.com/everruns/everruns/pull/3816)) by [@chaliy](https://github.com/chaliy)
- fix(ci): scrub Doppler token from server environment ([#3822](https://github.com/everruns/everruns/pull/3822)) by [@chaliy](https://github.com/chaliy)
- fix(ci): measure log-error-field growth against the merge base ([#3833](https://github.com/everruns/everruns/pull/3833)) by [@chaliy](https://github.com/chaliy)
- fix(host): bind shell writes to workspace root ([#3812](https://github.com/everruns/everruns/pull/3812)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): bind OAuth resource to server origin ([#3808](https://github.com/everruns/everruns/pull/3808)) by [@chaliy](https://github.com/chaliy)
- fix(ci): measure file-size growth against the merge base ([#3832](https://github.com/everruns/everruns/pull/3832)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): consume elicitation consent atomically ([#3818](https://github.com/everruns/everruns/pull/3818)) by [@chaliy](https://github.com/chaliy)
- fix(channel): deduplicate repeated Slack view context ([#3821](https://github.com/everruns/everruns/pull/3821)) by [@chaliy](https://github.com/chaliy)
- fix(agents): revoke grants on patch archive ([#3823](https://github.com/everruns/everruns/pull/3823)) by [@chaliy](https://github.com/chaliy)
- fix(agent-triggers): require dangerous permission for webhook publication ([#3810](https://github.com/everruns/everruns/pull/3810)) by [@chaliy](https://github.com/chaliy)
- docs(framework): fix session-history provider example ([#3824](https://github.com/everruns/everruns/pull/3824)) by [@chaliy](https://github.com/chaliy)
- fix(ci): enforce case-sensitive release gate ([#3809](https://github.com/everruns/everruns/pull/3809)) by [@chaliy](https://github.com/chaliy)
- feat: add per-organization Slack app provisioning ([#3830](https://github.com/everruns/everruns/pull/3830)) by [@warp-factories](https://github.com/warp-factories)
- feat(mcp): surface ask user through tasks ([#3828](https://github.com/everruns/everruns/pull/3828)) by [@warp-factories](https://github.com/warp-factories)
- fix(everruns): split agent.rs tests to restore file-size guard ([#3829](https://github.com/everruns/everruns/pull/3829)) by [@chaliy](https://github.com/chaliy)
- feat(serve): experimental agent app framework over Engine ([#3802](https://github.com/everruns/everruns/pull/3802)) by [@chaliy](https://github.com/chaliy)
- test(platform): review every platform test and drop waste ([#3825](https://github.com/everruns/everruns/pull/3825)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): enforce capability acting identity ([#3695](https://github.com/everruns/everruns/pull/3695)) by [@warp-factories](https://github.com/warp-factories)
- chore(knowledge): specify Anthropic Infinity Context compaction ([#3792](https://github.com/everruns/everruns/pull/3792)) by [@warp-factories](https://github.com/warp-factories)
- feat: add Framework observability integrations ([#3806](https://github.com/everruns/everruns/pull/3806)) by [@warp-factories](https://github.com/warp-factories)
- feat(framework): add engine-level event listeners (EVE-1100) ([#3804](https://github.com/everruns/everruns/pull/3804)) by [@warp-factories](https://github.com/warp-factories)
- test: merge remaining integration test binaries per crate ([#3805](https://github.com/everruns/everruns/pull/3805)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): design framework event listeners and observability ([#3803](https://github.com/everruns/everruns/pull/3803)) by [@chaliy](https://github.com/chaliy)
- test: merge repetitive unit tests into table-driven cases ([#3801](https://github.com/everruns/everruns/pull/3801)) by [@chaliy](https://github.com/chaliy)
- test(server): one domain test binary, faster slow tests ([#3800](https://github.com/everruns/everruns/pull/3800)) by [@chaliy](https://github.com/chaliy)
- refactor(worker): move session files onto the command transport ([#3797](https://github.com/everruns/everruns/pull/3797)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump opentelemetry to 0.33 with its tracing companion ([#3799](https://github.com/everruns/everruns/pull/3799)) by [@chaliy](https://github.com/chaliy)
- feat(files): compare-and-swap writes and a context search on the command layer ([#3791](https://github.com/everruns/everruns/pull/3791)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.32.0.

## [0.31.0] - 2026-09-24

### Highlights

- **Ask User over MCP and A2A** - The Ask User capability now reaches agents beyond Platform Chat: it projects as form-mode elicitation over `/mcp` ([#3781](https://github.com/everruns/everruns/pull/3781)) and is carried over the inbound A2A channel as a DataPart ([#3780](https://github.com/everruns/everruns/pull/3780)).
- **Always-thinking model reliability** - Always-thinking models no longer return 400s or empty answers ([#3782](https://github.com/everruns/everruns/pull/3782)), preserved thinking keeps the conversation append-only ([#3783](https://github.com/everruns/everruns/pull/3783)), append-only `clear_at` reminders land ([#3787](https://github.com/everruns/everruns/pull/3787)), and hosted tool-search replay order is preserved ([#3789](https://github.com/everruns/everruns/pull/3789)).
- **Server resilience under load** - Background sweeps run isolated with their own database pool ([#3786](https://github.com/everruns/everruns/pull/3786), [#3779](https://github.com/everruns/everruns/pull/3779)), and the server returns a graceful 503 on database pool exhaustion instead of failing hard ([#3788](https://github.com/everruns/everruns/pull/3788)).

### What's Changed

- fix(slack): connect new endpoints on save ([#3796](https://github.com/everruns/everruns/pull/3796)) by [@warp-factories](https://github.com/warp-factories)
- fix(server): repair app builder source-size gate ([#3795](https://github.com/everruns/everruns/pull/3795)) by [@warp-factories](https://github.com/warp-factories)
- feat(anthropic): add append-only clear_at reminders ([#3787](https://github.com/everruns/everruns/pull/3787)) by [@warp-factories](https://github.com/warp-factories)
- fix(server): return 503 on database pool exhaustion ([#3788](https://github.com/everruns/everruns/pull/3788)) by [@warp-factories](https://github.com/warp-factories)
- fix(server): isolate background sweep services (EVE-1090) ([#3786](https://github.com/everruns/everruns/pull/3786)) by [@warp-factories](https://github.com/warp-factories)
- fix(anthropic): preserve hosted tool search replay order (EVE-1083) ([#3789](https://github.com/everruns/everruns/pull/3789)) by [@warp-factories](https://github.com/warp-factories)
- fix(durable): align worker pool concurrency default ([#3785](https://github.com/everruns/everruns/pull/3785)) by [@warp-factories](https://github.com/warp-factories)
- fix(chat): prevent duplicate starter sessions (EVE-1094) ([#3784](https://github.com/everruns/everruns/pull/3784)) by [@chaliy](https://github.com/chaliy)
- fix(anthropic): keep the conversation append-only for preserved thinking ([#3783](https://github.com/everruns/everruns/pull/3783)) by [@chaliy](https://github.com/chaliy)
- fix(anthropic): no 400s or empty answers on always-thinking models ([#3782](https://github.com/everruns/everruns/pull/3782)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): project ask_user as form-mode elicitation over /mcp ([#3781](https://github.com/everruns/everruns/pull/3781)) by [@chaliy](https://github.com/chaliy)
- feat(a2a): carry ask_user over the inbound A2A channel as a DataPart ([#3780](https://github.com/everruns/everruns/pull/3780)) by [@chaliy](https://github.com/chaliy)
- fix(server): give background sweeps their own database pool ([#3779](https://github.com/everruns/everruns/pull/3779)) by [@chaliy](https://github.com/chaliy)
- docs(test-cases): add manual UI cases for the Ask User card ([#3778](https://github.com/everruns/everruns/pull/3778)) by [@chaliy](https://github.com/chaliy)
- fix(release): keep a resumed crate cascade publishing its own new crates ([#3777](https://github.com/everruns/everruns/pull/3777)) by [@chaliy](https://github.com/chaliy)
- fix(prompts): send Opus 5.5 default effort, drop dated prompt patterns ([#3776](https://github.com/everruns/everruns/pull/3776)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.31.0.

## [0.30.0] - 2026-09-23

### Highlights

- **Ask User** - Agents can pause mid-run to ask a person a question: an inline UI card in Platform Chat ([#3735](https://github.com/everruns/everruns/pull/3735)), in-process and hosted strategies ([#3738](https://github.com/everruns/everruns/pull/3738)), expiry that resolves to declared defaults ([#3757](https://github.com/everruns/everruns/pull/3757)), and credential collection that never enters the log or agent context ([#3747](https://github.com/everruns/everruns/pull/3747)). Enabled on the default chat harnesses ([#3737](https://github.com/everruns/everruns/pull/3737)).
- **Host Shell** - A new `host_shell` capability runs the `bash` tool as real child processes on the machine hosting the agent, bounded by a kernel policy (Seatbelt and Landlock). Behind the `host-shell` feature on `everruns` or `everruns-host`; see `examples/host-shell-agent` ([#3719](https://github.com/everruns/everruns/pull/3719)).
- **Slack one-click install** - Install the Slack app in one click, creating the app and taking its credentials straight from OAuth ([#3724](https://github.com/everruns/everruns/pull/3724)).
- **New models** - Claude Opus 5.5 lands as the recommended Opus ([#3769](https://github.com/everruns/everruns/pull/3769)), and GPT-6 Sol and Luna arrive with GPT-6 Luna as the default chat and utility model ([#3771](https://github.com/everruns/everruns/pull/3771), [#3774](https://github.com/everruns/everruns/pull/3774)).
- **Agent endpoint budget controls** - Set spend budgets on agent endpoints from the UI ([#3719](https://github.com/everruns/everruns/pull/3719)).

### Added

- **Host Shell** - A new `host_shell` capability runs the `bash` tool as real
  child processes on the machine hosting the agent, bounded by a kernel policy.
  Ported from Yolop into `everruns-host`: `containment` carries the Seatbelt and
  Landlock providers, `host_shell` the capability and tool, and
  `HostCompute::contained` makes `ContainmentLevel::Native` a level a target can
  actually enforce. Behind the `host-shell` feature on `everruns` or
  `everruns-host`. See `examples/host-shell-agent`.

### What's Changed

- refactor: rename Classifier to Decisions, jev_evaluate to jev_decision ([#3743](https://github.com/everruns/everruns/pull/3743)) by [@chaliy](https://github.com/chaliy)
- feat(utility-llm): default the utility model to GPT-6 Luna ([#3774](https://github.com/everruns/everruns/pull/3774)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump zod from 4.6.1 to 4.6.5 in /apps/docs ([#3764](https://github.com/everruns/everruns/pull/3764)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump zod from 4.6.1 to 4.6.5 in /apps/ui ([#3767](https://github.com/everruns/everruns/pull/3767)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump cron-parser from 5.10.0 to 5.10.1 in /apps/ui ([#3766](https://github.com/everruns/everruns/pull/3766)) by [@dependabot](https://github.com/dependabot)
- chore(deps-dev): bump @google/design.md from 0.3.0 to 0.4.0 in /apps/ui ([#3765](https://github.com/everruns/everruns/pull/3765)) by [@dependabot](https://github.com/dependabot)
- test(llm-tests): label synthetic quota-skip tests with a fake model ([#3773](https://github.com/everruns/everruns/pull/3773)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump marked from 18.0.12 to 18.0.13 in /apps/docs ([#3763](https://github.com/everruns/everruns/pull/3763)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump rust from 1.98.0-slim to 1.98.1-slim in /crates/worker ([#3761](https://github.com/everruns/everruns/pull/3761)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump rust from 1.98.0-slim-bookworm to 1.98.1-slim-bookworm in /docker ([#3762](https://github.com/everruns/everruns/pull/3762)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump rust from 1.98.0-slim to 1.98.1-slim in /crates/server ([#3760](https://github.com/everruns/everruns/pull/3760)) by [@dependabot](https://github.com/dependabot)
- fix(provider): retry quota 429s instead of failing as request-too-large ([#3772](https://github.com/everruns/everruns/pull/3772)) by [@chaliy](https://github.com/chaliy)
- fix(ask-user): refuse a credential-shaped free-text answer before it persists ([#3758](https://github.com/everruns/everruns/pull/3758)) by [@chaliy](https://github.com/chaliy)
- feat(ask-user): resolve an expired question with its declared defaults ([#3757](https://github.com/everruns/everruns/pull/3757)) by [@chaliy](https://github.com/chaliy)
- fix(framework): gate the Classifier::new doctest on the feature it needs ([#3759](https://github.com/everruns/everruns/pull/3759)) by [@chaliy](https://github.com/chaliy)
- fix(capabilities): fail closed when a stored definition cannot be parsed ([#3756](https://github.com/everruns/everruns/pull/3756)) by [@chaliy](https://github.com/chaliy)
- fix(provider): enforce limits on native non-streaming completions ([#3731](https://github.com/everruns/everruns/pull/3731)) by [@chaliy](https://github.com/chaliy)
- fix(framework): preserve harness requirement on resume ([#3730](https://github.com/everruns/everruns/pull/3730)) by [@chaliy](https://github.com/chaliy)
- fix(slack): consume approval cards atomically ([#3729](https://github.com/everruns/everruns/pull/3729)) by [@chaliy](https://github.com/chaliy)
- feat(facade): AgentBuilder::backends(HostBackends) for caller-owned persistence ([#3733](https://github.com/everruns/everruns/pull/3733)) by [@shbodya](https://github.com/shbodya)
- test(llm-tests): cover Opus 5.5 in basic and hosted tool-search live tests ([#3770](https://github.com/everruns/everruns/pull/3770)) by [@chaliy](https://github.com/chaliy)
- feat(models): add GPT-6 Sol and Luna, make GPT-6 Luna the default ([#3771](https://github.com/everruns/everruns/pull/3771)) by [@chaliy](https://github.com/chaliy)
- feat(models): add Claude Opus 5.5 and make it the recommended Opus ([#3769](https://github.com/everruns/everruns/pull/3769)) by [@chaliy](https://github.com/chaliy)
- test(sse): pin that dropping the stream releases the connection slot ([#3755](https://github.com/everruns/everruns/pull/3755)) by [@chaliy](https://github.com/chaliy)
- docs: public pages for Ask User ([#3751](https://github.com/everruns/everruns/pull/3751)) by [@chaliy](https://github.com/chaliy)
- ci(guards): stop discarding the error that explains a guard failure ([#3752](https://github.com/everruns/everruns/pull/3752)) by [@chaliy](https://github.com/chaliy)
- docs(examples): a terminal responder and a concierge that asks ([#3750](https://github.com/everruns/everruns/pull/3750)) by [@chaliy](https://github.com/chaliy)
- ci(observability): ratchet log sites that interpolate errors into messages ([#3749](https://github.com/everruns/everruns/pull/3749)) by [@chaliy](https://github.com/chaliy)
- fix(server): apply RequestIdLayer outside the access log so request_id is set ([#3748](https://github.com/everruns/everruns/pull/3748)) by [@chaliy](https://github.com/chaliy)
- fix(observability): report one pool exhaustion as one incident ([#3741](https://github.com/everruns/everruns/pull/3741)) by [@chaliy](https://github.com/chaliy)
- feat(ask-user): collect a credential without it entering the log or context ([#3747](https://github.com/everruns/everruns/pull/3747)) by [@chaliy](https://github.com/chaliy)
- feat(engine): never park an ask_user question nobody can answer ([#3744](https://github.com/everruns/everruns/pull/3744)) by [@chaliy](https://github.com/chaliy)
- fix(server): reject stale Ask User answers ([#3746](https://github.com/everruns/everruns/pull/3746)) by [@warp-factories](https://github.com/warp-factories)
- fix(ui): one definition of the question-answers request types ([#3745](https://github.com/everruns/everruns/pull/3745)) by [@chaliy](https://github.com/chaliy)
- fix(platform): enforce command capability boundary ([#3709](https://github.com/everruns/everruns/pull/3709)) by [@chaliy](https://github.com/chaliy)
- fix(server): recover parked-turn resolution after crashes ([#3742](https://github.com/everruns/everruns/pull/3742)) by [@warp-factories](https://github.com/warp-factories)
- fix(ci): require a token boundary before a credential prefix ([#3728](https://github.com/everruns/everruns/pull/3728)) by [@chaliy](https://github.com/chaliy)
- feat(server): one operation resolves an ask_user question set ([#3732](https://github.com/everruns/everruns/pull/3732)) by [@chaliy](https://github.com/chaliy)
- fix(server): share one session SQL database store in the composed server ([#3727](https://github.com/everruns/everruns/pull/3727)) by [@chaliy](https://github.com/chaliy)
- fix(ci): stop republishing merged PR bodies into the release log ([#3722](https://github.com/everruns/everruns/pull/3722)) by [@chaliy](https://github.com/chaliy)
- EVE-1052: Document the Agent Integrations Slack flow ([#3736](https://github.com/everruns/everruns/pull/3736)) by [@warp-factories](https://github.com/warp-factories)
- feat(mcp): add Linear application actor preset ([#3734](https://github.com/everruns/everruns/pull/3734)) by [@warp-factories](https://github.com/warp-factories)
- fix(provider): report provider-served response model — EVE-1049 ([#3739](https://github.com/everruns/everruns/pull/3739)) by [@chaliy](https://github.com/chaliy)
- feat(framework): share one generic harness between platform and Framework ([#3725](https://github.com/everruns/everruns/pull/3725)) by [@chaliy](https://github.com/chaliy)
- feat(harnesses): enable ask_user on default chat harnesses ([#3737](https://github.com/everruns/everruns/pull/3737)) by [@warp-factories](https://github.com/warp-factories)
- feat(framework): add in-process Ask User strategy ([#3738](https://github.com/everruns/everruns/pull/3738)) by [@warp-factories](https://github.com/warp-factories)
- feat(ui): add Ask User inline card — EVE-1055 ([#3735](https://github.com/everruns/everruns/pull/3735)) by [@warp-factories](https://github.com/warp-factories)
- test(mcp): add OAuth harness and gRPC acts-as coverage ([#3716](https://github.com/everruns/everruns/pull/3716)) by [@warp-factories](https://github.com/warp-factories)
- feat(slack): one-click install — create the app and take the credentials from OAuth ([#3724](https://github.com/everruns/everruns/pull/3724)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add agent endpoint budget controls (EVE-1051) ([#3719](https://github.com/everruns/everruns/pull/3719)) by [@warp-factories](https://github.com/warp-factories)

### Crate Releases

All published crates ship at the platform version 0.30.0.

## [0.29.0] - 2026-09-18

### Highlights

- **Platform Chat v2 on a unified command line** - One command line serves both people and agents, with Platform Chat rebuilt on top of it ([#3680](https://github.com/everruns/everruns/pull/3680)).
- **Soft approval** - A soft-approval capability lands and is on by default for Generic and Platform Chat, so an agent can proceed with a lightweight, reversible approval step ([#3655](https://github.com/everruns/everruns/pull/3655)).
- **Typed judgments and a guardrail engine** - Typed judgments become a capability, backing a guardrail engine for classifying and gating agent behavior ([#3644](https://github.com/everruns/everruns/pull/3644)).
- **Scoped MCP catalogs and acts-as** - MCP gains scoped catalog presets and acts-as credential semantics, with endpoint auth stored separately ([#3638](https://github.com/everruns/everruns/pull/3638), [#3635](https://github.com/everruns/everruns/pull/3635)).

### What's Changed

- refactor(lint-floor): clear unwrap/expect debt in 16 crates ([#3681](https://github.com/everruns/everruns/pull/3681)) by [@chaliy](https://github.com/chaliy)
- docs: drop marketing filler from page metadata ([#3685](https://github.com/everruns/everruns/pull/3685)) by [@chaliy](https://github.com/chaliy)
- fix(ci): make the log scan report an empty sweep instead of passing it ([#3683](https://github.com/everruns/everruns/pull/3683)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): complete service-owned MCP grant authorization by [@chaliy](https://github.com/chaliy)
- ci: guard workflows against secret writes and scan logs for leaks ([#3682](https://github.com/everruns/everruns/pull/3682)) by [@chaliy](https://github.com/chaliy)
- feat(cli-tree): one command line for people and agents, and Platform Chat v2 on it ([#3680](https://github.com/everruns/everruns/pull/3680)) by [@chaliy](https://github.com/chaliy)
- refactor(classifier): take the model up front, and document the primitives ([#3679](https://github.com/everruns/everruns/pull/3679)) by [@chaliy](https://github.com/chaliy)
- fix(ci): stop printing live-test API keys in workflow logs ([#3678](https://github.com/everruns/everruns/pull/3678)) by [@chaliy](https://github.com/chaliy)
- test(typesafe): close integration test gaps, keep the embeddable build platform-free ([#3677](https://github.com/everruns/everruns/pull/3677)) by [@chaliy](https://github.com/chaliy)
- refactor(classifier): name the provider TypeSafeAI, report the model that answered ([#3674](https://github.com/everruns/everruns/pull/3674)) by [@chaliy](https://github.com/chaliy)
- refactor(integrations): name the integration catalog, add size and lint-floor ratchets, split the oversized files ([#3672](https://github.com/everruns/everruns/pull/3672)) by [@chaliy](https://github.com/chaliy)
- feat(framework): promote provider model catalogs to the facade ([#3668](https://github.com/everruns/everruns/pull/3668)) by [@chaliy](https://github.com/chaliy)
- chore(deps): refresh UI and docs dependencies by [@chaliy](https://github.com/chaliy)
- fix(release): defer a new crate to the next platform version ([#3670](https://github.com/everruns/everruns/pull/3670)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): soft approval, default on Generic and Platform Chat ([#3655](https://github.com/everruns/everruns/pull/3655)) by [@chaliy](https://github.com/chaliy)
- feat(classifier): select the model, and publish the TypeSafe crate ([#3666](https://github.com/everruns/everruns/pull/3666)) by [@chaliy](https://github.com/chaliy)
- fix(release): fail closed on a stale crate release tag ([#3669](https://github.com/everruns/everruns/pull/3669)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): record the CI build-time investigation as a concept ([#3667](https://github.com/everruns/everruns/pull/3667)) by [@chaliy](https://github.com/chaliy)
- fix(chat): stop minting duplicate Platform Chat threads ([#3665](https://github.com/everruns/everruns/pull/3665)) by [@chaliy](https://github.com/chaliy)
- docs(framework): mark LLM APIs stable, classifier alpha ([#3664](https://github.com/everruns/everruns/pull/3664)) by [@chaliy](https://github.com/chaliy)
- docs(framework): open every page on a real provider ([#3663](https://github.com/everruns/everruns/pull/3663)) by [@chaliy](https://github.com/chaliy)
- fix(release): verify publish tags against the Cargo-resolved version ([#3662](https://github.com/everruns/everruns/pull/3662)) by [@chaliy](https://github.com/chaliy)
- refactor(release): single version for the whole platform ([#3661](https://github.com/everruns/everruns/pull/3661)) by [@chaliy](https://github.com/chaliy)
- refactor(classifier): one TypeSafe crate, Classifier terminology, and the agent path ([#3659](https://github.com/everruns/everruns/pull/3659)) by [@chaliy](https://github.com/chaliy)
- docs(framework): stop leading with the simulator, and list the providers ([#3657](https://github.com/everruns/everruns/pull/3657)) by [@chaliy](https://github.com/chaliy)
- perf(ci): cut integration test wall-clock by removing duplicate build waves ([#3654](https://github.com/everruns/everruns/pull/3654)) by [@chaliy](https://github.com/chaliy)
- chore(guardrails): run guardians on gpt-5.6-luna ([#3653](https://github.com/everruns/everruns/pull/3653)) by [@chaliy](https://github.com/chaliy)
- fix(release): publish resolvable host package ([#3656](https://github.com/everruns/everruns/pull/3656)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(release): repair the crate publication cone ([#3652](https://github.com/everruns/everruns/pull/3652)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(apps): preserve published OAuth2 introspection spelling ([#3650](https://github.com/everruns/everruns/pull/3650)) by [@warp-factories](https://github.com/apps/warp-factories)
- feat(apps): store endpoint auth separately ([#3635](https://github.com/everruns/everruns/pull/3635)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(mcp): resolve credentials fail-closed on actsAs ([#3649](https://github.com/everruns/everruns/pull/3649)) by [@chaliy](https://github.com/chaliy)
- fix(ui): add semantic status colors ([#3639](https://github.com/everruns/everruns/pull/3639)) by [@warp-factories](https://github.com/apps/warp-factories)
- refactor(framework): rename workspace providers to backends ([#3645](https://github.com/everruns/everruns/pull/3645)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(release): keep new typesafe crates private until registry token allows publish ([#3648](https://github.com/everruns/everruns/pull/3648)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): support scoped catalog presets and actsAs ([#3638](https://github.com/everruns/everruns/pull/3638)) by [@warp-factories](https://github.com/apps/warp-factories)
- chore(ui): capture demo screenshots at 2x ([#3647](https://github.com/everruns/everruns/pull/3647)) by [@chaliy](https://github.com/chaliy)
- fix(docs): strip rustdoc hidden lines in Rust code blocks ([#3646](https://github.com/everruns/everruns/pull/3646)) by [@chaliy](https://github.com/chaliy)
- feat(jev): typed judgments as a capability and a guardrail engine ([#3644](https://github.com/everruns/everruns/pull/3644)) by [@chaliy](https://github.com/chaliy)
- docs(harnesses): define the harness, and propose one for the Framework ([#3641](https://github.com/everruns/everruns/pull/3641)) by [@chaliy](https://github.com/chaliy)
- feat(framework): direct model calls, and driver-declared credential env vars ([#3642](https://github.com/everruns/everruns/pull/3642)) by [@chaliy](https://github.com/chaliy)
- docs(ui): add reproducible demo screenshots ([#3643](https://github.com/everruns/everruns/pull/3643)) by [@chaliy](https://github.com/chaliy)
- fix(ui): render link-styled actions as anchors ([#3640](https://github.com/everruns/everruns/pull/3640)) by [@warp-factories](https://github.com/apps/warp-factories)
- chore(knowledge): propose agent MCP attachments with acts-as semantics ([#3636](https://github.com/everruns/everruns/pull/3636)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

All published crates ship at the platform version 0.29.0.

## [0.28.0] - 2026-09-16

### Highlights

- **Agent exposure management** - An agent's endpoints and triggers now have one home, and a new cross-agent Exposures view lists exposure across all agents. Publish moves to the endpoint, and an agent's exposure can be suspended ([#3624](https://github.com/everruns/everruns/pull/3624), [#3627](https://github.com/everruns/everruns/pull/3627), [#3621](https://github.com/everruns/everruns/pull/3621)).
- **Endpoint-attributed sessions and budgets** - Sessions and budgets now attribute to the endpoint they arrive through, and Slack and FCP endpoint budgets bind and enforce their limits. Previously configured endpoint budgets that were inert will begin enforcing ([#3623](https://github.com/everruns/everruns/pull/3623), [#3625](https://github.com/everruns/everruns/pull/3625)).
- **Channels re-parent from App to Agent** - Channels move from the retired App abstraction to the agent, with grandfathered apps synthesized into agents automatically ([#3618](https://github.com/everruns/everruns/pull/3618), [#3598](https://github.com/everruns/everruns/pull/3598)).

### What's Changed

- fix(budgets): bind Slack and FCP endpoint budgets ([#3625](https://github.com/everruns/everruns/pull/3625)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(plugins): make marketplace DNS tests deterministic ([#3622](https://github.com/everruns/everruns/pull/3622)) by [@warp-factories](https://github.com/apps/warp-factories)
- docs(how-to): add a guide for building a foreman agent ([#3630](https://github.com/everruns/everruns/pull/3630)) by [@chaliy](https://github.com/chaliy)
- test(slack): publish endpoints before routing checks ([#3629](https://github.com/everruns/everruns/pull/3629)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(apps): start new endpoints in draft ([#3628](https://github.com/everruns/everruns/pull/3628)) by [@warp-factories](https://github.com/apps/warp-factories)
- refactor(ui): make managed-provider copy overridable by a distribution ([#3617](https://github.com/everruns/everruns/pull/3617)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add a cross-agent Exposures view ([#3627](https://github.com/everruns/everruns/pull/3627)) by [@chaliy](https://github.com/chaliy)
- test(slack): prove per-endpoint Slack identity and manifest isolation ([#3626](https://github.com/everruns/everruns/pull/3626)) by [@chaliy](https://github.com/chaliy)
- feat(ui): give an agent's endpoints and triggers one home ([#3624](https://github.com/everruns/everruns/pull/3624)) by [@chaliy](https://github.com/chaliy)
- refactor(provider): make additive public-type changes non-breaking ([#3610](https://github.com/everruns/everruns/pull/3610)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): attribute sessions and budgets to endpoints ([#3623](https://github.com/everruns/everruns/pull/3623)) by [@chaliy](https://github.com/chaliy)
- feat(apps): move publish to the endpoint, add an agent exposure suspend ([#3621](https://github.com/everruns/everruns/pull/3621)) by [@chaliy](https://github.com/chaliy)
- fix(server): use portable agent fixture array by [@warp-factories](https://github.com/apps/warp-factories)
- fix(email): correct default sender typo ([#3619](https://github.com/everruns/everruns/pull/3619)) by [@warp-factories](https://github.com/apps/warp-factories)
- chore(deps): bump the cargo group with 2 updates ([#3616](https://github.com/everruns/everruns/pull/3616)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump marked from 18.0.11 to 18.0.12 in /apps/docs ([#3615](https://github.com/everruns/everruns/pull/3615)) by [@dependabot](https://github.com/apps/dependabot)
- feat(migrations): re-parent channels from App to Agent ([#3618](https://github.com/everruns/everruns/pull/3618)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump starlight-openapi from 0.26.0 to 0.26.2 in /apps/docs ([#3614](https://github.com/everruns/everruns/pull/3614)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump astro from 7.2.8 to 7.3.2 in /apps/docs ([#3613](https://github.com/everruns/everruns/pull/3613)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump @astrojs/markdown-satteri from 0.4.0 to 0.4.1 in /apps/docs ([#3612](https://github.com/everruns/everruns/pull/3612)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump starlight-links-validator from 0.25.2 to 0.25.3 in /apps/docs ([#3611](https://github.com/everruns/everruns/pull/3611)) by [@dependabot](https://github.com/apps/dependabot)
- fix(onboarding): surface pending organization invitations by [@warp-factories](https://github.com/apps/warp-factories)
- feat(migrations): synthesize agents for grandfathered apps ([#3598](https://github.com/everruns/everruns/pull/3598)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(api): expose own pending org invitations ([#3608](https://github.com/everruns/everruns/pull/3608)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(ui): name the org per request so Platform Chat stops duplicating ([#3609](https://github.com/everruns/everruns/pull/3609)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

Independently versioned crates published this cycle, classified with `cargo-semver-checks` against each crate's crates.io baseline. Four base crates carry a one-time breaking change and take the 0.x breaking slot (minor): the `#[non_exhaustive]` markers added to existing public enums (`ContentPart`, `CapabilityStatus`) and a variant added to the exhaustive `BudgetSubjectType` enum ([#3610](https://github.com/everruns/everruns/pull/3610), [#3623](https://github.com/everruns/everruns/pull/3623)) are breaking for external consumers, so `everruns-core`, `everruns-platform`, `everruns-provider`, and `everruns-model-profiles` bump their minor. Every other published crate takes a compatible patch bump to re-pin the cone.

Breaking (minor bump — 0.x breaking slot):
- `everruns-core` 0.22.0 → 0.23.0
- `everruns-model-profiles` 0.2.1 → 0.3.0
- `everruns-platform` 0.22.0 → 0.23.0
- `everruns-provider` 0.23.0 → 0.24.0

Additive (patch bump):
- `everruns` 0.21.1 → 0.21.2
- `everruns-anthropic` 0.18.6 → 0.18.7
- `everruns-ard` 0.18.5 → 0.18.6
- `everruns-bedrock` 0.18.6 → 0.18.7
- `everruns-builtins` 0.18.9 → 0.18.10
- `everruns-capability` 0.18.3 → 0.18.4
- `everruns-cli` 0.18.6 → 0.18.7
- `everruns-engine` 0.19.1 → 0.19.2
- `everruns-fireworks` 0.18.6 → 0.18.7
- `everruns-gemini` 0.18.6 → 0.18.7
- `everruns-host` 0.22.0 → 0.22.1
- `everruns-integrations-bashkit` 0.18.5 → 0.18.6
- `everruns-integrations-brave-search` 0.18.5 → 0.18.6
- `everruns-integrations-browserless` 0.18.5 → 0.18.6
- `everruns-integrations-cursor` 0.18.5 → 0.18.6
- `everruns-integrations-daytona` 0.18.5 → 0.18.6
- `everruns-integrations-deno` 0.19.2 → 0.19.3
- `everruns-integrations-docker` 0.18.5 → 0.18.6
- `everruns-integrations-duckduckgo` 0.18.5 → 0.18.6
- `everruns-integrations-e2b` 0.18.5 → 0.18.6
- `everruns-integrations-filesystem` 0.18.6 → 0.18.7
- `everruns-integrations-github` 0.18.5 → 0.18.6
- `everruns-integrations-lua` 0.18.5 → 0.18.6
- `everruns-integrations-openai-image` 0.18.5 → 0.18.6
- `everruns-integrations-openrouter-workspace` 0.18.5 → 0.18.6
- `everruns-integrations-parallel` 0.18.5 → 0.18.6
- `everruns-integrations-sprites` 0.18.5 → 0.18.6
- `everruns-integrations-web-fetch` 0.18.5 → 0.18.6
- `everruns-llmsim` 0.18.8 → 0.18.9
- `everruns-macros` 0.18.3 → 0.18.4
- `everruns-mai` 0.18.6 → 0.18.7
- `everruns-mcp` 0.19.6 → 0.19.7
- `everruns-meta` 0.18.6 → 0.18.7
- `everruns-openai` 0.18.6 → 0.18.7
- `everruns-openrouter` 0.18.6 → 0.18.7
- `everruns-test-support` 0.18.8 → 0.18.9
- `everruns-turbopuffer` 0.18.6 → 0.18.7

## [0.27.0] - 2026-09-15

### Highlights

- **Slack agent surface** - Agents now run natively in Slack. The agent surface is enabled end to end: replies stream token-by-token into the pane, a stop button cancels the running turn, agent status and the thread title show while a turn runs, thread context is persisted and fed to the agent, and replies post as markdown blocks with correlation metadata ([#3560](https://github.com/everruns/everruns/pull/3560), [#3564](https://github.com/everruns/everruns/pull/3564), [#3568](https://github.com/everruns/everruns/pull/3568), [#3581](https://github.com/everruns/everruns/pull/3581), [#3567](https://github.com/everruns/everruns/pull/3567), [#3563](https://github.com/everruns/everruns/pull/3563)).
- **Session environments** - A session now declares where its commands run and what they may touch, giving agents an explicit execution environment ([#3599](https://github.com/everruns/everruns/pull/3599)).
- **Endpoint-ID ingress routing** - Ingress routes mount on endpoint IDs, with reserved routing tag prefixes to keep session routing unambiguous ([#3593](https://github.com/everruns/everruns/pull/3593), [#3589](https://github.com/everruns/everruns/pull/3589)).
- **Agent-owned exposure replaces Apps** - The App abstraction is retired from the product surface in favor of agent-owned exposure ([#3590](https://github.com/everruns/everruns/pull/3590), [#3585](https://github.com/everruns/everruns/pull/3585)).

### What's Changed

- fix(ci): point the sample-repo exclude at its current path ([#3604](https://github.com/everruns/everruns/pull/3604)) by [@chaliy](https://github.com/chaliy)
- fix(server): let a Slack channel exist before its credentials do ([#3602](https://github.com/everruns/everruns/pull/3602)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): move shared exposure policy (EVE-1001) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(provider): type OpenRouter billing pressure ([#3549](https://github.com/everruns/everruns/pull/3549)) by [@warp-factories](https://github.com/apps/warp-factories)
- feat(ui): hide Apps from the product surface ([#3590](https://github.com/everruns/everruns/pull/3590)) by [@warp-factories](https://github.com/apps/warp-factories)
- refactor(examples): standardize Bashkit repo agent ([#3601](https://github.com/everruns/everruns/pull/3601)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): reserve endpoint routing tag prefixes (EVE-1002) ([#3589](https://github.com/everruns/everruns/pull/3589)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(ui): unify quality list mastheads ([#3577](https://github.com/everruns/everruns/pull/3577)) by [@warp-factories](https://github.com/apps/warp-factories)
- feat(environments): where a session's commands run, and what they may touch ([#3599](https://github.com/everruns/everruns/pull/3599)) by [@chaliy](https://github.com/chaliy)
- fix(scripts): allow Factory author metadata tuple ([#3600](https://github.com/everruns/everruns/pull/3600)) by [@warp-factories](https://github.com/apps/warp-factories)
- feat(server): mount ingress routes on endpoint IDs ([#3593](https://github.com/everruns/everruns/pull/3593)) by [@warp-factories](https://github.com/apps/warp-factories)
- refactor(examples): standardize Everruns support agent ([#3597](https://github.com/everruns/everruns/pull/3597)) by [@chaliy](https://github.com/chaliy)
- test(knowledge): add manual Slack test cases for the agent surface ([#3596](https://github.com/everruns/everruns/pull/3596)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): unify session strategy and invocation mode into SessionBinding ([#3595](https://github.com/everruns/everruns/pull/3595)) by [@chaliy](https://github.com/chaliy)
- fix(email): render brand mark and CTA button in mail clients ([#3594](https://github.com/everruns/everruns/pull/3594)) by [@chaliy](https://github.com/chaliy)
- feat(chat): collapse Platform Chat empty state into one centered welcome ([#3587](https://github.com/everruns/everruns/pull/3587)) by [@chaliy](https://github.com/chaliy)
- fix(okf): guard test case identifiers and titles ([#3575](https://github.com/everruns/everruns/pull/3575)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(ci): correct the stale sample-repo workspace exclude path ([#3591](https://github.com/everruns/everruns/pull/3591)) by [@chaliy](https://github.com/chaliy)
- fix(deps): clear RUSTSEC-2026-0285 by moving to rustls 0.23.45 ([#3592](https://github.com/everruns/everruns/pull/3592)) by [@chaliy](https://github.com/chaliy)
- fix(auth): honor X-Org-Id for session requests ([#3583](https://github.com/everruns/everruns/pull/3583)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(ui): clarify empty session transcript ([#3571](https://github.com/everruns/everruns/pull/3571)) by [@warp-factories](https://github.com/apps/warp-factories)
- chore(knowledge): cover missing manual UI surfaces ([#3574](https://github.com/everruns/everruns/pull/3574)) by [@warp-factories](https://github.com/apps/warp-factories)
- refactor(examples): establish support agent reference layout ([#3586](https://github.com/everruns/everruns/pull/3586)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): decide to retire the App abstraction for agent-owned exposure ([#3585](https://github.com/everruns/everruns/pull/3585)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): rename Platform Chat section to Branding on agent and harness forms ([#3584](https://github.com/everruns/everruns/pull/3584)) by [@chaliy](https://github.com/chaliy)
- feat(slack): show agent status and thread title in the pane ([#3581](https://github.com/everruns/everruns/pull/3581)) by [@chaliy](https://github.com/chaliy)
- fix(skills): cap Chrome's TLS version so agent-browser works behind the egress proxy ([#3582](https://github.com/everruns/everruns/pull/3582)) by [@chaliy](https://github.com/chaliy)
- fix(slack): treat a cancelled turn as finished on recovery ([#3580](https://github.com/everruns/everruns/pull/3580)) by [@chaliy](https://github.com/chaliy)
- fix(server): stop worker gRPC statuses carrying storage errors ([#3579](https://github.com/everruns/everruns/pull/3579)) by [@chaliy](https://github.com/chaliy)
- fix(server): sanitize unique conflict details ([#3578](https://github.com/everruns/everruns/pull/3578)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(ui): remove nested link buttons ([#3576](https://github.com/everruns/everruns/pull/3576)) by [@warp-factories](https://github.com/apps/warp-factories)
- chore(knowledge): record why the Slack channel moved to the agent surface ([#3573](https://github.com/everruns/everruns/pull/3573)) by [@chaliy](https://github.com/chaliy)
- test(server): lock in that members cannot create LLM providers ([#3572](https://github.com/everruns/everruns/pull/3572)) by [@chaliy](https://github.com/chaliy)
- fix(slack): filter unsupported message subtypes ([#3559](https://github.com/everruns/everruns/pull/3559)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(tests): sample the context-change baseline after the message's event lands ([#3570](https://github.com/everruns/everruns/pull/3570)) by [@chaliy](https://github.com/chaliy)
- feat(slack): stream pane replies token-by-token ([#3564](https://github.com/everruns/everruns/pull/3564)) by [@chaliy](https://github.com/chaliy)
- fix(ui): render org settings read-only for members ([#3569](https://github.com/everruns/everruns/pull/3569)) by [@chaliy](https://github.com/chaliy)
- feat(slack): cancel the running turn on the pane stop button ([#3568](https://github.com/everruns/everruns/pull/3568)) by [@chaliy](https://github.com/chaliy)
- feat(channel): persist ThreadContext and feed it Slack context changes ([#3567](https://github.com/everruns/everruns/pull/3567)) by [@chaliy](https://github.com/chaliy)
- fix(tests): skip the wait=true live test on a provider account block ([#3566](https://github.com/everruns/everruns/pull/3566)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): scope server name uniqueness to the org and to live rows ([#3565](https://github.com/everruns/everruns/pull/3565)) by [@chaliy](https://github.com/chaliy)
- feat(slack): post replies as markdown blocks with correlation metadata ([#3563](https://github.com/everruns/everruns/pull/3563)) by [@chaliy](https://github.com/chaliy)
- fix(slack): page thread backfill instead of silently cutting it at 100 ([#3562](https://github.com/everruns/everruns/pull/3562)) by [@chaliy](https://github.com/chaliy)
- fix(slack): honour Slack's Retry-After on a rate limit ([#3561](https://github.com/everruns/everruns/pull/3561)) by [@chaliy](https://github.com/chaliy)
- feat(slack): enable the agent surface ([#3560](https://github.com/everruns/everruns/pull/3560)) by [@chaliy](https://github.com/chaliy)
- refactor(slack): route delivery through ChannelDeliveryAdapter ([#3558](https://github.com/everruns/everruns/pull/3558)) by [@chaliy](https://github.com/chaliy)
- feat(slack): generate event_subscriptions in the app manifest ([#3557](https://github.com/everruns/everruns/pull/3557)) by [@chaliy](https://github.com/chaliy)
- fix(slack): notify Slack when a turn ends without a reply ([#3556](https://github.com/everruns/everruns/pull/3556)) by [@chaliy](https://github.com/chaliy)
- fix(models): harden mutation provider preconditions ([#3548](https://github.com/everruns/everruns/pull/3548)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(tooling): sync version-carrying dev-dependency pins ([#3555](https://github.com/everruns/everruns/pull/3555)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

Independently versioned crates published this cycle, classified with `cargo-semver-checks` (computed
deterministically by `scripts/plan-crate-release.py`). Four crates took breaking public-contract
changes and take the breaking **minor** bump (the breaking slot for `0.x`): `everruns-core`,
`everruns-host`, and `everruns-platform` carry the SessionBinding unification
([#3595](https://github.com/everruns/everruns/pull/3595)), session environments
([#3599](https://github.com/everruns/everruns/pull/3599)), endpoint-ID ingress routing
([#3593](https://github.com/everruns/everruns/pull/3593)), and the shared exposure-policy move
(EVE-1001); `everruns-provider` adds the `BillingPressure` variant to the exhaustive `LlmErrorKind`
enum ([#3549](https://github.com/everruns/everruns/pull/3549)). Because these sit near the base of
the graph, their breaking bumps close the whole publish cone: every published dependant that pinned
the old requirement takes a compatibility **patch** re-pin so it republishes against the new
versions. The `everruns` facade, `everruns-engine`, `everruns-builtins`, and
`everruns-integrations-filesystem` also carry additive source changes; the remaining patch bumps are
pure cone re-pins.

Breaking (minor), old → new:
- `everruns-core` 0.21.0 → 0.22.0
- `everruns-host` 0.21.0 → 0.22.0
- `everruns-platform` 0.21.0 → 0.22.0
- `everruns-provider` 0.22.0 → 0.23.0

Additive / behavior / cone re-pin (patch), old → new:
- `everruns` 0.21.0 → 0.21.1
- `everruns-engine` 0.19.0 → 0.19.1
- `everruns-model-profiles` 0.2.0 → 0.2.1
- `everruns-builtins` 0.18.8 → 0.18.9
- `everruns-capability` 0.18.2 → 0.18.3
- `everruns-macros` 0.18.2 → 0.18.3
- `everruns-mcp` 0.19.5 → 0.19.6
- `everruns-ard` 0.18.4 → 0.18.5
- `everruns-cli` 0.18.5 → 0.18.6
- `everruns-test-support` 0.18.7 → 0.18.8
- `everruns-llmsim` 0.18.7 → 0.18.8
- `everruns-meta` 0.18.5 → 0.18.6
- `everruns-anthropic` 0.18.5 → 0.18.6
- `everruns-bedrock` 0.18.5 → 0.18.6
- `everruns-fireworks` 0.18.5 → 0.18.6
- `everruns-gemini` 0.18.5 → 0.18.6
- `everruns-mai` 0.18.5 → 0.18.6
- `everruns-openai` 0.18.5 → 0.18.6
- `everruns-openrouter` 0.18.5 → 0.18.6
- `everruns-turbopuffer` 0.18.5 → 0.18.6
- `everruns-integrations-bashkit` 0.18.4 → 0.18.5
- `everruns-integrations-brave-search` 0.18.4 → 0.18.5
- `everruns-integrations-browserless` 0.18.4 → 0.18.5
- `everruns-integrations-cursor` 0.18.4 → 0.18.5
- `everruns-integrations-daytona` 0.18.4 → 0.18.5
- `everruns-integrations-deno` 0.19.1 → 0.19.2
- `everruns-integrations-docker` 0.18.4 → 0.18.5
- `everruns-integrations-duckduckgo` 0.18.4 → 0.18.5
- `everruns-integrations-e2b` 0.18.4 → 0.18.5
- `everruns-integrations-filesystem` 0.18.5 → 0.18.6
- `everruns-integrations-github` 0.18.4 → 0.18.5
- `everruns-integrations-lua` 0.18.4 → 0.18.5
- `everruns-integrations-openai-image` 0.18.4 → 0.18.5
- `everruns-integrations-openrouter-workspace` 0.18.4 → 0.18.5
- `everruns-integrations-parallel` 0.18.4 → 0.18.5
- `everruns-integrations-sprites` 0.18.4 → 0.18.5
- `everruns-integrations-web-fetch` 0.18.4 → 0.18.5

No published crate was deleted or absorbed this cycle.

## [0.26.0] - 2026-09-13

### Highlights

- **PDF input with file attachments** - Agents can now accept PDF documents as file attachments alongside text input ([#3535](https://github.com/everruns/everruns/pull/3535)).
- **Muse image model** - A new Muse image-generation model with a configurable fallback ([#3523](https://github.com/everruns/everruns/pull/3523)).
- **Quick-connect provider grid** - Connecting an LLM provider is now a one-click grid in the UI ([#3526](https://github.com/everruns/everruns/pull/3526)).
- **Native async tool execution on durable workers** - Long-running tool calls execute natively on durable workers instead of blocking a turn ([#3466](https://github.com/everruns/everruns/pull/3466)).
- **Synchronous wait-for-completion** - A non-streaming wait-for-completion path spanning drivers, the sessions API, and the framework ([#3541](https://github.com/everruns/everruns/pull/3541)).
- **Agent discovery documents** - The server serves agent discovery documents, and create_agent/session/message descriptions surface their argument constraints ([#3533](https://github.com/everruns/everruns/pull/3533), [#3530](https://github.com/everruns/everruns/pull/3530)).

### What's Changed

- feat(image-gen): add Muse image model with configurable fallback ([#3523](https://github.com/everruns/everruns/pull/3523)) by [@chaliy](https://github.com/chaliy)
- test(builtins): exercise runtime capability configuration ([#3484](https://github.com/everruns/everruns/pull/3484)) by [@chaliy](https://github.com/chaliy)
- test(test-support): complete fixture and loop unit review ([#3480](https://github.com/everruns/everruns/pull/3480)) by [@chaliy](https://github.com/chaliy)
- feat(ui): quick-connect grid for LLM providers ([#3526](https://github.com/everruns/everruns/pull/3526)) by [@chaliy](https://github.com/chaliy)
- fix(server): claim session schedules atomically so replicas cannot double-fire ([#3527](https://github.com/everruns/everruns/pull/3527)) by [@chaliy](https://github.com/chaliy)
- fix(models): default OpenAI orgs to GPT-5.6 Terra, never an embedding model ([#3528](https://github.com/everruns/everruns/pull/3528)) by [@chaliy](https://github.com/chaliy)
- fix(discovery): surface argument constraints in create_agent/session/message descriptions ([#3530](https://github.com/everruns/everruns/pull/3530)) by [@chaliy](https://github.com/chaliy)
- fix(ui): render tool timeline rows as one-liners ([#3531](https://github.com/everruns/everruns/pull/3531)) by [@chaliy](https://github.com/chaliy)
- refactor(plugins): remove everruns-dev plugin and unify on everruns ([#3529](https://github.com/everruns/everruns/pull/3529)) by [@chaliy](https://github.com/chaliy)
- feat(mcp-oauth): allow switching accounts on the authorize page ([#3532](https://github.com/everruns/everruns/pull/3532)) by [@chaliy](https://github.com/chaliy)
- feat(server): serve agent discovery documents ([#3533](https://github.com/everruns/everruns/pull/3533)) by [@chaliy](https://github.com/chaliy)
- fix(plugins): list only everruns in agent marketplaces ([#3534](https://github.com/everruns/everruns/pull/3534)) by [@chaliy](https://github.com/chaliy)
- docs(sre): document agent discovery endpoints and the proxy rule they need ([#3537](https://github.com/everruns/everruns/pull/3537)) by [@chaliy](https://github.com/chaliy)
- fix(openrouter): advertise xhigh reasoning effort in discovery ([#3536](https://github.com/everruns/everruns/pull/3536)) by [@chaliy](https://github.com/chaliy)
- refactor(openrouter): carry routing as opaque driver option ([#3538](https://github.com/everruns/everruns/pull/3538)) by [@chaliy](https://github.com/chaliy)
- feat(files): add PDF input support with file attachments ([#3535](https://github.com/everruns/everruns/pull/3535)) by [@chaliy](https://github.com/chaliy)
- feat(nonstreaming): wait-for-completion across drivers, sessions API, and framework ([#3541](https://github.com/everruns/everruns/pull/3541)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): trim the dead legacy CRUD from PlatformStore ([#3542](https://github.com/everruns/everruns/pull/3542)) by [@chaliy](https://github.com/chaliy)
- fix(tests): make live workflow teardown assert, and stop it leaking ([#3543](https://github.com/everruns/everruns/pull/3543)) by [@chaliy](https://github.com/chaliy)
- fix(ui): report a failed logout instead of rejecting unhandled ([#3544](https://github.com/everruns/everruns/pull/3544)) by [@chaliy](https://github.com/chaliy)
- fix(tests): delete sessions in the live-provider workflow teardowns ([#3545](https://github.com/everruns/everruns/pull/3545)) by [@chaliy](https://github.com/chaliy)
- docs(evals): record Astra behavior comparison ([#3546](https://github.com/everruns/everruns/pull/3546)) by [@chaliy](https://github.com/chaliy)
- feat(compaction): emit structured lifecycle events attempt/skip/install/fail ([#3539](https://github.com/everruns/everruns/pull/3539)) by [@chaliy](https://github.com/chaliy)
- feat(examples): prototype OpenAI websocket steering ([#3524](https://github.com/everruns/everruns/pull/3524)) by [@chaliy](https://github.com/chaliy)
- fix(provider): complete Responses unit test review ([#3483](https://github.com/everruns/everruns/pull/3483)) by [@chaliy](https://github.com/chaliy)
- feat(tools): integrate native async execution with durable workers ([#3466](https://github.com/everruns/everruns/pull/3466)) by [@chaliy](https://github.com/chaliy)
- fix(builtins): honor timezones and strengthen tool contracts ([#3485](https://github.com/everruns/everruns/pull/3485)) by [@chaliy](https://github.com/chaliy)
- chore(ui): refresh non-major dependencies ([#3540](https://github.com/everruns/everruns/pull/3540)) by [@warp-factories](https://github.com/apps/warp-factories)
- fix(provider): omit reasoning include on continuations ([#3550](https://github.com/everruns/everruns/pull/3550)) by [@chaliy](https://github.com/chaliy)
- docs(framework): turn agent examples into teaching workflows ([#3547](https://github.com/everruns/everruns/pull/3547)) by [@chaliy](https://github.com/chaliy)
- feat(openai): account for cache writes and enforce Astra limits ([#3525](https://github.com/everruns/everruns/pull/3525)) by [@chaliy](https://github.com/chaliy)
- chore(tooling): remove repo-local Linear MCP config ([#3553](https://github.com/everruns/everruns/pull/3553)) by [@chaliy](https://github.com/chaliy)
- refactor(examples): keep agent assets under src ([#3552](https://github.com/everruns/everruns/pull/3552)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

Independently versioned crates published this cycle, classified with `cargo-semver-checks` (computed
deterministically by `scripts/plan-crate-release.py`). Seven crates took breaking public-contract
changes and take the breaking **minor** bump (the breaking slot for `0.x`); `everruns-provider`
carries the routing refactor ([#3538](https://github.com/everruns/everruns/pull/3538)) that removed
the `OpenRouter*` routing structs/consts and the `openrouter_routing` builder in favor of an opaque
driver option, plus new variants on exhaustive content/stream enums from PDF input
([#3535](https://github.com/everruns/everruns/pull/3535)) and native async tool calls
([#3466](https://github.com/everruns/everruns/pull/3466)); that change ripples up through
`everruns-core`, `everruns-engine`, `everruns-host`, `everruns-platform`, and the `everruns` facade.
`everruns-model-profiles` is breaking on its own — cache-write cost accounting
([#3525](https://github.com/everruns/everruns/pull/3525)) added a `cache_write` field to the
exhaustively-constructible `ModelCost`/`CostTier` structs. Everything else is additive or a
compatibility re-pin (patch), including the cone cascade across the wire-protocol drivers and
integrations.

Breaking (minor), old → new:
- `everruns-provider` 0.21.0 → 0.22.0
- `everruns-core` 0.20.0 → 0.21.0
- `everruns-engine` 0.18.4 → 0.19.0
- `everruns-host` 0.20.6 → 0.21.0
- `everruns-platform` 0.20.0 → 0.21.0
- `everruns` 0.20.1 → 0.21.0
- `everruns-model-profiles` 0.1.0 → 0.2.0

Additive / behavior (patch), old → new:
- `everruns-builtins` 0.18.7 → 0.18.8
- `everruns-capability` 0.18.1 → 0.18.2
- `everruns-macros` 0.18.1 → 0.18.2
- `everruns-mcp` 0.19.4 → 0.19.5
- `everruns-ard` 0.18.3 → 0.18.4
- `everruns-cli` 0.18.4 → 0.18.5
- `everruns-test-support` 0.18.6 → 0.18.7
- `everruns-llmsim` 0.18.6 → 0.18.7
- Wire-protocol drivers `everruns-anthropic`, `everruns-bedrock`, `everruns-fireworks`, `everruns-gemini`, `everruns-mai`, `everruns-meta`, `everruns-openai`, `everruns-openrouter`, `everruns-turbopuffer` each patch-bumped to `0.18.5`.
- All `everruns-integrations-*` crates patch-bumped to `0.18.4` (except `-filesystem` `0.18.5`, `-deno` `0.19.1`).

No published crate was deleted or absorbed this cycle.

## [0.25.0] - 2026-09-11

### Highlights

- **Hierarchical AGENTS.md as conversation context** - Agent instructions now resolve `AGENTS.md` files hierarchically and are injected as the leading user-role message of each turn, keeping untrusted workspace instructions below harness safety instructions in the instruction hierarchy ([#3501](https://github.com/everruns/everruns/pull/3501)).
- **Platform Chat for every user** - Each user gets a precreated, pinned Platform Chat thread, and the Platform Chat capability set is widened so it can drive more of the control plane ([#3508](https://github.com/everruns/everruns/pull/3508), [#3507](https://github.com/everruns/everruns/pull/3507)).
- **Capability deprecation lifecycle** - Capabilities can now be marked `Deprecated` (still functional, surfaces warn) or `Retired` (inert and hidden), and the `platform_management` capability was retired via the new lifecycle ([#3513](https://github.com/everruns/everruns/pull/3513)).
- **Unified `everruns` command tree for MCP and CLI** - A noun-verb command tree is now exposed over MCP, and a host can name the root token of its own command tree from the CLI ([#3490](https://github.com/everruns/everruns/pull/3490), [#3496](https://github.com/everruns/everruns/pull/3496)).
- **Safer provider onboarding and model management** - Provider API keys are validated before being stored, a configured key reliably produces a usable org, discovered models are adopted instead of conflicting on explicit create, and disabled models can be re-enabled ([#3516](https://github.com/everruns/everruns/pull/3516), [#3515](https://github.com/everruns/everruns/pull/3515), [#3517](https://github.com/everruns/everruns/pull/3517), [#3512](https://github.com/everruns/everruns/pull/3512)).

### What's Changed

- chore(deps): bump the npm_and_yarn group across 2 directories with 5 updates ([#3482](https://github.com/everruns/everruns/pull/3482)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump marked from 18.0.9 to 18.0.11 in /apps/docs ([#3459](https://github.com/everruns/everruns/pull/3459)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump zod from 4.4.3 to 4.5.4 in /apps/ui ([#3464](https://github.com/everruns/everruns/pull/3464)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump zod from 4.4.3 to 4.5.4 in /apps/docs ([#3460](https://github.com/everruns/everruns/pull/3460)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump the cargo group across 1 directory with 2 updates ([#3489](https://github.com/everruns/everruns/pull/3489)) by [@dependabot](https://github.com/apps/dependabot)
- feat(mcp): add the everruns noun-verb command tree ([#3490](https://github.com/everruns/everruns/pull/3490)) by [@chaliy](https://github.com/chaliy)
- feat(examples): add a bashkit-backed repo release agent example ([#3491](https://github.com/everruns/everruns/pull/3491)) by [@chaliy](https://github.com/chaliy)
- docs(framework): show the essential code on each example page ([#3492](https://github.com/everruns/everruns/pull/3492)) by [@chaliy](https://github.com/chaliy)
- refactor(examples): share one terminal observer across the agent examples ([#3493](https://github.com/everruns/everruns/pull/3493)) by [@chaliy](https://github.com/chaliy)
- fix(release): republish the everruns facade and close the under-bump hole ([#3494](https://github.com/everruns/everruns/pull/3494)) by [@chaliy](https://github.com/chaliy)
- fix(deps): clear the high advisories in the UI and docs dependency trees ([#3497](https://github.com/everruns/everruns/pull/3497)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump @astrojs/markdown-satteri to 0.4.0 in /apps/docs ([#3461](https://github.com/everruns/everruns/pull/3461)) by [@dependabot](https://github.com/apps/dependabot)
- fix(cli): stop the command tree making a wrong guess look valid ([#3495](https://github.com/everruns/everruns/pull/3495)) by [@chaliy](https://github.com/chaliy)
- feat(cli): let a host name the root token of its own command tree ([#3496](https://github.com/everruns/everruns/pull/3496)) by [@chaliy](https://github.com/chaliy)
- refactor(mcp): make --help the single source of truth for tree command flags ([#3498](https://github.com/everruns/everruns/pull/3498)) by [@chaliy](https://github.com/chaliy)
- refactor(builtins): use write_todos only for substantial multi-step work ([#3499](https://github.com/everruns/everruns/pull/3499)) by [@chaliy](https://github.com/chaliy)
- fix(provider): stop dropping Responses tool calls the added frame missed ([#3500](https://github.com/everruns/everruns/pull/3500)) by [@chaliy](https://github.com/chaliy)
- test(gemini): stop asserting that no stream reconnect happened ([#3502](https://github.com/everruns/everruns/pull/3502)) by [@chaliy](https://github.com/chaliy)
- feat(agent-instructions): resolve AGENTS.md hierarchically as conversation context ([#3501](https://github.com/everruns/everruns/pull/3501)) by [@chaliy](https://github.com/chaliy)
- docs(readme): move Everruns banner before Build an agent ([#3504](https://github.com/everruns/everruns/pull/3504)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit 0.17 to 0.18 ([#3505](https://github.com/everruns/everruns/pull/3505)) by [@chaliy](https://github.com/chaliy)
- fix(ui): align provider cards with the standard card anatomy ([#3506](https://github.com/everruns/everruns/pull/3506)) by [@chaliy](https://github.com/chaliy)
- feat(ui): precreate and pin a Platform Chat thread for every user ([#3508](https://github.com/everruns/everruns/pull/3508)) by [@chaliy](https://github.com/chaliy)
- docs: point readers at Everruns Cloud ([#3509](https://github.com/everruns/everruns/pull/3509)) by [@chaliy](https://github.com/chaliy)
- feat(harnesses): widen Platform Chat capability set ([#3507](https://github.com/everruns/everruns/pull/3507)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): move manual test cases into the OKF bundle ([#3514](https://github.com/everruns/everruns/pull/3514)) by [@chaliy](https://github.com/chaliy)
- fix(models): allow enabling a disabled model ([#3512](https://github.com/everruns/everruns/pull/3512)) by [@chaliy](https://github.com/chaliy)
- chore: move test fixtures into their owning crates ([#3510](https://github.com/everruns/everruns/pull/3510)) by [@chaliy](https://github.com/chaliy)
- fix(providers): make a configured provider key actually produce a usable org ([#3515](https://github.com/everruns/everruns/pull/3515)) by [@chaliy](https://github.com/chaliy)
- fix(models): adopt a discovered model instead of conflicting on explicit create ([#3517](https://github.com/everruns/everruns/pull/3517)) by [@chaliy](https://github.com/chaliy)
- fix(provider): report the account-attestation gate as its own error ([#3518](https://github.com/everruns/everruns/pull/3518)) by [@chaliy](https://github.com/chaliy)
- fix(ui): report failed Models page actions instead of rejecting unhandled ([#3521](https://github.com/everruns/everruns/pull/3521)) by [@chaliy](https://github.com/chaliy)
- feat(harnesses): code-defined icons for built-in harnesses ([#3519](https://github.com/everruns/everruns/pull/3519)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities)!: deprecation lifecycle, and retire platform_management ([#3513](https://github.com/everruns/everruns/pull/3513)) by [@chaliy](https://github.com/chaliy)
- feat(onboarding): validate provider API key before storing it ([#3516](https://github.com/everruns/everruns/pull/3516)) by [@chaliy](https://github.com/chaliy)
- ci: shard compile-bound jobs across matrix legs ([#3511](https://github.com/everruns/everruns/pull/3511)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

Independently versioned crates published this cycle, classified with `cargo-semver-checks` (computed
deterministically by `scripts/plan-crate-release.py`). Three crates took breaking public-contract
changes — `everruns-core` (a new `CapabilityStatus::Retired` variant on a non-`#[non_exhaustive]`
enum), `everruns-platform` (removed `platform_management` tool structs), and `everruns-provider` (a
new `LlmErrorKind::AttestationRequired` variant on an exhaustive enum) — plus `everruns-integrations-deno`
for a removed Cargo feature; each takes a breaking `0.x` minor bump. Everything else is additive or a
compatibility re-pin (patch), including the `everruns-provider` cone cascade across the wire-protocol
drivers.

Breaking (minor):
- `everruns-core` 0.19.1 → 0.20.0 (new `CapabilityStatus::Retired` variant; new public conversation-context fields/methods)
- `everruns-platform` 0.19.2 → 0.20.0 (removed the `platform_management` tool structs; added harness `icon` fields)
- `everruns-provider` 0.20.1 → 0.21.0 (new `LlmErrorKind::AttestationRequired` variant on an exhaustive enum; attestation-requirement parsing helpers)
- `everruns-integrations-deno` 0.18.2 → 0.19.0 (removed the `deno-live-tests` Cargo feature)

Additive / behavior (patch):
- `everruns-anthropic` 0.18.3 → 0.18.4 (classify Models API errors at the boundary)
- `everruns-engine` 0.18.3 → 0.18.4 (collect conversation-context contributions)
- `everruns-builtins` 0.18.6 → 0.18.7 (hierarchical AGENTS.md; write_todos gating)

Cone cascade — compatibility patch republish to re-pin `everruns-core`/`everruns-platform`/`everruns-provider` at their new requirements (own contract unchanged):
- `everruns` 0.20.0 → 0.20.1, `everruns-ard` 0.18.2 → 0.18.3, `everruns-host` 0.20.5 → 0.20.6, `everruns-mcp` 0.19.3 → 0.19.4, `everruns-test-support` 0.18.5 → 0.18.6, `everruns-turbopuffer` 0.18.3 → 0.18.4
- wire-protocol drivers re-pinning `everruns-provider` `0.21`: `everruns-bedrock`, `everruns-fireworks`, `everruns-gemini`, `everruns-mai`, `everruns-meta`, `everruns-openai`, `everruns-openrouter` 0.18.3 → 0.18.4; `everruns-llmsim` 0.18.5 → 0.18.6; `everruns-cli` 0.18.3 → 0.18.4
- `everruns-integrations-*` 0.18.2 → 0.18.3 (`bashkit`, `brave-search`, `browserless`, `cursor`, `daytona`, `docker`, `duckduckgo`, `e2b`, `github`, `lua`, `openai-image`, `openrouter-workspace`, `parallel`, `sprites`, `web-fetch`; `filesystem` 0.18.3 → 0.18.4; `deno` takes a breaking bump above)

No crates were deleted or absorbed this cycle.

### Migration Notes

- Downstream consumers of `everruns-core` that exhaustively `match` on `CapabilityStatus` must add a `Retired` arm; the enum is not `#[non_exhaustive]`.
- Consumers of `everruns-platform` that referenced the `platform_management` tool structs (`ReadHarnessesTool`, `ManageHarnessesTool`, `ReadAgentsTool`, etc.) must migrate — the `platform_management` capability has been retired.
- Downstream consumers of `everruns-provider` that exhaustively `match` on `LlmErrorKind` must add an `AttestationRequired` arm; the enum is not `#[non_exhaustive]`.

## [0.24.0] - 2026-09-09

### Highlights

- **~3.5x faster agent startup** - Agent startup-to-ready latency cut by roughly 3.5x ([#3486](https://github.com/everruns/everruns/pull/3486)).
- **MCP URL-mode elicitation with a consent pause** - MCP elicitation now works in URL mode on both sides, with an explicit consent pause surfaced in the UI ([#3354](https://github.com/everruns/everruns/pull/3354)).
- **Gen-AI and OpenInference trace conventions** - Observability now emits Gen-AI agent and OpenInference trace conventions for standard agent tracing ([#3353](https://github.com/everruns/everruns/pull/3353)).
- **Expanded model catalog** - Added OpenAI GPT-6 Astra, Claude Fable 5.1, and Muse Spark 1.3 profiles with live-matrix coverage ([#3363](https://github.com/everruns/everruns/pull/3363), [#3351](https://github.com/everruns/everruns/pull/3351), [#3352](https://github.com/everruns/everruns/pull/3352)).
- **Broad provider wire-contract hardening** - A large sweep of driver and provider fixes plus expanded contract tests across Anthropic, OpenAI, Gemini, OpenRouter, Bedrock, MAI, Meta, and Fireworks, tightening streaming, usage, reasoning, and request-shaping behavior.

### What's Changed

- fix(release): cascade-bump integration crates and gate the publish cone ([#3286](https://github.com/everruns/everruns/pull/3286)) by [@chaliy](https://github.com/chaliy)
- fix(release): republish everruns facade as 0.19.1 ([#3287](https://github.com/everruns/everruns/pull/3287)) by [@chaliy](https://github.com/chaliy)
- fix(ci): gate postgres integration on all provider crates ([#3289](https://github.com/everruns/everruns/pull/3289)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump distroless/cc-debian12 in /crates/worker ([#3282](https://github.com/everruns/everruns/pull/3282)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump distroless/cc-debian12 in /crates/server ([#3281](https://github.com/everruns/everruns/pull/3281)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump distroless/cc-debian12 in /docker ([#3283](https://github.com/everruns/everruns/pull/3283)) by [@dependabot](https://github.com/apps/dependabot)
- fix(ci): stop reporting a pass for runs that executed nothing ([#3290](https://github.com/everruns/everruns/pull/3290)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the cargo group with 2 updates ([#3284](https://github.com/everruns/everruns/pull/3284)) by [@dependabot](https://github.com/apps/dependabot)
- fix(reasoning): persist Chat Completions reasoning, and run the tests CI never ran ([#3288](https://github.com/everruns/everruns/pull/3288)) by [@chaliy](https://github.com/chaliy)
- fix(ci): repair the workflow tests that first ran on main ([#3291](https://github.com/everruns/everruns/pull/3291)) by [@chaliy](https://github.com/chaliy)
- chore(agents): drop the GitHub API token guidance ([#3293](https://github.com/everruns/everruns/pull/3293)) by [@chaliy](https://github.com/chaliy)
- chore(models): retire sunset models and seed Bedrock Claude 5 ([#3294](https://github.com/everruns/everruns/pull/3294)) by [@chaliy](https://github.com/chaliy)
- fix(ui): lock the chat composer when no model is available ([#3295](https://github.com/everruns/everruns/pull/3295)) by [@chaliy](https://github.com/chaliy)
- fix(ui): stop losing the first message of a fresh chat thread ([#3296](https://github.com/everruns/everruns/pull/3296)) by [@chaliy](https://github.com/chaliy)
- fix(ci): give the live provider matrix its own job and gate ([#3297](https://github.com/everruns/everruns/pull/3297)) by [@chaliy](https://github.com/chaliy)
- chore(models): retire Claude Sonnet 4 ([#3298](https://github.com/everruns/everruns/pull/3298)) by [@chaliy](https://github.com/chaliy)
- fix(ci): skip live workflow tests when the provider account is blocked ([#3299](https://github.com/everruns/everruns/pull/3299)) by [@chaliy](https://github.com/chaliy)
- fix(ci): surface live-provider skips in a green run's step summary ([#3300](https://github.com/everruns/everruns/pull/3300)) by [@chaliy](https://github.com/chaliy)
- fix(ci): echo live-provider skips into the job log, not just the summary ([#3301](https://github.com/everruns/everruns/pull/3301)) by [@chaliy](https://github.com/chaliy)
- fix(scripts): install just without the GitHub API so cloud sessions get it ([#3302](https://github.com/everruns/everruns/pull/3302)) by [@chaliy](https://github.com/chaliy)
- fix(scripts): verify gh and caddy checksums in the cloud bootstrap ([#3303](https://github.com/everruns/everruns/pull/3303)) by [@chaliy](https://github.com/chaliy)
- fix(evals): send typed ReasoningEffort from the generic eval subject ([#3331](https://github.com/everruns/everruns/pull/3331)) by [@claude](https://github.com/apps/claude)
- fix(everruns): disable repository Git hooks in LocalGitWorkspaceProvider ([#3304](https://github.com/everruns/everruns/pull/3304)) by [@chaliy](https://github.com/chaliy)
- fix(engine): prevent replay of provider-executed OpenRouter server tools ([#3305](https://github.com/everruns/everruns/pull/3305)) by [@chaliy](https://github.com/chaliy)
- fix(tools): validate arguments and enable strict schemas ([#3336](https://github.com/everruns/everruns/pull/3336)) by [@chaliy](https://github.com/chaliy)
- fix(budgets): price retrieval embeddings ([#3307](https://github.com/everruns/everruns/pull/3307)) by [@chaliy](https://github.com/chaliy)
- fix(core): exclude MCP connection secrets from serialized execution snapshots ([#3308](https://github.com/everruns/everruns/pull/3308)) by [@chaliy](https://github.com/chaliy)
- fix(host): enforce `user_prompt_submit` hooks on finalized steering ([#3309](https://github.com/everruns/everruns/pull/3309)) by [@chaliy](https://github.com/chaliy)
- fix(server): enforce org-effective feature flags for gRPC platform commands ([#3311](https://github.com/everruns/everruns/pull/3311)) by [@chaliy](https://github.com/chaliy)
- Preserve generation estimates when folding compaction cost (fix budgets) ([#3306](https://github.com/everruns/everruns/pull/3306)) by [@chaliy](https://github.com/chaliy)
- fix(ci): redact security alert report details ([#3318](https://github.com/everruns/everruns/pull/3318)) by [@chaliy](https://github.com/chaliy)
- fix(host): secure local event log opening ([#3310](https://github.com/everruns/everruns/pull/3310)) by [@chaliy](https://github.com/chaliy)
- fix(agents): enforce HARNESS_VIEW before exposing effective_harness metadata ([#3312](https://github.com/everruns/everruns/pull/3312)) by [@chaliy](https://github.com/chaliy)
- fix(ui): gate skills server prefetch ([#3319](https://github.com/everruns/everruns/pull/3319)) by [@chaliy](https://github.com/chaliy)
- fix(dev): generate private per-prefix KEK for local persisted provider keys ([#3320](https://github.com/everruns/everruns/pull/3320)) by [@chaliy](https://github.com/chaliy)
- fix(server): require admin for organization updates ([#3315](https://github.com/everruns/everruns/pull/3315)) by [@chaliy](https://github.com/chaliy)
- fix(providers): protect managed model catalogs ([#3316](https://github.com/everruns/everruns/pull/3316)) by [@chaliy](https://github.com/chaliy)
- fix(guardrails): make secret-leak judge stage-agnostic and add test ([#3317](https://github.com/everruns/everruns/pull/3317)) by [@chaliy](https://github.com/chaliy)
- fix(evals): surface event stream lag ([#3322](https://github.com/everruns/everruns/pull/3322)) by [@chaliy](https://github.com/chaliy)
- fix(everruns): preserve Agent Plugins v1 name validation during capability validation ([#3323](https://github.com/everruns/everruns/pull/3323)) by [@chaliy](https://github.com/chaliy)
- fix(cli): use versioned /v1/ API paths for plugins, skills, and knowledge-bases ([#3326](https://github.com/everruns/everruns/pull/3326)) by [@chaliy](https://github.com/chaliy)
- fix(ci): include knowledge job in aggregate Build Check ([#3328](https://github.com/everruns/everruns/pull/3328)) by [@chaliy](https://github.com/chaliy)
- fix(models): preserve verbosity in merged profiles ([#3329](https://github.com/everruns/everruns/pull/3329)) by [@chaliy](https://github.com/chaliy)
- fix(host): prevent concurrent JSONL writer corruption ([#3325](https://github.com/everruns/everruns/pull/3325)) by [@chaliy](https://github.com/chaliy)
- fix(evals): allow generic workspace writes ([#3324](https://github.com/everruns/everruns/pull/3324)) by [@chaliy](https://github.com/chaliy)
- chore(deno): mark the Deno integration unsupported and drop its live tests ([#3335](https://github.com/everruns/everruns/pull/3335)) by [@claude](https://github.com/apps/claude)
- fix(tests): truncate live response previews on char boundaries ([#3340](https://github.com/everruns/everruns/pull/3340)) by [@claude](https://github.com/apps/claude)
- fix(models): allow clearing organization default model ([#3321](https://github.com/everruns/everruns/pull/3321)) by [@chaliy](https://github.com/chaliy)
- fix(local): serialize reconnect with wake fallback ([#3327](https://github.com/everruns/everruns/pull/3327)) by [@chaliy](https://github.com/chaliy)
- fix(everruns): split reviewed and canonical session-event surfaces ([#3313](https://github.com/everruns/everruns/pull/3313)) by [@chaliy](https://github.com/chaliy)
- feat(events): record mid-session model changes in the transcript ([#3346](https://github.com/everruns/everruns/pull/3346)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): limit run summary utility spend ([#3330](https://github.com/everruns/everruns/pull/3330)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep active voice stop control enabled ([#3333](https://github.com/everruns/everruns/pull/3333)) by [@chaliy](https://github.com/chaliy)
- fix(provider): reject semantic model suffix fallbacks ([#3334](https://github.com/everruns/everruns/pull/3334)) by [@chaliy](https://github.com/chaliy)
- fix(core): prevent spawn target narration spoofing ([#3337](https://github.com/everruns/everruns/pull/3337)) by [@chaliy](https://github.com/chaliy)
- fix(server): reject git source redirects ([#3339](https://github.com/everruns/everruns/pull/3339)) by [@chaliy](https://github.com/chaliy)
- fix(engine): guard retained reasoning output ([#3338](https://github.com/everruns/everruns/pull/3338)) by [@chaliy](https://github.com/chaliy)
- fix(ci): include live provider matrix in build check ([#3332](https://github.com/everruns/everruns/pull/3332)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump rust from 1.97.1-slim to 1.98.0-slim in /crates/worker ([#3343](https://github.com/everruns/everruns/pull/3343)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump rust from 1.97.1-slim-bookworm to 1.98.0-slim-bookworm in /docker ([#3344](https://github.com/everruns/everruns/pull/3344)) by [@dependabot](https://github.com/apps/dependabot)
- fix(ui): patch browserslist advisories in the UI lockfile ([#3347](https://github.com/everruns/everruns/pull/3347)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump rust from 1.97.1-slim to 1.98.0-slim in /crates/server ([#3342](https://github.com/everruns/everruns/pull/3342)) by [@dependabot](https://github.com/apps/dependabot)
- fix(tests): assert message-history index support, not planner choice ([#3348](https://github.com/everruns/everruns/pull/3348)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the cargo group with 9 updates ([#3345](https://github.com/everruns/everruns/pull/3345)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): migrate to argon2 0.6 with a cross-version hash test ([#3349](https://github.com/everruns/everruns/pull/3349)) by [@chaliy](https://github.com/chaliy)
- feat(models): add Claude Fable 5.1 profile, seed it, and cover it in the live matrix ([#3351](https://github.com/everruns/everruns/pull/3351)) by [@chaliy](https://github.com/chaliy)
- feat(models): add Muse Spark 1.3 and move Meta coverage onto it ([#3352](https://github.com/everruns/everruns/pull/3352)) by [@chaliy](https://github.com/chaliy)
- docs: lead README with framework ([`ab13179`](https://github.com/everruns/everruns/commit/ab13179f82adb5df2fd07848205d1490faff3d0d)) by [@chaliy](https://github.com/chaliy)
- docs(readme): add Everruns banner ([#3355](https://github.com/everruns/everruns/pull/3355)) by [@chaliy](https://github.com/chaliy)
- feat(observability): Gen-AI agent and OpenInference trace conventions ([#3353](https://github.com/everruns/everruns/pull/3353)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the npm_and_yarn group across 1 directory with 2 updates ([#3357](https://github.com/everruns/everruns/pull/3357)) by [@dependabot](https://github.com/apps/dependabot)
- docs(readme): refine framework entry point ([#3359](https://github.com/everruns/everruns/pull/3359)) by [@chaliy](https://github.com/chaliy)
- fix(server): honour NATS_URL credentials and cut Sentry noise from prod logs ([#3356](https://github.com/everruns/everruns/pull/3356)) by [@chaliy](https://github.com/chaliy)
- docs(observability): OpenTelemetry page, and fix the OTLP traces endpoint ([#3360](https://github.com/everruns/everruns/pull/3360)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): URL mode elicitation on both sides, with a consent pause in the UI ([#3354](https://github.com/everruns/everruns/pull/3354)) by [@chaliy](https://github.com/chaliy)
- fix(platform): surface partial script failures and composed boolean flags ([#3358](https://github.com/everruns/everruns/pull/3358)) by [@chaliy](https://github.com/chaliy)
- feat(examples): add runnable framework agents ([#3361](https://github.com/everruns/everruns/pull/3361)) by [@chaliy](https://github.com/chaliy)
- fix(ci): back off before retrying a live turn that failed transiently ([#3362](https://github.com/everruns/everruns/pull/3362)) by [@chaliy](https://github.com/chaliy)
- feat(models): add OpenAI GPT-6 Astra profile, favorite, and live-matrix coverage ([#3363](https://github.com/everruns/everruns/pull/3363)) by [@chaliy](https://github.com/chaliy)
- feat(examples): add real framework agent demos ([#3364](https://github.com/everruns/everruns/pull/3364)) by [@chaliy](https://github.com/chaliy)
- feat(release): generate release cards ([#3365](https://github.com/everruns/everruns/pull/3365)) by [@chaliy](https://github.com/chaliy)
- feat(ci): report which providers the live matrix actually exercised ([#3366](https://github.com/everruns/everruns/pull/3366)) by [@chaliy](https://github.com/chaliy)
- fix(security): bump fast-uri override to 3.1.6 ([#3367](https://github.com/everruns/everruns/pull/3367)) by [@chaliy](https://github.com/chaliy)
- refactor(provider): move model profiles into everruns-model-profiles crate ([#3368](https://github.com/everruns/everruns/pull/3368)) by [@chaliy](https://github.com/chaliy)
- test: replace weak checks and fix provider URL errors ([#3369](https://github.com/everruns/everruns/pull/3369)) by [@chaliy](https://github.com/chaliy)
- feat(brave-search): support framework capability execution ([#3370](https://github.com/everruns/everruns/pull/3370)) by [@chaliy](https://github.com/chaliy)
- feat(examples): show useful live agent demos ([#3372](https://github.com/everruns/everruns/pull/3372)) by [@chaliy](https://github.com/chaliy)
- chore(tests): track reviews and strengthen ARD tests ([#3373](https://github.com/everruns/everruns/pull/3373)) by [@chaliy](https://github.com/chaliy)
- fix(core): replace stale ARD agents and improve listener tests ([#3375](https://github.com/everruns/everruns/pull/3375)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen policy and path conformance assertions ([#3376](https://github.com/everruns/everruns/pull/3376)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen event protocol assertions ([#3379](https://github.com/everruns/everruns/pull/3379)) by [@chaliy](https://github.com/chaliy)
- test(core): cover message preservation and index boundaries ([#3380](https://github.com/everruns/everruns/pull/3380)) by [@chaliy](https://github.com/chaliy)
- fix(core): preserve workspace roots after rejected updates ([#3377](https://github.com/everruns/everruns/pull/3377)) by [@chaliy](https://github.com/chaliy)
- test: consolidate portable contracts at their owning types ([#3378](https://github.com/everruns/everruns/pull/3378)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): preserve command paths and streamed Unicode ([#3381](https://github.com/everruns/everruns/pull/3381)) by [@chaliy](https://github.com/chaliy)
- test(core): isolate environment fixtures and verify complete overlays ([#3382](https://github.com/everruns/everruns/pull/3382)) by [@chaliy](https://github.com/chaliy)
- test: tighten model, CLI, and release-card coverage ([#3374](https://github.com/everruns/everruns/pull/3374)) by [@chaliy](https://github.com/chaliy)
- test(core): isolate feature gates and deployment environment cases ([#3384](https://github.com/everruns/everruns/pull/3384)) by [@chaliy](https://github.com/chaliy)
- fix(core): preserve network policy boundaries during narrowing ([#3385](https://github.com/everruns/everruns/pull/3385)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen telemetry projection and privacy contracts ([#3386](https://github.com/everruns/everruns/pull/3386)) by [@chaliy](https://github.com/chaliy)
- fix(ui): reject browser-normalized external return paths ([#3388](https://github.com/everruns/everruns/pull/3388)) by [@chaliy](https://github.com/chaliy)
- fix(core): preserve tool payloads when attaching raw output ([#3387](https://github.com/everruns/everruns/pull/3387)) by [@chaliy](https://github.com/chaliy)
- test(core): verify runtime assembly and snapshot boundaries ([#3383](https://github.com/everruns/everruns/pull/3383)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen model router boundaries and wire contracts ([#3389](https://github.com/everruns/everruns/pull/3389)) by [@chaliy](https://github.com/chaliy)
- fix(core): align hook glob validation and strengthen boundary tests ([#3390](https://github.com/everruns/everruns/pull/3390)) by [@chaliy](https://github.com/chaliy)
- test(evals): add opt-in harness behavior comparison ([#3371](https://github.com/everruns/everruns/pull/3371)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen file encoding and grep result contracts ([#3393](https://github.com/everruns/everruns/pull/3393)) by [@chaliy](https://github.com/chaliy)
- fix(core): preserve mount segment boundaries in grep filters ([#3392](https://github.com/everruns/everruns/pull/3392)) by [@chaliy](https://github.com/chaliy)
- test(server): isolate message history index eligibility from planner costs ([#3394](https://github.com/everruns/everruns/pull/3394)) by [@chaliy](https://github.com/chaliy)
- fix(server): accept reserved characters in the NATS_URL password ([#3395](https://github.com/everruns/everruns/pull/3395)) by [@chaliy](https://github.com/chaliy)
- fix(core): preserve output lines and tighten sanitizer tests ([#3396](https://github.com/everruns/everruns/pull/3396)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): accept OAuth config and strengthen domain tests ([#3398](https://github.com/everruns/everruns/pull/3398)) by [@chaliy](https://github.com/chaliy)
- fix(core): honor narration aliases and strengthen tests ([#3397](https://github.com/everruns/everruns/pull/3397)) by [@chaliy](https://github.com/chaliy)
- fix(tests): inventory conflicted source files only once ([#3402](https://github.com/everruns/everruns/pull/3402)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen guardrail boundaries and action coverage ([#3400](https://github.com/everruns/everruns/pull/3400)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): reject ambiguous server prefixes across routing ([#3399](https://github.com/everruns/everruns/pull/3399)) by [@chaliy](https://github.com/chaliy)
- test(core): verify permission matrices and rule precedence ([#3401](https://github.com/everruns/everruns/pull/3401)) by [@chaliy](https://github.com/chaliy)
- fix(skills): preserve literal and empty positional arguments ([#3403](https://github.com/everruns/everruns/pull/3403)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen capability composition coverage ([#3404](https://github.com/everruns/everruns/pull/3404)) by [@chaliy](https://github.com/chaliy)
- fix(capabilities): validate reserved skill path boundaries ([#3406](https://github.com/everruns/everruns/pull/3406)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen output guardrail orchestration coverage ([#3407](https://github.com/everruns/everruns/pull/3407)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen citation annotation orchestration ([#3409](https://github.com/everruns/everruns/pull/3409)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen progress reporting behavior checks ([#3408](https://github.com/everruns/everruns/pull/3408)) by [@chaliy](https://github.com/chaliy)
- fix(core): audit context reduction and prompt accounting ([#3410](https://github.com/everruns/everruns/pull/3410)) by [@chaliy](https://github.com/chaliy)
- fix(provider): audit typed ids and correct schema examples ([#3411](https://github.com/everruns/everruns/pull/3411)) by [@chaliy](https://github.com/chaliy)
- fix(skills): preserve reconstructed metadata without leaks ([#3405](https://github.com/everruns/everruns/pull/3405)) by [@chaliy](https://github.com/chaliy)
- test(core): verify completion decisions and independent budgets ([#3412](https://github.com/everruns/everruns/pull/3412)) by [@chaliy](https://github.com/chaliy)
- fix(core): release drained wake queues and verify delivery ([#3413](https://github.com/everruns/everruns/pull/3413)) by [@chaliy](https://github.com/chaliy)
- test(core): cover schedule limits and store failures ([#3414](https://github.com/everruns/everruns/pull/3414)) by [@chaliy](https://github.com/chaliy)
- fix(core): serialize observed task transitions and audit tests ([#3415](https://github.com/everruns/everruns/pull/3415)) by [@chaliy](https://github.com/chaliy)
- test(core): verify hook executor payloads and output boundaries ([#3416](https://github.com/everruns/everruns/pull/3416)) by [@chaliy](https://github.com/chaliy)
- test(core): verify lifecycle hook ordering and failure policies ([#3417](https://github.com/everruns/everruns/pull/3417)) by [@chaliy](https://github.com/chaliy)
- test(core): verify fingerprints and execution workspace lineage ([#3418](https://github.com/everruns/everruns/pull/3418)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen resource ownership enforcement coverage ([#3420](https://github.com/everruns/everruns/pull/3420)) by [@chaliy](https://github.com/chaliy)
- test(core): audit plugin file ingestion boundaries ([#3421](https://github.com/everruns/everruns/pull/3421)) by [@chaliy](https://github.com/chaliy)
- fix(core): preserve trait implementation types in outlines ([#3422](https://github.com/everruns/everruns/pull/3422)) by [@chaliy](https://github.com/chaliy)
- test(llm): accept complete opaque OpenAI reasoning artifacts ([#3424](https://github.com/everruns/everruns/pull/3424)) by [@chaliy](https://github.com/chaliy)
- test(core): remove no-value service tests and verify requests ([#3419](https://github.com/everruns/everruns/pull/3419)) by [@chaliy](https://github.com/chaliy)
- test(core): strengthen exec output and MCP proxy contracts ([#3426](https://github.com/everruns/everruns/pull/3426)) by [@chaliy](https://github.com/chaliy)
- fix(core): audit plugin compilation and allow IPv6 loopback ([#3423](https://github.com/everruns/everruns/pull/3423)) by [@chaliy](https://github.com/chaliy)
- fix(core): preserve concurrent task artifacts and strengthen lifecycle tests ([#3427](https://github.com/everruns/everruns/pull/3427)) by [@chaliy](https://github.com/chaliy)
- test(provider): strengthen credential precedence and document contracts ([#3428](https://github.com/everruns/everruns/pull/3428)) by [@chaliy](https://github.com/chaliy)
- test(core): audit support contracts and reduce fixture overhead ([#3425](https://github.com/everruns/everruns/pull/3425)) by [@chaliy](https://github.com/chaliy)
- test(core): consolidate private fixture tests around stored behavior ([#3429](https://github.com/everruns/everruns/pull/3429)) by [@chaliy](https://github.com/chaliy)
- test(provider): verify complete streaming call assembly and flush behavior ([#3430](https://github.com/everruns/everruns/pull/3430)) by [@chaliy](https://github.com/chaliy)
- fix(provider): preserve tool schema values during strict conversion ([#3431](https://github.com/everruns/everruns/pull/3431)) by [@chaliy](https://github.com/chaliy)
- test(provider): consolidate model and driver identity contracts ([#3433](https://github.com/everruns/everruns/pull/3433)) by [@chaliy](https://github.com/chaliy)
- fix(provider): clear stale error disclosure metadata ([#3435](https://github.com/everruns/everruns/pull/3435)) by [@chaliy](https://github.com/chaliy)
- test(provider): strengthen error classification contracts ([#3436](https://github.com/everruns/everruns/pull/3436)) by [@chaliy](https://github.com/chaliy)
- fix(provider): join endpoint paths on complete URL segments ([#3432](https://github.com/everruns/everruns/pull/3432)) by [@chaliy](https://github.com/chaliy)
- fix(provider): preserve stream recovery time budgets ([#3438](https://github.com/everruns/everruns/pull/3438)) by [@chaliy](https://github.com/chaliy)
- fix(provider): remove stale duplicate request headers on override ([#3434](https://github.com/everruns/everruns/pull/3434)) by [@chaliy](https://github.com/chaliy)
- fix(provider): enforce retry deadlines and numeric bounds ([#3437](https://github.com/everruns/everruns/pull/3437)) by [@chaliy](https://github.com/chaliy)
- fix(provider): validate discovery targets and ranking limits ([#3439](https://github.com/everruns/everruns/pull/3439)) by [@chaliy](https://github.com/chaliy)
- test(provider): strengthen tool wire contracts ([#3440](https://github.com/everruns/everruns/pull/3440)) by [@chaliy](https://github.com/chaliy)
- fix(provider): preserve operation query parameters ([#3444](https://github.com/everruns/everruns/pull/3444)) by [@chaliy](https://github.com/chaliy)
- fix(provider): enforce OpenResponses wire contracts ([#3441](https://github.com/everruns/everruns/pull/3441)) by [@chaliy](https://github.com/chaliy)
- fix(provider): preserve OpenRouter routing price units ([#3442](https://github.com/everruns/everruns/pull/3442)) by [@chaliy](https://github.com/chaliy)
- fix(provider): preserve chat completion terminal reasons ([#3443](https://github.com/everruns/everruns/pull/3443)) by [@chaliy](https://github.com/chaliy)
- fix(gemini): preserve tool replay and complete streamed frames ([#3446](https://github.com/everruns/everruns/pull/3446)) by [@chaliy](https://github.com/chaliy)
- test(provider): verify responses authentication on the wire ([#3445](https://github.com/everruns/everruns/pull/3445)) by [@chaliy](https://github.com/chaliy)
- fix(provider): preserve reported usage in streamed chat ([#3450](https://github.com/everruns/everruns/pull/3450)) by [@chaliy](https://github.com/chaliy)
- test(provider): replace weak and duplicate registry tests ([#3449](https://github.com/everruns/everruns/pull/3449)) by [@chaliy](https://github.com/chaliy)
- fix(gemini): preserve streamed unicode and schema literals ([#3451](https://github.com/everruns/everruns/pull/3451)) by [@chaliy](https://github.com/chaliy)
- test(meta): verify complete provider wire contracts ([#3452](https://github.com/everruns/everruns/pull/3452)) by [@chaliy](https://github.com/chaliy)
- fix(provider): stabilize Responses tool-search cache identity ([#3447](https://github.com/everruns/everruns/pull/3447)) by [@chaliy](https://github.com/chaliy)
- fix(deps): move off the yanked wnaf 0.14.0 ([#3457](https://github.com/everruns/everruns/pull/3457)) by [@chaliy](https://github.com/chaliy)
- fix(ci): absorb one transient Doppler CLI install failure ([#3458](https://github.com/everruns/everruns/pull/3458)) by [@chaliy](https://github.com/chaliy)
- fix(bedrock): preserve unsigned tool argument precision ([#3453](https://github.com/everruns/everruns/pull/3453)) by [@chaliy](https://github.com/chaliy)
- test(mai): verify auth precedence and token refresh contracts ([#3454](https://github.com/everruns/everruns/pull/3454)) by [@chaliy](https://github.com/chaliy)
- test(daytona): verify dead sessions without real-time waits ([#3455](https://github.com/everruns/everruns/pull/3455)) by [@chaliy](https://github.com/chaliy)
- fix(provider): preserve query parameters in compact requests ([#3448](https://github.com/everruns/everruns/pull/3448)) by [@chaliy](https://github.com/chaliy)
- fix(mai): preserve endpoint queries and review driver contracts ([#3456](https://github.com/everruns/everruns/pull/3456)) by [@chaliy](https://github.com/chaliy)
- test(openrouter): verify request decoration and retry metadata ([#3468](https://github.com/everruns/everruns/pull/3468)) by [@chaliy](https://github.com/chaliy)
- feat(engine): preserve Astra effort through compaction ([#3391](https://github.com/everruns/everruns/pull/3391)) by [@chaliy](https://github.com/chaliy)
- fix(openrouter): initialize reasoning state in test fixture ([#3473](https://github.com/everruns/everruns/pull/3473)) by [@chaliy](https://github.com/chaliy)
- fix(ui): preserve file previews with stronger test contracts ([#3475](https://github.com/everruns/everruns/pull/3475)) by [@chaliy](https://github.com/chaliy)
- fix(openrouter): reject invalid discovered model prices ([#3469](https://github.com/everruns/everruns/pull/3469)) by [@chaliy](https://github.com/chaliy)
- fix(anthropic): complete unit-test review and preserve metadata ([#3472](https://github.com/everruns/everruns/pull/3472)) by [@chaliy](https://github.com/chaliy)
- fix(openai): expose stateful continuation and verify contracts ([#3471](https://github.com/everruns/everruns/pull/3471)) by [@chaliy](https://github.com/chaliy)
- test(ci): run nested driver suites and enforce enumeration ([#3467](https://github.com/everruns/everruns/pull/3467)) by [@chaliy](https://github.com/chaliy)
- fix(provider): preserve discovery origin before authentication ([#3470](https://github.com/everruns/everruns/pull/3470)) by [@chaliy](https://github.com/chaliy)
- fix(web-fetch): reject invalid methods and tighten tests ([#3476](https://github.com/everruns/everruns/pull/3476)) by [@chaliy](https://github.com/chaliy)
- test(core): preserve reasoning controls in reduction contracts ([#3477](https://github.com/everruns/everruns/pull/3477)) by [@chaliy](https://github.com/chaliy)
- chore(tests): revalidate reviews after state field changes ([#3481](https://github.com/everruns/everruns/pull/3481)) by [@chaliy](https://github.com/chaliy)
- test(provider): cover native compaction replay state ([#3478](https://github.com/everruns/everruns/pull/3478)) by [@chaliy](https://github.com/chaliy)
- fix(test-support): emit one mock completion per response ([#3479](https://github.com/everruns/everruns/pull/3479)) by [@chaliy](https://github.com/chaliy)
- perf(everruns): cut agent startup to ready by ~3.5x ([#3486](https://github.com/everruns/everruns/pull/3486)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

Independently versioned crates published this cycle. This release carries broad behavior fixes,
additive features, and a re-export-preserving crate extraction; no public item was removed,
renamed, or re-signatured, so every existing crate takes the smallest compatible (patch) bump.

New crate (first crates.io publish):
- `everruns-model-profiles` 0.1.0 - dependency-light leaf crate holding model identity, profile, and service-taxonomy types, extracted from `everruns-provider` (which re-exports them for source compatibility) ([#3368](https://github.com/everruns/everruns/pull/3368))

Patch bumps (behavior/additive, non-breaking):
- `everruns-core` 0.19.0 → 0.19.1
- `everruns-provider` 0.20.0 → 0.20.1
- `everruns-host` 0.20.3 → 0.20.4
- `everruns-mcp` 0.19.2 → 0.19.3
- `everruns-engine` 0.18.2 → 0.18.3
- `everruns-builtins` 0.18.5 → 0.18.6
- `everruns-platform` 0.19.1 → 0.19.2
- `everruns-cli` 0.18.2 → 0.18.3
- `everruns-test-support` 0.18.4 → 0.18.5
- `everruns-turbopuffer` 0.18.2 → 0.18.3
- `everruns-anthropic` 0.18.2 → 0.18.3
- `everruns-bedrock` 0.18.2 → 0.18.3
- `everruns-fireworks` 0.18.2 → 0.18.3
- `everruns-gemini` 0.18.2 → 0.18.3
- `everruns-llmsim` 0.18.4 → 0.18.5
- `everruns-mai` 0.18.2 → 0.18.3
- `everruns-meta` 0.18.2 → 0.18.3
- `everruns-openai` 0.18.2 → 0.18.3
- `everruns-openrouter` 0.18.2 → 0.18.3

Already republished in-cycle: `everruns` (facade) 0.19.0 → 0.19.1 ([#3287](https://github.com/everruns/everruns/pull/3287)).

No public-contract change this cycle (not bumped): `everruns-ard`, `everruns-capability`, `everruns-macros`.


## [0.22.0] - 2026-08-25

### Highlights

- **Reasoning modeled as ordered artifacts** - Model reasoning is now captured as ordered artifacts with a published classification, so reasoning steps replay in the order they were produced and their kind is visible to consumers ([#3276](https://github.com/everruns/everruns/pull/3276)).
- **Bounded batch file reads** - The filesystem capability gained bounded batch reads, letting agents fetch several files in a single guarded call instead of one round-trip per file ([#3275](https://github.com/everruns/everruns/pull/3275)).

### What's Changed

- feat(reasoning): model reasoning as ordered artifacts and publish the classification ([#3276](https://github.com/everruns/everruns/pull/3276)) by [@chaliy](https://github.com/chaliy)
- feat(filesystem): add bounded batch reads ([#3275](https://github.com/everruns/everruns/pull/3275)) by [@chaliy](https://github.com/chaliy)
- fix(events): stop publishing reasoning replay state on the events API ([#3279](https://github.com/everruns/everruns/pull/3279)) by [@chaliy](https://github.com/chaliy)
- fix(openresponses): send the required summary on replayed reasoning items ([#3280](https://github.com/everruns/everruns/pull/3280)) by [@chaliy](https://github.com/chaliy)
- fix(narration): name the agent that spawn_agent spawns ([#3277](https://github.com/everruns/everruns/pull/3277)) by [@chaliy](https://github.com/chaliy)
- fix(builtins): hide redundant output recovery paths ([`5fe85ff`](https://github.com/everruns/everruns/commit/5fe85ffd67edf62f77d1d29e7fb827b8bc8ffdf1)) by [@chaliy](https://github.com/chaliy)
- refactor(tls): standardise on aws-lc-rs and drop the second crypto backend ([#3272](https://github.com/everruns/everruns/pull/3272)) by [@chaliy](https://github.com/chaliy)
- chore(sessions): retire the global chat singleton endpoints ([#3278](https://github.com/everruns/everruns/pull/3278)) by [@chaliy](https://github.com/chaliy)
- chore(test-cases): retarget retired-route references at their replacements ([#3273](https://github.com/everruns/everruns/pull/3273)) by [@chaliy](https://github.com/chaliy)
- fix(release): republish everruns facade as 0.18.4 ([#3271](https://github.com/everruns/everruns/pull/3271)) by [@chaliy](https://github.com/chaliy)
- fix(release): cascade-bump integration crates to close the v0.21.0 cone ([#3270](https://github.com/everruns/everruns/pull/3270)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

Two published library crates had breaking public-contract changes this cycle (the reasoning-artifact
work in [#3276](https://github.com/everruns/everruns/pull/3276) and the aws-lc-rs TLS
consolidation in [#3272](https://github.com/everruns/everruns/pull/3272)), classified with
`cargo semver-checks`:

- `everruns-core` 0.18.1 → 0.19.0 (breaking: reasoning content parts and reworked `ReasoningConfig`)
- `everruns-provider` 0.19.0 → 0.20.0 (breaking: `tls-ring` feature removed, crypto-provider installer renamed, reasoning types added)

The `everruns` facade takes a matching bump (0.18.4 → 0.19.0) for the new reasoning
`SessionEventKind` variants and provider re-exports. Because core and provider took breaking `0.x`
bumps, every other published crate that pins them receives a compatibility patch republish to close
the cone (`strand-check`):

- `everruns-ard` 0.18.1 → 0.18.2, `everruns-builtins` 0.18.4 → 0.18.5, `everruns-capability` 0.18.0 → 0.18.1, `everruns-cli` 0.18.1 → 0.18.2, `everruns-engine` 0.18.1 → 0.18.2, `everruns-host` 0.20.2 → 0.20.3, `everruns-mcp` 0.19.1 → 0.19.2, `everruns-platform` 0.19.0 → 0.19.1, `everruns-test-support` 0.18.3 → 0.18.4, `everruns-turbopuffer` 0.18.1 → 0.18.2
- Drivers: `everruns-anthropic` 0.18.1 → 0.18.2, `everruns-bedrock` 0.18.1 → 0.18.2, `everruns-fireworks` 0.18.1 → 0.18.2, `everruns-gemini` 0.18.1 → 0.18.2, `everruns-llmsim` 0.18.3 → 0.18.4, `everruns-mai` 0.18.1 → 0.18.2, `everruns-meta` 0.18.1 → 0.18.2, `everruns-openai` 0.18.1 → 0.18.2, `everruns-openrouter` 0.18.1 → 0.18.2

`everruns-macros` is unchanged and outside the cone, so it is not republished. No crate was
deleted or absorbed this cycle.

## [0.21.0] - 2026-08-22

### Highlights

- **Chat with harnesses, archive chats, and generated run summaries** - Sessions gained interactive chats against harnesses, the ability to archive chats and toggle showing all of them, and automatically generated run summaries, with count badges on session detail tabs ([#3262](https://github.com/everruns/everruns/pull/3262), [#3265](https://github.com/everruns/everruns/pull/3265), [#3260](https://github.com/everruns/everruns/pull/3260), [#3266](https://github.com/everruns/everruns/pull/3266)).
- **Connection-level custom provider headers** - Providers can now carry custom headers at the connection level, with cache diagnostics to see how they resolve; header values are redacted in diagnostics ([#3232](https://github.com/everruns/everruns/pull/3232), [#3240](https://github.com/everruns/everruns/pull/3240)).
- **Leaner supply chain and smaller binaries** - Owning 114 small third-party contracts in-tree removed those dependencies from the build, and stripping plus CLI dispatch boxing shrank shipped binaries by ~22% ([#3245](https://github.com/everruns/everruns/pull/3245), [#3227](https://github.com/everruns/everruns/pull/3227)).

### What's Changed

- chore(deps): bump bashkit to 0.17.0 ([#3268](https://github.com/everruns/everruns/pull/3268)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): count badges on session detail tabs ([#3266](https://github.com/everruns/everruns/pull/3266)) by [@chaliy](https://github.com/chaliy)
- chore(security): record why a scheduled session cannot read Dependabot alerts ([#3267](https://github.com/everruns/everruns/pull/3267)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): terminalize model-less chat turns ([#3264](https://github.com/everruns/everruns/pull/3264)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): archive chats and switch to show all ([#3265](https://github.com/everruns/everruns/pull/3265)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): rejoin users when they send messages ([#3263](https://github.com/everruns/everruns/pull/3263)) by [@chaliy](https://github.com/chaliy)
- feat(ui): allow chats with harnesses ([#3262](https://github.com/everruns/everruns/pull/3262)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): generated run summary ([#3260](https://github.com/everruns/everruns/pull/3260)) by [@chaliy](https://github.com/chaliy)
- chore(skills): note that exporting OpenAPI requires regenerating UI types ([#3261](https://github.com/everruns/everruns/pull/3261)) by [@chaliy](https://github.com/chaliy)
- fix(llm-tests): require live tool execution ([#3255](https://github.com/everruns/everruns/pull/3255)) by [@chaliy](https://github.com/chaliy)
- fix(server): bound hydrated capability transport ([#3258](https://github.com/everruns/everruns/pull/3258)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): return public IDs in agent facets ([#3257](https://github.com/everruns/everruns/pull/3257)) by [@chaliy](https://github.com/chaliy)
- fix(storage): release database connection during blob upload ([#3256](https://github.com/everruns/everruns/pull/3256)) by [@chaliy](https://github.com/chaliy)
- fix(worker): cancel queued durable tasks ([#3254](https://github.com/everruns/everruns/pull/3254)) by [@chaliy](https://github.com/chaliy)
- fix(platform): saturate discovery scores ([#3252](https://github.com/everruns/everruns/pull/3252)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): match runtime model resolution ([#3251](https://github.com/everruns/everruns/pull/3251)) by [@chaliy](https://github.com/chaliy)
- fix(examples): reject duplicate subagent task ids ([#3250](https://github.com/everruns/everruns/pull/3250)) by [@chaliy](https://github.com/chaliy)
- fix(core): preserve case in workspace allow scopes ([#3249](https://github.com/everruns/everruns/pull/3249)) by [@chaliy](https://github.com/chaliy)
- fix(everruns): reject ambiguous MCP server names ([#3248](https://github.com/everruns/everruns/pull/3248)) by [@chaliy](https://github.com/chaliy)
- fix(build): secure shared pre-push cache ([#3246](https://github.com/everruns/everruns/pull/3246)) by [@chaliy](https://github.com/chaliy)
- fix(everruns): bound live delta memory ([#3244](https://github.com/everruns/everruns/pull/3244)) by [@chaliy](https://github.com/chaliy)
- fix(ui): restrict chat routes to mutable threads ([#3243](https://github.com/everruns/everruns/pull/3243)) by [@chaliy](https://github.com/chaliy)
- fix(everruns): redact function tool handler errors ([#3242](https://github.com/everruns/everruns/pull/3242)) by [@chaliy](https://github.com/chaliy)
- fix(ui): neutralize formulas in session CSV exports ([#3241](https://github.com/everruns/everruns/pull/3241)) by [@chaliy](https://github.com/chaliy)
- fix(sandbox): reconcile uncommitted checkpoints on resume ([#3259](https://github.com/everruns/everruns/pull/3259)) by [@chaliy](https://github.com/chaliy)
- fix(providers): redact custom header values ([#3240](https://github.com/everruns/everruns/pull/3240)) by [@chaliy](https://github.com/chaliy)
- fix(sandbox): bind recovery state to session ([#3235](https://github.com/everruns/everruns/pull/3235)) by [@chaliy](https://github.com/chaliy)
- refactor: remove 114 third-party crates by owning small contracts in-tree ([#3245](https://github.com/everruns/everruns/pull/3245)) by [@chaliy](https://github.com/chaliy)
- fix(auth): reject admin mode without credentials ([#3239](https://github.com/everruns/everruns/pull/3239)) by [@chaliy](https://github.com/chaliy)
- fix(ui): bound tag chip rendering ([#3238](https://github.com/everruns/everruns/pull/3238)) by [@chaliy](https://github.com/chaliy)
- fix(core): fail closed in tool approval gate ([#3237](https://github.com/everruns/everruns/pull/3237)) by [@chaliy](https://github.com/chaliy)
- fix(ui): show full WebMCP message for approval ([#3236](https://github.com/everruns/everruns/pull/3236)) by [@chaliy](https://github.com/chaliy)
- docs(everruns): rewrite framework readme by [@chaliy](https://github.com/chaliy)
- feat(ci): publish open security alerts into a readable job log ([#3233](https://github.com/everruns/everruns/pull/3233)) by [@chaliy](https://github.com/chaliy)
- feat(providers): connection-level custom headers and cache diagnostics ([#3232](https://github.com/everruns/everruns/pull/3232)) by [@chaliy](https://github.com/chaliy)
- ci: restore the full Rust and integration matrix ([#3231](https://github.com/everruns/everruns/pull/3231)) by [@chaliy](https://github.com/chaliy)
- chore(build): add just prune and settle why the library crates are large ([#3230](https://github.com/everruns/everruns/pull/3230)) by [@chaliy](https://github.com/chaliy)
- chore(release): republish everruns-host as 0.20.1 by [@chaliy](https://github.com/chaliy)
- perf: shrink shipped binaries by ~22% (strip + CLI dispatch boxing) ([#3227](https://github.com/everruns/everruns/pull/3227)) by [@chaliy](https://github.com/chaliy)
- fix(release): break the crate-publish dev-dependency deadlock for 0.20.0 by [@chaliy](https://github.com/chaliy)

### Crate Releases

Independently versioned crates published this cycle (smallest compatible bump, breaking classification from the public-API diff):

- `everruns-provider` 0.18.0 → 0.19.0 (breaking: new public fields `extra_headers`/`cache_diagnostics` on the constructible, non-`#[non_exhaustive]` structs `LlmCallConfig`, `ProviderConfig`, and `LlmCompletionMetadata`; new public `ProviderRequestOptions`/`ProviderRequestHeader`/`CacheDiagnosticsConfig`, `merge_request_headers`, and `AgentLoopError::model_not_configured`)
- `everruns-platform` 0.18.2 → 0.19.0 (breaking: `SandboxCheckpointStore` gained a new required method `rollback_current_checkpoint`; new public fields on the constructible `Session` struct and new public `DurableToolResultStoreExt`)
- `everruns-host` 0.20.1 → 0.20.2 (public `is_internal_session_secret_name` now reserves `session_sandbox`; typed model-not-configured error)
- `everruns-core` 0.18.0 → 0.18.1 (`WorkspacePolicy` deny-matching is now case-insensitive)
- `everruns-builtins` 0.18.1 → 0.18.2 (tool approval hook now fails closed and gates readonly + destructive/open-world tools)
- `everruns-macros` 0.18.0 → 0.18.1 (`#[tool]` generated code returns a tool error instead of `Err` on bad arguments)
- `everruns-anthropic` 0.18.0 → 0.18.1 (prompt-cache diagnostics; forwards connection `extra_headers`)
- `everruns-gemini` 0.18.0 → 0.18.1 (forwards connection `extra_headers`)
- `everruns` 0.18.2 → 0.18.4 (function-tool errors redacted as internal; session delta events omit accumulated data; MCP server-name validation. Published as 0.18.4: the 0.18.3 crate publish was blocked by the integration-cone strand, and its `crate/everruns/v0.18.3` tag was left pinned to the pre-fix commit, so 0.18.4 is the identical facade republished under a fresh tag once the cone was closed.)

Cone cascade — patch republish to re-pin `everruns-provider`/`everruns-platform` at `0.19` (own contract unchanged): `everruns-engine` 0.18.1, `everruns-mcp` 0.19.1, `everruns-cli` 0.18.1, `everruns-ard` 0.18.1, `everruns-test-support` 0.18.3, `everruns-turbopuffer` 0.18.1, `everruns-llmsim` 0.18.3, the remaining wire-protocol drivers (`everruns-bedrock`, `everruns-fireworks`, `everruns-mai`, `everruns-meta`, `everruns-openai`, `everruns-openrouter`) 0.18.1, and every `everruns-integrations-*` crate (`bashkit`, `brave-search`, `browserless`, `cursor`, `daytona`, `deno`, `docker`, `duckduckgo`, `e2b`, `filesystem`, `github`, `lua`, `openai-image`, `openrouter-workspace`, `parallel`, `sprites`, `web-fetch`) 0.18.0 → 0.18.1.

No crates were deleted or absorbed this cycle. `everruns-capability` had no public-contract change and is outside the cone, so it is not re-released.

## [0.20.0] - 2026-08-19

### Highlights

- **Register capabilities on a running runtime** - A host holding `Arc<InProcessRuntime>` can now make a capability discovered after composition resolvable without rebuilding the runtime, via `register_capability`/`is_capability_registered`. Registration stays separate from activation, and readers always see a consistent registry snapshot ([#3224](https://github.com/everruns/everruns/pull/3224)).
- **A2A delegation is now opt-in** - Outbound A2A delegation moved behind a new `a2a` Cargo feature, off by default, so the standard build no longer drags a second HTTP/TLS stack into consumers that only run the local runtime. Hosts that delegate to remote A2A agents enable the `a2a` feature explicitly ([#3221](https://github.com/everruns/everruns/pull/3221)).

### What's Changed

- feat(host): register capabilities on a running runtime ([#3224](https://github.com/everruns/everruns/pull/3224)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): let session deletion pass the append-only guards ([#3222](https://github.com/everruns/everruns/pull/3222)) by [@chaliy](https://github.com/chaliy)
- feat(everruns): gate a2a delegation behind an opt-in feature ([#3221](https://github.com/everruns/everruns/pull/3221)) by [@chaliy](https://github.com/chaliy)
- ci(security): run the advisory gate on a schedule ([#3223](https://github.com/everruns/everruns/pull/3223)) by [@chaliy](https://github.com/chaliy)
- ci(security): advisory-scan non-workspace lockfiles ([#3213](https://github.com/everruns/everruns/pull/3213)) by [@chaliy](https://github.com/chaliy)
- ci(release): auto-tag and publish library crates on merge ([#3212](https://github.com/everruns/everruns/pull/3212)) by [@chaliy](https://github.com/chaliy)
- fix(release): close the crate-release cone after the host 0.19 breaking bump ([#3214](https://github.com/everruns/everruns/pull/3214)) by [@chaliy](https://github.com/chaliy)
- chore(release): release library crates for the 0.19.0 cycle ([#3211](https://github.com/everruns/everruns/pull/3211)) by [@chaliy](https://github.com/chaliy)
- chore(release): make library-crate release audit a mandatory release step ([#3210](https://github.com/everruns/everruns/pull/3210)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump react, react-dom and @types/react in /apps/ui ([#3219](https://github.com/everruns/everruns/pull/3219)) by [@dependabot](https://github.com/dependabot)
- chore(deps-dev): bump @typescript/native-preview to 7.0.0-dev.20260707.2 in /apps/ui ([#3220](https://github.com/everruns/everruns/pull/3220)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump @tanstack/react-query from 5.101.2 to 5.101.4 in /apps/ui ([#3218](https://github.com/everruns/everruns/pull/3218)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump @astrojs/starlight from 0.41.3 to 0.41.7 in /apps/docs ([#3217](https://github.com/everruns/everruns/pull/3217)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump shiki from 4.3.1 to 4.4.3 in /apps/docs ([#3216](https://github.com/everruns/everruns/pull/3216)) by [@dependabot](https://github.com/dependabot)

### Crate Releases

Independently versioned crates published this cycle (smallest compatible bump, breaking classification from the public-API diff):

- `everruns-host` 0.19.0 → 0.20.1 (breaking: `capability_registry()` now returns `Arc<CapabilityRegistry>` and `capability_registry_mut()` was removed; adds `register_capability`/`is_capability_registered`. Published as 0.20.1: the 0.20.0 crate publish was blocked by a dev-dependency publish-order deadlock, fixed in the same cycle, and 0.20.1 is the identical code republished under a fresh tag.)
- `everruns` 0.18.1 → 0.18.2 (additive: new opt-in `a2a` feature; host dependency baseline cascade)
- `everruns-platform` 0.18.1 → 0.18.2 (host dependency baseline cascade)
- `everruns-test-support` 0.18.1 → 0.18.2 (host dependency baseline cascade)
- `everruns-llmsim` 0.18.1 → 0.18.2 (host dependency baseline cascade)

No crates were deleted or absorbed this cycle. `everruns-mcp` and the remaining published crates had no public-contract change and are not re-released.

### Migration Notes

- Embedders that use outbound A2A delegation must enable the `everruns` crate's new `a2a` feature; it is off by default and the standard build no longer includes the A2A client.
- Consumers of `everruns-host` that called `HostComposition::capability_registry()` now receive an `Arc<CapabilityRegistry>` snapshot instead of a `&CapabilityRegistry`, and `capability_registry_mut()` is gone — register capabilities through `register_capability`/`register_capability_overriding` instead.

## [0.19.0] - 2026-08-18

### Highlights

- **First-class sandbox and checkpoint records** - Sandboxes and checkpoints are now first-class records, giving durable runs an explicit, addressable execution substrate ([#3197](https://github.com/everruns/everruns/pull/3197)).

### What's Changed

- docs(knowledge): align current architecture decisions ([#3208](https://github.com/everruns/everruns/pull/3208)) by [@chaliy](https://github.com/chaliy)
- refactor(drivers): group provider crates ([#3207](https://github.com/everruns/everruns/pull/3207)) by [@chaliy](https://github.com/chaliy)
- fix(ci): quote container sandbox test filter ([#3206](https://github.com/everruns/everruns/pull/3206)) by [@chaliy](https://github.com/chaliy)
- refactor(architecture): consolidate runtime implementation crates ([#3205](https://github.com/everruns/everruns/pull/3205)) by [@chaliy](https://github.com/chaliy)
- refactor(server): absorb session SQLite backend ([#3204](https://github.com/everruns/everruns/pull/3204)) by [@chaliy](https://github.com/chaliy)
- refactor(host): absorb session services ([#3203](https://github.com/everruns/everruns/pull/3203)) by [@chaliy](https://github.com/chaliy)
- refactor(builtins): absorb UI prompt catalogs ([#3202](https://github.com/everruns/everruns/pull/3202)) by [@chaliy](https://github.com/chaliy)
- refactor(host): absorb direct HTTP egress ([#3201](https://github.com/everruns/everruns/pull/3201)) by [@chaliy](https://github.com/chaliy)
- build(release): version crates independently ([#3200](https://github.com/everruns/everruns/pull/3200)) by [@chaliy](https://github.com/chaliy)
- refactor(host): invert platform extension dependency ([#3199](https://github.com/everruns/everruns/pull/3199)) by [@chaliy](https://github.com/chaliy)
- test(release): catch stale entries in the publish-crates version map ([#3198](https://github.com/everruns/everruns/pull/3198)) by [@chaliy](https://github.com/chaliy)
- feat(sandbox): add first-class sandbox and checkpoint records ([#3197](https://github.com/everruns/everruns/pull/3197)) by [@chaliy](https://github.com/chaliy)
- chore(security): drop the stale quick-xml advisory ignores ([#3196](https://github.com/everruns/everruns/pull/3196)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): record the coding CLI MCP trust boundary as TM-TOOL-031 ([#3195](https://github.com/everruns/everruns/pull/3195)) by [@chaliy](https://github.com/chaliy)
- chore(docs): remove em-dashes and AI-tell wording from prose ([#3191](https://github.com/everruns/everruns/pull/3191)) by [@chaliy](https://github.com/chaliy)
- fix(release): drop stale publish-map entries (duckduckgo/platform, builtins/local) ([#3194](https://github.com/everruns/everruns/pull/3194)) by [@chaliy](https://github.com/chaliy)
- fix(release): move openui/a2ui publish pins from core to builtins ([#3193](https://github.com/everruns/everruns/pull/3193)) by [@chaliy](https://github.com/chaliy)

### Crate Releases

Independently versioned crates published this cycle (smallest compatible bump, verified with `cargo-semver-checks`):

- `everruns-host` 0.18.0 → 0.19.0 (breaking: removed `PlatformStoreFactory` and other public items during the consolidation)
- `everruns-mcp` 0.18.0 → 0.19.0 (breaking: removed a public inherent method)
- `everruns` 0.18.0 → 0.18.1 (additive: absorbed `everruns-local` as `pub mod local`)
- `everruns-builtins` 0.18.0 → 0.18.1 (additive: absorbed the UI prompt catalogs)
- `everruns-platform` 0.18.0 → 0.18.1 (additive: sandbox/checkpoint records and `container-sandbox` feature)

Retired (absorbed — consumers migrate):

- `everruns-observability` → `everruns-host::observability`
- `everruns-session-services`, `everruns-http` → `everruns-host`
- `everruns-local` → `everruns` (`pub mod local`)
- `everruns-openui`, `everruns-a2ui` → `everruns-builtins`

## [0.18.0] - 2026-08-16

### Highlights

- **The 0.18 neutral-kernel boundary** - `everruns-core` is now a neutral execution kernel. Hosted platform records — sessions, agents and agent versions, harnesses, evals and observers, connectors, system email, feature flags, and OAuth/credential infrastructure — moved out to `everruns-platform` (and sibling crates), and the logic-free `everruns-runtime` compatibility crate was removed. REST/gRPC shapes and stored schema are unchanged; see the [0.18 migration guide](https://github.com/everruns/everruns/pull/3148) and the **Breaking** notes below ([#3160](https://github.com/everruns/everruns/pull/3160), [#3101](https://github.com/everruns/everruns/pull/3101)).
- **Engine-owned sessions and unified execution** - Engines now own the session lifecycle, and a single execution path serves both in-process and durable runs ([#3179](https://github.com/everruns/everruns/pull/3179), [#3173](https://github.com/everruns/everruns/pull/3173), [#3167](https://github.com/everruns/everruns/pull/3167)).
- **Multi-head workspaces** - Framework workspaces now support multiple heads ([#3166](https://github.com/everruns/everruns/pull/3166)).
- **Metered embedding spend** - Retrieval and knowledge-index embedding spend is now metered and ledgered against the organization ([#3149](https://github.com/everruns/everruns/pull/3149), [#3163](https://github.com/everruns/everruns/pull/3163)).
- **Chats as core functionality** - Chats is always present in navigation and search for every organization with no feature opt-in, and now supports chat pinning.

### Breaking

- **Moved concrete in-memory backends out of `everruns-core`.** Embedded-host
  agent, harness, session, and provider stores now live in `everruns-host`.
  Writable deterministic `InMemoryMessageRetriever` and
  `InMemoryEventEmitter` fixtures now live in `everruns-test-support`.
  Hosted conversation history has no writable message-store replacement:
  append through `EventLog` / `HostEventEmitter` and read through
  `EventHistory`, preserving canonical-events-only writes.

- **Moved connector, OAuth, and system-email infrastructure out of
  `everruns-core`.** The hosted connector catalog — `Connector`,
  `ConnectorRegistry`, `ConnectorRegistryBuilder`, `ConnectorPlugin`,
  `ConnectorType`, `ConnectorValidation`, `ConnectorFormSchema` — and the
  system email contract with its concrete senders — `EmailSender`,
  `EmailMessage`, the templates, `NoopEmailSender`/`DisabledEmailSender`,
  `SystemEmailConfig`, `ResendEmailSender` — now live in `everruns-platform`;
  the `everruns_core::connector` and `everruns_core::email` modules are gone.
  The OAuth 2.1 protocol client (`everruns_core::oauth`: `OAuthClient`,
  `TokenSet`, `PkcePair`, discovery/registration metadata types) moved to
  `everruns_mcp::oauth::protocol`, its only consumer. `PlatformDefinition`
  no longer carries `connectors`/`email_sender`; compose them on
  `ServerAppBuilder` (`connector_registry`, `email_sender`, defaulting to the
  OSS inventory preset and the env-configured sender). The
  `CredentialProvider`/`EnvCredentialProvider`/`ProviderCredentials` seam
  moved to `everruns-provider` and is re-exported by core at its previous
  paths. Secret-bearing types (`TokenSet`, `PkcePair`, `ProviderCredentials`,
  `ResendEmailConfig`) now redact credentials in `Debug` output. Core no
  longer depends on `serde_urlencoded` or `eventsource-stream`. REST/gRPC
  shapes and stored schema are unchanged.

- **Moved the eval, observer, and feature-management records out of
  `everruns-core`.** The persisted eval aggregates (`Eval`, `EvalCase`,
  `EvalRun`, `EvalCaseResult`, `EvalRunDataset`, `EvalTarget`, `Scorer`,
  `Score`, and their lifecycle enums), the observer records (`Observer`,
  `TraceScore`, `ObserverMatch`, `LlmJudgeConfig`, scorer configs and
  lifecycle enums), and the org/product feature-flag management surface
  (`FeatureFlags`, `FeatureFlagMap`, `FeatureFlagDefinition`,
  `API_FEATURE_FLAG_DEFINITIONS`, org opt-in resolution) now live in
  `everruns-platform`; the `everruns_core::eval`, `everruns_core::observer`,
  and `everruns_core::feature_flags` modules are gone. Core keeps only the
  resolved execution feature decisions in
  `everruns_core::execution_features` (`InternalFeatureFlags` plus the new
  `ExecutionFeatureDecisions` snapshot consulted at capability-registration
  time); per-org effective decisions are resolved by the server and applied
  as an already-filtered capability list before worker execution.
  REST/OpenAPI shapes and stored schema are unchanged. (EVE-878)

- **Moved the persisted `Session` aggregate and product lifecycle enums out of
  `everruns-core`.** The database/API record — `Session`, `SessionStatus`,
  `SessionSource`, `SessionActivity`, `SessionParticipant`,
  `SessionParticipantKind`, `SessionParticipantRole` — now lives in
  `everruns-platform`. Core keeps only the portable
  `everruns_core::ExecutionSession` (session correlation values plus the
  per-session configuration overlay a turn consumes) and the neutral
  `everruns_core::SessionExecutionState` the host lifecycle drives;
  `SessionStore`/`SessionMutator` implementations now return the execution
  view, and status mutation acknowledges without exposing a stored record.
  The stored record projects into the execution view via
  `everruns_platform::Session::execution_session()` at the platform loading
  seam (server repositories, worker adapters); `SessionId`, turn/message
  correlation IDs, and portable event/message values stay in core. Framework
  hosts seed `ExecutionSession` values (`SessionBuilder` now builds one, and
  no longer takes owner/timestamp fields). Direct core consumers that touch
  the stored record should depend on `everruns-platform` and import it from
  there. REST/gRPC shapes and stored schema are unchanged.

- **Moved the stored `Harness` record and built-in provisioning templates out
  of `everruns-core`.** The persistence record — `Harness`, `HarnessStatus`,
  `merge_harness`, `merge_harness_chain` — and the provisioning templates —
  `BuiltInHarnessDefinition`, `BuiltInHarnessRole`,
  `BuiltInCapabilityDefinition` — now live in `everruns-platform`; the
  `everruns_core::harness` module is gone and `PlatformDefinition` no longer
  carries built-in harness templates (compose them on `ServerAppBuilder`
  instead). Core keeps only the portable `everruns_core::HarnessDefinition`
  (the effective, inheritance-resolved environment configuration), which
  `HarnessStore` implementations now return: parent-chain loading,
  cycle/error handling, and archived/deleted validation happen at that
  loading seam, before host execution, so the host never requests or
  receives a stored Harness. The Framework host seeds `HarnessDefinition`
  values under an embedder-chosen id (`everruns_host::SeededHarness`).
  REST/gRPC shapes and stored schema are unchanged.

- **Moved the stored `Agent` and `AgentVersion` records out of
  `everruns-core`.** The persistence records — `Agent`, `AgentVersion`,
  `AgentStatus`, `AgentVersionChangeKind`, `MAX_ADDRESSABLE_NAME_LEN`,
  `validate_addressable_name`, `generate_agent_public_id`, and
  `validate_agent_public_id` — now live in `everruns-platform`; the
  `everruns_core::agent` module is gone. Core keeps only the portable
  `everruns_core::AgentDefinition` (the authored execution configuration),
  which `AgentStore` implementations now return, and archived or deleted
  agents fail at that loading seam instead of inside snapshot projection.
  Direct core consumers that touch the stored records should depend on
  `everruns-platform` and import them from there; execution-side code should
  consume `AgentDefinition` or the resolved execution snapshot. REST/gRPC
  shapes and stored schema are unchanged.

- **Removed the `everruns-runtime` crate.** It was a logic-free 0.17.x
  compatibility layer over `everruns-host` and is no longer published. The
  deprecated `everruns::runtime` module alias is removed with it.

  Migrate as follows:

  - **Ordinary applications** depend on `everruns` and use `Agent`, `Model`,
    and `Session`:

    ```bash
    cargo remove everruns-runtime
    cargo add everruns
    ```

    ```rust
    use everruns::{Agent, Model};
    ```

  - **Custom execution hosts** depend on `everruns` plus `everruns-host` and
    only the focused siblings they need (`everruns-engine`, `everruns-mcp`,
    `everruns-local`, provider and integration crates):

    ```bash
    cargo remove everruns-runtime
    cargo add everruns everruns-host
    ```

    ```rust
    use everruns_host::{HostBackends, InProcessRuntimeBuilder};
    ```

  Every `everruns_runtime::` path maps to the identical `everruns_host::` path,
  with one rename: `RuntimeBackends` is `everruns_host::HostBackends`. The two
  deprecated legacy shims, `RuntimeMessageStore` and `EventBus`, have no
  replacement — canonical events are the only maintained write path, so use
  `everruns_host::EventLog` and `EventHistory` for history and
  `everruns_host::EventSink` and `EventReader` for observation and replay.

### Changed

- Chats is now core functionality for every organization: it is always present in navigation and search, requires no feature opt-in, and retains voice as a separately controlled capability.
- Knowledge-index sync embedding spend is now ledgered. `llm_generations.session_id`
  is nullable so org-attributed background inference has a home, and the reporting
  projection left-joins sessions so those rows reach `fact_llm_generation` with null
  session dimensions instead of being dropped. Sync spend is org-attributed but not
  debited against a session budget.
- `InMemoryAgenticLoop::seed_events` replays pre-recorded conversation
  envelopes into a fixture session's event log. It is the supported way to
  give an in-memory loop a prior conversation now that history projects from
  canonical events and `EventHistory` is read-only.

### What's Changed

- refactor(llmsim): extract publishable simulator crate by [@chaliy](https://github.com/chaliy)
- fix(framework): close provider adoption gaps ([#3189](https://github.com/everruns/everruns/pull/3189)) by [@chaliy](https://github.com/chaliy)
- docs(framework): publish execution architecture ([#3188](https://github.com/everruns/everruns/pull/3188)) by [@chaliy](https://github.com/chaliy)
- fix: resolve deep smoke test regressions ([#3187](https://github.com/everruns/everruns/pull/3187)) by [@chaliy](https://github.com/chaliy)
- refactor(framework): simplify coding agent setup ([#3186](https://github.com/everruns/everruns/pull/3186)) by [@chaliy](https://github.com/chaliy)
- ci(actions): move every action off the deprecated Node 20 runtime ([#3184](https://github.com/everruns/everruns/pull/3184)) by [@chaliy](https://github.com/chaliy)
- refactor(engine): split reason execution states ([#3185](https://github.com/everruns/everruns/pull/3185)) by [@chaliy](https://github.com/chaliy)
- refactor(framework): complete library boundary cleanup ([#3182](https://github.com/everruns/everruns/pull/3182)) by [@chaliy](https://github.com/chaliy)
- fix(docs): bump the nanoid override to the actual GHSA-2v37-7h3g-55p8 fix ([#3183](https://github.com/everruns/everruns/pull/3183)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): move active proposals into knowledge ([#3181](https://github.com/everruns/everruns/pull/3181)) by [@chaliy](https://github.com/chaliy)
- chore(agents): document PR evidence publishing ([#3180](https://github.com/everruns/everruns/pull/3180)) by [@chaliy](https://github.com/chaliy)
- fix(engine): retry stalls after reasoning output ([#3177](https://github.com/everruns/everruns/pull/3177)) by [@chaliy](https://github.com/chaliy)
- refactor(framework)!: make engines own session lifecycle ([#3179](https://github.com/everruns/everruns/pull/3179)) by [@chaliy](https://github.com/chaliy)
- refactor(engine): finish unified execution migration ([#3175](https://github.com/everruns/everruns/pull/3175)) by [@chaliy](https://github.com/chaliy)
- perf(build): speed up worktree validation ([#3176](https://github.com/everruns/everruns/pull/3176)) by [@chaliy](https://github.com/chaliy)
- fix(ci): prevent shell injection in release workflow ([#3174](https://github.com/everruns/everruns/pull/3174)) by [@chaliy](https://github.com/chaliy)
- refactor(engine): unify in-process and durable execution ([#3173](https://github.com/everruns/everruns/pull/3173)) by [@chaliy](https://github.com/chaliy)
- revert(scale): remove portable distributed engine ([#3172](https://github.com/everruns/everruns/pull/3172)) by [@chaliy](https://github.com/chaliy)
- feat(scale): add portable distributed engine by [@chaliy](https://github.com/chaliy)
- refactor(engine)!: own shared execution kernel ([#3170](https://github.com/everruns/everruns/pull/3170)) by [@chaliy](https://github.com/chaliy)
- feat(framework): add engine-owned sessions ([#3167](https://github.com/everruns/everruns/pull/3167)) by [@chaliy](https://github.com/chaliy)
- refactor(example): use Framework workspace heads ([#3168](https://github.com/everruns/everruns/pull/3168)) by [@chaliy](https://github.com/chaliy)
- feat(framework): add multi-head workspaces ([#3166](https://github.com/everruns/everruns/pull/3166)) by [@chaliy](https://github.com/chaliy)
- fix(ui): bump the nanoid override to the actual GHSA-2v37-7h3g-55p8 fix ([#3165](https://github.com/everruns/everruns/pull/3165)) by [@chaliy](https://github.com/chaliy)
- feat(embeddings): ledger index-sync embedding spend against the org ([#3163](https://github.com/everruns/everruns/pull/3163)) by [@chaliy](https://github.com/chaliy)
- fix(research): migrate lua eval from core exports ([#3164](https://github.com/everruns/everruns/pull/3164)) by [@chaliy](https://github.com/chaliy)
- fix(server): preserve credentialless gRPC provider type ([#3162](https://github.com/everruns/everruns/pull/3162)) by [@chaliy](https://github.com/chaliy)
- fix(research): replay seeded conversation events into the session log ([#3161](https://github.com/everruns/everruns/pull/3161)) by [@chaliy](https://github.com/chaliy)
- refactor(core)!: freeze the 0.18 neutral-kernel boundary ([#3160](https://github.com/everruns/everruns/pull/3160)) by [@chaliy](https://github.com/chaliy)
- refactor(host): move store-backed execution resolution ([#3159](https://github.com/everruns/everruns/pull/3159)) by [@chaliy](https://github.com/chaliy)
- refactor(core): split execution service contracts ([#3158](https://github.com/everruns/everruns/pull/3158)) by [@chaliy](https://github.com/chaliy)
- refactor(core): isolate TLS and transport dependencies ([#3157](https://github.com/everruns/everruns/pull/3157)) by [@chaliy](https://github.com/chaliy)
- refactor(storage): move in-memory backends to owners by [@chaliy](https://github.com/chaliy)
- refactor(core): move concrete capabilities out of kernel by [@chaliy](https://github.com/chaliy)
- chore(knowledge): close EVE-897 and record why the context bag stays ([#3154](https://github.com/everruns/everruns/pull/3154)) by [@chaliy](https://github.com/chaliy)
- chore(ui): retire the Dashboard as a top-level page ([#3153](https://github.com/everruns/everruns/pull/3153)) by [@chaliy](https://github.com/chaliy)
- fix(research): finish the HostComposition rename in lua-vs-bash ([#3152](https://github.com/everruns/everruns/pull/3152)) by [@chaliy](https://github.com/chaliy)
- feat(openresponses): report per-call cost for compaction requests ([#3150](https://github.com/everruns/everruns/pull/3150)) by [@chaliy](https://github.com/chaliy)
- feat(ui): breadcrumbs name their navigation group ([#3151](https://github.com/everruns/everruns/pull/3151)) by [@chaliy](https://github.com/chaliy)
- feat(embeddings): meter retrieval embedding spend ([#3149](https://github.com/everruns/everruns/pull/3149)) by [@chaliy](https://github.com/chaliy)
- docs(how-to): add the 0.18 migration guide for direct core consumers ([#3148](https://github.com/everruns/everruns/pull/3148)) by [@chaliy](https://github.com/chaliy)
- refactor(core): drop the dead embedded-platform-docs feature from the kernel ([#3146](https://github.com/everruns/everruns/pull/3146)) by [@chaliy](https://github.com/chaliy)
- refactor(context): resolve the session mutator as a typed extension ([#3147](https://github.com/everruns/everruns/pull/3147)) by [@chaliy](https://github.com/chaliy)
- refactor(core): drop the vestigial sqlx feature from the kernel ([#3145](https://github.com/everruns/everruns/pull/3145)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): close EVE-880 — three session families stay in the kernel ([#3143](https://github.com/everruns/everruns/pull/3143)) by [@chaliy](https://github.com/chaliy)
- test(llm): skip explicit OpenRouter credit ceilings ([#3144](https://github.com/everruns/everruns/pull/3144)) by [@chaliy](https://github.com/chaliy)
- test(llm): separate sampling misses from contract failures ([#3142](https://github.com/everruns/everruns/pull/3142)) by [@chaliy](https://github.com/chaliy)
- refactor(core): move background tool runs out of the kernel ([#3140](https://github.com/everruns/everruns/pull/3140)) by [@chaliy](https://github.com/chaliy)
- fix(scripts): stop export-openapi truncating the committed spec ([#3139](https://github.com/everruns/everruns/pull/3139)) by [@chaliy](https://github.com/chaliy)
- refactor(context): resolve the session SQL store as a typed extension ([#3138](https://github.com/everruns/everruns/pull/3138)) by [@chaliy](https://github.com/chaliy)
- refactor(composition): move the composition root out of the kernel ([#3137](https://github.com/everruns/everruns/pull/3137)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): move the Workspace and managed session sandbox records out of the kernel ([#3133](https://github.com/everruns/everruns/pull/3133)) by [@chaliy](https://github.com/chaliy)
- feat(agents): protect built-in agents at the command layer ([#3136](https://github.com/everruns/everruns/pull/3136)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump @astrojs/markdown-satteri from 0.3.4 to 0.3.5 in /apps/docs ([#3125](https://github.com/everruns/everruns/pull/3125)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump distroless/cc-debian12 from `fccdbb0` to `adcd20c` in /docker ([#3124](https://github.com/everruns/everruns/pull/3124)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump distroless/cc-debian12 from `fccdbb0` to `adcd20c` in /crates/server ([#3122](https://github.com/everruns/everruns/pull/3122)) by [@dependabot](https://github.com/dependabot)
- chore(deps): take syn 3, hold buffa and js-yaml majors ([#3135](https://github.com/everruns/everruns/pull/3135)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump distroless/cc-debian12 from `fccdbb0` to `adcd20c` in /crates/worker ([#3123](https://github.com/everruns/everruns/pull/3123)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump marked from 18.0.6 to 18.0.9 in /apps/docs ([#3127](https://github.com/everruns/everruns/pull/3127)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump @astrojs/check from 0.9.9 to 0.9.10 in /apps/docs ([#3128](https://github.com/everruns/everruns/pull/3128)) by [@dependabot](https://github.com/dependabot)
- ci: stop third-party apt repo failures from reddening main ([#3134](https://github.com/everruns/everruns/pull/3134)) by [@chaliy](https://github.com/chaliy)
- refactor(capabilities): move session-service capabilities out of the kernel ([#3132](https://github.com/everruns/everruns/pull/3132)) by [@chaliy](https://github.com/chaliy)
- refactor(capabilities): move portable policy builtins out of core ([#3131](https://github.com/everruns/everruns/pull/3131)) by [@chaliy](https://github.com/chaliy)
- refactor(capabilities): move hosted knowledge, delegation and platform capabilities out of core ([#3111](https://github.com/everruns/everruns/pull/3111)) by [@chaliy](https://github.com/chaliy)
- refactor(capabilities): move environment implementations out of core ([#3119](https://github.com/everruns/everruns/pull/3119)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): move connector, OAuth, credential and system-email infrastructure out of core ([#3120](https://github.com/everruns/everruns/pull/3120)) by [@chaliy](https://github.com/chaliy)
- fix(core): fail closed on unknown capability registration gates ([#3121](https://github.com/everruns/everruns/pull/3121)) by [@chaliy](https://github.com/chaliy)
- feat(models): use platform default fallback ([#3114](https://github.com/everruns/everruns/pull/3114)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): move eval, observer and feature-management records out of core ([#3118](https://github.com/everruns/everruns/pull/3118)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): move the persisted Session aggregate out of core ([#3117](https://github.com/everruns/everruns/pull/3117)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): move Harness records and built-in provisioning out of core ([#3116](https://github.com/everruns/everruns/pull/3116)) by [@chaliy](https://github.com/chaliy)
- fix(llm-tests): skip subagent live test on provider quota exhaustion ([#3115](https://github.com/everruns/everruns/pull/3115)) by [@chaliy](https://github.com/chaliy)
- feat(ui): separate session recording projections ([#3113](https://github.com/everruns/everruns/pull/3113)) by [@chaliy](https://github.com/chaliy)
- feat(chats): add chat pinning by [@chaliy](https://github.com/chaliy)
- refactor(providers): remove provider crates' direct dependency on core ([#3110](https://github.com/everruns/everruns/pull/3110)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): move Agent and AgentVersion persistence records out of core ([#3109](https://github.com/everruns/everruns/pull/3109)) by [@chaliy](https://github.com/chaliy)
- refactor(observability): move telemetry and event-listener implementations out of core ([#3108](https://github.com/everruns/everruns/pull/3108)) by [@chaliy](https://github.com/chaliy)
- refactor(test-support): move llmsim, in-memory loop and fake capabilities out of core ([#3107](https://github.com/everruns/everruns/pull/3107)) by [@chaliy](https://github.com/chaliy)
- refactor(capabilities): establish one neutral capability contract for Framework and product ([#3106](https://github.com/everruns/everruns/pull/3106)) by [@chaliy](https://github.com/chaliy)
- fix(examples): repair standalone crates after session-events and DriverId API drift ([#3105](https://github.com/everruns/everruns/pull/3105)) by [@chaliy](https://github.com/chaliy)
- refactor(host): replace stored record inputs with resolved execution snapshot ([#3103](https://github.com/everruns/everruns/pull/3103)) by [@chaliy](https://github.com/chaliy)
- fix(host): make the canonical EventLog SPI externally implementable ([#3102](https://github.com/everruns/everruns/pull/3102)) by [@chaliy](https://github.com/chaliy)
- refactor(0.18)!: delete the everruns-runtime compatibility crate ([#3101](https://github.com/everruns/everruns/pull/3101)) by [@chaliy](https://github.com/chaliy)
- fix(chat): make Chats unconditional ([#3100](https://github.com/everruns/everruns/pull/3100)) by [@chaliy](https://github.com/chaliy)
- test: use obvious credential fixtures ([#3099](https://github.com/everruns/everruns/pull/3099)) by [@chaliy](https://github.com/chaliy)
- fix(release): correct everruns-local publish dependency map ([#3098](https://github.com/everruns/everruns/pull/3098)) by [@chaliy](https://github.com/chaliy)

## [0.17.26] - 2026-08-10

### Highlights

- **Live, steerable sessions** - Sessions are now live and steerable, with canonical session events, session history and resume, and a session work and wake API ([#3095](https://github.com/everruns/everruns/pull/3095), [#3090](https://github.com/everruns/everruns/pull/3090), [#3089](https://github.com/everruns/everruns/pull/3089), [#3083](https://github.com/everruns/everruns/pull/3083)).
- **Sessions as the operational list** - The Sessions surface was rebuilt as the operational list, recording session source and offering a filterable list with facet counts ([#3078](https://github.com/everruns/everruns/pull/3078), [#3073](https://github.com/everruns/everruns/pull/3073)).
- **Advanced capability authoring** - New advanced capability authoring API with typed lifecycle hooks, a workspace access policy, unified capability configuration, and separated provider and model configuration ([#3084](https://github.com/everruns/everruns/pull/3084), [#3086](https://github.com/everruns/everruns/pull/3086), [#3085](https://github.com/everruns/everruns/pull/3085), [#3096](https://github.com/everruns/everruns/pull/3096), [#3093](https://github.com/everruns/everruns/pull/3093)).
- **Daytona workspace recovery** - Sandboxes recover Daytona workspaces after instance loss ([#3092](https://github.com/everruns/everruns/pull/3092)).

### What's Changed

- feat(framework)!: unify capability configuration ([#3096](https://github.com/everruns/everruns/pull/3096)) by [@chaliy](https://github.com/chaliy)
- docs(runtime): add 0.17 migration path ([#3091](https://github.com/everruns/everruns/pull/3091)) by [@chaliy](https://github.com/chaliy)
- feat(framework): make sessions live and steerable ([#3095](https://github.com/everruns/everruns/pull/3095)) by [@chaliy](https://github.com/chaliy)
- feat(sandbox): recover Daytona workspaces after instance loss ([#3092](https://github.com/everruns/everruns/pull/3092)) by [@chaliy](https://github.com/chaliy)
- fix(framework): bundle simulated error provider ([#3094](https://github.com/everruns/everruns/pull/3094)) by [@chaliy](https://github.com/chaliy)
- feat(framework)!: separate provider and model configuration ([#3093](https://github.com/everruns/everruns/pull/3093)) by [@chaliy](https://github.com/chaliy)
- feat(framework): expose canonical session events ([#3090](https://github.com/everruns/everruns/pull/3090)) by [@chaliy](https://github.com/chaliy)
- feat(framework): add session history and resume ([#3089](https://github.com/everruns/everruns/pull/3089)) by [@chaliy](https://github.com/chaliy)
- refactor(runtime): migrate first-party consumers off compatibility crate ([#3088](https://github.com/everruns/everruns/pull/3088)) by [@chaliy](https://github.com/chaliy)
- feat(framework): add workspace access policy ([#3085](https://github.com/everruns/everruns/pull/3085)) by [@chaliy](https://github.com/chaliy)
- refactor(runtime): make runtime a host compatibility adapter ([#3087](https://github.com/everruns/everruns/pull/3087)) by [@chaliy](https://github.com/chaliy)
- feat(framework): add typed lifecycle hooks ([#3086](https://github.com/everruns/everruns/pull/3086)) by [@chaliy](https://github.com/chaliy)
- feat(framework): add advanced capability authoring API ([#3084](https://github.com/everruns/everruns/pull/3084)) by [@chaliy](https://github.com/chaliy)
- feat(everruns): add session work and wake API ([#3083](https://github.com/everruns/everruns/pull/3083)) by [@chaliy](https://github.com/chaliy)
- refactor(host): extract shared orchestration ([#3082](https://github.com/everruns/everruns/pull/3082)) by [@chaliy](https://github.com/chaliy)
- feat(framework): expose typed session identity by [@chaliy](https://github.com/chaliy)
- docs(framework): establish primary library documentation by [@chaliy](https://github.com/chaliy)
- feat(everruns): close application runtime API gaps ([#3079](https://github.com/everruns/everruns/pull/3079)) by [@chaliy](https://github.com/chaliy)
- fix(features): hide disabled surfaces ([#3075](https://github.com/everruns/everruns/pull/3075)) by [@chaliy](https://github.com/chaliy)
- feat(ui): rebuild Sessions as the operational list ([#3078](https://github.com/everruns/everruns/pull/3078)) by [@chaliy](https://github.com/chaliy)
- fix(security): resolve open Dependabot advisories in ui and docs ([#3076](https://github.com/everruns/everruns/pull/3076)) by [@chaliy](https://github.com/chaliy)
- feat(examples): port public everruns examples ([#3074](https://github.com/everruns/everruns/pull/3074)) by [@chaliy](https://github.com/chaliy)
- fix(ui): regenerate stale API types and gate the UI job on the spec ([#3077](https://github.com/everruns/everruns/pull/3077)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): redact reflected bound credentials ([#3062](https://github.com/everruns/everruns/pull/3062)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): record session source, filterable list with facet counts ([#3073](https://github.com/everruns/everruns/pull/3073)) by [@chaliy](https://github.com/chaliy)
- chore(macros): move crate to concise path ([#3070](https://github.com/everruns/everruns/pull/3070)) by [@chaliy](https://github.com/chaliy)
- fix(security): gate machine-payment custody surfaces ([#3069](https://github.com/everruns/everruns/pull/3069)) by [@chaliy](https://github.com/chaliy)
- refactor(provider): separate providers from drivers ([#3072](https://github.com/everruns/everruns/pull/3072)) by [@chaliy](https://github.com/chaliy)

## [0.17.25] - 2026-08-09

### What's Changed

- fix(docker): install perl and make in the unified builder so git2's `vendored-openssl` build succeeds ([#3071](https://github.com/everruns/everruns/pull/3071)) by [@chaliy](https://github.com/chaliy)
- fix(docker): copy `pnpm-workspace.yaml` into the UI image build so the frozen install finds the `overrides` config ([#3071](https://github.com/everruns/everruns/pull/3071)) by [@chaliy](https://github.com/chaliy)

## [0.17.24] - 2026-08-09

### Highlights

- **Publishable `everruns` library** - A new value-first `everruns` facade crate lets you build agents in Rust with `AgentBuilder`, async functions and closures as tools (including the `#[everruns::tool]` macro), multi-turn `Session::run()`, session events and cancellation, an `openai` feature with `OpenAI::from_env()`, and JSONL session save/resume ([#3032](https://github.com/everruns/everruns/pull/3032), [#3033](https://github.com/everruns/everruns/pull/3033), [#3034](https://github.com/everruns/everruns/pull/3034), [#3038](https://github.com/everruns/everruns/pull/3038), [#3046](https://github.com/everruns/everruns/pull/3046), [#3045](https://github.com/everruns/everruns/pull/3045), [#3048](https://github.com/everruns/everruns/pull/3048)).
- **Chat-centric UI** - Chats are now the landing surface with a thread list in the sidebar and a regrouped navigation (Chats · Operational · Building · Registries · Quality); you can address participants with @mentions, session detail becomes a read-only recording you can Fork into a chat, and the agent and harness editors were restructured ([#3061](https://github.com/everruns/everruns/pull/3061), [#3057](https://github.com/everruns/everruns/pull/3057), [#3030](https://github.com/everruns/everruns/pull/3030), [#3059](https://github.com/everruns/everruns/pull/3059), [#3029](https://github.com/everruns/everruns/pull/3029)).
- **Catalog-backed Platform capability** - Platform Chat now drives Everruns through a built-in `platform` capability with the same catalog-backed `discover`, `query`, and `execute` contracts as the MCP endpoint, so it can discover models, set an agent's default model, manage MCP resources, and create Agent Triggers directly ([#2986](https://github.com/everruns/everruns/pull/2986)).
- **Secure MCP credential bindings** - Agents can now bind MCP server credentials through a secure store instead of inline configuration ([#3051](https://github.com/everruns/everruns/pull/3051)).
- **Agent Plugins v1** - Everruns installs portable canonical Agent Plugins v1 packages (`plugin.json`/`mcp.json`, validated against the v1 schema) alongside the existing Claude, Codex, and Cursor plugin layouts ([#2953](https://github.com/everruns/everruns/pull/2953)).

### What's Changed

- refactor(platform): move identity family out of core ([#3060](https://github.com/everruns/everruns/pull/3060)) by [@chaliy](https://github.com/chaliy)
- feat(ui): Chats as the landing surface — thread list in the sidebar, thread detail ([#3061](https://github.com/everruns/everruns/pull/3061)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): session detail becomes a read-only recording with Fork into chat ([#3059](https://github.com/everruns/everruns/pull/3059)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): move app and agent-trigger records out of core ([#3058](https://github.com/everruns/everruns/pull/3058)) by [@chaliy](https://github.com/chaliy)
- feat(ui): regroup the sidebar into Chats · Operational · Building · Registries · Quality ([#3057](https://github.com/everruns/everruns/pull/3057)) by [@chaliy](https://github.com/chaliy)
- fix(release): publish everruns-engine and everruns-macros ([#3056](https://github.com/everruns/everruns/pull/3056)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): move PlatformStore and hosted management capabilities out of core ([#3053](https://github.com/everruns/everruns/pull/3053)) by [@chaliy](https://github.com/chaliy)
- fix(ui): reorder agent detail tabs ([#3055](https://github.com/everruns/everruns/pull/3055)) by [@chaliy](https://github.com/chaliy)
- refactor(runtime): drive InProcessRuntime turns through everruns-engine ([#3052](https://github.com/everruns/everruns/pull/3052)) by [@chaliy](https://github.com/chaliy)
- feat(security): add secure MCP credential bindings ([#3051](https://github.com/everruns/everruns/pull/3051)) by [@chaliy](https://github.com/chaliy)
- fix(deps): update quinn-proto security patch ([#3050](https://github.com/everruns/everruns/pull/3050)) by [@chaliy](https://github.com/chaliy)
- refactor(engine): extract the turn planner into everruns-engine ([#3049](https://github.com/everruns/everruns/pull/3049)) by [@chaliy](https://github.com/chaliy)
- feat(library): add JSONL session save and resume ([#3048](https://github.com/everruns/everruns/pull/3048)) by [@chaliy](https://github.com/chaliy)
- refactor(example): migrate coding-cli to depend only on everruns ([#3047](https://github.com/everruns/everruns/pull/3047)) by [@chaliy](https://github.com/chaliy)
- feat(macros): implement #[everruns::tool] for typed async functions ([#3046](https://github.com/everruns/everruns/pull/3046)) by [@chaliy](https://github.com/chaliy)
- feat(library): expose session events and cancellation ([#3045](https://github.com/everruns/everruns/pull/3045)) by [@chaliy](https://github.com/chaliy)
- fix(platform): ground chat resource discovery ([#3040](https://github.com/everruns/everruns/pull/3040)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): move payment, reporting, and audit records out of everruns-core ([#3044](https://github.com/everruns/everruns/pull/3044)) by [@chaliy](https://github.com/chaliy)
- fix(plugins): restore connected remote MCP tools ([#3043](https://github.com/everruns/everruns/pull/3043)) by [@chaliy](https://github.com/chaliy)
- feat(library): add `openai` feature and `OpenAI::from_env()` model configuration ([#3042](https://github.com/everruns/everruns/pull/3042)) by [@chaliy](https://github.com/chaliy)
- fix(chat): stabilize tool activity narration ([#3037](https://github.com/everruns/everruns/pull/3037)) by [@chaliy](https://github.com/chaliy)
- fix(reporting): wire MCP report queries ([#3039](https://github.com/everruns/everruns/pull/3039)) by [@chaliy](https://github.com/chaliy)
- feat(library): accept async Rust functions and closures as agent tools ([#3038](https://github.com/everruns/everruns/pull/3038)) by [@chaliy](https://github.com/chaliy)
- fix(ui): simplify agent version history by [@chaliy](https://github.com/chaliy)
- refactor(platform): create everruns-platform crate and move organization/principal models out of core ([#3036](https://github.com/everruns/everruns/pull/3036)) by [@chaliy](https://github.com/chaliy)
- feat(library): add `Agent::session()` and multi-turn `Session::run()` ([#3034](https://github.com/everruns/everruns/pull/3034)) by [@chaliy](https://github.com/chaliy)
- fix(chat): render markdown in work logs ([#3035](https://github.com/everruns/everruns/pull/3035)) by [@chaliy](https://github.com/chaliy)
- feat(library): add value-first `everruns::AgentBuilder` ([#3033](https://github.com/everruns/everruns/pull/3033)) by [@chaliy](https://github.com/chaliy)
- feat(cli): manage composition resources ([#3031](https://github.com/everruns/everruns/pull/3031)) by [@chaliy](https://github.com/chaliy)
- feat(library): add the publishable `everruns` facade crate ([#3032](https://github.com/everruns/everruns/pull/3032)) by [@chaliy](https://github.com/chaliy)
- fix(chat): restore slash commands and global ownership ([#3027](https://github.com/everruns/everruns/pull/3027)) by [@chaliy](https://github.com/chaliy)
- feat(chat): address participants with mentions by [@chaliy](https://github.com/chaliy)
- feat(ui): restructure agent and harness editors ([#3029](https://github.com/everruns/everruns/pull/3029)) by [@chaliy](https://github.com/chaliy)
- fix(dev): preserve local encryption key across startups ([#3028](https://github.com/everruns/everruns/pull/3028)) by [@chaliy](https://github.com/chaliy)
- chore(dev): canonicalize agent startup ([#3026](https://github.com/everruns/everruns/pull/3026)) by [@chaliy](https://github.com/chaliy)
- fix(platform): make agent provisioning reliable ([#3022](https://github.com/everruns/everruns/pull/3022)) by [@chaliy](https://github.com/chaliy)
- fix(evals): bound async dataset exports ([#3004](https://github.com/everruns/everruns/pull/3004)) by [@chaliy](https://github.com/chaliy)
- fix(api): hide private memory from workspace grep ([#3025](https://github.com/everruns/everruns/pull/3025)) by [@chaliy](https://github.com/chaliy)
- fix(server): cascade org seed resources on rollback ([#3002](https://github.com/everruns/everruns/pull/3002)) by [@chaliy](https://github.com/chaliy)
- fix(session-files): exclude private memory before grep ([#2991](https://github.com/everruns/everruns/pull/2991)) by [@chaliy](https://github.com/chaliy)
- fix(providers): ignore disabled provider credentials ([#2997](https://github.com/everruns/everruns/pull/2997)) by [@chaliy](https://github.com/chaliy)
- fix(settings): persist organization default model ([#3020](https://github.com/everruns/everruns/pull/3020)) by [@chaliy](https://github.com/chaliy)
- fix(agents): surface terminal diagnostic failures ([#3023](https://github.com/everruns/everruns/pull/3023)) by [@chaliy](https://github.com/chaliy)
- fix(harnesses): show inheritance on summary cards ([#3021](https://github.com/everruns/everruns/pull/3021)) by [@chaliy](https://github.com/chaliy)
- fix(local): preserve wakes after host disconnect ([#3003](https://github.com/everruns/everruns/pull/3003)) by [@chaliy](https://github.com/chaliy)
- fix(capabilities): read bash commands in progress guard ([#2998](https://github.com/everruns/everruns/pull/2998)) by [@chaliy](https://github.com/chaliy)
- fix(provider): harden model discovery fallback ([#3001](https://github.com/everruns/everruns/pull/3001)) by [@chaliy](https://github.com/chaliy)
- fix(server): reject unsafe OKF export paths ([#3000](https://github.com/everruns/everruns/pull/3000)) by [@chaliy](https://github.com/chaliy)
- fix(authz): restrict Platform Chat turns to owner ([#3008](https://github.com/everruns/everruns/pull/3008)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add Slate component showcase ([#3024](https://github.com/everruns/everruns/pull/3024)) by [@chaliy](https://github.com/chaliy)
- chore(deps): refresh frontend security overrides ([#3017](https://github.com/everruns/everruns/pull/3017)) by [@chaliy](https://github.com/chaliy)
- fix(ui): make page layouts responsive ([#3018](https://github.com/everruns/everruns/pull/3018)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep local user actions in sidebar ([#3019](https://github.com/everruns/everruns/pull/3019)) by [@chaliy](https://github.com/chaliy)
- feat(ui): standardize entity ID affordances ([#3016](https://github.com/everruns/everruns/pull/3016)) by [@chaliy](https://github.com/chaliy)
- fix(dev): propagate auth mode across start-all ([#3015](https://github.com/everruns/everruns/pull/3015)) by [@chaliy](https://github.com/chaliy)
- fix(ui): refine responsive mobile chrome ([#3014](https://github.com/everruns/everruns/pull/3014)) by [@chaliy](https://github.com/chaliy)
- fix(knowledge): normalize GitHub repository sources ([#3013](https://github.com/everruns/everruns/pull/3013)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove duplicate compact masthead actions by [@chaliy](https://github.com/chaliy)
- test(evals): prove platform capability behavior ([#3011](https://github.com/everruns/everruns/pull/3011)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): use Opus 5 for extended-thinking reasoning assertion ([#3009](https://github.com/everruns/everruns/pull/3009)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): widen extended-thinking retry budget to 6 ([#3007](https://github.com/everruns/everruns/pull/3007)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): require captured reasoning before accepting extended-thinking attempt ([#3006](https://github.com/everruns/everruns/pull/3006)) by [@chaliy](https://github.com/chaliy)
- fix(web-fetch): require egress for policy-scoped crawl ([#2988](https://github.com/everruns/everruns/pull/2988)) by [@chaliy](https://github.com/chaliy)
- fix(evals): bound external import fan-out ([#2995](https://github.com/everruns/everruns/pull/2995)) by [@chaliy](https://github.com/chaliy)
- fix(auth): reject cross-provider OAuth auto-linking ([#2985](https://github.com/everruns/everruns/pull/2985)) by [@chaliy](https://github.com/chaliy)
- fix(filesystem): bound serialized grep context ([#2989](https://github.com/everruns/everruns/pull/2989)) by [@chaliy](https://github.com/chaliy)
- fix(storage): reclaim superseded file blob revisions ([#2990](https://github.com/everruns/everruns/pull/2990)) by [@chaliy](https://github.com/chaliy)
- fix(security): omit sensitive tool narration input ([#2987](https://github.com/everruns/everruns/pull/2987)) by [@chaliy](https://github.com/chaliy)
- fix(provider): keep SSRF IP blocking global ([#2984](https://github.com/everruns/everruns/pull/2984)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): enforce prompt hooks on wake messages ([#2993](https://github.com/everruns/everruns/pull/2993)) by [@chaliy](https://github.com/chaliy)
- fix(core): fail closed when detached cancel cannot signal peer ([#2992](https://github.com/everruns/everruns/pull/2992)) by [@chaliy](https://github.com/chaliy)
- fix(core): resolve input before displaying paths ([#2996](https://github.com/everruns/everruns/pull/2996)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): bind OAuth resource to server origin ([#2983](https://github.com/everruns/everruns/pull/2983)) by [@chaliy](https://github.com/chaliy)
- fix(ui): redact secret_store values in trajectory details ([#2982](https://github.com/everruns/everruns/pull/2982)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump js-yaml from 4.3.0 to 4.3.1 in /apps/docs ([#2956](https://github.com/everruns/everruns/pull/2956)) by [@app/dependabot](https://github.com/apps/dependabot)
- feat(plugins): support Agent Plugins v1 ([#2953](https://github.com/everruns/everruns/pull/2953)) by [@chaliy](https://github.com/chaliy)
- fix(ui): align compact actions with masthead icon ([#2999](https://github.com/everruns/everruns/pull/2999)) by [@chaliy](https://github.com/chaliy)
- fix(knowledge): ingest new indexes automatically ([#2974](https://github.com/everruns/everruns/pull/2974)) by [@chaliy](https://github.com/chaliy)
- feat(platform): add catalog-backed platform capability ([#2986](https://github.com/everruns/everruns/pull/2986)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit to 0.16.0 ([#2980](https://github.com/everruns/everruns/pull/2980)) by [@chaliy](https://github.com/chaliy)
- fix(ui): prioritize detail actions responsively ([#2994](https://github.com/everruns/everruns/pull/2994)) by [@chaliy](https://github.com/chaliy)
- fix(plugins): stabilize capability assignment ([#2981](https://github.com/everruns/everruns/pull/2981)) by [@chaliy](https://github.com/chaliy)
- docs(guardrails): add capability page and refresh gallery blurb ([#2979](https://github.com/everruns/everruns/pull/2979)) by [@chaliy](https://github.com/chaliy)
- fix(ui): make page mastheads responsive ([#2978](https://github.com/everruns/everruns/pull/2978)) by [@chaliy](https://github.com/chaliy)
- fix(models): configure embedding models separately ([#2975](https://github.com/everruns/everruns/pull/2975)) by [@chaliy](https://github.com/chaliy)
- fix(ui): reconcile marketplace plugin installs ([#2977](https://github.com/everruns/everruns/pull/2977)) by [@chaliy](https://github.com/chaliy)
- fix(ui): move agent diagnostics into edit rail ([#2976](https://github.com/everruns/everruns/pull/2976)) by [@chaliy](https://github.com/chaliy)
- fix(release): publish everruns-meta crate ([#2972](https://github.com/everruns/everruns/pull/2972)) by [@chaliy](https://github.com/chaliy)
- fix(knowledge-indexes): surface actionable issue states ([#2973](https://github.com/everruns/everruns/pull/2973)) by [@chaliy](https://github.com/chaliy)
- chore(knowledge): migrate specs to OKF v0.2 ([#2950](https://github.com/everruns/everruns/pull/2950)) by [@chaliy](https://github.com/chaliy)
- fix(ui): contain agent identity card content ([#2971](https://github.com/everruns/everruns/pull/2971)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add chip-based tag editor ([#2970](https://github.com/everruns/everruns/pull/2970)) by [@chaliy](https://github.com/chaliy)
- fix(ui): correct knowledge index form validation ([#2969](https://github.com/everruns/everruns/pull/2969)) by [@chaliy](https://github.com/chaliy)
- fix(ui): make model rows responsive ([#2968](https://github.com/everruns/everruns/pull/2968)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): show user names for participants ([#2966](https://github.com/everruns/everruns/pull/2966)) by [@chaliy](https://github.com/chaliy)
- fix(plugins): install plugins from larger repositories ([#2964](https://github.com/everruns/everruns/pull/2964)) by [@chaliy](https://github.com/chaliy)
- fix(chat): summarize repeated tool activity ([#2960](https://github.com/everruns/everruns/pull/2960)) by [@chaliy](https://github.com/chaliy)
- fix(tools): keep bash schema loaded ([#2959](https://github.com/everruns/everruns/pull/2959)) by [@chaliy](https://github.com/chaliy)
- feat(provider): search model catalogs across providers ([#2961](https://github.com/everruns/everruns/pull/2961)) by [@chaliy](https://github.com/chaliy)
- fix(ui): show resolved default chat model ([#2958](https://github.com/everruns/everruns/pull/2958)) by [@chaliy](https://github.com/chaliy)
- feat(core): serializable TurnState with pure transitions ([#2952](https://github.com/everruns/everruns/pull/2952)) by [@chaliy](https://github.com/chaliy)
- fix(ui): show tool execution in session trajectory ([#2963](https://github.com/everruns/everruns/pull/2963)) by [@chaliy](https://github.com/chaliy)
- fix(ui): move agent checks into edit tab ([#2962](https://github.com/everruns/everruns/pull/2962)) by [@chaliy](https://github.com/chaliy)

## [0.17.23] - 2026-08-06

### Highlights

- **New model providers** - Meta Model API and Muse Spark are now available as first-class providers ([#2941](https://github.com/everruns/everruns/pull/2941)).
- **Host-managed providers** - Org admins now see host-provisioned provider rows as read-only, making platform-managed providers visible without being editable ([#2944](https://github.com/everruns/everruns/pull/2944)).

### What's Changed

- feat(provider): add Meta Model API and Muse Spark ([#2941](https://github.com/everruns/everruns/pull/2941)) by [@chaliy](https://github.com/chaliy)
- feat(providers): host-managed provider rows (read-only to org admins) ([#2944](https://github.com/everruns/everruns/pull/2944)) by [@chaliy](https://github.com/chaliy)
- feat(embedding): org-initialization hook for embedder-provisioned org resources ([#2943](https://github.com/everruns/everruns/pull/2943)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump brace-expansion and undici to patched versions (security) ([#2945](https://github.com/everruns/everruns/pull/2945)) by [@chaliy](https://github.com/chaliy)
- chore(ship): prompt for PR evidence in the ship skill ([#2942](https://github.com/everruns/everruns/pull/2942)) by [@chaliy](https://github.com/chaliy)

## [0.17.22] - 2026-08-06

### Highlights

- **Automatic interrupted-turn recovery** - Agent turns now classify provider failures, recover safely from transient transport, overload, 5xx, and stream-stall failures within bounded retry budgets, preserve completed tool effects, and surface permanent failures as precise resumable errors ([#2937](https://github.com/everruns/everruns/pull/2937)).
- **Safer interactive tools** - Tool calls can now request host approval and receive cooperative cancellation through `ToolContext`, giving hosts explicit control without abandoning in-flight work ([#2931](https://github.com/everruns/everruns/pull/2931), [#2938](https://github.com/everruns/everruns/pull/2938)).
- **Model-backed secret screening** - Gallery presets can now add a judge guardrail that catches likely secret leakage beyond deterministic pattern matching ([#2932](https://github.com/everruns/everruns/pull/2932)).

### What's Changed

- fix(runtime): recover interrupted provider turns ([#2937](https://github.com/everruns/everruns/pull/2937)) by [@chaliy](https://github.com/chaliy)
- feat(tools): cooperative cancellation token on ToolContext ([#2938](https://github.com/everruns/everruns/pull/2938)) by [@chaliy](https://github.com/chaliy)
- perf(anthropic): make prompt caching incremental ([#2934](https://github.com/everruns/everruns/pull/2934)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): interactive tool-approval gate ([#2931](https://github.com/everruns/everruns/pull/2931)) by [@chaliy](https://github.com/chaliy)
- feat(tools): host-owned metadata hatch on tool hints and capabilities ([#2936](https://github.com/everruns/everruns/pull/2936)) by [@chaliy](https://github.com/chaliy)
- feat(guardrails): add model-backed secret-leak judge gallery preset ([#2932](https://github.com/everruns/everruns/pull/2932)) by [@chaliy](https://github.com/chaliy)

## [0.17.21] - 2026-08-06

### Highlights

- **Cumulative-cost context checkpoints** - Long tool trajectories now compact before context-window pressure when cumulative uncached input or raw tool results become costly, while preserving lossless history and query access ([#2933](https://github.com/everruns/everruns/pull/2933)).
- **Lower tool context overhead** - Deferred tools now keep compact permissive schemas until revealed, reducing the production tool-list payload by 65% while preserving provider-agnostic structured tool calling ([#2935](https://github.com/everruns/everruns/pull/2935)).

### What's Changed

- feat(compaction): trigger checkpoints from cumulative cost ([#2933](https://github.com/everruns/everruns/pull/2933)) by [@chaliy](https://github.com/chaliy)
- perf(tool-search): compact deferred schemas ([#2935](https://github.com/everruns/everruns/pull/2935)) by [@chaliy](https://github.com/chaliy)

## [0.17.20] - 2026-08-06

### Highlights

- **Linked OAuth accounts** - Verified OAuth sign-ins now link to an existing account with a matching email instead of creating a duplicate ([#2914](https://github.com/everruns/everruns/pull/2914)).
- **Operator SSRF allowlist** - Self-hosted deployments can exempt specific CIDR ranges from SSRF blocking (`EVERRUNS_SSRF_ALLOW_CIDRS`), making in-cluster MCP servers reachable without exposing them publicly ([#2923](https://github.com/everruns/everruns/pull/2923)).
- **Auth reliability** - Sessions and org selection now persist across token refresh, and MCP OAuth consent redirects pass the CSP form-action policy ([#2919](https://github.com/everruns/everruns/pull/2919), [#2918](https://github.com/everruns/everruns/pull/2918)).

### What's Changed

- fix(sessions): mount registry skills referenced as skill capabilities ([#2927](https://github.com/everruns/everruns/pull/2927)) by [@chaliy](https://github.com/chaliy)
- feat(security): operator CIDR allowlist for SSRF validation ([#2923](https://github.com/everruns/everruns/pull/2923)) by [@shbodya](https://github.com/shbodya)
- chore(deps): bump the npm_and_yarn group across 1 directory with 2 updates ([#2925](https://github.com/everruns/everruns/pull/2925)) by [@app/dependabot](https://github.com/apps/dependabot)
- chore(deps): bump the cargo group with 3 updates ([#2926](https://github.com/everruns/everruns/pull/2926)) by [@app/dependabot](https://github.com/apps/dependabot)
- fix(deps): bump fast-uri and postcss to clear security advisories ([#2924](https://github.com/everruns/everruns/pull/2924)) by [@chaliy](https://github.com/chaliy)
- fix(integrations): fall back to Azure OpenAI credentials for image generation ([#2922](https://github.com/everruns/everruns/pull/2922)) by [@shbodya](https://github.com/shbodya)
- fix(skills): allow restoring archived skills via status-only update ([#2921](https://github.com/everruns/everruns/pull/2921)) by [@shbodya](https://github.com/shbodya)
- fix(auth): keep session and org selection across token refresh ([#2919](https://github.com/everruns/everruns/pull/2919)) by [@shbodya](https://github.com/shbodya)
- fix(server): allow MCP OAuth consent redirect through CSP form-action ([#2918](https://github.com/everruns/everruns/pull/2918)) by [@shbodya](https://github.com/shbodya)
- feat(docker): add authentication environment variables to docker-compose ([#2917](https://github.com/everruns/everruns/pull/2917)) by [@shbodya](https://github.com/shbodya)
- chore: green main CI (OpenAI credit-exhaustion skip) + patch brace-expansion DoS (GHSA-mh99-v99m-4gvg) ([#2916](https://github.com/everruns/everruns/pull/2916)) by [@chaliy](https://github.com/chaliy)
- fix(provider): retry provider stream stalls via shared transient path ([#2915](https://github.com/everruns/everruns/pull/2915)) by [@chaliy](https://github.com/chaliy)
- feat(auth): link verified OAuth accounts ([#2914](https://github.com/everruns/everruns/pull/2914)) by [@chaliy](https://github.com/chaliy)

## [0.17.19] - 2026-07-31

### Highlights

- **Safer coding-agent file edits** - Exact multi-hunk edits can now rebase over unrelated concurrent changes while conflicts remain atomic and leave files untouched ([#2912](https://github.com/everruns/everruns/pull/2912)).

### What's Changed

- fix(fs): safely rebase exact stale edits ([#2912](https://github.com/everruns/everruns/pull/2912)) by [@chaliy](https://github.com/chaliy)
- fix(core): detect read_file images by content ([#2911](https://github.com/everruns/everruns/pull/2911)) by [@chaliy](https://github.com/chaliy)

## [0.17.18] - 2026-07-31

### Highlights

- **MCP 2026-07-28 specification** - Adopts the final MCP 2026-07-28 specification ([#2906](https://github.com/everruns/everruns/pull/2906)).
- **Security and reliability fixes** - Throttles chat session creation, enforces session rate limits in commands, bounds file grep and user-preference resource usage, and hardens citation, harness-dispatch, and snapshot handling ([#2902](https://github.com/everruns/everruns/pull/2902), [#2899](https://github.com/everruns/everruns/pull/2899), [#2895](https://github.com/everruns/everruns/pull/2895), [#2898](https://github.com/everruns/everruns/pull/2898), [#2893](https://github.com/everruns/everruns/pull/2893), [#2894](https://github.com/everruns/everruns/pull/2894), [#2900](https://github.com/everruns/everruns/pull/2900)).

### What's Changed

- fix(deps): force @hono/node-server >=2.0.5 in .deepsec (GHSA-frvp-7c67-39w9) ([#2909](https://github.com/everruns/everruns/pull/2909)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch critical/high npm security advisories (astro, node-tar) ([#2908](https://github.com/everruns/everruns/pull/2908)) by [@chaliy](https://github.com/chaliy)
- chore(deps): upgrade jsonwebtoken 10.4.0 to 11.0.0 ([#2907](https://github.com/everruns/everruns/pull/2907)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): adopt the final MCP 2026-07-28 specification ([#2906](https://github.com/everruns/everruns/pull/2906)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the cargo group with 7 updates ([#2905](https://github.com/everruns/everruns/pull/2905)) by [@app/dependabot](https://github.com/apps/dependabot)
- chore(deps): bump @hono/node-server from 1.19.15 to 1.19.17 in /.deepsec in the npm_and_yarn group across 1 directory ([#2904](https://github.com/everruns/everruns/pull/2904)) by [@app/dependabot](https://github.com/apps/dependabot)
- chore(deps): bump bashkit to 0.14.4 and fix touch in the session filesystem ([#2903](https://github.com/everruns/everruns/pull/2903)) by [@chaliy](https://github.com/chaliy)
- fix(security): throttle chat session creation ([#2902](https://github.com/everruns/everruns/pull/2902)) by [@chaliy](https://github.com/chaliy)
- fix(files): scope glob grep content scans ([#2896](https://github.com/everruns/everruns/pull/2896)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): preserve filtered history with prompt hooks ([#2891](https://github.com/everruns/everruns/pull/2891)) by [@chaliy](https://github.com/chaliy)
- fix(api): bound user preference storage ([#2898](https://github.com/everruns/everruns/pull/2898)) by [@chaliy](https://github.com/chaliy)
- fix(agent-triggers): preserve harness during dispatch ([#2894](https://github.com/everruns/everruns/pull/2894)) by [@chaliy](https://github.com/chaliy)
- fix(security): enforce session rate limits in commands ([#2899](https://github.com/everruns/everruns/pull/2899)) by [@chaliy](https://github.com/chaliy)
- fix(messages): route turns with public agent IDs ([#2901](https://github.com/everruns/everruns/pull/2901)) by [@chaliy](https://github.com/chaliy)
- fix(citations): guard citation metadata output ([#2893](https://github.com/everruns/everruns/pull/2893)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): preserve stateful request delta ([#2892](https://github.com/everruns/everruns/pull/2892)) by [@chaliy](https://github.com/chaliy)
- fix(local): preserve task webhook secrets in snapshots ([#2900](https://github.com/everruns/everruns/pull/2900)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): bound file grep resource usage ([#2895](https://github.com/everruns/everruns/pull/2895)) by [@chaliy](https://github.com/chaliy)

## [0.17.17] - 2026-07-25

### Highlights

- **Claude Opus 5** - Adds model support and makes it the platform default ([#2885](https://github.com/everruns/everruns/pull/2885)).
- **Tool narration** - Adds narration for session and built-in tool activity ([#2878](https://github.com/everruns/everruns/pull/2878)).
- **Security and reliability fixes** - Hardens prompt rewriting, MCP OAuth grants, provider bindings, secret redaction, and signup URLs ([#2876](https://github.com/everruns/everruns/pull/2876), [#2877](https://github.com/everruns/everruns/pull/2877), [#2879](https://github.com/everruns/everruns/pull/2879), [#2880](https://github.com/everruns/everruns/pull/2880), [#2882](https://github.com/everruns/everruns/pull/2882)).
- **Citations by default** - Enables citations in the generic harness ([#2865](https://github.com/everruns/everruns/pull/2865)).

### What's Changed

- chore(deps): bump fast-uri to 3.1.4 in apps/docs ([#2889](https://github.com/everruns/everruns/pull/2889)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump vulnerable ui transitive deps ([#2888](https://github.com/everruns/everruns/pull/2888)) by [@chaliy](https://github.com/chaliy)
- chore(specs): remove duplicated implementation detail ([#2887](https://github.com/everruns/everruns/pull/2887)) by [@chaliy](https://github.com/chaliy)
- chore(agents): apply Claude 5 context engineering to agent docs ([#2886](https://github.com/everruns/everruns/pull/2886)) by [@chaliy](https://github.com/chaliy)
- feat(models): add Claude Opus 5 and make it the platform default ([#2885](https://github.com/everruns/everruns/pull/2885)) by [@chaliy](https://github.com/chaliy)
- feat(core): add tool narration for session and built-in tools ([#2878](https://github.com/everruns/everruns/pull/2878)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): prevent prompt rewrite history bypass ([#2876](https://github.com/everruns/everruns/pull/2876)) by [@chaliy](https://github.com/chaliy)
- fix(evals): redact structured dataset secrets ([#2880](https://github.com/everruns/everruns/pull/2880)) by [@chaliy](https://github.com/chaliy)
- fix(server): bind MCP OAuth grants to provider authority ([#2877](https://github.com/everruns/everruns/pull/2877)) by [@chaliy](https://github.com/chaliy)
- fix(session-tasks): preserve root session on updates ([#2884](https://github.com/everruns/everruns/pull/2884)) by [@chaliy](https://github.com/chaliy)
- fix(providers): reject disabled service bindings ([#2879](https://github.com/everruns/everruns/pull/2879)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): preserve literal workspace display paths ([#2883](https://github.com/everruns/everruns/pull/2883)) by [@chaliy](https://github.com/chaliy)
- fix(auth): keep signup email out of urls ([#2882](https://github.com/everruns/everruns/pull/2882)) by [@chaliy](https://github.com/chaliy)
- fix(cli): truncate table cells on UTF-8 boundaries ([#2881](https://github.com/everruns/everruns/pull/2881)) by [@chaliy](https://github.com/chaliy)
- chore(deps): upgrade docs and security tooling ([`80a0085`](https://github.com/everruns/everruns/commit/80a0085e53a8a9c26090481506d5bce703f3cccd))
- chore(deps): bump next from 16.2.10 to 16.2.11 in apps/ui ([#2874](https://github.com/everruns/everruns/pull/2874)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the npm_and_yarn group across 1 directory with 2 updates ([#2871](https://github.com/everruns/everruns/pull/2871)) by [@app/dependabot](https://github.com/apps/dependabot)
- feat(harness): enable citations by default in the generic harness ([#2865](https://github.com/everruns/everruns/pull/2865)) by [@chaliy](https://github.com/chaliy)


<!-- New changes go here. Use `/prepare-release X.Y.Z` to generate draft from commits. -->

## [0.17.16] - 2026-07-22

### Highlights

- **Automatic session titles** — Sessions now generate titles automatically via title events, with a policy enforcing consistent automatic titling ([#2867](https://github.com/everruns/everruns/pull/2867), [#2869](https://github.com/everruns/everruns/pull/2869)).
- **Durable context checkpoints** — Compaction persists durable context checkpoints, improving reliability of long-running sessions across compaction ([#2868](https://github.com/everruns/everruns/pull/2868), [#2870](https://github.com/everruns/everruns/pull/2870), [#2866](https://github.com/everruns/everruns/pull/2866)).

### What's Changed

- feat(runtime): surface structured turn stop reasons ([#2864](https://github.com/everruns/everruns/pull/2864)) by [@chaliy](https://github.com/chaliy)
- feat(session): add automatic title events ([#2867](https://github.com/everruns/everruns/pull/2867)) by [@chaliy](https://github.com/chaliy)
- feat(compaction): persist durable context checkpoints ([#2868](https://github.com/everruns/everruns/pull/2868)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): preserve native compact context ([#2866](https://github.com/everruns/everruns/pull/2866)) by [@chaliy](https://github.com/chaliy)
- fix(session): enforce automatic title policy ([#2869](https://github.com/everruns/everruns/pull/2869)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): persist effective proactive checkpoints ([#2870](https://github.com/everruns/everruns/pull/2870)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the cargo group with 6 updates ([#2863](https://github.com/everruns/everruns/pull/2863))
- chore(deps): bump the npm_and_yarn group across 1 directory with 2 updates ([#2856](https://github.com/everruns/everruns/pull/2856))
- chore(deps): bump rust to 1.97.1-slim across server, worker, and docker ([#2858](https://github.com/everruns/everruns/pull/2858), [#2860](https://github.com/everruns/everruns/pull/2860), [#2862](https://github.com/everruns/everruns/pull/2862))
- chore(deps): bump distroless/cc-debian12 across server, worker, and docker ([#2857](https://github.com/everruns/everruns/pull/2857), [#2859](https://github.com/everruns/everruns/pull/2859), [#2861](https://github.com/everruns/everruns/pull/2861))

## [0.17.15] - 2026-07-20

### Highlights

- **Claim-level citations** — Added composable citation capabilities so agents can attach sources directly to individual claims ([#2852](https://github.com/everruns/everruns/pull/2852)).

### What's Changed

- feat(citations): claim-level citations as composable capabilities ([#2852](https://github.com/everruns/everruns/pull/2852)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): validate tool context services ([#2854](https://github.com/everruns/everruns/pull/2854)) by [@chaliy](https://github.com/chaliy)
- style(docs): refine sidebar hierarchy ([#2853](https://github.com/everruns/everruns/pull/2853)) by [@chaliy](https://github.com/chaliy)
- test(ui): browser regression test for Settings org create dialog ([#2851](https://github.com/everruns/everruns/pull/2851)) by [@chaliy](https://github.com/chaliy)

## [0.17.14] - 2026-07-19

### Highlights

- **Kimi K3 model** — Added a model profile for Kimi K3, so it can be selected as a provider model ([#2848](https://github.com/everruns/everruns/pull/2848)).

### What's Changed

- feat(provider): add Kimi K3 model profile ([#2848](https://github.com/everruns/everruns/pull/2848)) by [@chaliy](https://github.com/chaliy)
- refactor(core): avoid if_let_guard in spawn-mode parsing ([#2847](https://github.com/everruns/everruns/pull/2847)) by [@chaliy](https://github.com/chaliy)

## [0.17.13] - 2026-07-19

### Highlights

- **Agent-first CLI** — New `triggers` and `participants` CLI commands, and agent-trigger sessions are now owned by the agent's own identity ([#2828](https://github.com/everruns/everruns/pull/2828), [#2829](https://github.com/everruns/everruns/pull/2829)).
- **Steadier live streaming** — Streaming message lifecycle events are correlated and output is projected by message id, so in-progress responses render more reliably ([#2842](https://github.com/everruns/everruns/pull/2842), [#2843](https://github.com/everruns/everruns/pull/2843)).

### What's Changed

- feat(runtime): reconfigure live capabilities ([#2844](https://github.com/everruns/everruns/pull/2844)) by [@chaliy](https://github.com/chaliy)
- feat(events): correlate streaming message lifecycle ([#2842](https://github.com/everruns/everruns/pull/2842)) by [@chaliy](https://github.com/chaliy)
- feat(agents): own agent-trigger sessions by the agent's identity ([#2829](https://github.com/everruns/everruns/pull/2829)) by [@chaliy](https://github.com/chaliy)
- feat(cli): add triggers and participants commands ([#2828](https://github.com/everruns/everruns/pull/2828)) by [@chaliy](https://github.com/chaliy)
- fix(streaming): project output by message id ([#2843](https://github.com/everruns/everruns/pull/2843)) by [@chaliy](https://github.com/chaliy)
- fix(server): refresh expiring MCP OAuth tokens ([#2841](https://github.com/everruns/everruns/pull/2841)) by [@chaliy](https://github.com/chaliy)
- fix(core): keep compacted tool exchanges atomic ([#2840](https://github.com/everruns/everruns/pull/2840)) by [@chaliy](https://github.com/chaliy)
- fix(agent-triggers): add execution-context columns to preserve app context ([#2832](https://github.com/everruns/everruns/pull/2832)) by [@chaliy](https://github.com/chaliy)
- fix(agent-identities): block archived trigger owners ([#2831](https://github.com/everruns/everruns/pull/2831)) by [@chaliy](https://github.com/chaliy)
- fix(export): enforce session view on exports ([#2836](https://github.com/everruns/everruns/pull/2836)) by [@chaliy](https://github.com/chaliy)
- fix(server): gate AG-UI reasoning summaries ([#2835](https://github.com/everruns/everruns/pull/2835)) by [@chaliy](https://github.com/chaliy)
- fix(plugins): validate package identity on update ([#2834](https://github.com/everruns/everruns/pull/2834)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): enforce endpoint gate on org overrides ([#2833](https://github.com/everruns/everruns/pull/2833)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): fall back on unsupported RC versions by [@chaliy](https://github.com/chaliy)
- fix(runtime): forward contextual grep through decorators ([#2830](https://github.com/everruns/everruns/pull/2830)) by [@chaliy](https://github.com/chaliy)
- perf(ui): eliminate Early Access banner layout shift ([#2839](https://github.com/everruns/everruns/pull/2839)) by [@chaliy](https://github.com/chaliy)
- perf(ui): stop /agents/new prefetches on Agents page startup ([#2838](https://github.com/everruns/everruns/pull/2838)) by [@chaliy](https://github.com/chaliy)
- refactor: extract everruns-provider so providers don't depend on core ([#2825](https://github.com/everruns/everruns/pull/2825)) by [@chaliy](https://github.com/chaliy)
- refactor(ard): move ARD from integrations to a platform crate ([#2824](https://github.com/everruns/everruns/pull/2824)) by [@chaliy](https://github.com/chaliy)

## [0.17.12] - 2026-07-17

### What's Changed

- feat(evals): generic in-process eval study over the local runtime ([#2818](https://github.com/everruns/everruns/pull/2818)) by [@chaliy](https://github.com/chaliy)
- fix(core): keep embedder display policy in system-prompt file store ([#2819](https://github.com/everruns/everruns/pull/2819)) by [@chaliy](https://github.com/chaliy)

## [0.17.11] - 2026-07-16

### What's Changed

- feat(core): MountFs display policy seam for host-native paths ([#2816](https://github.com/everruns/everruns/pull/2816)) by [@chaliy](https://github.com/chaliy)
- fix(ci): run workflow tests against real gRPC control-plane ([#2799](https://github.com/everruns/everruns/pull/2799)) by [@chaliy](https://github.com/chaliy)

## [0.17.10] - 2026-07-16

### Highlights

- **Expanded global search** — Global search now covers more of the workspace, so results surface across more session and content types ([#2810](https://github.com/everruns/everruns/pull/2810)).
- **Resend email plugin & plugin MCP OAuth** — New Resend OAuth email plugin, plus OAuth support for plugin-provided MCP servers ([#2808](https://github.com/everruns/everruns/pull/2808)).
- **Web fetch on fetchkit 0.5** — The web-fetch tool adopts fetchkit 0.5 capabilities ([#2807](https://github.com/everruns/everruns/pull/2807)).
- **Live reasoning stream** — Streamed phase hints on message start/delta and projected `reason.item` summaries into the reasoning channel make in-progress model reasoning more visible ([#2804](https://github.com/everruns/everruns/pull/2804), [#2803](https://github.com/everruns/everruns/pull/2803)).

### What's Changed

- feat(ui): expand global search coverage ([#2810](https://github.com/everruns/everruns/pull/2810)) by [@chaliy](https://github.com/chaliy)
- feat(plugins): Resend OAuth email plugin + plugin MCP OAuth support ([#2808](https://github.com/everruns/everruns/pull/2808)) by [@chaliy](https://github.com/chaliy)
- feat(web-fetch): adopt fetchkit 0.5 features ([#2807](https://github.com/everruns/everruns/pull/2807)) by [@chaliy](https://github.com/chaliy)
- feat(core): streamed phase hint on output.message started/delta ([#2804](https://github.com/everruns/everruns/pull/2804)) by [@chaliy](https://github.com/chaliy)
- feat(server): project reason.item summaries to reasoning channel ([#2803](https://github.com/everruns/everruns/pull/2803)) by [@chaliy](https://github.com/chaliy)
- feat(filesystem): return bounded grep context by [@chaliy](https://github.com/chaliy)
- perf(api): compress non-streaming responses ([#2811](https://github.com/everruns/everruns/pull/2811)) by [@chaliy](https://github.com/chaliy)
- perf(ui): scope sidebar prefetch to intent ([#2809](https://github.com/everruns/everruns/pull/2809)) by [@chaliy](https://github.com/chaliy)
- perf(agent): teach shared hints single-read/contextual-search policy ([#2805](https://github.com/everruns/everruns/pull/2805)) by [@chaliy](https://github.com/chaliy)
- fix(session-files): keep grep available by redacting private memory ([#2801](https://github.com/everruns/everruns/pull/2801)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): honor grep files regex contract ([#2800](https://github.com/everruns/everruns/pull/2800)) by [@chaliy](https://github.com/chaliy)
- fix(agents): restore harness on version rollback ([#2797](https://github.com/everruns/everruns/pull/2797)) by [@chaliy](https://github.com/chaliy)
- fix(subagents): guard report_result task finalization ([#2796](https://github.com/everruns/everruns/pull/2796)) by [@chaliy](https://github.com/chaliy)
- fix(providers): validate KB embedding provider service ([#2795](https://github.com/everruns/everruns/pull/2795)) by [@chaliy](https://github.com/chaliy)
- fix(session-tasks): restrict scheduled probe tools ([#2794](https://github.com/everruns/everruns/pull/2794)) by [@chaliy](https://github.com/chaliy)
- fix(harnesses): bound embedder metadata ([#2793](https://github.com/everruns/everruns/pull/2793)) by [@chaliy](https://github.com/chaliy)
- fix(core): reject malformed legacy edit scalars ([#2792](https://github.com/everruns/everruns/pull/2792)) by [@chaliy](https://github.com/chaliy)
- fix(core): preserve accumulator effective cost ([#2791](https://github.com/everruns/everruns/pull/2791)) by [@chaliy](https://github.com/chaliy)
- fix(server): reconcile canceled one-shot monitors ([#2790](https://github.com/everruns/everruns/pull/2790)) by [@chaliy](https://github.com/chaliy)
- test(durable): make counter reset atomic ([#2789](https://github.com/everruns/everruns/pull/2789)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): require tasks opt-in for task methods ([#2788](https://github.com/everruns/everruns/pull/2788)) by [@chaliy](https://github.com/chaliy)
- fix(core): require spawn_agent target fields ([#2787](https://github.com/everruns/everruns/pull/2787)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): seed participant agent versions ([#2786](https://github.com/everruns/everruns/pull/2786)) by [@chaliy](https://github.com/chaliy)
- fix(reporting): guard malformed usage records ([#2785](https://github.com/everruns/everruns/pull/2785)) by [@chaliy](https://github.com/chaliy)
- fix(auth): clear signup return_to after instant auth ([#2784](https://github.com/everruns/everruns/pull/2784)) by [@chaliy](https://github.com/chaliy)
- fix(llm): enforce model speed tier support ([#2783](https://github.com/everruns/everruns/pull/2783)) by [@chaliy](https://github.com/chaliy)
- fix(worker): preserve non-wake durable signals ([#2782](https://github.com/everruns/everruns/pull/2782)) by [@chaliy](https://github.com/chaliy)
- fix(core): accept legacy A2A wait run records ([#2781](https://github.com/everruns/everruns/pull/2781)) by [@chaliy](https://github.com/chaliy)
- fix(server): remove org feature flag read cache ([#2780](https://github.com/everruns/everruns/pull/2780)) by [@chaliy](https://github.com/chaliy)
- fix(evals): validate imported attribution urls ([#2777](https://github.com/everruns/everruns/pull/2777)) by [@chaliy](https://github.com/chaliy)
- fix(fs): keep mounted display paths host-agnostic ([#2776](https://github.com/everruns/everruns/pull/2776)) by [@chaliy](https://github.com/chaliy)
- fix(providers): block unsafe trace links ([#2775](https://github.com/everruns/everruns/pull/2775)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): restore endpoint feature gate ([#2774](https://github.com/everruns/everruns/pull/2774)) by [@chaliy](https://github.com/chaliy)
- fix(ui): pin design lint dependency ([#2773](https://github.com/everruns/everruns/pull/2773)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): reject duplicate routing headers ([#2772](https://github.com/everruns/everruns/pull/2772)) by [@chaliy](https://github.com/chaliy)
- fix(storage): avoid deleting reusable file blob keys ([#2771](https://github.com/everruns/everruns/pull/2771)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): scope HTTP negotiation cache ([#2770](https://github.com/everruns/everruns/pull/2770)) by [@chaliy](https://github.com/chaliy)
- fix(ui): bound eval run comparison inputs ([#2768](https://github.com/everruns/everruns/pull/2768)) by [@chaliy](https://github.com/chaliy)
- fix(core): prevent host-scope symlink escapes ([#2767](https://github.com/everruns/everruns/pull/2767)) by [@chaliy](https://github.com/chaliy)
- fix(public-chat): bind sessions to visitor identity ([#2766](https://github.com/everruns/everruns/pull/2766)) by [@chaliy](https://github.com/chaliy)
- fix(subagents): cap background watcher concurrency ([#2765](https://github.com/everruns/everruns/pull/2765)) by [@chaliy](https://github.com/chaliy)
- fix(apps): reject future cron bursts ([#2764](https://github.com/everruns/everruns/pull/2764)) by [@chaliy](https://github.com/chaliy)
- fix(bashkit): stream capped HTTP responses ([#2763](https://github.com/everruns/everruns/pull/2763)) by [@chaliy](https://github.com/chaliy)
- fix(drivers): bound streaming reconnect first item wait ([#2762](https://github.com/everruns/everruns/pull/2762)) by [@chaliy](https://github.com/chaliy)
- fix(core): fence subagent progress attempts ([#2761](https://github.com/everruns/everruns/pull/2761)) by [@chaliy](https://github.com/chaliy)
- fix(subagents): gate session overrides as high risk ([#2760](https://github.com/everruns/everruns/pull/2760)) by [@chaliy](https://github.com/chaliy)
- fix(subagents): serialize spawn admission ([#2759](https://github.com/everruns/everruns/pull/2759)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): require agent permission for agent sessions ([#2757](https://github.com/everruns/everruns/pull/2757)) by [@chaliy](https://github.com/chaliy)
- fix(models): apply tiered cost estimates ([#2755](https://github.com/everruns/everruns/pull/2755)) by [@chaliy](https://github.com/chaliy)
- fix(core): keep spawn_agent schema free of top-level oneOf ([#2806](https://github.com/everruns/everruns/pull/2806)) by [@chaliy](https://github.com/chaliy)
- fix(core): preserve workspace display paths ([#2779](https://github.com/everruns/everruns/pull/2779)) by [@chaliy](https://github.com/chaliy)
- fix(auth): harden recovery endpoint timing ([#2769](https://github.com/everruns/everruns/pull/2769)) by [@chaliy](https://github.com/chaliy)
- perf(ui): avoid dashboard capability and model overfetch ([#2814](https://github.com/everruns/everruns/pull/2814)) by [@chaliy](https://github.com/chaliy)
- perf(ui): eliminate duplicate dashboard agent-list requests ([#2813](https://github.com/everruns/everruns/pull/2813)) by [@chaliy](https://github.com/chaliy)
- perf(ui): stop automatic /agents/new prefetch on dashboard startup ([#2815](https://github.com/everruns/everruns/pull/2815)) by [@chaliy](https://github.com/chaliy)

## [0.17.9] - 2026-07-14

### Highlights

- **Participant rail & session addressing** — Sessions now show a live participant rail with join/leave lines and explicit addressing, making multi-agent conversations easier to follow ([#2718](https://github.com/everruns/everruns/pull/2718)).
- **Cross-session Work view** — A new Work view groups tasks across sessions by their delegation tree, so you can see delegated work in one place ([#2715](https://github.com/everruns/everruns/pull/2715)).
- **Expanded model catalog** — Surfaced Sonnet 5 and recent Gemini models, defaulted to GPT-5.6 Sol, and seeded Claude Opus 4.8 ([#2712](https://github.com/everruns/everruns/pull/2712), [#2713](https://github.com/everruns/everruns/pull/2713)).
- **Per-message verbosity control** — GPT-5.x sessions can now set output verbosity per message ([#2717](https://github.com/everruns/everruns/pull/2717)).
- **Resilient usage limits** — Sessions auto-continue after LLM usage-limit errors instead of stalling ([#2714](https://github.com/everruns/everruns/pull/2714)).

### What's Changed

- feat(agents): unify structured delegation results ([#2722](https://github.com/everruns/everruns/pull/2722)) by [@chaliy](https://github.com/chaliy)
- feat(agents): agent_triggers data model + storage (EVE-757 A) ([#2721](https://github.com/everruns/everruns/pull/2721)) by [@chaliy](https://github.com/chaliy)
- fix(local): scope schedule claims to routable sessions ([#2720](https://github.com/everruns/everruns/pull/2720)) by [@chaliy](https://github.com/chaliy)
- feat(ui): participant rail, join/leave lines, and addressing (EVE-759) ([#2718](https://github.com/everruns/everruns/pull/2718)) by [@chaliy](https://github.com/chaliy)
- feat(models): add per-message verbosity control for GPT-5.x ([#2717](https://github.com/everruns/everruns/pull/2717)) by [@chaliy](https://github.com/chaliy)
- fix(examples): add harness_id to weekend-concierge Agent initializer ([#2716](https://github.com/everruns/everruns/pull/2716)) by [@chaliy](https://github.com/chaliy)
- feat(ui): cross-session Work view grouping tasks by delegation tree ([#2715](https://github.com/everruns/everruns/pull/2715)) by [@chaliy](https://github.com/chaliy)
- feat(core): auto-continue after LLM usage-limit errors ([#2714](https://github.com/everruns/everruns/pull/2714)) by [@chaliy](https://github.com/chaliy)
- chore(models): default to GPT-5.6 Sol and seed Claude Opus 4.8 ([#2713](https://github.com/everruns/everruns/pull/2713)) by [@chaliy](https://github.com/chaliy)
- feat(models): surface Sonnet 5 and recent Gemini models in catalog ([#2712](https://github.com/everruns/everruns/pull/2712)) by [@chaliy](https://github.com/chaliy)
- fix(files): support glob path filters in grep ([#2707](https://github.com/everruns/everruns/pull/2707)) by [@chaliy](https://github.com/chaliy)
- fix(tools): preserve requested output verbosity ([#2705](https://github.com/everruns/everruns/pull/2705)) by [@chaliy](https://github.com/chaliy)

## [0.17.8] - 2026-07-11

### Highlights

- **Embedded schedule execution** — `everruns-local` now runs due one-shot and recurring session schedules through the host's live `LocalSessionRunner`, with atomic claims, stale recovery, retryable delivery, timezone-aware advancement, and graceful lifecycle. Embedded hosts that enable scheduled monitors must start and retain `LocalScheduleRunner` ([#2706](https://github.com/everruns/everruns/pull/2706)).

### What's Changed

- feat(local): execute due session schedules ([#2706](https://github.com/everruns/everruns/pull/2706)) by [@chaliy](https://github.com/chaliy)
- fix(auth): harden audit client IP extraction ([#2704](https://github.com/everruns/everruns/pull/2704)) by [@chaliy](https://github.com/chaliy)
- fix(llm): retry structured in-band provider errors ([#2702](https://github.com/everruns/everruns/pull/2702)) by [@chaliy](https://github.com/chaliy)
- test(local): stabilize spawn_agent runtime proof ([#2703](https://github.com/everruns/everruns/pull/2703)) by [@chaliy](https://github.com/chaliy)

## [0.17.7] - 2026-07-11

### Highlights

- **Real-time session tasks** — Task state transitions now wake a running session mid-turn on the durable path, deliver every transition, and support per-task webhook configs and structured task results over A2A + MCP (EVE-681) ([#2699](https://github.com/everruns/everruns/pull/2699), [#2691](https://github.com/everruns/everruns/pull/2691), [#2690](https://github.com/everruns/everruns/pull/2690), [#2681](https://github.com/everruns/everruns/pull/2681), [#2674](https://github.com/everruns/everruns/pull/2674)).
- **Scoped agent & user memory** — Added scoped memory for agents and users.
- **Composer model/effort menu** — Combined model and effort selection into one composer menu with recent models ([#2663](https://github.com/everruns/everruns/pull/2663)).
- **Speed selector** — New LLM speed selector mapped to OpenAI's `service_tier` ([#2669](https://github.com/everruns/everruns/pull/2669)).
- **Detached & handoff sessions** — Spawn detached peer sessions and invite handoff agents ([#2684](https://github.com/everruns/everruns/pull/2684), [#2655](https://github.com/everruns/everruns/pull/2655)).

### What's Changed

- feat(session-tasks): deliver task wakes mid-turn on the durable path (EVE-681) ([#2699](https://github.com/everruns/everruns/pull/2699)) by [@chaliy](https://github.com/chaliy)
- fix(test): stop spawn_agent llmsim proof double-spawning a subagent ([#2700](https://github.com/everruns/everruns/pull/2700)) by [@chaliy](https://github.com/chaliy)
- feat(session-tasks): surface root_session_id on task reads (EVE-681) ([#2690](https://github.com/everruns/everruns/pull/2690)) by [@chaliy](https://github.com/chaliy)
- docs(api): use scanner-safe example for push-config secret ([#2696](https://github.com/everruns/everruns/pull/2696)) by [@chaliy](https://github.com/chaliy)
- docs(mcp): reconcile tasks field names by [@chaliy](https://github.com/chaliy)
- fix(duckduckgo): clarify instant-answer scope, add empty-result caveat ([#2689](https://github.com/everruns/everruns/pull/2689)) by [@chaliy](https://github.com/chaliy)
- fix(core): make activate_skill missing-name error self-repairing ([#2694](https://github.com/everruns/everruns/pull/2694)) by [@chaliy](https://github.com/chaliy)
- chore(process-issues): doubt issue text and reproduce before fixing ([#2695](https://github.com/everruns/everruns/pull/2695)) by [@chaliy](https://github.com/chaliy)
- feat(export): export image content and link subagent trajectories in ATIF ([#2692](https://github.com/everruns/everruns/pull/2692)) by [@chaliy](https://github.com/chaliy)
- test(delegation): in-process spawn_agent runtime proof via llmsim ([#2687](https://github.com/everruns/everruns/pull/2687)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): add detached peer session spawning ([#2684](https://github.com/everruns/everruns/pull/2684)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): mid-turn task wake delivery — EVE-681 (part A) ([#2691](https://github.com/everruns/everruns/pull/2691)) by [@chaliy](https://github.com/chaliy)
- fix(durable): make workflow start idempotent ([#2688](https://github.com/everruns/everruns/pull/2688)) by [@chaliy](https://github.com/chaliy)
- feat(core): embeddable in-process task transition observer (EVE-729) ([#2686](https://github.com/everruns/everruns/pull/2686)) by [@chaliy](https://github.com/chaliy)
- test(cli): wait for harness seed before agent e2e ([#2685](https://github.com/everruns/everruns/pull/2685)) by [@chaliy](https://github.com/chaliy)
- fix(storage): bound message history reads ([#2682](https://github.com/everruns/everruns/pull/2682)) by [@chaliy](https://github.com/chaliy)
- feat(api): surface structured task result via A2A + MCP ([#2681](https://github.com/everruns/everruns/pull/2681)) by [@chaliy](https://github.com/chaliy)
- fix(reporting): optimize fact_session projection for large histories ([#2680](https://github.com/everruns/everruns/pull/2680)) by [@chaliy](https://github.com/chaliy)
- test(memory): expect scoped memory in workflow fs test ([#2679](https://github.com/everruns/everruns/pull/2679)) by [@chaliy](https://github.com/chaliy)
- feat(cli): typed --harness flag on agents create/update (EVE-693) by [@chaliy](https://github.com/chaliy)
- feat(memory): add scoped agent and user memory by [@chaliy](https://github.com/chaliy)
- feat(session-tasks): per-task webhook configs + all-transition delivery ([#2674](https://github.com/everruns/everruns/pull/2674)) by [@chaliy](https://github.com/chaliy)
- test(catalog): refresh agent MCP and app cases ([#2677](https://github.com/everruns/everruns/pull/2677)) by [@chaliy](https://github.com/chaliy)
- test(sessions): refresh API contract cases ([#2676](https://github.com/everruns/everruns/pull/2676)) by [@chaliy](https://github.com/chaliy)
- fix(fs): present persisted output paths via file store ([#2673](https://github.com/everruns/everruns/pull/2673)) by [@chaliy](https://github.com/chaliy)
- fix(signup): show inline password-policy error instead of native block ([#2672](https://github.com/everruns/everruns/pull/2672)) by [@chaliy](https://github.com/chaliy)
- fix(subagents): rename interim tool to report_task_progress ([#2671](https://github.com/everruns/everruns/pull/2671)) by [@chaliy](https://github.com/chaliy)
- feat(llm): add speed selector mapped to OpenAI service_tier ([#2669](https://github.com/everruns/everruns/pull/2669)) by [@chaliy](https://github.com/chaliy)
- fix(auth): return fresh user name after profile updates ([#2668](https://github.com/everruns/everruns/pull/2668)) by [@chaliy](https://github.com/chaliy)
- feat(ui): combined model/effort composer menu with recent models ([#2663](https://github.com/everruns/everruns/pull/2663)) by [@chaliy](https://github.com/chaliy)
- fix(fs): preserve primary mount path identity ([#2666](https://github.com/everruns/everruns/pull/2666)) by [@chaliy](https://github.com/chaliy)
- feat(mcp-ui): edit MCP server name, description, and URL ([#2670](https://github.com/everruns/everruns/pull/2670)) by [@chaliy](https://github.com/chaliy)
- fix(auth): honor GitHub-reported email_verified in OAuth ([#2656](https://github.com/everruns/everruns/pull/2656)) by [@chaliy](https://github.com/chaliy)
- fix(core): strip echoed [time] annotations from assistant replies ([#2657](https://github.com/everruns/everruns/pull/2657)) by [@chaliy](https://github.com/chaliy)
- fix(members-ui): hide owner-only controls from org admins, show errors ([#2667](https://github.com/everruns/everruns/pull/2667)) by [@chaliy](https://github.com/chaliy)
- docs(skills): require PR template structure by [@chaliy](https://github.com/chaliy)
- fix(test-cases): align TC010 disabled-chat copy with Platform Chat rebrand ([#2658](https://github.com/everruns/everruns/pull/2658)) by [@chaliy](https://github.com/chaliy)
- chore(policy): allow yolop attribution by [@chaliy](https://github.com/chaliy)
- fix(auth): normalize user email to case-insensitive identity ([#2661](https://github.com/everruns/everruns/pull/2661)) by [@chaliy](https://github.com/chaliy)
- fix(auth): derive JWT platform roles from database ([#2659](https://github.com/everruns/everruns/pull/2659)) by [@chaliy](https://github.com/chaliy)
- docs(skills): clarify issue processing workflow by [@chaliy](https://github.com/chaliy)
- feat(sessions): invite handoff agents ([#2655](https://github.com/everruns/everruns/pull/2655)) by [@chaliy](https://github.com/chaliy)
- fix(auth): preserve invite return_to through signup ([#2654](https://github.com/everruns/everruns/pull/2654)) by [@chaliy](https://github.com/chaliy)
- fix(auth): derive rate-limit client IP from trusted proxy hops, not leftmost XFF ([#2652](https://github.com/everruns/everruns/pull/2652)) by [@chaliy](https://github.com/chaliy)
- fix(auth): reject unsupported personal access token scopes at creation ([#2651](https://github.com/everruns/everruns/pull/2651)) by [@chaliy](https://github.com/chaliy)
- fix(auth-ui): refetch current user after email verification ([#2653](https://github.com/everruns/everruns/pull/2653)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): settle session to idle when a turn is cancelled ([#2650](https://github.com/everruns/everruns/pull/2650)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): reject harnesses requiring unavailable capabilities ([#2649](https://github.com/everruns/everruns/pull/2649)) by [@chaliy](https://github.com/chaliy)
- chore(skills): remove agent-browser skill ([#2648](https://github.com/everruns/everruns/pull/2648)) by [@chaliy](https://github.com/chaliy)
- chore(cursor): remove cloud agent environment config ([#2642](https://github.com/everruns/everruns/pull/2642)) by [@chaliy](https://github.com/chaliy)

## [0.17.6] - 2026-07-10

### Highlights

- **ATIF session/eval export** — Export sessions and eval datasets to ATIF, segmented for large sessions with image refs, size guards, and CLI (`--format atif`) support ([#2591](https://github.com/everruns/everruns/pull/2591), [#2609](https://github.com/everruns/everruns/pull/2609), [#2610](https://github.com/everruns/everruns/pull/2610), [#2619](https://github.com/everruns/everruns/pull/2619), [#2626](https://github.com/everruns/everruns/pull/2626), [#2627](https://github.com/everruns/everruns/pull/2627), [#2596](https://github.com/everruns/everruns/pull/2596)).
- **New model profiles** — Added GPT-5.6 Sol, Terra, and Luna ([#2631](https://github.com/everruns/everruns/pull/2631)).
- **Streaming reliability** — LLM streaming responses now reconnect automatically on transport failure ([#2594](https://github.com/everruns/everruns/pull/2594)).
- **Auth fixes** — Closed reachability dead-ends across the auth flow, added OAuth password-reset links, and improved the signup path ([#2606](https://github.com/everruns/everruns/pull/2606), [#2603](https://github.com/everruns/everruns/pull/2603), [#2592](https://github.com/everruns/everruns/pull/2592)).

### What's Changed

- feat(email): add logo to branded template by [@chaliy](https://github.com/chaliy)
- feat(sessions): record user participant provenance ([#2639](https://github.com/everruns/everruns/pull/2639)) by [@chaliy](https://github.com/chaliy)
- perf(sessions): add org created-at index (EVE-697) by [@chaliy](https://github.com/chaliy)
- perf(sessions): eliminate list N+1 queries (EVE-695) ([#2637](https://github.com/everruns/everruns/pull/2637)) by [@chaliy](https://github.com/chaliy)
- fix(reporting): bound event projection repair (EVE-696) by [@chaliy](https://github.com/chaliy)
- chore: deep maintenance — refresh UI deps, fix specs drift ([#2617](https://github.com/everruns/everruns/pull/2617)) by [@chaliy](https://github.com/chaliy)
- feat(models): add GPT-5.6 Sol, Terra, and Luna profiles ([#2631](https://github.com/everruns/everruns/pull/2631)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): route addressed participant turns ([#2634](https://github.com/everruns/everruns/pull/2634)) by [@chaliy](https://github.com/chaliy)
- perf(ui): reduce Settings prefetches (EVE-694) ([#2635](https://github.com/everruns/everruns/pull/2635)) by [@chaliy](https://github.com/chaliy)
- fix(auth): gate default-org auto-join behind opt-in flag ([#2632](https://github.com/everruns/everruns/pull/2632)) by [@chaliy](https://github.com/chaliy)
- fix(openapi): add sdk model metadata ([#2633](https://github.com/everruns/everruns/pull/2633)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): add participant API by [@chaliy](https://github.com/chaliy)
- feat(sessions): agent-first session creation (EVE-686 B–F) by [@chaliy](https://github.com/chaliy)
- feat(ui): segmented ATIF export for large sessions ([#2627](https://github.com/everruns/everruns/pull/2627)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): add participant model ([#2629](https://github.com/everruns/everruns/pull/2629)) by [@chaliy](https://github.com/chaliy)
- feat(export): segmented ATIF export for large sessions ([#2626](https://github.com/everruns/everruns/pull/2626)) by [@chaliy](https://github.com/chaliy)
- test(subagents): cover nested reaper orphan handling ([#2625](https://github.com/everruns/everruns/pull/2625)) by [@chaliy](https://github.com/chaliy)
- feat(subagents): cap root task fanout ([#2624](https://github.com/everruns/everruns/pull/2624)) by [@chaliy](https://github.com/chaliy)
- feat(budgets): share root session budgets with subagents ([#2623](https://github.com/everruns/everruns/pull/2623)) by [@chaliy](https://github.com/chaliy)
- test(auth): manual reachability cases for the auth state machine ([#2622](https://github.com/everruns/everruns/pull/2622)) by [@chaliy](https://github.com/chaliy)
- feat(subagents): enforce governed nesting depth ([#2621](https://github.com/everruns/everruns/pull/2621)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): denormalize root_session_id for delegation trees ([#2620](https://github.com/everruns/everruns/pull/2620)) by [@chaliy](https://github.com/chaliy)
- feat(agents): persist agent harness ownership ([#2618](https://github.com/everruns/everruns/pull/2618)) by [@chaliy](https://github.com/chaliy)
- feat(cli): add --format atif to sessions export ([#2619](https://github.com/everruns/everruns/pull/2619)) by [@chaliy](https://github.com/chaliy)
- chore(specs): add auth flow-reachability state diagram ([#2616](https://github.com/everruns/everruns/pull/2616)) by [@chaliy](https://github.com/chaliy)
- feat(core): add subagent progress schema by [@chaliy](https://github.com/chaliy)
- chore(ui): typecheck on the native TypeScript 7 compiler ([#2612](https://github.com/everruns/everruns/pull/2612)) by [@chaliy](https://github.com/chaliy)
- feat(subagents): report schema-bound task results by [@chaliy](https://github.com/chaliy)
- fix(runtime): default to runtime-safe capabilities by [@chaliy](https://github.com/chaliy)
- feat(export): ATIF export image refs and size guard ([#2610](https://github.com/everruns/everruns/pull/2610)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): retire legacy delegation tools by [@chaliy](https://github.com/chaliy)
- feat(ui): ATIF session export with limit alerts ([#2609](https://github.com/everruns/everruns/pull/2609)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): dispatch spawn_agent targets by [@chaliy](https://github.com/chaliy)
- fix(auth): close reachability dead-ends across the auth flow ([#2606](https://github.com/everruns/everruns/pull/2606)) by [@chaliy](https://github.com/chaliy)
- feat(agent-handoff): expose spawn_agent target by [@chaliy](https://github.com/chaliy)
- chore: standardize PR descriptions on functional change + before/after ([#2605](https://github.com/everruns/everruns/pull/2605)) by [@chaliy](https://github.com/chaliy)
- feat(subagents): expose spawn_agent subagent target by [@chaliy](https://github.com/chaliy)
- fix(auth): send reset links for oauth accounts ([#2603](https://github.com/everruns/everruns/pull/2603)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): extend live-turn resilience to the thinking matrix ([#2602](https://github.com/everruns/everruns/pull/2602)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): make live agent-run matrix resilient to transient flakes ([#2601](https://github.com/everruns/everruns/pull/2601)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): retry live tool-call case to absorb model non-determinism ([#2600](https://github.com/everruns/everruns/pull/2600)) by [@chaliy](https://github.com/chaliy)
- feat(handoff): give agent handoffs a dedicated task kind ([#2599](https://github.com/everruns/everruns/pull/2599)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): repin Fireworks live case to served Kimi K2 model ([#2598](https://github.com/everruns/everruns/pull/2598)) by [@chaliy](https://github.com/chaliy)
- feat(evals): add ATIF dataset export and case import ([#2596](https://github.com/everruns/everruns/pull/2596)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): repin Fireworks live case to llama-v3p3-70b ([#2597](https://github.com/everruns/everruns/pull/2597)) by [@chaliy](https://github.com/chaliy)
- fix(egress): keep host transports outside runtime policy ([#2595](https://github.com/everruns/everruns/pull/2595)) by [@chaliy](https://github.com/chaliy)
- feat(drivers): reconnect streaming LLM responses on transport failure ([#2594](https://github.com/everruns/everruns/pull/2594)) by [@chaliy](https://github.com/chaliy)
- feat(export): add ATIF session export ([#2591](https://github.com/everruns/everruns/pull/2591)) by [@chaliy](https://github.com/chaliy)
- fix(auth): signup path from password screen + prefill + copy space ([#2592](https://github.com/everruns/everruns/pull/2592)) by [@chaliy](https://github.com/chaliy)
- test(llm-tests): revert "skip live matrix on transient transport errors" ([#2556](https://github.com/everruns/everruns/pull/2556)) by [@chaliy](https://github.com/chaliy)

## [0.17.5] - 2026-07-08

### Highlights

- **Public Chat** — Turn an App into a standalone, branded public-facing chat site behind a feature flag, with anonymous or Google sign-in and Turnstile bot protection ([#2400](https://github.com/everruns/everruns/pull/2400)).
- **Redesigned sign-up & login** — Explicit signup path with an email-confirmation gate, unified auth entry, and clearer credential-failure recovery ([#2574](https://github.com/everruns/everruns/pull/2574), [#2572](https://github.com/everruns/everruns/pull/2572), [#2571](https://github.com/everruns/everruns/pull/2571), [#2573](https://github.com/everruns/everruns/pull/2573), [#2570](https://github.com/everruns/everruns/pull/2570)).
- **Eval run share links** — Publish read-only, revocable share links for eval runs ([#2565](https://github.com/everruns/everruns/pull/2565)).
- **Background subagents** — `spawn_subagent` now runs in the background by default, waking the parent on completion ([#2576](https://github.com/everruns/everruns/pull/2576)).
- **Claude Sonnet 5 model support** ([#2583](https://github.com/everruns/everruns/pull/2583)).

### What's Changed

- feat(runtime): add multi-root host workspace mounts by [@chaliy](https://github.com/chaliy)
- feat(auth): link OAuth identity to existing account by verified email ([#2570](https://github.com/everruns/everruns/pull/2570)) by [@chaliy](https://github.com/chaliy)
- feat(evals): read-only share links for eval runs ([#2565](https://github.com/everruns/everruns/pull/2565)) by [@chaliy](https://github.com/chaliy)
- fix(server): map MCP/plugin validation errors to 400 ([#2534](https://github.com/everruns/everruns/pull/2534)) by [@chaliy](https://github.com/chaliy)
- feat(public-chat): isolated public chat app behind feature flag ([#2400](https://github.com/everruns/everruns/pull/2400)) by [@chaliy](https://github.com/chaliy)
- feat(ui): unified auth entry and onboarding arc continuity ([#2571](https://github.com/everruns/everruns/pull/2571)) by [@chaliy](https://github.com/chaliy)
- feat(auth): abuse limits, password cap, logout revoke, oauth UX ([#2572](https://github.com/everruns/everruns/pull/2572)) by [@chaliy](https://github.com/chaliy)
- fix(ui): offer password reset from login credential-failure alert ([#2573](https://github.com/everruns/everruns/pull/2573)) by [@chaliy](https://github.com/chaliy)
- feat(auth): explicit signup path with email-confirm gate ([#2574](https://github.com/everruns/everruns/pull/2574)) by [@chaliy](https://github.com/chaliy)
- feat(subagents): background spawn_subagent with foreground opt-in ([#2576](https://github.com/everruns/everruns/pull/2576)) by [@chaliy](https://github.com/chaliy)
- feat(models): add Claude Sonnet 5 model profile ([#2583](https://github.com/everruns/everruns/pull/2583)) by [@chaliy](https://github.com/chaliy)
- fix(auth): require verified email before auto-linking OAuth identity ([#2575](https://github.com/everruns/everruns/pull/2575)) by [@chaliy](https://github.com/chaliy)
- fix(budgets): meter cached prompt tokens ([#2579](https://github.com/everruns/everruns/pull/2579)) by [@chaliy](https://github.com/chaliy)
- fix(evals): bound oversized run case loading ([#2581](https://github.com/everruns/everruns/pull/2581)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): rate limit session forks ([#2580](https://github.com/everruns/everruns/pull/2580)) by [@chaliy](https://github.com/chaliy)
- fix(guardrails): buffer post-output guarded deltas ([#2578](https://github.com/everruns/everruns/pull/2578)) by [@chaliy](https://github.com/chaliy)
- fix(apps): harden schedule channel limits ([#2582](https://github.com/everruns/everruns/pull/2582)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): reject forged parent links ([#2577](https://github.com/everruns/everruns/pull/2577)) by [@chaliy](https://github.com/chaliy)
- feat(bashkit): egress-routed outbound HTTP behind enable_http config ([#2588](https://github.com/everruns/everruns/pull/2588)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump rust 1.96.0 to 1.96.1-slim-bookworm in /docker ([#2586](https://github.com/everruns/everruns/pull/2586)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump rust 1.96.0-slim to 1.96.1-slim in /crates/worker ([#2585](https://github.com/everruns/everruns/pull/2585)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump rust 1.96.0-slim to 1.96.1-slim in /crates/server ([#2584](https://github.com/everruns/everruns/pull/2584)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump cargo group (ed25519-dalek 3, mlua 0.12, aws-smithy-types 1.6) ([#2589](https://github.com/everruns/everruns/pull/2589)) by [@dependabot](https://github.com/apps/dependabot)

## [0.17.4] - 2026-07-05

### Highlights

- **Streamlined Onboarding** — Durable onboarding-complete + resume state, sidebar-less setup flow ([#2560](https://github.com/everruns/everruns/pull/2560)).
- **Eval Run Comparison** — Compare eval runs side-by-side with regression highlighting ([#2531](https://github.com/everruns/everruns/pull/2531)).

### What's Changed

- test(llm): update Fireworks live model by [@chaliy](https://github.com/chaliy)
- chore(deps): bump fetchkit to 0.4.1 by [@chaliy](https://github.com/chaliy)
- feat(evals): add platform-capability Mira eval study ([#2564](https://github.com/everruns/everruns/pull/2564)) by [@chaliy](https://github.com/chaliy)
- test(ui): drop CSS-class change-detector tests ([#2563](https://github.com/everruns/everruns/pull/2563)) by [@chaliy](https://github.com/chaliy)
- test(server): drop trivial DTO serde round-trips in api ([#2562](https://github.com/everruns/everruns/pull/2562)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): cache-friendly Facts for dynamic context ([#2557](https://github.com/everruns/everruns/pull/2557)) by [@chaliy](https://github.com/chaliy)
- feat(onboarding): durable onboarding-complete + resume, sidebar-less setup ([#2560](https://github.com/everruns/everruns/pull/2560)) by [@chaliy](https://github.com/chaliy)
- chore(specs): index signup-experience-redesign-brief in README ([#2561](https://github.com/everruns/everruns/pull/2561)) by [@chaliy](https://github.com/chaliy)
- feat(ui): cross-run eval comparison with regression highlighting ([#2531](https://github.com/everruns/everruns/pull/2531)) by [@chaliy](https://github.com/chaliy)
- test(core): replace per-model profile mirrors with invariant ([#2558](https://github.com/everruns/everruns/pull/2558)) by [@chaliy](https://github.com/chaliy)
- test(core): prune capability metadata mirrors across modules ([#2551](https://github.com/everruns/everruns/pull/2551)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump the cargo group across 1 directory with 10 updates ([#2554](https://github.com/everruns/everruns/pull/2554)) by [@dependabot](https://github.com/apps/dependabot)
- test(llm-tests): skip live matrix on transient transport errors ([#2550](https://github.com/everruns/everruns/pull/2550)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump react and @types/react in /apps/ui ([#2538](https://github.com/everruns/everruns/pull/2538)) by [@dependabot](https://github.com/apps/dependabot)
- chore(deps): bump cmov from 0.5.3 to 0.5.4 in /examples/weekend-concierge-host in the cargo group across 1 directory ([#2553](https://github.com/everruns/everruns/pull/2553)) by [@dependabot](https://github.com/apps/dependabot)

## [0.17.3] - 2026-07-02

### What's Changed

- fix(ui): restore `pnpm.overrides`/`onlyBuiltDependencies` in `apps/ui/package.json`, accidentally dropped in v0.17.2, which broke the release Docker image build (`pnpm install --frozen-lockfile` lockfile-config mismatch) by [@chaliy](https://github.com/chaliy)

## [0.17.2] - 2026-07-02

### Highlights

- **Native Account Recovery** — Self-service account recovery flow with a branded onboarding shell ([#2541](https://github.com/everruns/everruns/pull/2541)).
- **Observers** — New Observers UI to create/edit observers with a scorer catalog and a per-observer Quality tab; `llm_judge` scorers referencing a model the org cannot use are now rejected ([#2524](https://github.com/everruns/everruns/pull/2524)).
- **Imported Eval Runs** — Ingest externally-executed eval runs and view them with attribution, transcript, and matrix ([#2516](https://github.com/everruns/everruns/pull/2516), [#2517](https://github.com/everruns/everruns/pull/2517)).
- **Chat Transcript Turn Navigation** — Step through turns with the keyboard and a new turn navigation rail ([#2542](https://github.com/everruns/everruns/pull/2542), [#2548](https://github.com/everruns/everruns/pull/2548)).
- **OpenRouter OAuth** — Connect OpenRouter directly from the Add Provider dialog ([#2519](https://github.com/everruns/everruns/pull/2519)).

### What's Changed

- feat(auth): native account recovery + branded onboarding shell ([#2541](https://github.com/everruns/everruns/pull/2541)) by [@chaliy](https://github.com/chaliy)
- feat(ui): keyboard turn stepping for chat transcript ([#2548](https://github.com/everruns/everruns/pull/2548)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add turn navigation rail to chat transcript ([#2542](https://github.com/everruns/everruns/pull/2542)) by [@chaliy](https://github.com/chaliy)
- feat(evals): async dataset export handle + e2e/tenant tests ([#2545](https://github.com/everruns/everruns/pull/2545)) by [@chaliy](https://github.com/chaliy)
- feat(evals): view imported eval runs — attribution, transcript, matrix ([#2517](https://github.com/everruns/everruns/pull/2517)) by [@chaliy](https://github.com/chaliy)
- feat(evals): ingest externally-executed eval runs ([#2516](https://github.com/everruns/everruns/pull/2516)) by [@chaliy](https://github.com/chaliy)
- feat(observers): Observers UI + llm_judge model-access validation ([#2524](https://github.com/everruns/everruns/pull/2524)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): align async tools with 2026 Tasks extension vocab ([#2544](https://github.com/everruns/everruns/pull/2544)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): auto-negotiate legacy, current, and 2026 RC protocols ([#2502](https://github.com/everruns/everruns/pull/2502)) by [@chaliy](https://github.com/chaliy)
- feat(ui): surface OpenRouter OAuth in Add Provider dialog ([#2519](https://github.com/everruns/everruns/pull/2519)) by [@chaliy](https://github.com/chaliy)
- feat(ui): reimplement create app page and detail identity editor ([#2521](https://github.com/everruns/everruns/pull/2521)) by [@chaliy](https://github.com/chaliy)
- feat(ui): unify list empty states with shared EmptyState ([#2525](https://github.com/everruns/everruns/pull/2525)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add early-access banner with user-preferences store ([#2510](https://github.com/everruns/everruns/pull/2510)) by [@chaliy](https://github.com/chaliy)
- fix(security): collapse public-app & OAuth-signup enumeration leaks ([#2533](https://github.com/everruns/everruns/pull/2533)) by [@chaliy](https://github.com/chaliy)
- fix(security): route provider/LLM and MCP-OAuth HTTP through egress boundary ([#2530](https://github.com/everruns/everruns/pull/2530)) by [@chaliy](https://github.com/chaliy)
- fix(security): gate user hooks before validation ([#2496](https://github.com/everruns/everruns/pull/2496)) by [@chaliy](https://github.com/chaliy)
- fix(files): block network in HTML previews ([#2490](https://github.com/everruns/everruns/pull/2490)) by [@chaliy](https://github.com/chaliy)
- fix(local): secure local profile storage ([#2494](https://github.com/everruns/everruns/pull/2494)) by [@chaliy](https://github.com/chaliy)
- fix(api): register 13 plugin/marketplace handlers in OpenAPI ApiDoc ([#2523](https://github.com/everruns/everruns/pull/2523)) by [@chaliy](https://github.com/chaliy)
- fix(providers): allow OAuth provider creation without key ([#2500](https://github.com/everruns/everruns/pull/2500)) by [@chaliy](https://github.com/chaliy)
- fix(schedules): make schedule cap creation atomic ([#2492](https://github.com/everruns/everruns/pull/2492)) by [@chaliy](https://github.com/chaliy)
- fix(storage): delete replaced workspace file blobs ([#2491](https://github.com/everruns/everruns/pull/2491)) by [@chaliy](https://github.com/chaliy)
- fix(core): clear reasoning effort override per turn ([#2501](https://github.com/everruns/everruns/pull/2501)) by [@chaliy](https://github.com/chaliy)
- fix(rate-limit): gate grpc worker tool calls ([#2495](https://github.com/everruns/everruns/pull/2495)) by [@chaliy](https://github.com/chaliy)
- fix(server): idle sealed turns without input turn id ([#2497](https://github.com/everruns/everruns/pull/2497)) by [@chaliy](https://github.com/chaliy)
- fix(server): unify control-plane FS path normalization (EVE-670) ([#2505](https://github.com/everruns/everruns/pull/2505)) by [@chaliy](https://github.com/chaliy)
- fix(guardrails): fail open on malformed judge output ([#2493](https://github.com/everruns/everruns/pull/2493)) by [@chaliy](https://github.com/chaliy)
- fix(evals): avoid mutable scorer labels in exports ([#2499](https://github.com/everruns/everruns/pull/2499)) by [@chaliy](https://github.com/chaliy)
- fix(ui): lazy-load command palette data, gate evals on feature flag ([#2518](https://github.com/everruns/everruns/pull/2518)) by [@chaliy](https://github.com/chaliy)
- fix(ui): reword empty feature-flags state for SaaS users ([#2520](https://github.com/everruns/everruns/pull/2520)) by [@chaliy](https://github.com/chaliy)
- perf(worker): use native protobuf for session-task RPC payloads ([#2543](https://github.com/everruns/everruns/pull/2543)) by [@chaliy](https://github.com/chaliy)
- perf(durable): cut redundant event-log loads/replays and N+1 writes on hot path ([#2532](https://github.com/everruns/everruns/pull/2532)) by [@chaliy](https://github.com/chaliy)
- perf(ui): lazy-load trajectory/metrics deps, gate live-activity poll ([#2522](https://github.com/everruns/everruns/pull/2522)) by [@chaliy](https://github.com/chaliy)
- refactor: fold everruns-config into everruns-core ([#2547](https://github.com/everruns/everruns/pull/2547)) by [@chaliy](https://github.com/chaliy)
- refactor(drivers): golden streaming harness + shared accumulator ([#2546](https://github.com/everruns/everruns/pull/2546)) by [@chaliy](https://github.com/chaliy)
- refactor(drivers): extract shared provider-driver helpers (EVE-647) ([#2504](https://github.com/everruns/everruns/pull/2504)) by [@chaliy](https://github.com/chaliy)
- refactor(capabilities): shared tool scaffolding, less boilerplate (EVE-646) ([#2507](https://github.com/everruns/everruns/pull/2507)) by [@chaliy](https://github.com/chaliy)
- refactor(core): adopt shared tool scaffolding in session_tasks/subagents ([#2528](https://github.com/everruns/everruns/pull/2528)) by [@chaliy](https://github.com/chaliy)
- refactor(core): collapse EventData identity into one tagged table ([#2487](https://github.com/everruns/everruns/pull/2487)) by [@chaliy](https://github.com/chaliy)
- refactor(observability): extract exporters from core (EVE-651) by [@chaliy](https://github.com/chaliy)
- refactor(errors): typed HTTP/fs/a2a error classification (EVE-645) by [@chaliy](https://github.com/chaliy)
- refactor(server): supervise startup background tasks by [@chaliy](https://github.com/chaliy)
- chore(deps): bump cargo group (19 updates) + migrate breaking APIs ([#2515](https://github.com/everruns/everruns/pull/2515)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump next from 16.2.6 to 16.2.9 in /apps/ui ([#2540](https://github.com/everruns/everruns/pull/2540)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump @base-ui/react from 1.5.0 to 1.6.0 in /apps/ui ([#2539](https://github.com/everruns/everruns/pull/2539)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump @rjsf/validator-ajv8 from 6.5.3 to 6.6.2 in /apps/ui ([#2537](https://github.com/everruns/everruns/pull/2537)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump sharp from 0.34.5 to 0.35.2 in /apps/docs ([#2536](https://github.com/everruns/everruns/pull/2536)) by [@dependabot](https://github.com/dependabot)

## [0.17.1] - 2026-06-27

### Highlights

- **Session Forking** — Sessions can now be forked into independent copies, enabling branched experimentation from any point in a conversation ([#2471](https://github.com/everruns/everruns/pull/2471)).
- **MCP Stateless Spec** — MCP endpoint now conforms to the 2026-07-28 stateless spec for improved interoperability ([#2484](https://github.com/everruns/everruns/pull/2484)).
- **Unified UI Layout** — Agents, Harnesses, Sessions, Dashboard, and Settings pages are now unified on a consistent five-zone layout ([#2476](https://github.com/everruns/everruns/pull/2476), [#2477](https://github.com/everruns/everruns/pull/2477), [#2478](https://github.com/everruns/everruns/pull/2478)).

### What's Changed

- test(ci): wire unrun server integration tests + enumeration guard ([#2482](https://github.com/everruns/everruns/pull/2482)) by [@chaliy](https://github.com/chaliy)
- fix(worker): finish TaskWorker migration by [@chaliy](https://github.com/chaliy)
- fix(storage): add repository conformance suite by [@chaliy](https://github.com/chaliy)
- feat(mcp): conform MCP endpoint to 2026-07-28 stateless spec ([#2484](https://github.com/everruns/everruns/pull/2484)) by [@chaliy](https://github.com/chaliy)
- docs(ui): adopt DESIGN.md for the Slate design system ([#2488](https://github.com/everruns/everruns/pull/2488)) by [@chaliy](https://github.com/chaliy)
- refactor(core): make MountFs the single workspace path resolver ([#2483](https://github.com/everruns/everruns/pull/2483)) by [@chaliy](https://github.com/chaliy)
- fix(examples): repair weekend-concierge-host compile against core API drift ([#2481](https://github.com/everruns/everruns/pull/2481)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): drop org from MCP OAuth consent page ([#2480](https://github.com/everruns/everruns/pull/2480)) by [@chaliy](https://github.com/chaliy)
- fix(auth): bind MCP OAuth consent to session, not a second cookie ([#2479](https://github.com/everruns/everruns/pull/2479)) by [@chaliy](https://github.com/chaliy)
- feat(core): mount-based workspace path resolver ([#2469](https://github.com/everruns/everruns/pull/2469)) by [@chaliy](https://github.com/chaliy)
- feat(ui): align Sessions, Dashboard, and Settings with the page language ([#2478](https://github.com/everruns/everruns/pull/2478)) by [@chaliy](https://github.com/chaliy)
- feat(ui): unify building-block entity pages on the five-zone layout ([#2477](https://github.com/everruns/everruns/pull/2477)) by [@chaliy](https://github.com/chaliy)
- feat(ui): unify Agents and Harnesses pages on a five-zone layout ([#2476](https://github.com/everruns/everruns/pull/2476)) by [@chaliy](https://github.com/chaliy)
- ci(security): gate Rust deps on RustSec advisories + fix git2 by [@chaliy](https://github.com/chaliy)
- refactor(internal-protocol): prefixed_id helper + role logs by [@chaliy](https://github.com/chaliy)
- fix(internal-protocol): surface conversion data loss instead of dropping silently ([#2470](https://github.com/everruns/everruns/pull/2470)) by [@chaliy](https://github.com/chaliy)
- perf(server): read-through cache for org feature-flag lookups ([#2468](https://github.com/everruns/everruns/pull/2468)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): fork a session into an independent copy ([#2471](https://github.com/everruns/everruns/pull/2471)) by [@chaliy](https://github.com/chaliy)
- feat(core): normalize token usage to disjoint cache buckets ([#2467](https://github.com/everruns/everruns/pull/2467)) by [@chaliy](https://github.com/chaliy)
- fix(llm): retry transient connection send errors across providers ([#2466](https://github.com/everruns/everruns/pull/2466)) by [@chaliy](https://github.com/chaliy)
- feat(guardrails): end-of-message output seam + moderation check ([#2465](https://github.com/everruns/everruns/pull/2465)) by [@chaliy](https://github.com/chaliy)
- feat(voice): per-connection realtime provider binding ([#2460](https://github.com/everruns/everruns/pull/2460)) by [@chaliy](https://github.com/chaliy)

## [0.17.0] - 2026-06-25

### Highlights

- **Sandboxed File Previews** — HTML and PDF files can now be previewed in a secure sandboxed viewer ([#2418](https://github.com/everruns/everruns/pull/2418)).
- **Security Hardening** — Broad security pass: constant-time auth comparisons, Argon2id parameter pinning, OAuth CSRF/replay protection, DNS-pinned webhook delivery (SSRF), and rate-limited OAuth client registration ([#2427](https://github.com/everruns/everruns/pull/2427), [#2432](https://github.com/everruns/everruns/pull/2432), [#2434](https://github.com/everruns/everruns/pull/2434), [#2435](https://github.com/everruns/everruns/pull/2435), [#2429](https://github.com/everruns/everruns/pull/2429)).
- **Per-domain Agent Permissions** — `OrgAgentsManage` is now split into fine-grained per-domain permissions for tighter access control ([#2451](https://github.com/everruns/everruns/pull/2451)).

### What's Changed

- fix(storage): harden bare-id repository methods (tenant isolation) ([#2458](https://github.com/everruns/everruns/pull/2458)) by [@chaliy](https://github.com/chaliy)
- fix(subagents): settle idle turns from terminal events ([#2444](https://github.com/everruns/everruns/pull/2444)) by [@chaliy](https://github.com/chaliy)
- refactor(authz): split OrgAgentsManage into per-domain permissions ([#2451](https://github.com/everruns/everruns/pull/2451)) by [@chaliy](https://github.com/chaliy)
- fix(container-sandbox): secure Docker-host default; document runtime/egress assumptions ([#2450](https://github.com/everruns/everruns/pull/2450)) by [@chaliy](https://github.com/chaliy)
- perf(server,worker): mimalloc global allocator; bound history read ([#2457](https://github.com/everruns/everruns/pull/2457)) by [@chaliy](https://github.com/chaliy)
- perf(server): bound agent_version_metadata_cache with moka ([#2456](https://github.com/everruns/everruns/pull/2456)) by [@chaliy](https://github.com/chaliy)
- fix(storage): keep blob GC prefix scans delimited ([#2441](https://github.com/everruns/everruns/pull/2441)) by [@chaliy](https://github.com/chaliy)
- fix(usage): preserve aggregate effective cost ([#2446](https://github.com/everruns/everruns/pull/2446)) by [@chaliy](https://github.com/chaliy)
- fix(server): prune recorded task artifacts ([#2440](https://github.com/everruns/everruns/pull/2440)) by [@chaliy](https://github.com/chaliy)
- fix(server): enforce session caps in app channels ([#2439](https://github.com/everruns/everruns/pull/2439)) by [@chaliy](https://github.com/chaliy)
- fix(agents): persist parallel tool call updates ([#2443](https://github.com/everruns/everruns/pull/2443)) by [@chaliy](https://github.com/chaliy)
- fix(server): avoid canceling fired one-shot monitors ([#2445](https://github.com/everruns/everruns/pull/2445)) by [@chaliy](https://github.com/chaliy)
- fix(agents): bound custom check rules ([#2442](https://github.com/everruns/everruns/pull/2442)) by [@chaliy](https://github.com/chaliy)
- feat(docs): add llms.txt generation and build-time link validation ([#2448](https://github.com/everruns/everruns/pull/2448)) by [@chaliy](https://github.com/chaliy)
- fix(ui): guard /dev showcase pages behind isDev ([#2449](https://github.com/everruns/everruns/pull/2449)) by [@chaliy](https://github.com/chaliy)
- fix(cli): validate OAuth CSRF state on login callback ([#2447](https://github.com/everruns/everruns/pull/2447)) by [@chaliy](https://github.com/chaliy)
- fix(grpc): constant-time worker token compare; document TM-AUTHZ-002 ([#2436](https://github.com/everruns/everruns/pull/2436)) by [@chaliy](https://github.com/chaliy)
- fix(auth): rate-limit OAuth dynamic client registration ([#2435](https://github.com/everruns/everruns/pull/2435)) by [@chaliy](https://github.com/chaliy)
- feat(docs): add suggested + recent quick links to search empty state ([#2438](https://github.com/everruns/everruns/pull/2438)) by [@chaliy](https://github.com/chaliy)
- fix(auth): use constant-time comparison for credential checks ([#2434](https://github.com/everruns/everruns/pull/2434)) by [@chaliy](https://github.com/chaliy)
- fix(auth): pin Argon2id password-hashing parameters ([#2432](https://github.com/everruns/everruns/pull/2432)) by [@chaliy](https://github.com/chaliy)
- fix(webhooks): pin DNS on task-webhook delivery (SSRF) ([#2429](https://github.com/everruns/everruns/pull/2429)) by [@chaliy](https://github.com/chaliy)
- fix(auth): fail closed on AUTH_MODE misconfiguration ([#2428](https://github.com/everruns/everruns/pull/2428)) by [@chaliy](https://github.com/chaliy)
- fix(auth): reject MCP OAuth authorization-code replay (TOCTOU) ([#2427](https://github.com/everruns/everruns/pull/2427)) by [@chaliy](https://github.com/chaliy)
- fix(email): avoid remote logo loads in templates ([#2424](https://github.com/everruns/everruns/pull/2424)) by [@chaliy](https://github.com/chaliy)
- fix(guardrails): reject client-side MCP tool names ([#2421](https://github.com/everruns/everruns/pull/2421)) by [@chaliy](https://github.com/chaliy)
- fix(core): avoid role-promoting tool errors ([#2420](https://github.com/everruns/everruns/pull/2420)) by [@chaliy](https://github.com/chaliy)
- fix(core): serialize session sandbox tools ([#2422](https://github.com/everruns/everruns/pull/2422)) by [@chaliy](https://github.com/chaliy)
- fix(ui): quote names in coding-agent prompts ([#2423](https://github.com/everruns/everruns/pull/2423)) by [@chaliy](https://github.com/chaliy)
- fix(storage): correct events message index predicate, prune indexes ([#2425](https://github.com/everruns/everruns/pull/2425)) by [@chaliy](https://github.com/chaliy)
- fix(session-file-system): make edit_file edits[]-only ([#2419](https://github.com/everruns/everruns/pull/2419)) by [@chaliy](https://github.com/chaliy)
- feat(files): add sandboxed HTML and PDF file previews ([#2418](https://github.com/everruns/everruns/pull/2418)) by [@chaliy](https://github.com/chaliy)

## [0.16.2] - 2026-06-23

### Highlights

- **First-class OAuth Credentials** — Providers now support typed multi-field credential schemas, enabling proper OAuth credential configuration ([#2413](https://github.com/everruns/everruns/pull/2413)).
- **MCP Always On** — The MCP endpoint is now always exposed; the `mcp_endpoint` feature flag has been removed ([#2395](https://github.com/everruns/everruns/pull/2395)).
- **Parallel Tool Calls** — New `parallel_tool_calls` preference unified across all drivers ([#2398](https://github.com/everruns/everruns/pull/2398)).

### What's Changed

- chore(deps): bump llmsim to 0.5.0 and gate it behind a feature ([#2416](https://github.com/everruns/everruns/pull/2416)) by [@chaliy](https://github.com/chaliy)
- feat(evals): join scorer names in dataset export ([#2415](https://github.com/everruns/everruns/pull/2415)) by [@chaliy](https://github.com/chaliy)
- feat(core): pluggable request auth for OpenResponses driver ([#2414](https://github.com/everruns/everruns/pull/2414)) by [@chaliy](https://github.com/chaliy)
- feat(providers): typed multi-field credential schemas (first-class OAuth) ([#2413](https://github.com/everruns/everruns/pull/2413)) by [@chaliy](https://github.com/chaliy)
- fix(release): correct provider core version-pins after default-features opt-out ([#2412](https://github.com/everruns/everruns/pull/2412)) by [@chaliy](https://github.com/chaliy)
- fix(loop-detection): interrupt repeated identical failed mutating calls ([#2411](https://github.com/everruns/everruns/pull/2411)) by [@chaliy](https://github.com/chaliy)
- fix(session-file-system): make edit_file mixed-mode error corrective ([#2410](https://github.com/everruns/everruns/pull/2410)) by [@chaliy](https://github.com/chaliy)
- fix(llm-tests): narrow quota detector for 429s ([#2408](https://github.com/everruns/everruns/pull/2408)) by [@chaliy](https://github.com/chaliy)
- fix(storage): use immutable session file blob keys ([#2407](https://github.com/everruns/everruns/pull/2407)) by [@chaliy](https://github.com/chaliy)
- fix(ard): enforce egress controls ([#2406](https://github.com/everruns/everruns/pull/2406)) by [@chaliy](https://github.com/chaliy)
- fix(orgs): require verified email for invites ([#2405](https://github.com/everruns/everruns/pull/2405)) by [@chaliy](https://github.com/chaliy)
- fix(providers): sign OAuth state cookie ([#2404](https://github.com/everruns/everruns/pull/2404)) by [@chaliy](https://github.com/chaliy)
- fix(guardrails): reject client-side MCP allowlist entries ([#2403](https://github.com/everruns/everruns/pull/2403)) by [@chaliy](https://github.com/chaliy)
- fix(ui): preserve AG-UI endpoint auth on edit ([#2402](https://github.com/everruns/everruns/pull/2402)) by [@chaliy](https://github.com/chaliy)
- refactor(providers): shed core default features in thin provider crates ([#2401](https://github.com/everruns/everruns/pull/2401)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): always expose MCP endpoint, drop mcp_endpoint flag ([#2395](https://github.com/everruns/everruns/pull/2395)) by [@chaliy](https://github.com/chaliy)
- refactor(core): gate telemetry, a2a, web-fetch behind cargo features ([#2399](https://github.com/everruns/everruns/pull/2399)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): parallel_tool_calls preference, unify drivers ([#2398](https://github.com/everruns/everruns/pull/2398)) by [@chaliy](https://github.com/chaliy)
- refactor(api): expose feature flags as untyped key→bool map ([#2396](https://github.com/everruns/everruns/pull/2396)) by [@chaliy](https://github.com/chaliy)
- feat(evals): reward-labeled trajectory dataset export from eval runs ([#2397](https://github.com/everruns/everruns/pull/2397)) by [@chaliy](https://github.com/chaliy)
- fix(chat): enforce global_chat flag end-to-end; clarify description ([#2392](https://github.com/everruns/everruns/pull/2392)) by [@chaliy](https://github.com/chaliy)
- feat(schedules): min cron interval + per-org cap on session schedules ([#2394](https://github.com/everruns/everruns/pull/2394)) by [@chaliy](https://github.com/chaliy)
- refactor(apps): graduate apps.detailV2, remove legacy app detail ([#2393](https://github.com/everruns/everruns/pull/2393)) by [@chaliy](https://github.com/chaliy)
- docs(feature-flags): humanize org settings flag descriptions ([#2390](https://github.com/everruns/everruns/pull/2390)) by [@chaliy](https://github.com/chaliy)
- feat(ui): integration guides for agents, harnesses, and apps ([#2389](https://github.com/everruns/everruns/pull/2389)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): unify list cards behind shared EntityCard ([#2391](https://github.com/everruns/everruns/pull/2391)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add shared SearchInput for consistent search box height ([#2388](https://github.com/everruns/everruns/pull/2388)) by [@chaliy](https://github.com/chaliy)
- fix(ui): use accent variant for MCP Servers add button ([#2387](https://github.com/everruns/everruns/pull/2387)) by [@chaliy](https://github.com/chaliy)
- test(runtime): make crate-level example a tested doctest ([#2386](https://github.com/everruns/everruns/pull/2386)) by [@chaliy](https://github.com/chaliy)
- fix(providers): classify provider type validation ([#2409](https://github.com/everruns/everruns/pull/2409)) by [@chaliy](https://github.com/chaliy)

## [0.16.1] - 2026-06-21

### What's Changed

- feat(server): add per-org limits for harnesses, agents, sessions ([#2383](https://github.com/everruns/everruns/pull/2383)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add Create app shortcut from harness and agent pages ([#2382](https://github.com/everruns/everruns/pull/2382)) by [@chaliy](https://github.com/chaliy)
- feat(providers): link session chats to provider trace/logs ([#2380](https://github.com/everruns/everruns/pull/2380)) by [@chaliy](https://github.com/chaliy)
- feat(ui): per-task drill-down on the session Tasks tab ([#2378](https://github.com/everruns/everruns/pull/2378)) by [@chaliy](https://github.com/chaliy)
- feat(onboarding): add OSS-owned zero-org onboarding surface ([#2379](https://github.com/everruns/everruns/pull/2379)) by [@chaliy](https://github.com/chaliy)
- feat(orgs): add org creation policy extension point for wrappers ([#2375](https://github.com/everruns/everruns/pull/2375)) by [@chaliy](https://github.com/chaliy)
- fix(worker): bound worker concurrency, claim batch, and idle polling ([#2373](https://github.com/everruns/everruns/pull/2373)) by [@chaliy](https://github.com/chaliy)
- fix(durable): serve system-health totals from maintained counters ([#2372](https://github.com/everruns/everruns/pull/2372)) by [@chaliy](https://github.com/chaliy)
- fix(brand): center all logos on the rings centroid ([#2370](https://github.com/everruns/everruns/pull/2370)) by [@chaliy](https://github.com/chaliy)
- chore(events): retire subagent.* event types ([#2376](https://github.com/everruns/everruns/pull/2376)) by [@chaliy](https://github.com/chaliy)
- docs(skills): add public everruns-runtime skill ([#2381](https://github.com/everruns/everruns/pull/2381)) by [@chaliy](https://github.com/chaliy)
- docs: expand OpenRouter docs and add server-tools capability ([#2374](https://github.com/everruns/everruns/pull/2374)) by [@chaliy](https://github.com/chaliy)
- ci: cut redundant rust recompiles to speed up cold CI ([#2371](https://github.com/everruns/everruns/pull/2371)) by [@chaliy](https://github.com/chaliy)

## [0.16.0] - 2026-06-20

### Highlights

- **Tool-Call Repair** — New capability that automatically detects and repairs malformed tool calls from LLMs, improving reliability across providers ([#2364](https://github.com/everruns/everruns/pull/2364)).
- **OAuth Connect Flow for Providers** — Connect model providers via OAuth, starting with OpenRouter ([#2353](https://github.com/everruns/everruns/pull/2353)).
- **Organization Invitations** — OSS-owned org invitation system with optional email delivery ([#2350](https://github.com/everruns/everruns/pull/2350)).
- **Fireworks AI Provider** — New built-in Fireworks AI provider for open models (Llama, Qwen, DeepSeek, and more) with automatic model discovery ([#2344](https://github.com/everruns/everruns/pull/2344)).
- **Environment Credential Injection** — Inject provider credentials via `CredentialProvider` for zero-config deployments ([#2348](https://github.com/everruns/everruns/pull/2348)).

### What's Changed

- feat(capabilities): tool-call repair capability for malformed tool calls ([#2364](https://github.com/everruns/everruns/pull/2364)) by [@chaliy](https://github.com/chaliy)
- feat(providers): OAuth connect flow for drivers, starting with OpenRouter ([#2353](https://github.com/everruns/everruns/pull/2353)) by [@chaliy](https://github.com/chaliy)
- feat(email): app-styled minimal template and branded basic template ([#2354](https://github.com/everruns/everruns/pull/2354)) by [@chaliy](https://github.com/chaliy)
- feat(orgs): add OSS-owned organization invitations with optional email ([#2350](https://github.com/everruns/everruns/pull/2350)) by [@chaliy](https://github.com/chaliy)
- feat(local): publish everruns-local crate to crates.io ([#2351](https://github.com/everruns/everruns/pull/2351)) by [@chaliy](https://github.com/chaliy)
- feat(providers): inject env credentials via CredentialProvider ([#2348](https://github.com/everruns/everruns/pull/2348)) by [@chaliy](https://github.com/chaliy)
- feat(fireworks): add Fireworks AI provider with model sync ([#2344](https://github.com/everruns/everruns/pull/2344)) by [@chaliy](https://github.com/chaliy)
- fix(email): point basic template logo at hosted 64px PNG ([#2367](https://github.com/everruns/everruns/pull/2367)) by [@chaliy](https://github.com/chaliy)
- fix(context): make infinity anchor opt-in ([#2360](https://github.com/everruns/everruns/pull/2360)) by [@chaliy](https://github.com/chaliy)
- fix(events): allow transcript repair filters ([#2362](https://github.com/everruns/everruns/pull/2362)) by [@chaliy](https://github.com/chaliy)
- fix(core): sanitize narrated fetch URLs ([#2358](https://github.com/everruns/everruns/pull/2358)) by [@chaliy](https://github.com/chaliy)
- fix(guardrails): scope mcp guardrail invoker ([#2357](https://github.com/everruns/everruns/pull/2357)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): preserve capability narration hooks in act execution ([#2363](https://github.com/everruns/everruns/pull/2363)) by [@chaliy](https://github.com/chaliy)
- fix(infinity-context): cap anchored head messages ([#2359](https://github.com/everruns/everruns/pull/2359)) by [@chaliy](https://github.com/chaliy)
- fix(core): preserve legacy agent run records ([#2361](https://github.com/everruns/everruns/pull/2361)) by [@chaliy](https://github.com/chaliy)
- fix(openrouter): admin-gate server web tools ([#2356](https://github.com/everruns/everruns/pull/2356)) by [@chaliy](https://github.com/chaliy)
- chore(security): adopt security policy, testing spec, and process wiring ([#2368](https://github.com/everruns/everruns/pull/2368)) by [@chaliy](https://github.com/chaliy)
- docs,ui: use official OpenRouter logo ([#2355](https://github.com/everruns/everruns/pull/2355)) by [@chaliy](https://github.com/chaliy)
- docs,ui: fix OpenRouter icon and add provider sidebar icons ([#2352](https://github.com/everruns/everruns/pull/2352)) by [@chaliy](https://github.com/chaliy)
- docs(fireworks): provider guide, publishable README, UI taglines ([#2349](https://github.com/everruns/everruns/pull/2349)) by [@chaliy](https://github.com/chaliy)
- docs: add model providers section under integrations ([#2343](https://github.com/everruns/everruns/pull/2343)) by [@chaliy](https://github.com/chaliy)
- docs: point README links to docs.everruns.com and fill doc gaps ([#2341](https://github.com/everruns/everruns/pull/2341)) by [@chaliy](https://github.com/chaliy)

## [0.15.0] - 2026-06-19

### Highlights

- **Knowledge Indexes** - Source-backed semantic search with OKF-backed knowledge bases, enabling structured retrieval across indexed sources.
- **Agentic Resource Discovery (ARD)** - New ARD client capability for discovering and connecting to agentic resources ([#2324](https://github.com/everruns/everruns/pull/2324)).
- **everruns-local Crate** - Embedded host backends for local development and testing ([#2298](https://github.com/everruns/everruns/pull/2298)).
- **MCP External Guardrails** - New `mcp` check type for external guardrail validation over scoped MCP connections ([#2302](https://github.com/everruns/everruns/pull/2302)).
- **LLM Judge Guardrails** - New `llm_judge` check type for tool stages, enabling LLM-evaluated guardrail policies ([#2229](https://github.com/everruns/everruns/pull/2229)).
- **Session Task Retention** - Retention TTL and reaper cleanup for terminal tasks ([#2318](https://github.com/everruns/everruns/pull/2318)).
- **Org-Scoped Task Listing** - New endpoint for listing session tasks scoped to an organization (EVE-583) ([#2339](https://github.com/everruns/everruns/pull/2339)).

### What's Changed

- feat(session-tasks): org-scoped task listing endpoint (EVE-583) ([#2339](https://github.com/everruns/everruns/pull/2339)) by [@chaliy](https://github.com/chaliy)
- fix(mai): validate OAuth authority URLs ([#2337](https://github.com/everruns/everruns/pull/2337)) by [@chaliy](https://github.com/chaliy)
- feat(openrouter): support provider-executed server tools ([#2330](https://github.com/everruns/everruns/pull/2330)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump everruns-sdk to 0.1.10 ([#2329](https://github.com/everruns/everruns/pull/2329)) by [@chaliy](https://github.com/chaliy)
- feat(durable): seal non-progressing turns (EVE-534) ([#2336](https://github.com/everruns/everruns/pull/2336)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): plumb request-level parallel_tool_calls (EVE-598) ([#2335](https://github.com/everruns/everruns/pull/2335)) by [@chaliy](https://github.com/chaliy)
- fix(auth): scope MCP OAuth tokens to /mcp resource (EVE-596) ([#2333](https://github.com/everruns/everruns/pull/2333)) by [@chaliy](https://github.com/chaliy)
- fix(ci): skip live LLM tests when provider quota is exhausted ([#2334](https://github.com/everruns/everruns/pull/2334)) by [@chaliy](https://github.com/chaliy)
- fix(budgets): cache-aware cost estimation (EVE-599) by [@chaliy](https://github.com/chaliy)
- fix(agents): throttle LLM analysis ([#2310](https://github.com/everruns/everruns/pull/2310)) by [@chaliy](https://github.com/chaliy)
- fix(core): avoid completing idle subagents ([#2316](https://github.com/everruns/everruns/pull/2316)) by [@chaliy](https://github.com/chaliy)
- fix(guardrails): prioritize tool output checks ([#2309](https://github.com/everruns/everruns/pull/2309)) by [@chaliy](https://github.com/chaliy)
- fix(openresponses): reject dangling function calls after compaction ([#2328](https://github.com/everruns/everruns/pull/2328)) by [@chaliy](https://github.com/chaliy)
- fix(openrouter): route workspace checks through egress ([#2307](https://github.com/everruns/everruns/pull/2307)) by [@chaliy](https://github.com/chaliy)
- fix(model-scout): enforce probe guardrails ([#2308](https://github.com/everruns/everruns/pull/2308)) by [@chaliy](https://github.com/chaliy)
- fix(openrouter): delay failed generation reconciliation ([#2312](https://github.com/everruns/everruns/pull/2312)) by [@chaliy](https://github.com/chaliy)
- fix(llm): drop orphan tool results for stateless providers ([#2317](https://github.com/everruns/everruns/pull/2317)) by [@chaliy](https://github.com/chaliy)
- fix(providers): reject empty provider types ([#2315](https://github.com/everruns/everruns/pull/2315)) by [@chaliy](https://github.com/chaliy)
- feat(knowledge-bases): adopt Open Knowledge Format (OKF) ([#2321](https://github.com/everruns/everruns/pull/2321)) by [@chaliy](https://github.com/chaliy)
- feat(ard): Agentic Resource Discovery (ARD) client capability ([#2324](https://github.com/everruns/everruns/pull/2324)) by [@chaliy](https://github.com/chaliy)
- chore: use SeaweedFS instead of MinIO for S3 blob backend ([#2323](https://github.com/everruns/everruns/pull/2323)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch Dependabot npm vulnerabilities (undici, dompurify) ([#2326](https://github.com/everruns/everruns/pull/2326)) by [@chaliy](https://github.com/chaliy)
- fix(knowledge-indexes): rebind source update owner ([#2304](https://github.com/everruns/everruns/pull/2304)) by [@chaliy](https://github.com/chaliy)
- fix(observers): bound scorer configuration ([#2311](https://github.com/everruns/everruns/pull/2311)) by [@chaliy](https://github.com/chaliy)
- fix(fs): escape display root in prompt ([#2306](https://github.com/everruns/everruns/pull/2306)) by [@chaliy](https://github.com/chaliy)
- fix(worker): provide file store for task reattach ([#2314](https://github.com/everruns/everruns/pull/2314)) by [@chaliy](https://github.com/chaliy)
- fix(openresponses): surface reasoning summaries as text by [@chaliy](https://github.com/chaliy)
- feat(session-tasks): retention TTL + reaper cleanup for terminal tasks ([#2318](https://github.com/everruns/everruns/pull/2318)) by [@chaliy](https://github.com/chaliy)
- fix(hooks): preserve commit signing by default ([#2313](https://github.com/everruns/everruns/pull/2313)) by [@chaliy](https://github.com/chaliy)
- fix(deps): patch Dependabot-flagged npm vulnerabilities ([#2303](https://github.com/everruns/everruns/pull/2303)) by [@chaliy](https://github.com/chaliy)
- feat(guardrails): mcp check type — external guardrail over scoped MCP ([#2302](https://github.com/everruns/everruns/pull/2302)) by [@chaliy](https://github.com/chaliy)
- feat(guardrails): llm_judge check type for tool stages ([#2229](https://github.com/everruns/everruns/pull/2229)) by [@chaliy](https://github.com/chaliy)
- feat(storage): garbage-collect orphaned object-storage blobs ([#2300](https://github.com/everruns/everruns/pull/2300)) by [@chaliy](https://github.com/chaliy)
- feat(core): mid-turn reasoning-effort changes within a single run_turn ([#2299](https://github.com/everruns/everruns/pull/2299)) by [@chaliy](https://github.com/chaliy)
- feat(local): everruns-local crate for embedded host backends ([#2298](https://github.com/everruns/everruns/pull/2298)) by [@chaliy](https://github.com/chaliy)
- feat(knowledge): Knowledge Indexes — source-backed semantic search by [@chaliy](https://github.com/chaliy)
- feat(harnesses): make base system prompt optional ([#2296](https://github.com/everruns/everruns/pull/2296)) by [@chaliy](https://github.com/chaliy)
- fix(core): detect repeated read range loops by [@chaliy](https://github.com/chaliy)
- fix(core): keep paginated reads in model view by [@chaliy](https://github.com/chaliy)
- fix(docs): render GFM tables in .mdx pages ([#2293](https://github.com/everruns/everruns/pull/2293)) by [@chaliy](https://github.com/chaliy)
- docs(runtime): add runnable OpenAI example and clarify provider setup ([#2291](https://github.com/everruns/everruns/pull/2291)) by [@chaliy](https://github.com/chaliy)

## [0.14.0] - 2026-06-17

### Highlights

- **Microsoft MAI Provider** - New Azure AI Foundry integration with OAuth authentication, bringing Microsoft's MAI model family to the provider ecosystem ([#2269](https://github.com/everruns/everruns/pull/2269)).
- **S3-Compatible Object Storage** - Optional S3-compatible blob backend for file attachments, enabling flexible deployment with external storage ([#2286](https://github.com/everruns/everruns/pull/2286)).
- **Org-Level Default Provider Resolution** - Configure per-service default providers at the organization level for more precise routing control ([#2288](https://github.com/everruns/everruns/pull/2288)).
- **LLM-as-Judge Online Scorer** - Automatic quality scoring of production sessions using LLM evaluation for continuous observability ([#2263](https://github.com/everruns/everruns/pull/2263)).

### What's Changed

- refactor(narration): tool-owned narration with capability default ([#2289](https://github.com/everruns/everruns/pull/2289)) by [@chaliy](https://github.com/chaliy)
- feat(providers): org-level default-provider-per-service resolution tier ([#2288](https://github.com/everruns/everruns/pull/2288)) by [@chaliy](https://github.com/chaliy)
- feat(storage): optional S3-compatible object-storage blob backend ([#2286](https://github.com/everruns/everruns/pull/2286)) by [@chaliy](https://github.com/chaliy)
- feat(agents): populate token usage in health-check summary ([#2287](https://github.com/everruns/everruns/pull/2287)) by [@chaliy](https://github.com/chaliy)
- feat(agents): show latest health-check run on agent editor mount ([#2285](https://github.com/everruns/everruns/pull/2285)) by [@chaliy](https://github.com/chaliy)
- fix(agents): reap interrupted agent health-check runs ([#2281](https://github.com/everruns/everruns/pull/2281)) by [@chaliy](https://github.com/chaliy)
- feat(infinity-context): load head+tail so task anchor survives long histories ([#2278](https://github.com/everruns/everruns/pull/2278)) by [@chaliy](https://github.com/chaliy)
- fix(drivers): preserve agent system prompt with multiple system messages ([#2279](https://github.com/everruns/everruns/pull/2279)) by [@chaliy](https://github.com/chaliy)
- feat(mai): add Microsoft MAI provider (Azure AI Foundry) with OAuth ([#2269](https://github.com/everruns/everruns/pull/2269)) by [@chaliy](https://github.com/chaliy)
- feat(observers): LLM-as-judge scorer for online scoring ([#2263](https://github.com/everruns/everruns/pull/2263)) by [@chaliy](https://github.com/chaliy)
- feat(auth): improve MCP OAuth consent page by [@chaliy](https://github.com/chaliy)
- feat(openrouter): add attribution headers by [@chaliy](https://github.com/chaliy)
- fix(openrouter): honor provider rate limit reset by [@chaliy](https://github.com/chaliy)
- fix(web-fetch): block cross-host redirects under system allowlist ([#2249](https://github.com/everruns/everruns/pull/2249)) by [@chaliy](https://github.com/chaliy)
- fix(core): keep DNS pinning inside egress policy ([#2239](https://github.com/everruns/everruns/pull/2239)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): reserve active turn slots ([#2251](https://github.com/everruns/everruns/pull/2251)) by [@chaliy](https://github.com/chaliy)
- fix(core): prevent orphaned A2A background runs ([#2241](https://github.com/everruns/everruns/pull/2241)) by [@chaliy](https://github.com/chaliy)
- fix(evals): make run cap enforcement atomic ([#2252](https://github.com/everruns/everruns/pull/2252)) by [@chaliy](https://github.com/chaliy)
- fix(feature-flags): enforce org-scoped runtime gates ([#2250](https://github.com/everruns/everruns/pull/2250)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): bound stale tool cache serving ([#2248](https://github.com/everruns/everruns/pull/2248)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): bound MCP discovery cache ([#2247](https://github.com/everruns/everruns/pull/2247)) by [@chaliy](https://github.com/chaliy)
- fix(core): bound tool output distillation work ([#2245](https://github.com/everruns/everruns/pull/2245)) by [@chaliy](https://github.com/chaliy)
- fix(plugins): cap full tarball extraction size ([#2244](https://github.com/everruns/everruns/pull/2244)) by [@chaliy](https://github.com/chaliy)
- fix(core): prevent raw error details in fallback text ([#2243](https://github.com/everruns/everruns/pull/2243)) by [@chaliy](https://github.com/chaliy)
- fix(agents): cap preview check findings ([#2242](https://github.com/everruns/everruns/pull/2242)) by [@chaliy](https://github.com/chaliy)
- fix(security): reserve internal session kv keys ([#2237](https://github.com/everruns/everruns/pull/2237)) by [@chaliy](https://github.com/chaliy)
- fix(worker): preserve A2A reattach network ACL ([#2236](https://github.com/everruns/everruns/pull/2236)) by [@chaliy](https://github.com/chaliy)
- fix(server): fail closed on missing task harness ACL ([#2235](https://github.com/everruns/everruns/pull/2235)) by [@chaliy](https://github.com/chaliy)
- fix(session-files): enforce workspace write boundary on legacy alias ([#2234](https://github.com/everruns/everruns/pull/2234)) by [@chaliy](https://github.com/chaliy)
- fix(agents): gate health checks on session limits ([#2232](https://github.com/everruns/everruns/pull/2232)) by [@chaliy](https://github.com/chaliy)
- fix(core): keep base system prompt before capabilities by [@chaliy](https://github.com/chaliy)

## [0.13.0] - 2026-06-15

### Highlights

- **Outbound Webhooks for Task Transitions** - Receive webhook callbacks when session tasks reach terminal states (EVE-579).
- **Agent Behavioral Health Checks** - Phase 3 of automatic behavioral health monitoring, adding scheduled health session runs and scoring for agents ([#2205](https://github.com/everruns/everruns/pull/2205)).

### What's Changed

- feat(agents): behavioral health checks (phase 3) ([#2205](https://github.com/everruns/everruns/pull/2205)) by [@chaliy](https://github.com/chaliy)
- fix(openrouter): keep reasoning private by default by [@chaliy](https://github.com/chaliy)
- feat(harnesses): add embedder_metadata for LLM and observability flows by [@chaliy](https://github.com/chaliy)
- feat(openrouter): reconcile authoritative generation cost and usage by [@chaliy](https://github.com/chaliy)
- fix(openrouter): handle Responses [DONE] sentinel + live coverage ([#2225](https://github.com/everruns/everruns/pull/2225)) by [@chaliy](https://github.com/chaliy)
- fix(context): anchor original task in infinity_context + compaction ([#2224](https://github.com/everruns/everruns/pull/2224)) by [@chaliy](https://github.com/chaliy)
- feat(session-tasks): outbound webhooks on terminal task transitions (EVE-579) by [@chaliy](https://github.com/chaliy)
- feat(session-tasks): re-attach orphaned background_tool runs after worker loss ([#2222](https://github.com/everruns/everruns/pull/2222)) by [@chaliy](https://github.com/chaliy)
- feat(session-tasks): cursor pagination for task messages (EVE-582) by [@chaliy](https://github.com/chaliy)
- feat(session-tasks): monitors execute probe tools directly on schedule fire ([#2221](https://github.com/everruns/everruns/pull/2221)) by [@chaliy](https://github.com/chaliy)
- feat(session-tasks): reject POST /messages for subagent-kind tasks ([#2219](https://github.com/everruns/everruns/pull/2219)) by [@chaliy](https://github.com/chaliy)
- refactor(openrouter): move request augmentation behind core seam ([#2218](https://github.com/everruns/everruns/pull/2218)) by [@chaliy](https://github.com/chaliy)
- feat(openrouter): session tracking + extract dedicated crate ([#2217](https://github.com/everruns/everruns/pull/2217)) by [@chaliy](https://github.com/chaliy)
- fix(fs): expose real disk workspace display paths ([#2216](https://github.com/everruns/everruns/pull/2216)) by [@chaliy](https://github.com/chaliy)

## [0.12.0] - 2026-06-13

### Highlights

- **Adoptable Guardrail Gallery** - Browse and adopt guardrail configurations from a curated gallery ([#2214](https://github.com/everruns/everruns/pull/2214)).
- **Plugins Subsystem** - Marketplace of plugins with install management for orgs ([#2150](https://github.com/everruns/everruns/pull/2150)).
- **OpenRouter Advanced Routing** - Capacity strategies (shared/BYOK-first/BYOK-only), quality routing presets, workspace inspection, and model scout benchmark (EVE-564, EVE-565, EVE-566, [#2204](https://github.com/everruns/everruns/pull/2204), [#2206](https://github.com/everruns/everruns/pull/2206)).
- **Workspace-Attached Sessions** - Sessions now attach to a shared workspace with unified file I/O and move/copy/download ([#2207](https://github.com/everruns/everruns/pull/2207)).
- **Config-Driven Guardrails** - Deterministic guardrail capability configurable per workspace ([#2193](https://github.com/everruns/everruns/pull/2193)).
- **Hosted Tool Search** - `claude_tool_search` available as a hosted capability with name-weighted ranking ([#2166](https://github.com/everruns/everruns/pull/2166)).
- **Online Session Scoring** - Automatic online scoring of production sessions for quality observability ([#2191](https://github.com/everruns/everruns/pull/2191)).

### What's Changed

- feat(guardrails): adoptable guardrail gallery (EVE-571) ([#2214](https://github.com/everruns/everruns/pull/2214)) by [@chaliy](https://github.com/chaliy)
- feat(openrouter): add provider-quality routing presets (EVE-564) by [@chaliy](https://github.com/chaliy)
- refactor(server): drop dead subagent_name/task columns from spawn handles ([#2209](https://github.com/everruns/everruns/pull/2209)) by [@chaliy](https://github.com/chaliy)
- feat(providers): service-kind resolution + voice realtime rerouting (phase 4) ([#2210](https://github.com/everruns/everruns/pull/2210)) by [@chaliy](https://github.com/chaliy)
- fix(ui): address session file browser by the session's workspace_id ([#2212](https://github.com/everruns/everruns/pull/2212)) by [@chaliy](https://github.com/chaliy)
- feat(openrouter): add capacity strategy (shared/BYOK-first/BYOK-only) (EVE-565) by [@chaliy](https://github.com/chaliy)
- feat(openrouter): add workspace inspection and policy compatibility tools (EVE-566) by [@chaliy](https://github.com/chaliy)
- feat(workspace): attach sessions to a shared workspace + re-key I/O ([#2207](https://github.com/everruns/everruns/pull/2207)) by [@chaliy](https://github.com/chaliy)
- feat(openrouter): expose optional plugin-style provider capabilities ([#2206](https://github.com/everruns/everruns/pull/2206)) by [@chaliy](https://github.com/chaliy)
- feat(openrouter): add model scout benchmark blueprint ([#2204](https://github.com/everruns/everruns/pull/2204)) by [@chaliy](https://github.com/chaliy)
- refactor(api): rename provider/model routes to /v1/providers,/v1/models ([#2188](https://github.com/everruns/everruns/pull/2188)) by [@chaliy](https://github.com/chaliy)
- refactor: retire sessions.subagent_* columns for the task registry ([#2202](https://github.com/everruns/everruns/pull/2202)) by [@chaliy](https://github.com/chaliy)
- feat(guardrails): config-driven deterministic guardrail capability ([#2193](https://github.com/everruns/everruns/pull/2193)) by [@chaliy](https://github.com/chaliy)
- feat(agents): on-demand LLM analysis of agent configs (phase 2) ([#2194](https://github.com/everruns/everruns/pull/2194)) by [@chaliy](https://github.com/chaliy)
- refactor(providers): rename LLM types, modules, and DB tables (phase 2) by [@chaliy](https://github.com/chaliy)
- feat(providers): add EmbeddingsDriver trait and knowledge-base embedding config (phase 6) by [@chaliy](https://github.com/chaliy)
- fix(auth): require proxy secret for mTLS endpoint auth (EVE-545) by [@chaliy](https://github.com/chaliy)
- feat(observers): online scoring of production sessions (Phase 1) ([#2191](https://github.com/everruns/everruns/pull/2191)) by [@chaliy](https://github.com/chaliy)
- refactor(providers): rename ConnectionProvider → Connector across core, server, and plugin crates (phase 5) by [@chaliy](https://github.com/chaliy)
- refactor(core): retire legacy per-kind task tools for generic ones ([#2196](https://github.com/everruns/everruns/pull/2196)) by [@chaliy](https://github.com/chaliy)
- test(policy): enforce SESSION_VIEW on ListSessionFiles and GetSessionFile (EVE-551) by [@chaliy](https://github.com/chaliy)
- feat(workspace): fs move/copy/download, workspace_id, file rename ([#2189](https://github.com/everruns/everruns/pull/2189)) by [@chaliy](https://github.com/chaliy)
- refactor(core): nest web_fetch egress transport as a submodule ([#2195](https://github.com/everruns/everruns/pull/2195)) by [@chaliy](https://github.com/chaliy)
- fix(auth): validate expires_in_days range for personal access tokens by [@chaliy](https://github.com/chaliy)
- feat(core): configurable multi-scope skills capability ([#2185](https://github.com/everruns/everruns/pull/2185)) by [@chaliy](https://github.com/chaliy)
- fix(files): encode special chars in workspace filesystem URL paths (EVE-558, EVE-555) by [@chaliy](https://github.com/chaliy)
- fix(chat): validate MCP card URI, size, and tool provenance before rendering ([#2187](https://github.com/everruns/everruns/pull/2187)) by [@chaliy](https://github.com/chaliy)
- refactor(capabilities): regroup capabilities into Core and Sandboxes ([#2183](https://github.com/everruns/everruns/pull/2183)) by [@chaliy](https://github.com/chaliy)
- fix(apps): gate publish/unpublish/archive on app.dangerous ([#2186](https://github.com/everruns/everruns/pull/2186)) by [@chaliy](https://github.com/chaliy)
- feat(mcp-servers): add custom headers management UI ([#2184](https://github.com/everruns/everruns/pull/2184)) by [@chaliy](https://github.com/chaliy)
- fix(ui): guard against invalid scheduledAt in formatScheduledDateTime (EVE-559) by [@chaliy](https://github.com/chaliy)
- fix(mcp-servers): redact header values in API responses (EVE-550) by [@chaliy](https://github.com/chaliy)
- fix(schedule): fix default cron and add minimum-interval validation by [@chaliy](https://github.com/chaliy)
- feat(cli): render session task lifecycle events in session follow ([#2177](https://github.com/everruns/everruns/pull/2177)) by [@chaliy](https://github.com/chaliy)
- fix(authz): add EVAL_VIEW and SESSION_VIEW to GET read commands by [@chaliy](https://github.com/chaliy)
- fix(security): allowlist raster MIME types in read-file image rendering by [@chaliy](https://github.com/chaliy)
- fix(core): match profile-key vendor segment case-insensitively ([#2174](https://github.com/everruns/everruns/pull/2174)) by [@chaliy](https://github.com/chaliy)
- fix(evals): CreateEvalRun requires session permission (EVE-549) by [@chaliy](https://github.com/chaliy)
- feat(server): seed default everruns plugin marketplace per org ([#2160](https://github.com/everruns/everruns/pull/2160)) by [@chaliy](https://github.com/chaliy)
- refactor(capabilities): align all built-in capabilities to pub const ID pattern ([#2173](https://github.com/everruns/everruns/pull/2173)) by [@chaliy](https://github.com/chaliy)
- feat(core): driver descriptors with services and credential schemas ([#2170](https://github.com/everruns/everruns/pull/2170)) by [@chaliy](https://github.com/chaliy)
- feat(tool-search): add hosted claude_tool_search and wire into auto ([#2166](https://github.com/everruns/everruns/pull/2166)) by [@chaliy](https://github.com/chaliy)
- refactor(core): rename LlmDriver to ChatDriver ([#2169](https://github.com/everruns/everruns/pull/2169)) by [@chaliy](https://github.com/chaliy)
- feat(agents): advisory agent config checks (phase 1) ([#2167](https://github.com/everruns/everruns/pull/2167)) by [@chaliy](https://github.com/chaliy)
- feat(server): reconcile monitors when schedules are canceled ([#2164](https://github.com/everruns/everruns/pull/2164)) by [@chaliy](https://github.com/chaliy)
- fix(tool-search): preserve deferred schemas across serde ([#2135](https://github.com/everruns/everruns/pull/2135)) by [@chaliy](https://github.com/chaliy)
- fix(core): ignore empty stream events for stall timeout ([#2132](https://github.com/everruns/everruns/pull/2132)) by [@chaliy](https://github.com/chaliy)
- feat(core): compact model-facing output after tool output persistence ([#2151](https://github.com/everruns/everruns/pull/2151)) by [@chaliy](https://github.com/chaliy)
- feat(core): open LLM driver model for embedder-defined providers ([#2161](https://github.com/everruns/everruns/pull/2161)) by [@chaliy](https://github.com/chaliy)
- feat(workspace): decouple Workspace from Session, add fs API by [@chaliy](https://github.com/chaliy)
- feat(server): invoke task executors from the session-task API ([#2159](https://github.com/everruns/everruns/pull/2159)) by [@chaliy](https://github.com/chaliy)
- feat(core): semantic driver errors and error-disclosure capability ([#2147](https://github.com/everruns/everruns/pull/2147)) by [@chaliy](https://github.com/chaliy)
- feat(worker): re-attach orphaned external_agent tasks ([#2153](https://github.com/everruns/everruns/pull/2153)) by [@chaliy](https://github.com/chaliy)
- feat: plugins subsystem — marketplaces and installed plugins ([#2150](https://github.com/everruns/everruns/pull/2150)) by [@chaliy](https://github.com/chaliy)
- feat(worker): gRPC session task reaper and stale-attempt fencing ([#2152](https://github.com/everruns/everruns/pull/2152)) by [@chaliy](https://github.com/chaliy)
- fix(memory): enforce file API RBAC with RFC 9457-compliant errors ([#2128](https://github.com/everruns/everruns/pull/2128)) by [@chaliy](https://github.com/chaliy)
- fix(session-tasks): enforce command policies ([#2127](https://github.com/everruns/everruns/pull/2127)) by [@chaliy](https://github.com/chaliy)
- fix(voice): redact provider error bodies ([#2105](https://github.com/everruns/everruns/pull/2105)) by [@chaliy](https://github.com/chaliy)
- fix(core): prune background session permits ([#2104](https://github.com/everruns/everruns/pull/2104)) by [@chaliy](https://github.com/chaliy)
- fix(core): guard OpenAI tool call DONE fallback ([#2134](https://github.com/everruns/everruns/pull/2134)) by [@chaliy](https://github.com/chaliy)
- fix(lua): avoid multibyte catalog truncation panic ([#2133](https://github.com/everruns/everruns/pull/2133)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): add tool_output_distillation capability ([#2148](https://github.com/everruns/everruns/pull/2148)) by [@chaliy](https://github.com/chaliy)
- feat(core): name-weighted tool_search ranking with top-band reveal ([#2146](https://github.com/everruns/everruns/pull/2146)) by [@chaliy](https://github.com/chaliy)
- feat: retire session_resources dual-write for work kinds ([#2143](https://github.com/everruns/everruns/pull/2143)) by [@chaliy](https://github.com/chaliy)

## [0.11.0] - 2026-06-12

### Highlights

- **Declarative Capability Editor** - New full-page UI for managing MCP servers, skills, and files in one place ([#2141](https://github.com/everruns/everruns/pull/2141)).
- **Web Fetch via Egress + Network Access UI** - `web_fetch` is now routed through the egress service with a network access controls panel in the UI ([#2118](https://github.com/everruns/everruns/pull/2118)).
- **Session Tasks** - Background task registry with cancellation, wake policy, reaper, and chat chips for visibility ([#2119](https://github.com/everruns/everruns/pull/2119)).
- **Memory API** - Memory file CRUD HTTP API; "Workspace Volume" renamed to "Memory" throughout ([#2111](https://github.com/everruns/everruns/pull/2111), [#2106](https://github.com/everruns/everruns/pull/2106)).
- **Subagent Durable Reattach** - Durable spawn handles let long-running subagents reconnect after interruption (EVE-535).
- **OpenRouter Routing Controls** - Fine-grained model routing configuration for OpenRouter ([#2123](https://github.com/everruns/everruns/pull/2123)).

### What's Changed

- feat(ui): full-page declarative capability editor with MCP, skills, files UI ([#2141](https://github.com/everruns/everruns/pull/2141)) by [@chaliy](https://github.com/chaliy)
- feat(core): fetchkit 0.4 transport injection for web_fetch egress ([#2139](https://github.com/everruns/everruns/pull/2139)) by [@chaliy](https://github.com/chaliy)
- perf(runtime-mcp): concurrent + cached per-session tool discovery ([#2138](https://github.com/everruns/everruns/pull/2138)) by [@chaliy](https://github.com/chaliy)
- feat(core): progressive disclosure + never-defer for tool_search ([#2130](https://github.com/everruns/everruns/pull/2130)) by [@chaliy](https://github.com/chaliy)
- feat(harness): enable message_metadata on generic harness ([#2136](https://github.com/everruns/everruns/pull/2136)) by [@chaliy](https://github.com/chaliy)
- perf(mcp): stale-while-revalidate + single-flight tool cache ([#2131](https://github.com/everruns/everruns/pull/2131)) by [@chaliy](https://github.com/chaliy)
- feat: monitor session task kind ([#2129](https://github.com/everruns/everruns/pull/2129)) by [@chaliy](https://github.com/chaliy)
- feat(llm): add OpenRouter routing controls ([#2123](https://github.com/everruns/everruns/pull/2123)) by [@chaliy](https://github.com/chaliy)
- fix(worker): handle non-terminal subagent waits ([#2124](https://github.com/everruns/everruns/pull/2124)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): config schemas and localized metadata (uk) ([#2120](https://github.com/everruns/everruns/pull/2120)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): rename virtual_bash to bashkit_shell ([#2122](https://github.com/everruns/everruns/pull/2122)) by [@chaliy](https://github.com/chaliy)
- feat: session task cancellation, wake policy, reaper, and chat chips ([#2119](https://github.com/everruns/everruns/pull/2119)) by [@chaliy](https://github.com/chaliy)
- feat(core): streaming session completions for command host (EVE-543) ([#2117](https://github.com/everruns/everruns/pull/2117)) by [@chaliy](https://github.com/chaliy)
- feat: web_fetch via egress service + network access UI ([#2118](https://github.com/everruns/everruns/pull/2118)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): annotate LLM-facing messages with metadata ([#2116](https://github.com/everruns/everruns/pull/2116)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): inject user connection resolver into in-process runtime ([#2115](https://github.com/everruns/everruns/pull/2115)) by [@chaliy](https://github.com/chaliy)
- fix(core): simplify web_fetch system-policy block message ([#2113](https://github.com/everruns/everruns/pull/2113)) by [@chaliy](https://github.com/chaliy)
- feat: session task registry for background work ([#2110](https://github.com/everruns/everruns/pull/2110)) by [@chaliy](https://github.com/chaliy)
- feat(memory): Memory file CRUD HTTP API ([#2111](https://github.com/everruns/everruns/pull/2111)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): /btw via extended command contract (EVE-543) ([#2109](https://github.com/everruns/everruns/pull/2109)) by [@chaliy](https://github.com/chaliy)
- feat(core): durable spawn handles and subagent reattach (EVE-535) by [@chaliy](https://github.com/chaliy)
- refactor: rename Workspace Volume to Memory; drop legacy memory_stores ([#2106](https://github.com/everruns/everruns/pull/2106)) by [@chaliy](https://github.com/chaliy)
- feat(core): partial-stream finalize on replay (EVE-532) ([#2098](https://github.com/everruns/everruns/pull/2098)) by [@chaliy](https://github.com/chaliy)
- fix(a2a): accept linked client JSON-RPC methods (EVE-540) by [@chaliy](https://github.com/chaliy)
- feat(core): transcript repair for dangling tool calls (EVE-533) by [@chaliy](https://github.com/chaliy)
- fix(worker): support subagent metadata over grpc (EVE-538) by [@chaliy](https://github.com/chaliy)
- feat(ui): custom HTTP headers in Add MCP Server form (EVE-541) ([#2107](https://github.com/everruns/everruns/pull/2107)) by [@chaliy](https://github.com/chaliy)
- fix(core): guard thinking stream output ([#2103](https://github.com/everruns/everruns/pull/2103)) by [@chaliy](https://github.com/chaliy)
- fix(egress): narrow system allowlist hosts ([#2101](https://github.com/everruns/everruns/pull/2101)) by [@chaliy](https://github.com/chaliy)
- fix(openai): restrict OpenRouter model discovery ([#2100](https://github.com/everruns/everruns/pull/2100)) by [@chaliy](https://github.com/chaliy)
- fix(bedrock): bound stream event buffering by [@chaliy](https://github.com/chaliy)
- refactor(brand): mathematically center the three-ring logo ([#2099](https://github.com/everruns/everruns/pull/2099)) by [@chaliy](https://github.com/chaliy)

## [0.10.0] - 2026-06-10

### Highlights

- **Claude Fable 5 support** - New model with adaptive thinking capability ([#2083](https://github.com/everruns/everruns/pull/2083)).
- **AWS Bedrock Runtime provider** - Run agents on any Bedrock-hosted model without leaving your AWS environment ([#2080](https://github.com/everruns/everruns/pull/2080)).
- **OpenRouter provider** - Route to hundreds of models through a single OpenRouter integration.
- **Sandboxed Lua execution** - Experimental capability to run tool logic in an isolated Lua sandbox ([#2078](https://github.com/everruns/everruns/pull/2078)).
- **System-wide outbound allowlist** - Operators can now restrict all agent egress to an explicit allowlist ([#2088](https://github.com/everruns/everruns/pull/2088)).
- **Stream-liveness heartbeat** - Reason activity now sends periodic heartbeats so long-running inference never silently stalls (EVE-531).

### What's Changed

- feat(worker): stream-liveness heartbeat for Reason activity (EVE-531) by [@chaliy](https://github.com/chaliy)
- fix(seed): block env key seeding for open auth ([#2086](https://github.com/everruns/everruns/pull/2086)) by [@chaliy](https://github.com/chaliy)
- fix(lua): validate HTTP egress DNS targets by [@chaliy](https://github.com/chaliy)
- feat(durable): per-tool-call idempotency in Act activity (EVE-530) by [@chaliy](https://github.com/chaliy)
- feat(llm): split Opus/Fable into 200K and 1M context profiles ([#2089](https://github.com/everruns/everruns/pull/2089)) by [@chaliy](https://github.com/chaliy)
- feat(llm): add OpenRouter provider by [@chaliy](https://github.com/chaliy)
- fix(a2a): publish supportedInterfaces in app AgentCard by [@chaliy](https://github.com/chaliy)
- feat(egress): system-wide outbound allowlist ([#2088](https://github.com/everruns/everruns/pull/2088)) by [@chaliy](https://github.com/chaliy)
- feat(lua): route non-essential tool calls through Lua code mode ([#2087](https://github.com/everruns/everruns/pull/2087)) by [@chaliy](https://github.com/chaliy)
- fix(bedrock): drop legacy rustls 0.21 stack from AWS SDK features ([#2084](https://github.com/everruns/everruns/pull/2084)) by [@chaliy](https://github.com/chaliy)
- feat(models): Claude Fable 5 support with adaptive thinking ([#2083](https://github.com/everruns/everruns/pull/2083)) by [@chaliy](https://github.com/chaliy)
- fix(core): classify 403 model_not_found as model_unavailable by [@chaliy](https://github.com/chaliy)
- feat(bedrock): add AWS Bedrock Runtime LLM provider ([#2080](https://github.com/everruns/everruns/pull/2080)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): honor user prompt mutations ([#2074](https://github.com/everruns/everruns/pull/2074)) by [@chaliy](https://github.com/chaliy)
- feat(lua): sandboxed Lua execution capability (experimental) ([#2078](https://github.com/everruns/everruns/pull/2078)) by [@chaliy](https://github.com/chaliy)
- fix(core): disclose generic tool search stubs by [@chaliy](https://github.com/chaliy)

## [0.9.0] - 2026-06-05

### Highlights

- **Model-adaptive `auto_tool_search`** - Uses OpenAI's hosted `tool_search` on supported models and the generic client-side fallback everywhere else; now the default in the `generic` harness ([#2056](https://github.com/everruns/everruns/pull/2056)).
- **Deferred MCP tool schemas** - `tool_search` now defers MCP tool schema loading for any generic MCP server, reducing context overhead on first turn (EVE-524).
- **Per-generation cost tracking** - Actual and estimated cost captured per-generation with denormalized totals for accurate billing attribution ([#2060](https://github.com/everruns/everruns/pull/2060)).
- **OpenRouter enhancements** - Reasoning capability discovery ([#2063](https://github.com/everruns/everruns/pull/2063)) and enriched model sync with profiles and vendor icons ([#2067](https://github.com/everruns/everruns/pull/2067)).
- **Flat model registry** - Vendor tags and surface predicates for cleaner model resolution ([#2066](https://github.com/everruns/everruns/pull/2066)).

### What's Changed

- feat(capabilities): model-adaptive `auto_tool_search` dispatcher ([#2056](https://github.com/everruns/everruns/pull/2056)) by [@chaliy](https://github.com/chaliy)
- test(llm): verify auto_tool_search hosted round-trip on GPT-5.4 ([#2058](https://github.com/everruns/everruns/pull/2058)) by [@chaliy](https://github.com/chaliy)
- refactor(capabilities): align tool search capability name by [@chaliy](https://github.com/chaliy)
- feat(models): add profiles and vendor icons for latest flagship models ([#2057](https://github.com/everruns/everruns/pull/2057)) by [@chaliy](https://github.com/chaliy)
- feat(usage): per-generation actual/estimated cost + denormalized totals ([#2060](https://github.com/everruns/everruns/pull/2060)) by [@chaliy](https://github.com/chaliy)
- fix(llm): support hosted OpenAI tool search by [@chaliy](https://github.com/chaliy)
- fix(coding-cli): use is_local() instead of hard-coded Stdio check ([#2055](https://github.com/everruns/everruns/pull/2055)) by [@chaliy](https://github.com/chaliy)
- fix(tools): atomic per-session background run cap via in-process semaphore ([#2061](https://github.com/everruns/everruns/pull/2061)) by [@chaliy](https://github.com/chaliy)
- fix(capabilities): honor resolve_for_model in all collection paths ([#2064](https://github.com/everruns/everruns/pull/2064)) by [@chaliy](https://github.com/chaliy)
- feat(openai): discover OpenRouter reasoning capability ([#2063](https://github.com/everruns/everruns/pull/2063)) by [@chaliy](https://github.com/chaliy)
- feat(tool-search): defer MCP tool schemas under generic tool_search (EVE-524) by [@chaliy](https://github.com/chaliy)
- refactor(models): flat model registry with vendor tags and surface predicates ([#2066](https://github.com/everruns/everruns/pull/2066)) by [@chaliy](https://github.com/chaliy)
- feat(models): enrich OpenRouter model sync ([#2067](https://github.com/everruns/everruns/pull/2067)) by [@chaliy](https://github.com/chaliy)
- fix(core): scope tool_search registry introspection by [@chaliy](https://github.com/chaliy)
- fix(ci): enforce msrv in aggregate gate ([#2073](https://github.com/everruns/everruns/pull/2073)) by [@chaliy](https://github.com/chaliy)
- fix(session-files): enforce quotas on copy and CAS writes ([#2068](https://github.com/everruns/everruns/pull/2068)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): preserve stateful OpenAI tool outputs ([#2072](https://github.com/everruns/everruns/pull/2072)) by [@chaliy](https://github.com/chaliy)
- fix(core): abort cpu-bound tool tasks on cancellation ([#2069](https://github.com/everruns/everruns/pull/2069)) by [@chaliy](https://github.com/chaliy)
- fix(capabilities): honor auto tool search threshold ([#2071](https://github.com/everruns/everruns/pull/2071)) by [@chaliy](https://github.com/chaliy)

## [0.8.38] - 2026-06-05

### Highlights

- **Generic `tool_search` capability** - Provider-agnostic deferred tool loading now works on any model (Anthropic, Gemini, and others); MCP server tools are first-class `ToolRegistry` tools across all hosts via `McpProxyTool`/`McpToolInvoker`, so `tool_search`, `openai_tool_search`, and `spawn_background` work transparently with MCP tools ([#2050](https://github.com/everruns/everruns/pull/2050)).
- **Pre-tool-use hook seam** - New `pre_tool_use_hooks` capability seam enables fine-grained tool gating before execution ([#2048](https://github.com/everruns/everruns/pull/2048)).

### What's Changed

- fix(core): emit tool calls when finish chunk carries empty content (EVE-522) ([#2052](https://github.com/everruns/everruns/pull/2052)) by [@chaliy](https://github.com/chaliy)
- fix(core): replay full transcript on stateless Responses gateways ([#2051](https://github.com/everruns/everruns/pull/2051)) by [@chaliy](https://github.com/chaliy)
- feat: generic tool_search + first-class MCP tools across all hosts ([#2050](https://github.com/everruns/everruns/pull/2050)) by [@chaliy](https://github.com/chaliy)
- fix(llm): gate tool_search off on gpt-5.5 family (EVE-521) ([#2049](https://github.com/everruns/everruns/pull/2049)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): add pre_tool_use_hooks seam for tool gating ([#2048](https://github.com/everruns/everruns/pull/2048)) by [@chaliy](https://github.com/chaliy)
- refactor(payments): move Parallel paid capability out of core ([#2047](https://github.com/everruns/everruns/pull/2047)) by [@chaliy](https://github.com/chaliy)
## [0.8.37] - 2026-06-03

### Highlights

- **MCP client in the runtime** - New `everruns-mcp` crate ships a first-class MCP client with stdio transport, wired into the runtime and coding-CLI ([#2045](https://github.com/everruns/everruns/pull/2045)).
- **API keys renamed to personal access tokens** - User-scoped auth credentials are now consistently called "personal access tokens" across the table (`personal_access_tokens`), API (`/v1/auth/personal-access-tokens`), UI (Settings > Personal access tokens), CLI, specs, and docs. Tokens are now prefixed `evr_pat_` instead of `evr_`; existing tokens are invalidated and must be re-created (re-run `everruns login`) ([#2043](https://github.com/everruns/everruns/pull/2043)).
- **Security hardening** - SSRF DNS pinning for MCP server execution (EVE-516), ReDoS hardening for grep-based tool call regex (EVE-517), distributed + per-account rate limiting (EVE-513), and fail-closed LLM key resolution with env fallback removed (EVE-511).
- **Org-level controls** - Feature flags with opt-in UI and API, per-org soft caps on concurrent sessions and active turns (EVE-508), per-org outbound tool-call rate limiting, and concurrency/volume caps for eval runs (EVE-509).
- **User-defined hooks** - Composable bash executor for lifecycle hooks; `user_prompt_submit` and `turn_end` events now available ([#2022](https://github.com/everruns/everruns/pull/2022)).
- **Session file quotas** - Per-file and per-session byte quotas enforced (EVE-510).

### What's Changed

- feat(mcp): MCP client in the runtime (everruns-mcp crate, stdio, coding-CLI) ([#2045](https://github.com/everruns/everruns/pull/2045)) by [@chaliy](https://github.com/chaliy)
- fix(deno): retry connect_sandbox on 404 DEPLOYMENT_NOT_FOUND ([#2044](https://github.com/everruns/everruns/pull/2044)) by [@chaliy](https://github.com/chaliy)
- refactor(auth): rename API keys to personal access tokens ([#2043](https://github.com/everruns/everruns/pull/2043)) by [@chaliy](https://github.com/chaliy)
- feat(seed): materialize DEFAULT_*_API_KEY for single-tenant/dev ([#2042](https://github.com/everruns/everruns/pull/2042)) by [@chaliy](https://github.com/chaliy)
- feat(feature-flags): org-level feature flag opt-in UI and API by [@chaliy](https://github.com/chaliy)
- feat(sessions): add per-org soft cap on concurrent sessions and active turns (EVE-508) by [@chaliy](https://github.com/chaliy)
- docs(user-hooks): add user_prompt_submit and turn_end examples by [@chaliy](https://github.com/chaliy)
- fix(runtime): keep OpenAI tool call/result pairs during history trimming (EVE-519) by [@chaliy](https://github.com/chaliy)
- feat(evals): concurrency and volume caps for eval runs (EVE-509) by [@chaliy](https://github.com/chaliy)
- feat(session-files): enforce per-file and per-session byte quotas (EVE-510) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): wire the four remaining user-hook lifecycle events ([#2032](https://github.com/everruns/everruns/pull/2032)) by [@chaliy](https://github.com/chaliy)
- feat(security): SSRF DNS pinning for MCP server execution (EVE-516) by [@chaliy](https://github.com/chaliy)
- fix(security): harden grep-based tool call regex against ReDoS (EVE-517) by [@chaliy](https://github.com/chaliy)
- feat(e2b,deno): BYO-only sandbox credentials (EVE-505) ([#2033](https://github.com/everruns/everruns/pull/2033)) by [@chaliy](https://github.com/chaliy)
- feat(rate-limit): per-org outbound tool-call rate limiting (TM-TOOL-009) by [@chaliy](https://github.com/chaliy)
- feat(apps): schedule channel rate limits (EVE-507) by [@chaliy](https://github.com/chaliy)
- feat(feature-flags): agent_delegation feature flag (EVE-506) by [@chaliy](https://github.com/chaliy)
- feat(security): distributed + per-account rate limiting (EVE-513) by [@chaliy](https://github.com/chaliy)
- feat(llm): fail-closed key resolution, remove env fallback (EVE-511) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): user-defined hooks via composable bash executor ([#2022](https://github.com/everruns/everruns/pull/2022)) by [@chaliy](https://github.com/chaliy)
- feat(plugin): add production everruns plugin by [@chaliy](https://github.com/chaliy)
- feat(core): class-aware tool execution scheduler for ActAtom ([#2020](https://github.com/everruns/everruns/pull/2020)) by [@chaliy](https://github.com/chaliy)
- feat(ui): smooth chat streaming text by [@chaliy](https://github.com/chaliy)
- test(runtime): end-to-end ActAtom scheduler integration tests ([#2021](https://github.com/everruns/everruns/pull/2021)) by [@chaliy](https://github.com/chaliy)
- fix(openapi): preserve enum refs for schema examples ([#2014](https://github.com/everruns/everruns/pull/2014)) by [@chaliy](https://github.com/chaliy)
- fix(events): correct SSE id cursor and voice event docs ([#2012](https://github.com/everruns/everruns/pull/2012)) by [@chaliy](https://github.com/chaliy)
- fix(api): fail-close llm metadata defaults ([#2008](https://github.com/everruns/everruns/pull/2008)) by [@chaliy](https://github.com/chaliy)
- fix(voice): bridge realtime speech to durable chat by [@chaliy](https://github.com/chaliy)
- fix(ui): hide work log for direct answers by [@chaliy](https://github.com/chaliy)
- fix(mcp): extract JSON from SSE response body on tools fetch by [@chaliy](https://github.com/chaliy)
- fix(core): disable direct egress redirect following by [@chaliy](https://github.com/chaliy)
- fix(api): align session cancel action with command behavior by [@chaliy](https://github.com/chaliy)
- fix(api): delegate allowed_actions from ResourceWithCounts by [@chaliy](https://github.com/chaliy)
- fix(api): correct cancel turn OpenAPI success example by [@chaliy](https://github.com/chaliy)
- fix(core): avoid unwrapping user _raw_output_scalar keys by [@chaliy](https://github.com/chaliy)
- fix(coding-cli): replay reason.item signatures on resume by [@chaliy](https://github.com/chaliy)
- fix(cli): clarify /clear command scope in description by [@chaliy](https://github.com/chaliy)
- fix(plugin): use neutral Codex marketplace label by [@chaliy](https://github.com/chaliy)
- chore(specs): resolve TM-TENANT-008 — GET /v1/users already org-scoped (EVE-515) by [@chaliy](https://github.com/chaliy)
- chore(rust): upgrade toolchain to 1.96 by [@chaliy](https://github.com/chaliy)

## [0.8.36] - 2026-05-29

### Highlights

- **Hypermedia entity actions across resources** - Foundation for entity-level HATEOAS actions ([#1986](https://github.com/everruns/everruns/pull/1986)), now rolled out to Agents, Harnesses, Apps, and Skills ([#1989](https://github.com/everruns/everruns/pull/1989)).
- **MCP traffic governed by EgressService** - MCP client calls now route through the dedicated outbound egress service ([#1993](https://github.com/everruns/everruns/pull/1993)), and MCP execute returns a structured-error envelope ([#1987](https://github.com/everruns/everruns/pull/1987)).
- **OpenAPI extensions and example coverage** - LLM-specific OpenAPI extension foundation (`x-llm-*`) ([#1991](https://github.com/everruns/everruns/pull/1991)), SSE event-type catalog for the session stream ([#1990](https://github.com/everruns/everruns/pull/1990)), per-operation request/response example pairs foundation ([#1992](https://github.com/everruns/everruns/pull/1992)), and field-example coverage 37% → 44% ([#1988](https://github.com/everruns/everruns/pull/1988)).
- **background_execution capability surfaces spawn_background** - Capabilities can now expose `spawn_background` through `background_execution` ([#1996](https://github.com/everruns/everruns/pull/1996)).
- **ERcode persists reasoning artifacts** - Reasoning artifacts are persisted and rendered on session restore ([#1985](https://github.com/everruns/everruns/pull/1985)).

### What's Changed

- fix(ui): route sidebar Profile menu to /settings/profile ([#2001](https://github.com/everruns/everruns/pull/2001)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit 0.7.2 -> 0.8.0 ([#2000](https://github.com/everruns/everruns/pull/2000)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump OTEL 0.32, async-nats 0.49, sqlx 0.9, rusqlite 0.39 ([#1998](https://github.com/everruns/everruns/pull/1998)) by [@chaliy](https://github.com/chaliy)
- feat(core): add scripted llmsim responses by [@chaliy](https://github.com/chaliy)
- fix(ui): interpolate duration in chat turn divider ([#1997](https://github.com/everruns/everruns/pull/1997)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): expose spawn_background via background_execution ([#1996](https://github.com/everruns/everruns/pull/1996)) by [@chaliy](https://github.com/chaliy)
- fix(coding-cli): confine output chmod walk to /outputs subtree ([#1994](https://github.com/everruns/everruns/pull/1994)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump llmsim from 0.3.0 to 0.4.0 ([#1995](https://github.com/everruns/everruns/pull/1995)) by [@chaliy](https://github.com/chaliy)
- docs(api): per-operation request/response example pairs (foundation) ([#1992](https://github.com/everruns/everruns/pull/1992)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): route MCP client traffic through EgressService ([#1993](https://github.com/everruns/everruns/pull/1993)) by [@chaliy](https://github.com/chaliy)
- feat(api): LLM-specific OpenAPI extensions foundation (x-llm-*) ([#1991](https://github.com/everruns/everruns/pull/1991)) by [@chaliy](https://github.com/chaliy)
- docs(api): SSE event-type catalog in OpenAPI (session stream) ([#1990](https://github.com/everruns/everruns/pull/1990)) by [@chaliy](https://github.com/chaliy)
- feat(api): roll out hypermedia entity actions to Agents/Harnesses/Apps/Skills ([#1989](https://github.com/everruns/everruns/pull/1989)) by [@chaliy](https://github.com/chaliy)
- feat(api): structured-error envelope for MCP execute (server-side) ([#1987](https://github.com/everruns/everruns/pull/1987)) by [@chaliy](https://github.com/chaliy)
- docs(api): push field-example coverage 37% → 44% (operator + LLM model wave) ([#1988](https://github.com/everruns/everruns/pull/1988)) by [@chaliy](https://github.com/chaliy)
- feat(api): hypermedia entity actions foundation, sessions pilot ([#1986](https://github.com/everruns/everruns/pull/1986)) by [@chaliy](https://github.com/chaliy)
- feat(ercode): persist and render reasoning artifacts for session restore ([#1985](https://github.com/everruns/everruns/pull/1985)) by [@chaliy](https://github.com/chaliy)

## [0.8.35] - 2026-05-27

### Highlights

- **Outbound egress service** - Core gains a dedicated outbound egress service for governing external network calls from runtime components.
- **Auto output mode for exec tools** - Exec tools default to a smarter `auto` output mode that adapts presentation to result size ([#1961](https://github.com/everruns/everruns/pull/1961)).
- **Security hardening across CI and tokens** - Fork PRs can no longer read Doppler or LLM keys via env ([#1970](https://github.com/everruns/everruns/pull/1970)), the GitHub integration blocks implicit parent-token fallback ([#1966](https://github.com/everruns/everruns/pull/1966)), and the coding CLI tightens session output artifact permissions ([#1967](https://github.com/everruns/everruns/pull/1967)).
- **OpenAPI documentation completeness** - Field-example coverage climbed from 24% to 37% ([#1980](https://github.com/everruns/everruns/pull/1980)) and Reporting/Payment/Voice/list-query schemas reached a 99% description floor ([#1972](https://github.com/everruns/everruns/pull/1972)).

### What's Changed

- chore(deps): bump bashkit to 0.7.2 ([#1982](https://github.com/everruns/everruns/pull/1982)) by [@chaliy](https://github.com/chaliy)
- chore(docs): switch docs app to pnpm isolated linker ([#1953](https://github.com/everruns/everruns/pull/1953)) by [@chaliy](https://github.com/chaliy)
- fix(core): harden edit_file placeholders by [@chaliy](https://github.com/chaliy)
- docs(api): field-example coverage 24% -> 37% (grand finale) ([#1980](https://github.com/everruns/everruns/pull/1980)) by [@chaliy](https://github.com/chaliy)
- docs(api): describe Reporting/Payment/Voice/list-query schemas; floor 99% ([#1972](https://github.com/everruns/everruns/pull/1972)) by [@chaliy](https://github.com/chaliy)
- fix(core): type-dispatch Event and EventRequest deserialization ([#1979](https://github.com/everruns/everruns/pull/1979)) by [@chaliy](https://github.com/chaliy)
- fix(core): cap oversized native tool images ([#1976](https://github.com/everruns/everruns/pull/1976)) by [@chaliy](https://github.com/chaliy)
- fix(container-sandbox): persist raw output in auto success ([#1977](https://github.com/everruns/everruns/pull/1977)) by [@chaliy](https://github.com/chaliy)
- fix(api): correct schedule execution status example ([#1968](https://github.com/everruns/everruns/pull/1968)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove deleted .npmrc from Docker build inputs ([#1978](https://github.com/everruns/everruns/pull/1978)) by [@chaliy](https://github.com/chaliy)
- feat(core): add outbound egress service by [@chaliy](https://github.com/chaliy)
- docs: add physical-architecture page covering deployable components ([#1973](https://github.com/everruns/everruns/pull/1973)) by [@chaliy](https://github.com/chaliy)
- chore(skills): mark internal repo skills by [@chaliy](https://github.com/chaliy)
- fix(ci): stop fork PRs from reading Doppler + LLM keys via env ([#1970](https://github.com/everruns/everruns/pull/1970)) by [@chaliy](https://github.com/chaliy)
- docs(api): describe Voice/Report/GitDiff fields; floor 92% ([#1965](https://github.com/everruns/everruns/pull/1965)) by [@chaliy](https://github.com/chaliy)
- docs: remove internal spec references from public docs ([#1969](https://github.com/everruns/everruns/pull/1969)) by [@chaliy](https://github.com/chaliy)
- chore(deps): enforce pnpm release age floor by [@chaliy](https://github.com/chaliy)
- fix(coding-cli): secure session output artifact permissions ([#1967](https://github.com/everruns/everruns/pull/1967)) by [@chaliy](https://github.com/chaliy)
- fix(github): block implicit parent token fallback ([#1966](https://github.com/everruns/everruns/pull/1966)) by [@chaliy](https://github.com/chaliy)
- ci(release): use homebrew tap token by [@chaliy](https://github.com/chaliy)
- feat(api): examples on payments, reports, voice, misc; floor 24% ([#1958](https://github.com/everruns/everruns/pull/1958)) by [@chaliy](https://github.com/chaliy)
- fix(tests): make Daytona /sandbox listing assertion best-effort ([#1963](https://github.com/everruns/everruns/pull/1963)) by [@chaliy](https://github.com/chaliy)
- fix(tests): tolerate Daytona /sandbox pagination shape ([#1962](https://github.com/everruns/everruns/pull/1962)) by [@chaliy](https://github.com/chaliy)
- feat(tools): add auto output mode and make it default for exec ([#1961](https://github.com/everruns/everruns/pull/1961)) by [@chaliy](https://github.com/chaliy)
- fix(llm): avoid mixing previous_response_id with full transcript ([#1960](https://github.com/everruns/everruns/pull/1960)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump starlight-openapi from 0.24.0 to 0.25.3 in /apps/docs ([#1937](https://github.com/everruns/everruns/pull/1937)) by @dependabot
- chore(deps-dev): bump typescript from 5.9.3 to 6.0.3 in /apps/ui ([#1940](https://github.com/everruns/everruns/pull/1940)) by @dependabot
- chore(deps-dev): bump @ag-ui/core from 0.0.45 to 0.0.53 in /apps/ui ([#1938](https://github.com/everruns/everruns/pull/1938)) by @dependabot
- chore(deps): bump astro from 6.3.6 to 6.3.7 in /apps/docs ([#1936](https://github.com/everruns/everruns/pull/1936)) by @dependabot
- chore(deps-dev): bump oxfmt from 0.48.0 to 0.51.0 in /apps/ui ([#1939](https://github.com/everruns/everruns/pull/1939)) by @dependabot
- fix(llm): stabilize prompt cache requests by [@chaliy](https://github.com/chaliy)
- chore(examples): upgrade ercode similar dependency by [@chaliy](https://github.com/chaliy)

## [0.8.34] - 2026-05-24

### Highlights

- **Coding-cli supports OpenRouter and Ollama** - The embedded coding CLI now talks to OpenRouter and Ollama in addition to the existing providers, broadening local and BYO-model setups.
- **Capability-provided slash commands in the embedded CLI** - Capabilities can register their own slash commands inside the embedded coding CLI ([#1903](https://github.com/everruns/everruns/pull/1903)).
- **Fingerprint-based loop detection** - Runtime now detects repeating-output loops via fingerprints and breaks them automatically.
- **Stale tool result masking for cost control** - Compaction masks stale tool results so long sessions stay within budget without losing recent context.
- **GitHub Scout blueprint** - New built-in GitHub Scout blueprint plus a fallback to the parent session token when the scout runs ([#1951](https://github.com/everruns/everruns/pull/1951)).
- **Hypermedia pagination links** - Paginated API responses now include `next_url` / `prev_url` for HATEOAS-style navigation ([#1889](https://github.com/everruns/everruns/pull/1889)).
- **OpenAPI examples expansion** - Examples and field descriptions added across Create*/Update* schemas, Schedules, A2A channel, volume sources, Memory + Knowledge clusters, and file/git/durable/tool-results endpoints; field-example floor ratcheted from 15% to 21% ([#1904](https://github.com/everruns/everruns/pull/1904), [#1915](https://github.com/everruns/everruns/pull/1915), [#1923](https://github.com/everruns/everruns/pull/1923), [#1949](https://github.com/everruns/everruns/pull/1949), [#1952](https://github.com/everruns/everruns/pull/1952)).

### What's Changed

- feat(api): examples on file ops, git, durable, tool-results; floor 21% ([#1952](https://github.com/everruns/everruns/pull/1952)) by [@chaliy](https://github.com/chaliy)
- chore(ui): adopt Turbopack and drop hoisted-linker custom ([#1950](https://github.com/everruns/everruns/pull/1950)) by [@chaliy](https://github.com/chaliy)
- fix(github): fallback to parent session token for scout ([#1951](https://github.com/everruns/everruns/pull/1951)) by [@chaliy](https://github.com/chaliy)
- fix(ui): clean up jsx-a11y and react lint warnings ([#1955](https://github.com/everruns/everruns/pull/1955)) by [@chaliy](https://github.com/chaliy)
- fix(ci): restore docker build triggers for rust inputs ([#1933](https://github.com/everruns/everruns/pull/1933)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): preserve CAS semantics in approval-gated writes ([#1930](https://github.com/everruns/everruns/pull/1930)) by [@chaliy](https://github.com/chaliy)
- fix(coding-cli): bound write_todos transcript rendering ([#1932](https://github.com/everruns/everruns/pull/1932)) by [@chaliy](https://github.com/chaliy)
- fix(coding-cli): redact credentials in git remote context ([#1931](https://github.com/everruns/everruns/pull/1931)) by [@chaliy](https://github.com/chaliy)
- fix(core): bound infinity candidate load with max cap ([#1929](https://github.com/everruns/everruns/pull/1929)) by [@chaliy](https://github.com/chaliy)
- fix(core): tighten token-efficient tool outputs ([#1954](https://github.com/everruns/everruns/pull/1954)) by [@chaliy](https://github.com/chaliy)
- feat(events): persist opaque assistant reasoning items ([#1948](https://github.com/everruns/everruns/pull/1948)) by [@chaliy](https://github.com/chaliy)
- feat(api): examples on Memory + Knowledge clusters; floor 19% ([#1949](https://github.com/everruns/everruns/pull/1949)) by [@chaliy](https://github.com/chaliy)
- feat(ercode): store session artifacts in folders by [@chaliy](https://github.com/chaliy)
- fix(core): keep model view masking capability-owned ([#1945](https://github.com/everruns/everruns/pull/1945)) by [@chaliy](https://github.com/chaliy)
- feat(coding-cli): support OpenRouter and Ollama by [@chaliy](https://github.com/chaliy)
- feat(context): attribute session usage sources by [@chaliy](https://github.com/chaliy)
- feat(core): bound prompt tool output by default ([#1943](https://github.com/everruns/everruns/pull/1943)) by [@chaliy](https://github.com/chaliy)
- feat(core): add fingerprint loop detection by [@chaliy](https://github.com/chaliy)
- fix(cli): group consecutive tool output rows by [@chaliy](https://github.com/chaliy)
- fix(coding-cli): support multiline TUI input by [@chaliy](https://github.com/chaliy)
- chore(ui,docs): adopt pnpm for UI dev across all environments ([#1927](https://github.com/everruns/everruns/pull/1927)) by [@chaliy](https://github.com/chaliy)
- feat(compaction): mask stale tool results for cost control by [@chaliy](https://github.com/chaliy)
- feat(core): add utility llm service by [@chaliy](https://github.com/chaliy)
- feat(api): examples on Schedules, A2A channel, volume sources; floor 17% ([#1923](https://github.com/everruns/everruns/pull/1923)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): avoid lossy in-process org id folding ([#1924](https://github.com/everruns/everruns/pull/1924)) by [@chaliy](https://github.com/chaliy)
- fix(agents): bound automatic snapshots by [@chaliy](https://github.com/chaliy)
- feat(github): add github scout blueprint by [@chaliy](https://github.com/chaliy)
- perf(prompts): trim remaining capability prompts by [@chaliy](https://github.com/chaliy)
- docs(crates): prepare published packages ([#1919](https://github.com/everruns/everruns/pull/1919)) by [@chaliy](https://github.com/chaliy)
- fix(agent-handoff): require explicit target harness for child session ([#1921](https://github.com/everruns/everruns/pull/1921)) by [@chaliy](https://github.com/chaliy)
- perf(prompts): trim hot capability and harness prompts ([#1913](https://github.com/everruns/everruns/pull/1913)) by [@chaliy](https://github.com/chaliy)
- feat(api): examples on Update* request schemas; status enums; floor 15% ([#1915](https://github.com/everruns/everruns/pull/1915)) by [@chaliy](https://github.com/chaliy)
- docs(capabilities): order overview first by [@chaliy](https://github.com/chaliy)
- feat(events): summarize completed turns ([#1918](https://github.com/everruns/everruns/pull/1918)) by [@chaliy](https://github.com/chaliy)
- fix(events): persist llm generation events ([#1917](https://github.com/everruns/everruns/pull/1917)) by [@chaliy](https://github.com/chaliy)
- feat(ercode): inject environment context by [@chaliy](https://github.com/chaliy)
- chore(deps): bump distroless/cc-debian12 from `e2d29ae` to `bd2899c` in /crates/server ([#1900](https://github.com/everruns/everruns/pull/1900)) by [@dependabot](https://github.com/dependabot)
- fix(cli): hide assistant thinking in session logs by [@chaliy](https://github.com/chaliy)
- fix(runtime): derive in-process org id from session org ([#1890](https://github.com/everruns/everruns/pull/1890)) by [@chaliy](https://github.com/chaliy)
- fix(core): trim infinity context by token budget by [@chaliy](https://github.com/chaliy)
- ci: filter postgres integration tests by [@chaliy](https://github.com/chaliy)
- feat(api): examples on high-traffic Create*/Update* schemas; field-example gate ([#1904](https://github.com/everruns/everruns/pull/1904)) by [@chaliy](https://github.com/chaliy)
- feat(coding-cli): persist bash output by [@chaliy](https://github.com/chaliy)
- fix(coding-cli): tighten todo rendering by [@chaliy](https://github.com/chaliy)
- chore(deps): bump distroless/cc-debian12 from `e2d29ae` to `bd2899c` in /crates/worker ([#1901](https://github.com/everruns/everruns/pull/1901)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump distroless/cc-debian12 from `e2d29ae` to `bd2899c` in /docker ([#1902](https://github.com/everruns/everruns/pull/1902)) by [@dependabot](https://github.com/dependabot)
- refactor(examples): move coding CLI capabilities by [@chaliy](https://github.com/chaliy)
- refactor(coding-cli): split runtime wiring result by [@chaliy](https://github.com/chaliy)
- chore(docs): slim agent instructions by [@chaliy](https://github.com/chaliy)
- feat(coding-cli): improve turn progress rendering by [@chaliy](https://github.com/chaliy)
- feat(core,runtime,examples): capability-provided slash commands in the embedded CLI ([#1903](https://github.com/everruns/everruns/pull/1903)) by [@chaliy](https://github.com/chaliy)
- test(api): count utoipa oneOf-nested descriptions; ratchet field floor to 85% ([#1898](https://github.com/everruns/everruns/pull/1898)) by [@chaliy](https://github.com/chaliy)
- feat(coding-cli): show live turn progress by [@chaliy](https://github.com/chaliy)
- feat(api): hypermedia next_url / prev_url on paginated responses ([#1889](https://github.com/everruns/everruns/pull/1889)) by [@chaliy](https://github.com/chaliy)
- feat(examples): coding-cli — seed event collector on resume ([#1896](https://github.com/everruns/everruns/pull/1896)) by [@chaliy](https://github.com/chaliy)
- ci: bump actions/checkout to v5 (Node 24) ([#1893](https://github.com/everruns/everruns/pull/1893)) by [@chaliy](https://github.com/chaliy)
- feat(runtime): SingleSessionBuilder::session_id setter ([#1894](https://github.com/everruns/everruns/pull/1894)) by [@chaliy](https://github.com/chaliy)
- ci(publish-crates): allow manual dispatch + retry on rate limit ([#1895](https://github.com/everruns/everruns/pull/1895)) by [@chaliy](https://github.com/chaliy)

## [0.8.33] - 2026-05-19

### What's Changed

- chore(release): align `crates/core/Cargo.toml` path-dep version pins (`everruns-config`, `everruns-openui`, `everruns-a2ui`) with the workspace version so the crates-publish workflow accepts the release tag. Add `scripts/sync-publish-pin-versions.py` helper and wire it into the prepare-release flow so future releases stay in sync. By [@chaliy](https://github.com/chaliy)

## [0.8.32] - 2026-05-19

### Highlights

- **Reporting product surface** - Completes the async reporting subsystem with finalized analytics, saved reports, and export flows.
- **Agent versions with automatic draft snapshots** - Immutable agent configuration snapshots are now captured automatically as drafts to enable audit, rollback, forks, and pinned App deployments.
- **RFC 9457 Problem Details API errors** - HTTP error responses now follow RFC 9457 with structured `CommandError` extensions ([#1834](https://github.com/everruns/everruns/pull/1834)).
- **Coding-cli example** - New TUI coding agent example built on `everruns-runtime` with JSONL session log, `--session` resume, and proper harness system prompt ([#1839](https://github.com/everruns/everruns/pull/1839), [#1870](https://github.com/everruns/everruns/pull/1870), [#1871](https://github.com/everruns/everruns/pull/1871)).
- **Runtime FileSystem policy decorators** - Filesystem access in the runtime now ships with composable policy decorators for ACL enforcement and pluggable real-disk `SessionFileStore` (EVE-478) ([#1857](https://github.com/everruns/everruns/pull/1857), [#1886](https://github.com/everruns/everruns/pull/1886)).
- **OpenAPI surface expansion** - Health, agent versions, skills, schedules ([#1873](https://github.com/everruns/everruns/pull/1873)), and payments/LLM/durable field descriptions ([#1851](https://github.com/everruns/everruns/pull/1851)) are now documented in the OpenAPI spec.

### What's Changed

- feat(examples): coding-cli — JSONL session log + --session resume ([#1871](https://github.com/everruns/everruns/pull/1871)) by [@chaliy](https://github.com/chaliy)
- feat(examples): coding-cli — proper system prompt for the harness ([#1870](https://github.com/everruns/everruns/pull/1870)) by [@chaliy](https://github.com/chaliy)
- chore(ci): add affected CI opt-out labels ([#1887](https://github.com/everruns/everruns/pull/1887)) by [@chaliy](https://github.com/chaliy)
- chore(test-cases): ignore manual test results by [@chaliy](https://github.com/chaliy)
- feat(runtime): ship FileSystem policy decorators (EVE-478) ([#1886](https://github.com/everruns/everruns/pull/1886)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): reject symlink workspace paths ([#1876](https://github.com/everruns/everruns/pull/1876)) by [@chaliy](https://github.com/chaliy)
- fix(core): pin fetchkit to 0.2.0 to enforce egress ACL ([#1881](https://github.com/everruns/everruns/pull/1881)) by [@chaliy](https://github.com/chaliy)
- fix(server): harden app run history window parsing ([#1878](https://github.com/everruns/everruns/pull/1878)) by [@chaliy](https://github.com/chaliy)
- fix(openai): cap prompt cache key length by [@chaliy](https://github.com/chaliy)
- fix(runtime): preserve ACLs in single-session builder ([#1877](https://github.com/everruns/everruns/pull/1877)) by [@chaliy](https://github.com/chaliy)
- chore(deps): remove unused integration dependencies by [@chaliy](https://github.com/chaliy)
- feat(agents): add authenticated agent handoff by [@chaliy](https://github.com/chaliy)
- ci: narrow docker build trigger by [@chaliy](https://github.com/chaliy)
- refactor(runtime): resolve filesystem from platform by [@chaliy](https://github.com/chaliy)
- feat(openapi): health + agent versions + skills + schedules ([#1873](https://github.com/everruns/everruns/pull/1873)) by [@chaliy](https://github.com/chaliy)
- refactor(runtime): InProcessRuntime drives turns via host activity functions ([#1874](https://github.com/everruns/everruns/pull/1874)) by [@chaliy](https://github.com/chaliy)
- fix(ci): harden crates publish ref validation by [@chaliy](https://github.com/chaliy)
- feat(coding-cli): add model command suggestions by [@chaliy](https://github.com/chaliy)
- chore(release): publish provider crates by [@chaliy](https://github.com/chaliy)
- refactor(runtime): drop store shim wrappers, add EventBus + in_memory() ([#1872](https://github.com/everruns/everruns/pull/1872)) by [@chaliy](https://github.com/chaliy)
- feat(openapi): payments + LLM + durable field descriptions ([#1851](https://github.com/everruns/everruns/pull/1851)) by [@chaliy](https://github.com/chaliy)
- feat(api): RFC 9457 Problem Details + CommandError extensions ([#1834](https://github.com/everruns/everruns/pull/1834)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump fetchkit to 0.3.0 ([#1865](https://github.com/everruns/everruns/pull/1865)) by [@chaliy](https://github.com/chaliy)
- feat(examples): add coding-cli — TUI coding agent on everruns-runtime ([#1839](https://github.com/everruns/everruns/pull/1839)) by [@chaliy](https://github.com/chaliy)
- feat(agents): add automatic draft snapshots by [@chaliy](https://github.com/chaliy)
- chore(deps): bump brace-expansion from 5.0.5 to 5.0.6 in /.deepsec ([#1864](https://github.com/everruns/everruns/pull/1864)) by [@dependabot](https://github.com/dependabot)
- refactor(runtime): add session filesystem factory by [@chaliy](https://github.com/chaliy)
- feat(core): configure agent instruction files by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit to 0.6.0 by [@chaliy](https://github.com/chaliy)
- feat(runtime): add embedder builders by [@chaliy](https://github.com/chaliy)
- feat(runtime): pluggable real-disk SessionFileStore + capability examples ([#1857](https://github.com/everruns/everruns/pull/1857)) by [@chaliy](https://github.com/chaliy)
- chore(release): publish public crates by [@chaliy](https://github.com/chaliy)
- fix(fcp): resume sessions by cookie id ([#1840](https://github.com/everruns/everruns/pull/1840)) by [@chaliy](https://github.com/chaliy)
- fix(apps): add app run history endpoint by [@chaliy](https://github.com/chaliy)
- fix(a2a): bind signing HMAC to app channel scope ([#1830](https://github.com/everruns/everruns/pull/1830)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump typescript to 6 in apps/docs ([#1855](https://github.com/everruns/everruns/pull/1855)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump marked to 18 ([#1854](https://github.com/everruns/everruns/pull/1854)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump lucide-react to 1.16 ([#1853](https://github.com/everruns/everruns/pull/1853)) by [@chaliy](https://github.com/chaliy)
- chore(specs): remove dash-gap-analysis.md ([#1852](https://github.com/everruns/everruns/pull/1852)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump tokio-tungstenite to 0.29 ([#1847](https://github.com/everruns/everruns/pull/1847)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump @openuidev/react-{lang,ui} to 0.2 / 0.11 ([#1850](https://github.com/everruns/everruns/pull/1850)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump governor to 0.10 ([#1848](https://github.com/everruns/everruns/pull/1848)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump rstest to 0.26 ([#1845](https://github.com/everruns/everruns/pull/1845)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump async-nats to 0.48 ([#1844](https://github.com/everruns/everruns/pull/1844)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump a2a stack to 0.3 ([#1842](https://github.com/everruns/everruns/pull/1842)) by [@chaliy](https://github.com/chaliy)
- chore(deps): refresh Cargo.lock within semver ([#1836](https://github.com/everruns/everruns/pull/1836)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump @astrojs/starlight to 0.39.2 ([#1837](https://github.com/everruns/everruns/pull/1837)) by [@chaliy](https://github.com/chaliy)
- chore: index 6 missing specs in AGENTS.md ([#1838](https://github.com/everruns/everruns/pull/1838)) by [@chaliy](https://github.com/chaliy)
- chore(deps): override @anthropic-ai/sdk to 0.91.1+ in .deepsec ([#1835](https://github.com/everruns/everruns/pull/1835)) by [@chaliy](https://github.com/chaliy)
- feat(reporting): complete reporting product surface by [@chaliy](https://github.com/chaliy)
- fix(ui): standardize organization label by [@chaliy](https://github.com/chaliy)
- fix(memory): wire memory store for grpc workers by [@chaliy](https://github.com/chaliy)
- chore(specs): add maintenance completeness checks by [@chaliy](https://github.com/chaliy)
- docs(railway): update release template guidance by [@chaliy](https://github.com/chaliy)
- feat(ui): add provider model counts and edit page by [@chaliy](https://github.com/chaliy)

## [0.8.31] - 2026-05-17

### Highlights

- **Free Communication Protocol (FCP) app channel** - New text-first HTTP inbound channel for App invocation alongside AG-UI and A2A ([#1827](https://github.com/everruns/everruns/pull/1827)).
- **A2A HMAC request signing** - Opt-in HMAC request signing on outbound A2A delegation guards against replay attacks ([#1826](https://github.com/everruns/everruns/pull/1826)).

### What's Changed

- fix(reporting): escape LF-prefixed CSV formulas by [@chaliy](https://github.com/chaliy)
- feat(fcp): Free Communication Protocol app channel ([#1827](https://github.com/everruns/everruns/pull/1827)) by [@chaliy](https://github.com/chaliy)
- fix(ui): default AG-UI channels to generated token ([#1828](https://github.com/everruns/everruns/pull/1828)) by [@chaliy](https://github.com/chaliy)
- feat(a2a): opt-in HMAC request signing for replay protection ([#1826](https://github.com/everruns/everruns/pull/1826)) by [@chaliy](https://github.com/chaliy)
- refactor(config): simplify deployment env vars by [@chaliy](https://github.com/chaliy)
- docs: restructure documentation along Diataxis quadrants ([#1824](https://github.com/everruns/everruns/pull/1824)) by [@chaliy](https://github.com/chaliy)
- fix(core): classify OpenAI insufficient_quota as provider_misconfigured ([#1819](https://github.com/everruns/everruns/pull/1819)) by [@chaliy](https://github.com/chaliy)
- fix(server): block DNS-rebinding SSRF in endpoint auth ([#1820](https://github.com/everruns/everruns/pull/1820)) by [@chaliy](https://github.com/chaliy)
- fix(session-files): enforce readonly ancestor writes ([#1821](https://github.com/everruns/everruns/pull/1821)) by [@chaliy](https://github.com/chaliy)
- fix(reporting): scope projector runs to caller org ([#1822](https://github.com/everruns/everruns/pull/1822)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): align discover output schema with response ([#1823](https://github.com/everruns/everruns/pull/1823)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump node from 25-alpine to 26-alpine in /apps/ui ([#1817](https://github.com/everruns/everruns/pull/1817)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump the npm_and_yarn group across 2 directories with 2 updates ([#1818](https://github.com/everruns/everruns/pull/1818)) by [@dependabot](https://github.com/dependabot)
- fix(reporting): make outbox enqueue best-effort on event/session/llm writes ([#1816](https://github.com/everruns/everruns/pull/1816)) by [@chaliy](https://github.com/chaliy)
- docs(readme): rewrite to reflect current platform scope ([#1808](https://github.com/everruns/everruns/pull/1808)) by [@chaliy](https://github.com/chaliy)

## [0.8.30] - 2026-05-11

### Highlights

- **Shared App endpoint auth framework** - App-published endpoints (AG-UI, A2A, webhook) now share a unified inbound auth framework with OIDC/JWT, OAuth2 introspection, HTTP Basic, and mTLS ([#1810](https://github.com/everruns/everruns/pull/1810)).
- **App channel management redesign** - Apps now ship redesigned channel management with publish guards and aligned schedule channel tools.
- **Async reporting foundation** - New async reporting subsystem with capability usage analytics, saved reports, and exports.
- **Source-backed volume sync** - Source-backed volumes can now sync their files and expose source sync controls so agents can reason about and refresh provenance.
- **A2A capability** - Outbound A2A agent card preview in the UI plus per-channel rate limiting at parity with AG-UI ([#1800](https://github.com/everruns/everruns/pull/1800)).
- **Session feature flags in CLI** - CLI now supports per-session feature flag overrides ([#1802](https://github.com/everruns/everruns/pull/1802)).

### What's Changed

- feat(deploy): add Railway template ingress scaffold by [@chaliy](https://github.com/chaliy)
- feat(apps): add endpoint auth for app channels by [@chaliy](https://github.com/chaliy)
- fix(migrations): restore sequential numbering by [@chaliy](https://github.com/chaliy)
- feat(apps): redesign app channel management by [@chaliy](https://github.com/chaliy)
- feat(reporting): add saved reports and exports by [@chaliy](https://github.com/chaliy)
- feat(reporting): add capability usage analytics by [@chaliy](https://github.com/chaliy)
- docs(specs): add shared App endpoint auth framework ([#1810](https://github.com/everruns/everruns/pull/1810)) by [@chaliy](https://github.com/chaliy)
- feat(cli): support session feature flags ([#1802](https://github.com/everruns/everruns/pull/1802)) by [@chaliy](https://github.com/chaliy)
- fix(ui): fetch A2A agent card preview by [@chaliy](https://github.com/chaliy)
- feat(ui): preview A2A agent cards by [@chaliy](https://github.com/chaliy)
- feat(settings): add organization settings groups by [@chaliy](https://github.com/chaliy)
- chore(deps): bump everruns-sdk to 0.1.9 by [@chaliy](https://github.com/chaliy)
- feat(a2a): per-channel rate limit (parity with AG-UI) ([#1800](https://github.com/everruns/everruns/pull/1800)) by [@chaliy](https://github.com/chaliy)
- fix(memory): enforce default-store invariant in storage update ([#1775](https://github.com/everruns/everruns/pull/1775)) by [@chaliy](https://github.com/chaliy)
- chore(apps): drop unused bare app_id from invocation message metadata ([#1797](https://github.com/everruns/everruns/pull/1797)) by [@chaliy](https://github.com/chaliy)
- fix(apps): align schedule channel tools by [@chaliy](https://github.com/chaliy)
- fix(core): harden email recipient validation ([#1780](https://github.com/everruns/everruns/pull/1780)) by [@chaliy](https://github.com/chaliy)
- fix(volumes): block internal git source URLs ([#1781](https://github.com/everruns/everruns/pull/1781)) by [@chaliy](https://github.com/chaliy)
- feat(api): add utoipa annotations to A2A admin endpoints ([#1795](https://github.com/everruns/everruns/pull/1795)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): harden oauth refresh rotation ([#1788](https://github.com/everruns/everruns/pull/1788)) by [@chaliy](https://github.com/chaliy)
- fix(cursor): verify Valkey tarball integrity ([#1778](https://github.com/everruns/everruns/pull/1778)) by [@chaliy](https://github.com/chaliy)
- docs(specs): document app-channel session ownership invariant ([#1794](https://github.com/everruns/everruns/pull/1794)) by [@chaliy](https://github.com/chaliy)
- fix(apps): require channel before publish by [@chaliy](https://github.com/chaliy)
- feat(volumes): add source sync controls by [@chaliy](https://github.com/chaliy)
- feat(models): allow editing model provider by [@chaliy](https://github.com/chaliy)
- fix(apps): remove experimental gate by [@chaliy](https://github.com/chaliy)
- feat(reporting): build async reporting foundation by [@chaliy](https://github.com/chaliy)
- fix(ui): handle legacy capability configs by [@chaliy](https://github.com/chaliy)
- feat(ui): add full-page skill view by [@chaliy](https://github.com/chaliy)
- fix(memory): resolve configured/default persistent memory store (EVE-459) ([#1783](https://github.com/everruns/everruns/pull/1783)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): hide HTTP metadata from discovery by [@chaliy](https://github.com/chaliy)
- fix(apps): accept five-field schedule cron by [@chaliy](https://github.com/chaliy)
- feat(volumes): sync source-backed volume files by [@chaliy](https://github.com/chaliy)
- chore(skills): refresh agent-browser skill (observability dashboard) ([#1777](https://github.com/everruns/everruns/pull/1777)) by [@chaliy](https://github.com/chaliy)

## [0.8.29] - 2026-05-08

### Highlights

- **Realtime voice sessions** - New voice capability allows sessions to interact via realtime voice with hardened authorization on tool execution ([#1767](https://github.com/everruns/everruns/pull/1767)).
- **Skills discovery** - Skills page now ships search, view dialog, and usage counts so operators can find and adopt skills faster ([#1751](https://github.com/everruns/everruns/pull/1751)).
- **Memory store management** - Memory stores can now be renamed and toggled as default through a new PATCH endpoint ([#1696](https://github.com/everruns/everruns/pull/1696)), with a redesigned memory stores page UX ([#1750](https://github.com/everruns/everruns/pull/1750)).
- **Source-backed volumes** - Workspace volumes now carry source-backed metadata so agents can reason about volume provenance.
- **Cursor host in everruns-dev plugin** - The everruns-dev plugin now supports Cursor as a host alongside Claude Code and Codex ([#1754](https://github.com/everruns/everruns/pull/1754)).
- **Auth hardening** - Generic login errors hide credential validity ([#1763](https://github.com/everruns/everruns/pull/1763)), registration enforces password minimums ([#1762](https://github.com/everruns/everruns/pull/1762)), refresh token rotation is now atomic ([#1761](https://github.com/everruns/everruns/pull/1761)), and Google OAuth requires `email_verified` plus an allowed domain ([#1759](https://github.com/everruns/everruns/pull/1759)).

### What's Changed

- feat(volumes): add source-backed volume metadata by [@chaliy](https://github.com/chaliy)
- fix(cursor): make cloud Dockerfile build with Valkey on amd64 ([#1773](https://github.com/everruns/everruns/pull/1773)) by [@chaliy](https://github.com/chaliy)
- fix(skills): hide deleted skills from usage and content ([#1770](https://github.com/everruns/everruns/pull/1770)) by [@chaliy](https://github.com/chaliy)
- feat(core): add system email sender by [@chaliy](https://github.com/chaliy)
- test(apps): pin shared session reuse by [@chaliy](https://github.com/chaliy)
- fix(voice): disable unauthorized realtime tool execution ([#1767](https://github.com/everruns/everruns/pull/1767)) by [@chaliy](https://github.com/chaliy)
- feat(memory): add PATCH endpoint to rename memory store and toggle default ([#1696](https://github.com/everruns/everruns/pull/1696)) by [@chaliy](https://github.com/chaliy)
- fix(apps): audit app-channel invocations by [@chaliy](https://github.com/chaliy)
- fix(server): resolve org for volume IDs ([#1734](https://github.com/everruns/everruns/pull/1734)) by [@chaliy](https://github.com/chaliy)
- fix(cloud-agent): verify doppler tarball checksum in Dockerfile ([#1765](https://github.com/everruns/everruns/pull/1765)) by [@chaliy](https://github.com/chaliy)
- fix(llm-models): enforce enabled flag in model resolution paths ([#1730](https://github.com/everruns/everruns/pull/1730)) by [@chaliy](https://github.com/chaliy)
- fix(agents): enforce high-risk checks on version activation ([#1749](https://github.com/everruns/everruns/pull/1749)) by [@chaliy](https://github.com/chaliy)
- fix(server): avoid double-applying message query window ([#1746](https://github.com/everruns/everruns/pull/1746)) by [@chaliy](https://github.com/chaliy)
- fix(server): bound harness usage count fan-out ([#1740](https://github.com/everruns/everruns/pull/1740)) by [@chaliy](https://github.com/chaliy)
- fix(ui): hide raw chat failure diagnostics ([#1743](https://github.com/everruns/everruns/pull/1743)) by [@chaliy](https://github.com/chaliy)
- fix(a2a): align stream taskId with session task identity ([#1745](https://github.com/everruns/everruns/pull/1745)) by [@chaliy](https://github.com/chaliy)
- fix(server): bound in-memory AG-UI limiter cache per app ([#1742](https://github.com/everruns/everruns/pull/1742)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): block scoped preview commands from read-only query ([#1741](https://github.com/everruns/everruns/pull/1741)) by [@chaliy](https://github.com/chaliy)
- fix(plugin): shorten everruns dev default prompt ([#1766](https://github.com/everruns/everruns/pull/1766)) by [@chaliy](https://github.com/chaliy)
- fix(server): map domain anyhow::bail! cases to typed 4xx errors ([#1764](https://github.com/everruns/everruns/pull/1764)) by [@chaliy](https://github.com/chaliy)
- fix(auth): use generic login errors for credential failures ([#1763](https://github.com/everruns/everruns/pull/1763)) by [@chaliy](https://github.com/chaliy)
- fix(auth): enforce password minimum on registration API ([#1762](https://github.com/everruns/everruns/pull/1762)) by [@chaliy](https://github.com/chaliy)
- fix(server): authorize AG-UI before parsing JSON body ([#1755](https://github.com/everruns/everruns/pull/1755)) by [@chaliy](https://github.com/chaliy)
- fix(core): strip human_intent from client-side tool calls ([#1756](https://github.com/everruns/everruns/pull/1756)) by [@chaliy](https://github.com/chaliy)
- feat(organizations): add resolve_org command for entity-id lookup ([#1758](https://github.com/everruns/everruns/pull/1758)) by [@chaliy](https://github.com/chaliy)
- fix(events): bound q filter for list_events ([#1737](https://github.com/everruns/everruns/pull/1737)) by [@chaliy](https://github.com/chaliy)
- fix(core): avoid utf8 panic in prompt canary truncation ([#1744](https://github.com/everruns/everruns/pull/1744)) by [@chaliy](https://github.com/chaliy)
- fix(auth): make refresh token rotation atomic ([#1761](https://github.com/everruns/everruns/pull/1761)) by [@chaliy](https://github.com/chaliy)
- fix(ui): restrict MCP card resources to ui://everruns ([#1736](https://github.com/everruns/everruns/pull/1736)) by [@chaliy](https://github.com/chaliy)
- fix(durable): direct workflow lookup for detail and SSE ([#1760](https://github.com/everruns/everruns/pull/1760)) by [@chaliy](https://github.com/chaliy)
- feat(skills): add search, view dialog, and usage counts ([#1751](https://github.com/everruns/everruns/pull/1751)) by [@chaliy](https://github.com/chaliy)
- fix(auth): enforce Google OAuth email_verified and allowed-domain ([#1759](https://github.com/everruns/everruns/pull/1759)) by [@chaliy](https://github.com/chaliy)
- chore(skills): upgrade agent-browser skill to discovery stub ([#1757](https://github.com/everruns/everruns/pull/1757)) by [@chaliy](https://github.com/chaliy)
- feat(plugin): add cursor host to everruns-dev plugin ([#1754](https://github.com/everruns/everruns/pull/1754)) by [@chaliy](https://github.com/chaliy)
- chore(cloud-agent): add repo environment setup ([#1753](https://github.com/everruns/everruns/pull/1753)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): count card sessions by internal agent id ([#1733](https://github.com/everruns/everruns/pull/1733)) by [@chaliy](https://github.com/chaliy)
- fix(ui): handle null workspace volume configs ([#1731](https://github.com/everruns/everruns/pull/1731)) by [@chaliy](https://github.com/chaliy)
- fix(memory): redesign memory stores page UX ([#1750](https://github.com/everruns/everruns/pull/1750)) by [@chaliy](https://github.com/chaliy)
- chore(plugin): sync everruns-dev claude manifest with codex ([#1752](https://github.com/everruns/everruns/pull/1752)) by [@chaliy](https://github.com/chaliy)
- fix(memory): honor capability store config in memory tools ([#1729](https://github.com/everruns/everruns/pull/1729)) by [@chaliy](https://github.com/chaliy)
- fix(ui): block unsafe memory image media types ([#1728](https://github.com/everruns/everruns/pull/1728)) by [@chaliy](https://github.com/chaliy)
- fix(a2a): block stream on shared-session channels ([#1727](https://github.com/everruns/everruns/pull/1727)) by [@chaliy](https://github.com/chaliy)
- fix(cursor): remove global api key fallback ([#1726](https://github.com/everruns/everruns/pull/1726)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): block oauth token use in explicit scoped servers ([#1714](https://github.com/everruns/everruns/pull/1714)) by [@chaliy](https://github.com/chaliy)
- feat(voice): add realtime voice sessions by [@chaliy](https://github.com/chaliy)
- chore(maintenance): add deepsec scan workflow by [@chaliy](https://github.com/chaliy)

## [0.8.28] - 2026-05-07

### Highlights

- **Agent versioning** - Agent definitions can now be versioned, letting operators iterate on agent configurations safely while keeping a stable production version.
- **A2A inbound and outbound parity** - Inbound A2A channels now support `message/stream` SSE ([#1716](https://github.com/everruns/everruns/pull/1716)) and `tasks/get`/`tasks/cancel` with derived state ([#1720](https://github.com/everruns/everruns/pull/1720)); outbound A2A delegation is now governed by the network access policy ([#1711](https://github.com/everruns/everruns/pull/1711)).
- **Declarative capabilities** - Capabilities can now be defined declaratively, with a runtime gate that blocks high-risk declarative dependencies ([#1710](https://github.com/everruns/everruns/pull/1710)).
- **Cursor cloud agents integration** - New first-class integration for running Everruns agents from Cursor's cloud agents surface.
- **MCP app resource rendering in chat** - Chat now renders `ui://everruns/...` MCP app resources inline so agents can return rich UI cards.
- **Machine payment authority** - New payment authority surface lets agents and machine clients act on behalf of an authenticated principal for paid actions ([#1703](https://github.com/everruns/everruns/pull/1703)).
- **Apps channels UI redesign** - The app channels management UI has been redesigned for clarity and faster channel configuration.

### What's Changed

- feat(capabilities): add declarative capabilities by [@chaliy](https://github.com/chaliy)
- feat(payments): add machine payment authority ([#1703](https://github.com/everruns/everruns/pull/1703)) by [@chaliy](https://github.com/chaliy)
- docs(reporting): evaluate StarRocks and DuckDB backends ([#1707](https://github.com/everruns/everruns/pull/1707)) by [@chaliy](https://github.com/chaliy)
- feat(events): list_events debug filters + events_summary tool ([#1706](https://github.com/everruns/everruns/pull/1706)) by [@chaliy](https://github.com/chaliy)
- docs(getting-started): add Claude Code section to Use in AI Tools ([#1702](https://github.com/everruns/everruns/pull/1702)) by [@chaliy](https://github.com/chaliy)
- fix(apps): preserve app owner across channel ingress + wire tests into CI ([#1701](https://github.com/everruns/everruns/pull/1701)) by [@chaliy](https://github.com/chaliy)
- docs(a2a): cross-link inbound channel and outbound capability specs ([#1708](https://github.com/everruns/everruns/pull/1708)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): remove stateless org switch tool by [@chaliy](https://github.com/chaliy)
- fix(durable): reduce turn startup latency by [@chaliy](https://github.com/chaliy)
- fix(payments): disable redirects in payment authority HTTP client ([#1709](https://github.com/everruns/everruns/pull/1709)) by [@chaliy](https://github.com/chaliy)
- feat(a2a): implement message/stream SSE on inbound channel ([#1716](https://github.com/everruns/everruns/pull/1716)) by [@chaliy](https://github.com/chaliy)
- feat(chat): render MCP app resources by [@chaliy](https://github.com/chaliy)
- fix(capabilities): gate declarative high-risk dependencies ([#1710](https://github.com/everruns/everruns/pull/1710)) by [@chaliy](https://github.com/chaliy)
- feat(ui): search organisations in command palette by [@chaliy](https://github.com/chaliy)
- feat(cursor): add cloud agents integration by [@chaliy](https://github.com/chaliy)
- feat(a2a): add tasks/get and tasks/cancel with derived state ([#1720](https://github.com/everruns/everruns/pull/1720)) by [@chaliy](https://github.com/chaliy)
- chore(specs): design realtime voice sessions by [@chaliy](https://github.com/chaliy)
- feat(apps): redesign app channels UI by [@chaliy](https://github.com/chaliy)
- fix(core): enforce network policy for A2A delegation ([#1711](https://github.com/everruns/everruns/pull/1711)) by [@chaliy](https://github.com/chaliy)
- fix(ui): bump next to 16.2.6 for security patches ([#1732](https://github.com/everruns/everruns/pull/1732)) by [@chaliy](https://github.com/chaliy)
- test(worker): scaffold turmoil-based transport reliability tests ([#1724](https://github.com/everruns/everruns/pull/1724)) by [@chaliy](https://github.com/chaliy)
- fix(server): keep AG-UI open through tool commentary by [@chaliy](https://github.com/chaliy)
- feat(agent-versions): add flagged agent versioning by [@chaliy](https://github.com/chaliy)
- fix(ui): skip auth proxy redirects when AUTH_MODE is none by [@chaliy](https://github.com/chaliy)
- fix(server): harden public AG-UI image uploads ([#1712](https://github.com/everruns/everruns/pull/1712)) by [@chaliy](https://github.com/chaliy)

## [0.8.27] - 2026-05-07

### Highlights

- **A2A (Agent2Agent) channel** - Apps can now expose agents over the A2A JSON-RPC protocol with API key auth, and agents can delegate outbound to other A2A agents ([#1695](https://github.com/everruns/everruns/pull/1695)).
- **Knowledge Bases foundation** - New first-class Knowledge Bases entity with curated entries and an agent-facing `search_knowledge` capability ([#1688](https://github.com/everruns/everruns/pull/1688)).
- **Org memory stores** - Persistent cross-session memory now ships with org-scoped stores (API + UI), a memory detail drawer, and tag filtering on the Memory page ([#1687](https://github.com/everruns/everruns/pull/1687), [#1689](https://github.com/everruns/everruns/pull/1689), [#1693](https://github.com/everruns/everruns/pull/1693)).
- **MCP Apps entity-card standard** - New `agent_get_card` tool plus the MCP Apps entity-card spec gives clients a standard way to render rich agent cards from MCP responses ([#1691](https://github.com/everruns/everruns/pull/1691)).
- **Session context usage report** - Sessions now expose a structured context usage report so operators and agents can see token budget consumption ([#1694](https://github.com/everruns/everruns/pull/1694)).

### What's Changed

- chore(maintenance): refresh docs and dependency locks by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): support public image uploads by [@chaliy](https://github.com/chaliy)
- feat(memory): add org memory stores API and UI ([#1687](https://github.com/everruns/everruns/pull/1687)) by [@chaliy](https://github.com/chaliy)
- feat(knowledge): add Knowledge Bases foundation (EVE-423) ([#1688](https://github.com/everruns/everruns/pull/1688)) by [@chaliy](https://github.com/chaliy)
- chore(specs): add reporting design by [@chaliy](https://github.com/chaliy)
- feat(memory): add memory detail drawer on Memory page ([#1689](https://github.com/everruns/everruns/pull/1689)) by [@chaliy](https://github.com/chaliy)
- feat(memory): add tag filter UI on Memory page ([#1693](https://github.com/everruns/everruns/pull/1693)) by [@chaliy](https://github.com/chaliy)
- test(volumes): add UI test cases for workspace volumes ([#1692](https://github.com/everruns/everruns/pull/1692)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): add context usage report ([#1694](https://github.com/everruns/everruns/pull/1694)) by [@chaliy](https://github.com/chaliy)
- feat(apps): add A2A (Agent2Agent) channel with API key auth ([#1695](https://github.com/everruns/everruns/pull/1695)) by [@chaliy](https://github.com/chaliy)
- feat(core): add outbound A2A delegation by [@chaliy](https://github.com/chaliy)
- feat(mcp): add MCP Apps entity-card standard with agent_get_card tool ([#1691](https://github.com/everruns/everruns/pull/1691)) by [@chaliy](https://github.com/chaliy)
- test(memory): add UI test cases for memory stores ([#1697](https://github.com/everruns/everruns/pull/1697)) by [@chaliy](https://github.com/chaliy)
- chore(ship): surface follow-ups explicitly in ship workflow ([#1698](https://github.com/everruns/everruns/pull/1698)) by [@chaliy](https://github.com/chaliy)

## [0.8.26] - 2026-05-06

### Highlights

- **Workspace volumes** - Sessions can now declare reusable workspace volumes through new CRUD APIs, a dedicated UI for managing them, and a capability mount picker that lets agents bind volumes via `workspace_volumes` ([#1682](https://github.com/everruns/everruns/pull/1682)).
- **AG-UI public surface hardening** - Public AG-UI now supports per-channel tokens for scoped access, redacts public tool activity to keep internal details private, and emits structured ingress timing so operators can attribute pre-LLM latency ([#1672](https://github.com/everruns/everruns/pull/1672)).
- **Capabilities catalog rebuild** - The capabilities page now ships search, categories, usage stats, and direct documentation links so operators can discover and adopt capabilities faster ([#1668](https://github.com/everruns/everruns/pull/1668)).
- **MCP robustness** - MCP dispatch now emits structured errors with broader bool coercion ([#1670](https://github.com/everruns/everruns/pull/1670)) and walks `allOf`/`$ref` to coerce JSON aggregate flags for flatten commands ([#1678](https://github.com/everruns/everruns/pull/1678)), tightening the contract for generated bashkit builtins.
- **UI polish** - Per-page document titles ([#1665](https://github.com/everruns/everruns/pull/1665)), models grouped by enabled state with recency sorting and release dates ([#1664](https://github.com/everruns/everruns/pull/1664)), markdown link icons, and improved SEO titles & descriptions across the app.

### What's Changed

- chore(release): tighten highlights guidance for maintenance releases ([#1661](https://github.com/everruns/everruns/pull/1661)) by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): add channel token support by [@chaliy](https://github.com/chaliy)
- feat(ui): group models by enabled, sort by recency, surface release date ([#1664](https://github.com/everruns/everruns/pull/1664)) by [@chaliy](https://github.com/chaliy)
- feat(ui): set per-page document titles ([#1665](https://github.com/everruns/everruns/pull/1665)) by [@chaliy](https://github.com/chaliy)
- fix(billing): omit event_id FK for ephemeral llm.generation events ([#1666](https://github.com/everruns/everruns/pull/1666)) by [@chaliy](https://github.com/chaliy)
- docs(plugin): clarify everruns-dev skill by [@chaliy](https://github.com/chaliy)
- fix(llm-models): accept lenient bool coercion for MCP update_model ([#1667](https://github.com/everruns/everruns/pull/1667)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): structured dispatch errors and broader bool coercion sweep ([#1670](https://github.com/everruns/everruns/pull/1670)) by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): redact public tool activity by [@chaliy](https://github.com/chaliy)
- feat(capabilities): rebuild page with search, categories, stats, docs links ([#1668](https://github.com/everruns/everruns/pull/1668)) by [@chaliy](https://github.com/chaliy)
- chore(llm): log read failures with org/resource context ([#1671](https://github.com/everruns/everruns/pull/1671)) by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): emit structured ingress timing for pre-LLM latency budget ([#1672](https://github.com/everruns/everruns/pull/1672)) by [@chaliy](https://github.com/chaliy)
- docs(getting-started): add Codex plugin setup guide by [@chaliy](https://github.com/chaliy)
- docs(seo): improve page titles and descriptions by [@chaliy](https://github.com/chaliy)
- refactor(llm-models): derive `healthy` from provider, drop status ([#1674](https://github.com/everruns/everruns/pull/1674)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add markdown link icons by [@chaliy](https://github.com/chaliy)
- feat(volumes): add workspace volume CRUD APIs by [@chaliy](https://github.com/chaliy)
- refactor(api): introduce Dispatcher chokepoint and instrument Command::run ([#1679](https://github.com/everruns/everruns/pull/1679)) by [@chaliy](https://github.com/chaliy)
- feat(volumes): add workspace volumes UI by [@chaliy](https://github.com/chaliy)
- fix(mcp): walk allOf/$ref to coerce JSON aggregate flags for flatten cmds ([#1678](https://github.com/everruns/everruns/pull/1678)) by [@chaliy](https://github.com/chaliy)
- fix(deps): clear dependency security alerts by [@chaliy](https://github.com/chaliy)
- feat(capabilities): add volume mount picker for workspace_volumes ([#1682](https://github.com/everruns/everruns/pull/1682)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump oxfmt + document cargo-outdated gap ([#1683](https://github.com/everruns/everruns/pull/1683)) by [@chaliy](https://github.com/chaliy)

## [0.8.25] - 2026-05-04

### Highlights

- **App lifecycle deepens** - Apps gain configurable AG-UI thread expiration ([#1646](https://github.com/everruns/everruns/pull/1646)), per-app rate limits on the public AG-UI endpoint ([#1647](https://github.com/everruns/everruns/pull/1647)), app/channel-scoped budgets with periodic resets ([#1649](https://github.com/everruns/everruns/pull/1649)), session provenance tracking, and a guard that blocks deletion of app-backed entities so live channels stay consistent.
- **Streaming output guardrails + prompt canary capability** - New core capability lets agents validate streaming output and surface prompt canaries for safer model interactions ([#1651](https://github.com/everruns/everruns/pull/1651)).
- **Agent and harness usage stats** - UI now surfaces per-agent and per-harness usage counts so operators can see where activity actually concentrates.
- **AG-UI public-endpoint hardening** - Public AG-UI errors are sanitized and now follow the defined public-endpoint contract ([#1645](https://github.com/everruns/everruns/pull/1645)), privileged message roles are rejected in AG-UI requests ([#1653](https://github.com/everruns/everruns/pull/1653)), and unsafe redirect URI schemes are rejected during MCP OAuth registration ([#1652](https://github.com/everruns/everruns/pull/1652)).
- **bashkit bumped to v0.4.1 from crates.io** - Picks up the latest sandbox capabilities and hardening, and switches the dependency to crates.io ([#1650](https://github.com/everruns/everruns/pull/1650), [#1656](https://github.com/everruns/everruns/pull/1656)).

### What's Changed

- fix(ui): handle missing initial_files in agent and harness preview ([#1634](https://github.com/everruns/everruns/pull/1634)) by [@chaliy](https://github.com/chaliy)
- fix(ui): improve app 404 resource states ([#1638](https://github.com/everruns/everruns/pull/1638)) by [@chaliy](https://github.com/chaliy)
- fix(ui): add shared page layout shell and apply to models page ([#1635](https://github.com/everruns/everruns/pull/1635)) by [@chaliy](https://github.com/chaliy)
- fix(ui): simplify organisations settings by [@chaliy](https://github.com/chaliy)
- fix(ui): smooth cross-org entity links by [@chaliy](https://github.com/chaliy)
- fix(api): add UI links to command outputs by [@chaliy](https://github.com/chaliy)
- fix(worker): notify initial durable tasks via active backend by [@chaliy](https://github.com/chaliy)
- test(mcp): add adversarial org-scope coverage by [@chaliy](https://github.com/chaliy)
- fix(deletion): block deleting app-backed entities by [@chaliy](https://github.com/chaliy)
- feat(ui): show agent and harness usage counts by [@chaliy](https://github.com/chaliy)
- fix(core): cap infinity context prompt window by [@chaliy](https://github.com/chaliy)
- feat(apps): add configurable AG-UI thread expiration ([#1646](https://github.com/everruns/everruns/pull/1646)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit to v0.4.0 ([#1650](https://github.com/everruns/everruns/pull/1650)) by [@chaliy](https://github.com/chaliy)
- fix(server): reject unsafe redirect URI schemes in MCP OAuth registration ([#1652](https://github.com/everruns/everruns/pull/1652)) by [@chaliy](https://github.com/chaliy)
- fix(server): reject privileged message roles in AG-UI request body ([#1653](https://github.com/everruns/everruns/pull/1653)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): accept array and object flags in generated bashkit builtins ([#1654](https://github.com/everruns/everruns/pull/1654)) by [@chaliy](https://github.com/chaliy)
- fix(ui): show display names in selects, never internal values ([#1648](https://github.com/everruns/everruns/pull/1648)) by [@chaliy](https://github.com/chaliy)
- fix(server): sanitize AG-UI public errors + define public-endpoint contract ([#1645](https://github.com/everruns/everruns/pull/1645)) by [@chaliy](https://github.com/chaliy)
- feat(ag-ui): configurable per-app rate limit on public endpoint ([#1647](https://github.com/everruns/everruns/pull/1647)) by [@chaliy](https://github.com/chaliy)
- feat(budgets): app/channel scoped budgets with periodic resets ([#1649](https://github.com/everruns/everruns/pull/1649)) by [@chaliy](https://github.com/chaliy)
- feat(stats): add agent and harness usage stats by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit to v0.4.1 from crates.io ([#1656](https://github.com/everruns/everruns/pull/1656)) by [@chaliy](https://github.com/chaliy)
- feat(apps): track app session provenance by [@chaliy](https://github.com/chaliy)
- fix(ui): show chat error alerts by [@chaliy](https://github.com/chaliy)
- feat(core): streaming output guardrails + prompt canary capability ([#1651](https://github.com/everruns/everruns/pull/1651)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): rebuild dev showcases with real components ([#1657](https://github.com/everruns/everruns/pull/1657)) by [@chaliy](https://github.com/chaliy)
- chore(ship): validate migration ordering after rebase and pre-merge ([#1659](https://github.com/everruns/everruns/pull/1659)) by [@chaliy](https://github.com/chaliy)

## [0.8.24] - 2026-05-03

### Highlights

- **Harness examples gallery** - New gallery surfaces built-in harness examples so users can browse and adopt them more easily ([#1629](https://github.com/everruns/everruns/pull/1629)).
- **MCP discover exposes output schemas** - `discover` now includes command output schemas, giving MCP clients richer typing information ([#1627](https://github.com/everruns/everruns/pull/1627)).
- **MCP OAuth metadata reliability** - Path-specific OAuth protected-resource metadata URL fixes resource discovery for clients that probe per-endpoint metadata ([#1623](https://github.com/everruns/everruns/pull/1623)), and the Everruns Dev plugin declares its `oauth_resource` so Codex MCP login satisfies RFC 8707 ([#1624](https://github.com/everruns/everruns/pull/1624)).
- **bashkit bumped to v0.3.0** - Picks up the latest sandbox capabilities and hardening from upstream bashkit ([#1630](https://github.com/everruns/everruns/pull/1630), [#1625](https://github.com/everruns/everruns/pull/1625)).
- **Everruns Dev plugin docs** - Plugin README and metadata aligned with the Claude Code spec for clearer surfacing in marketplaces ([#1628](https://github.com/everruns/everruns/pull/1628)).

### What's Changed

- fix(plugin): add Everruns Dev MCP OAuth resource ([#1624](https://github.com/everruns/everruns/pull/1624)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): use path-specific OAuth protected-resource metadata URL ([#1623](https://github.com/everruns/everruns/pull/1623)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit to v0.2.1 ([#1625](https://github.com/everruns/everruns/pull/1625)) by [@chaliy](https://github.com/chaliy)
- chore(plugins): enforce maintenance parity checks by [@chaliy](https://github.com/chaliy)
- fix(mcp): expose command output schemas in discover ([#1627](https://github.com/everruns/everruns/pull/1627)) by [@chaliy](https://github.com/chaliy)
- docs(plugin): align everruns-dev with Claude Code spec and surface in README ([#1628](https://github.com/everruns/everruns/pull/1628)) by [@chaliy](https://github.com/chaliy)
- feat(harnesses): add harness examples gallery ([#1629](https://github.com/everruns/everruns/pull/1629)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit to v0.3.0 ([#1630](https://github.com/everruns/everruns/pull/1630)) by [@chaliy](https://github.com/chaliy)

## [0.8.23] - 2026-04-30

### Highlights

- **Default model bumped to `gpt-5.5`** - The out-of-the-box default model is now `gpt-5.5`, replacing the previous default. Existing agents and sessions with explicit `default_model_id` are unaffected.
- **Embeddable auth & search MCP integration** - New `ServerAppBuilder` hook lets embedders wrap the API key CRUD router ([#1617](https://github.com/everruns/everruns/pull/1617)), and the parallel-search MCP integration adds a first-class search backend that capabilities can consume.
- **Human-intent tool hooks** - Core gains explicit hooks for human-intent tool flows, giving capabilities a structured place to participate in user-driven tool execution.
- **Per-request HTTP access logs** - Server now emits one `INFO` log per HTTP request with `request_id`, status, and latency ([#1614](https://github.com/everruns/everruns/pull/1614)), so operators get a uniform request audit trail without enabling debug-level logs.
- **Auth hardening** - External OAuth misconfiguration now fails fast at startup, the signup harness-seed safety net is restored via `platform_definition`, and `/btw` LLM errors are classified instead of returning `500` ([#1613](https://github.com/everruns/everruns/pull/1613)).

### What's Changed

- fix(commands): classify /btw LLM errors instead of returning 500 ([#1613](https://github.com/everruns/everruns/pull/1613)) by [@chaliy](https://github.com/chaliy)
- feat(server): emit one INFO log per HTTP request with request_id, status, latency ([#1614](https://github.com/everruns/everruns/pull/1614)) by [@chaliy](https://github.com/chaliy)
- feat(core): add human intent tool hooks by [@chaliy](https://github.com/chaliy)
- fix(discovery): add homepage link headers by [@chaliy](https://github.com/chaliy)
- feat(auth): add ServerAppBuilder hook to wrap API key CRUD router ([#1617](https://github.com/everruns/everruns/pull/1617)) by [@chaliy](https://github.com/chaliy)
- feat(parallel): add search mcp integration by [@chaliy](https://github.com/chaliy)
- chore(agents): make agents dirs source of truth ([#1618](https://github.com/everruns/everruns/pull/1618)) by [@chaliy](https://github.com/chaliy)
- chore(docs): keep proposals out of public docs by [@chaliy](https://github.com/chaliy)
- fix(auth): restore signup harness-seed safety net via platform_definition by [@chaliy](https://github.com/chaliy)
- fix(auth): fail fast on external OAuth config by [@chaliy](https://github.com/chaliy)
- chore(plugins): update everruns dev metadata by [@chaliy](https://github.com/chaliy)
- feat(models): default to gpt-5.5 by [@chaliy](https://github.com/chaliy)

## [0.8.22] - 2026-04-27

### Highlights

- **Model Router & workspace volumes scaffolding** - Foundation slices land for the upcoming Model Router ([EVE-397](https://linear.app/everruns/issue/EVE-397)) and `workspace_volumes` capability ([EVE-396](https://linear.app/everruns/issue/EVE-396)): durable specs, typed IDs, migrations `025_volumes.sql` / `026_model_routers.sql`, core types with structural validation, and capability registration. CRUD APIs, runtime resolution, and UI ship as follow-up vertical slices; existing concrete `default_model_id` behavior is preserved.
- **GitHub Enterprise Daytona clone-auth** - `daytona_git_clone` and `daytona_git_credentials` honor an operator-configured trusted-host allowlist (`EVERRUNS_DAYTONA_GITHUB_TRUSTED_HOSTS`), so Enterprise customers can authenticate against `github.acme.com` / `git.internal.corp` while public-SaaS behavior and lookalike-host rejection are unchanged. See `integrations/daytona/SPEC.md` and `knowledge/security/threat-model.md` (TM-DAYTONA-008).
- **Schema-driven capability settings** - Capability config UIs are now rendered from capability-provided JSON Schema metadata; per-capability settings editors disappear from shared UI code and server-side config validation is centralized.
- **Security hardening sweep** - Public `/metrics` endpoint disabled by default ([#1596](https://github.com/everruns/everruns/pull/1596)), Valkey auth rate-limiter fails closed on backend errors ([#1597](https://github.com/everruns/everruns/pull/1597)), admin-seed reuse requires `admin` role + `email_verified` ([#1590](https://github.com/everruns/everruns/pull/1590)), `bashkit` bumped to v0.1.21 catching up on three security/hardening releases ([#1606](https://github.com/everruns/everruns/pull/1606)), and `virtual_bash` / `web_fetch` admin-only tier is now an explicit product-tier decision (specs + decision comments).
- **Tools-field deprecation window** - `CreateSessionRequest.tools`, `CreateAgentRequest.tools`, and `UpdateAgentRequest.tools` now soft-drop legacy non-`client_side` entries with a structured `tracing::warn!` instead of returning `400`. Operators can flip `EVERRUNS_REJECT_NON_CLIENT_SIDE_TOOLS=1` in dev/staging to surface remaining offenders before the strict cutover. See `knowledge/execution/client-side-tools.md` (Tools-Field Deprecation Window).

### What's Changed

- feat(model-router): add Model Router scaffolding ([#1610](https://github.com/everruns/everruns/pull/1610)) by [@chaliy](https://github.com/chaliy)
- feat(volumes): add workspace_volumes capability scaffolding ([#1609](https://github.com/everruns/everruns/pull/1609)) by [@chaliy](https://github.com/chaliy)
- docs(capabilities): document admin-only tier for virtual_bash and web_fetch ([#1608](https://github.com/everruns/everruns/pull/1608)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit to v0.1.21 ([#1606](https://github.com/everruns/everruns/pull/1606)) by [@chaliy](https://github.com/chaliy)
- fix(server): stage client_side tools rejection with deprecation window ([#1602](https://github.com/everruns/everruns/pull/1602)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): support GitHub Enterprise clone-auth allowlist ([#1601](https://github.com/everruns/everruns/pull/1601)) by [@chaliy](https://github.com/chaliy)
- fix(cli): allow opt-in hidden directories in initial_files ([#1600](https://github.com/everruns/everruns/pull/1600)) by [@chaliy](https://github.com/chaliy)
- fix(ui): prune unsequenced usage IDs on SSE trim ([#1598](https://github.com/everruns/everruns/pull/1598)) by [@chaliy](https://github.com/chaliy)
- fix(server): fail closed on valkey auth rate-limit errors ([#1597](https://github.com/everruns/everruns/pull/1597)) by [@chaliy](https://github.com/chaliy)
- fix(server): disable public /metrics by default ([#1596](https://github.com/everruns/everruns/pull/1596)) by [@chaliy](https://github.com/chaliy)
- fix(server): block admin seed promotion for untrusted email ([#1590](https://github.com/everruns/everruns/pull/1590)) by [@chaliy](https://github.com/chaliy)
- feat(settings): split organisations page by [@chaliy](https://github.com/chaliy)
- feat(capabilities): render config settings from schemas by [@chaliy](https://github.com/chaliy)
- chore(migrations): enforce migration immutability by [@chaliy](https://github.com/chaliy)

## [0.8.21] - 2026-04-25

### Highlights

- **Hotfix: bound migration 024 input to fit `to_tsvector` 1 MiB cap** - The v0.8.20 search-vector rebuild migration crashed dev startup with `string is too long for tsvector (3108640 bytes, max 1048575 bytes)` because individual event rows can carry tool results, accumulated streaming text, or message-content arrays well beyond Postgres' 1 MiB tsvector input limit. The canonical-text expression is now wrapped in `LEFT(..., 250000)` so any single row's contribution stays under tsvector's hard cap. Search relevance is dominated by early tokens, so the truncation has negligible effect on the index's usefulness.
- **GPT-5.5 / GPT-5.5 Pro** - New OpenAI model entries are wired into the LLM driver registry ([#1593](https://github.com/everruns/everruns/pull/1593)).

### What's Changed

- fix(migrations): bound migration 024 input to 250 000 chars so to_tsvector stays within Postgres' 1 MiB cap by [@chaliy](https://github.com/chaliy)
- feat(llm): add GPT-5.5 and GPT-5.5 Pro ([#1593](https://github.com/everruns/everruns/pull/1593)) by [@chaliy](https://github.com/chaliy)

## [0.8.20] - 2026-04-25

### Highlights

- **Hotfix: restore migration 006 checksum** - Migration `006_v0.8.5.sql` was edited in-place by [#1566](https://github.com/everruns/everruns/pull/1566) to broaden `events.search_vector` coverage to nested message text. Modifying an applied migration breaks startup against existing databases because sqlx tracks per-migration checksums in `_sqlx_migrations`. v0.8.20 reverts migration 006 to its original v0.8.18 form and re-delivers the search-vector update as a new additive migration `024_event_search_vector_canonical_fields.sql`. Restores deploys against dev/prod databases.
- **UI: SVG previews behind sandboxed iframe** - SVG file previews are restored under a sandboxed iframe so user-supplied vectors can't break out into the host page ([#1587](https://github.com/everruns/everruns/pull/1587)).

### What's Changed

- fix(migrations): restore migration 006 checksum; re-deliver search_vector via additive 024 by [@chaliy](https://github.com/chaliy)
- fix(ui): restore SVG previews behind sandboxed iframe ([#1587](https://github.com/everruns/everruns/pull/1587)) by [@chaliy](https://github.com/chaliy)
- chore(plugin): rename everruns dev plugin by [@chaliy](https://github.com/chaliy)
- feat(ui): move models to building blocks by [@chaliy](https://github.com/chaliy)

## [0.8.19] - 2026-04-24

### Highlights

- **Security hardening sweep** - Broad audit pass across auth, sessions, MCP, durable execution, CLI, and UI: API-key revalidation, CSRF-confirmed MCP OAuth, bounded buffers, UTF-8 panic guards, path/symlink traversal blocks, ACL and policy enforcement via `Command::run`, and redacted tool timelines. See `knowledge/security/threat-model.md`.
- **OpenAI image generation** - `gpt-image-2` now streams generation progress and the end-to-end pipeline is reliable for everyday use.
- **Raw session file downloads** - New API endpoint exposes raw session file downloads for external consumers ([#1443](https://github.com/everruns/everruns/pull/1443)).
- **MCP `WWW-Authenticate` on 401 (RFC 9728)** - `/mcp` endpoints now emit `WWW-Authenticate` on 401 so compliant clients can discover the OAuth resource server automatically ([#1441](https://github.com/everruns/everruns/pull/1441)).
- **Multitenancy auto-select** - Direct links to a resource now auto-select the owning organization, removing a sharp UX edge when users belong to multiple orgs ([#1450](https://github.com/everruns/everruns/pull/1450)).

### Security

- Document the `activate_skill` ``!`command` `` trust gate. The gate remains forced off for every source because `SessionFile::is_readonly` is user-controllable via the session-files API and `InitialFile`. `preprocess_command_injections` is kept wired up (with bounded fan-out: 32 placeholders per activation, 4 concurrent shells) so a follow-up can flip it on once a platform-controlled provenance signal is added to `SessionFile`. See `knowledge/project/skills-registry.md` "Activation Substitution Pipeline" and threat-model entry TM-TOOL-020 (EVE-388).
- Restore SVG file preview behind a sandboxed `<iframe sandbox="" srcDoc=...>` with a strict CSP meta tag (`default-src 'none'; style-src 'unsafe-inline'; img-src data:`). PR #1513 had blocked SVG previews entirely to close an XSS surface; the iframe + CSP gate restores the feature while keeping `<script>`, `on*`, `javascript:`, and `<foreignObject>` payloads inert. See threat-model entry TM-WEB-009 (EVE-389).

### What's Changed

- fix(skills): keep !`command` gated off; document re-enable prerequisites ([#1581](https://github.com/everruns/everruns/pull/1581)) by [@chaliy](https://github.com/chaliy)
- build(deps): bump postcss from 8.5.8 to 8.5.10 in /apps/docs in the npm_and_yarn group across 1 directory ([#1584](https://github.com/everruns/everruns/pull/1584)) by [@dependabot](https://github.com/apps/dependabot)
- fix(platform-chat): enforce platform tool permissions ([#1582](https://github.com/everruns/everruns/pull/1582)) by [@chaliy](https://github.com/chaliy)
- chore(docs): fix broken spec cross-refs and index stale references ([#1585](https://github.com/everruns/everruns/pull/1585)) by [@chaliy](https://github.com/chaliy)
- test(server): cover owner-scoped connection resolution ([#1574](https://github.com/everruns/everruns/pull/1574)) by [@chaliy](https://github.com/chaliy)
- build(deps): bump rustls-webpki from 0.103.12 to 0.103.13 in /examples/weekend-concierge-host in the cargo group across 1 directory ([#1583](https://github.com/everruns/everruns/pull/1583)) by [@dependabot](https://github.com/apps/dependabot)
- test(cli): regression tests for connections set argv key leak ([#1580](https://github.com/everruns/everruns/pull/1580)) by [@chaliy](https://github.com/chaliy)
- feat(openai): stream image generation progress by [@chaliy](https://github.com/chaliy)
- test(capabilities): lock in high-risk gating for bash/fetch ([#1579](https://github.com/everruns/everruns/pull/1579)) by [@chaliy](https://github.com/chaliy)
- test(slack): cross-org recovery app lookup rejection ([#1578](https://github.com/everruns/everruns/pull/1578)) by [@chaliy](https://github.com/chaliy)
- test(mcp): policy enforcement on resources/read list commands ([#1577](https://github.com/everruns/everruns/pull/1577)) by [@chaliy](https://github.com/chaliy)
- test(auth): regression tests for API key revalidation ([#1576](https://github.com/everruns/everruns/pull/1576)) by [@chaliy](https://github.com/chaliy)
- fix(storage): preserve forward in-memory event catch-up window ([#1563](https://github.com/everruns/everruns/pull/1563)) by [@chaliy](https://github.com/chaliy)
- fix(server): handle existing admin email during seed ([#1561](https://github.com/everruns/everruns/pull/1561)) by [@chaliy](https://github.com/chaliy)
- fix(apps): re-encrypt legacy channel configs on app update ([#1472](https://github.com/everruns/everruns/pull/1472)) by [@chaliy](https://github.com/chaliy)
- fix(skills): preserve user-invocable flag on skill update ([#1569](https://github.com/everruns/everruns/pull/1569)) by [@chaliy](https://github.com/chaliy)
- fix(ui): sync org cookie on automatic org fallback ([#1558](https://github.com/everruns/everruns/pull/1558)) by [@chaliy](https://github.com/chaliy)
- fix(server): preserve activity type in NATS notifications ([#1555](https://github.com/everruns/everruns/pull/1555)) by [@chaliy](https://github.com/chaliy)
- fix(server): block deleted status in manage update endpoints ([#1494](https://github.com/everruns/everruns/pull/1494)) by [@chaliy](https://github.com/chaliy)
- fix(worker): block pending takeover with claimed tasks ([#1557](https://github.com/everruns/everruns/pull/1557)) by [@chaliy](https://github.com/chaliy)
- fix(anthropic): avoid utf8 panic in model id normalization ([#1521](https://github.com/everruns/everruns/pull/1521)) by [@chaliy](https://github.com/chaliy)
- fix(ui): block route-manifest path traversal ([#1544](https://github.com/everruns/everruns/pull/1544)) by [@chaliy](https://github.com/chaliy)
- fix(ui): guard invalid schedule timezone rendering ([#1515](https://github.com/everruns/everruns/pull/1515)) by [@chaliy](https://github.com/chaliy)
- fix(ui): block svg file previews ([#1513](https://github.com/everruns/everruns/pull/1513)) by [@chaliy](https://github.com/chaliy)
- fix(otel): preserve parent-child span nesting ([#1573](https://github.com/everruns/everruns/pull/1573)) by [@chaliy](https://github.com/chaliy)
- fix(server): refresh stale MCP caches in batch load ([#1572](https://github.com/everruns/everruns/pull/1572)) by [@chaliy](https://github.com/chaliy)
- fix(migrations): backfill owner for legacy org memberships ([#1571](https://github.com/everruns/everruns/pull/1571)) by [@chaliy](https://github.com/chaliy)
- fix(durable): bind correct params when resetting workflow pending ([#1570](https://github.com/everruns/everruns/pull/1570)) by [@chaliy](https://github.com/chaliy)
- fix(ui): avoid global chat init when flag disabled ([#1568](https://github.com/everruns/everruns/pull/1568)) by [@chaliy](https://github.com/chaliy)
- fix(dev): bind Caddy admin API to localhost ([#1567](https://github.com/everruns/everruns/pull/1567)) by [@chaliy](https://github.com/chaliy)
- fix(storage): search nested message content in event filters ([#1566](https://github.com/everruns/everruns/pull/1566)) by [@chaliy](https://github.com/chaliy)
- fix(server): bound turn-prefix pagination query ([#1565](https://github.com/everruns/everruns/pull/1565)) by [@chaliy](https://github.com/chaliy)
- fix(durable): handle snapshot sequence zero correctly ([#1564](https://github.com/everruns/everruns/pull/1564)) by [@chaliy](https://github.com/chaliy)
- fix(ui): keep live usage updating after SSE trim cap ([#1562](https://github.com/everruns/everruns/pull/1562)) by [@chaliy](https://github.com/chaliy)
- fix(ui): avoid render-phase state updates in command and file views ([#1560](https://github.com/everruns/everruns/pull/1560)) by [@chaliy](https://github.com/chaliy)
- fix(skills): preserve disable-model-invocation on update ([#1559](https://github.com/everruns/everruns/pull/1559)) by [@chaliy](https://github.com/chaliy)
- fix(ci): avoid exposing PAT in homebrew tap clone ([#1556](https://github.com/everruns/everruns/pull/1556)) by [@chaliy](https://github.com/chaliy)
- fix(setup): avoid top-level local in Linux NATS install ([#1554](https://github.com/everruns/everruns/pull/1554)) by [@chaliy](https://github.com/chaliy)
- fix(core): restore bash narration for commands arg ([#1553](https://github.com/everruns/everruns/pull/1553)) by [@chaliy](https://github.com/chaliy)
- fix(server): handle NULL display_name in harness search ([#1552](https://github.com/everruns/everruns/pull/1552)) by [@chaliy](https://github.com/chaliy)
- fix(ci): restore Linux formula URL on AMD x86_64 ([#1551](https://github.com/everruns/everruns/pull/1551)) by [@chaliy](https://github.com/chaliy)
- fix(evals): prevent orphaned eval runs without a target ([#1550](https://github.com/everruns/everruns/pull/1550)) by [@chaliy](https://github.com/chaliy)
- fix(session-files): handle root virtual mount lookups ([#1549](https://github.com/everruns/everruns/pull/1549)) by [@chaliy](https://github.com/chaliy)
- fix(container-sandbox): bound Docker API response buffering ([#1548](https://github.com/everruns/everruns/pull/1548)) by [@chaliy](https://github.com/chaliy)
- fix(core): avoid double-applying capability configs ([#1547](https://github.com/everruns/everruns/pull/1547)) by [@chaliy](https://github.com/chaliy)
- fix(worker): preserve steering signals across act/failure ([#1546](https://github.com/everruns/everruns/pull/1546)) by [@chaliy](https://github.com/chaliy)
- fix(docs): block unsafe notebook markdown URLs ([#1545](https://github.com/everruns/everruns/pull/1545)) by [@chaliy](https://github.com/chaliy)
- fix(evals): prevent NameError in SWE-bench score write-back ([#1543](https://github.com/everruns/everruns/pull/1543)) by [@chaliy](https://github.com/chaliy)
- fix(core): avoid UTF-8 panic when truncating AGENTS.md ([#1542](https://github.com/everruns/everruns/pull/1542)) by [@chaliy](https://github.com/chaliy)
- fix(core): escape AGENTS.md XML content in prompts ([#1541](https://github.com/everruns/everruns/pull/1541)) by [@chaliy](https://github.com/chaliy)
- fix(server): clamp turn context message limits ([#1540](https://github.com/everruns/everruns/pull/1540)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): scope unpin to caller org ([#1539](https://github.com/everruns/everruns/pull/1539)) by [@chaliy](https://github.com/chaliy)
- fix(ci): run rust-gated jobs when CLI E2E script changes ([#1538](https://github.com/everruns/everruns/pull/1538)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): reject traversal segments in default clone path ([#1537](https://github.com/everruns/everruns/pull/1537)) by [@chaliy](https://github.com/chaliy)
- fix(auth): sanitize register return_to redirect ([#1536](https://github.com/everruns/everruns/pull/1536)) by [@chaliy](https://github.com/chaliy)
- fix(server): bound Slack users.info cache growth ([#1535](https://github.com/everruns/everruns/pull/1535)) by [@chaliy](https://github.com/chaliy)
- fix(slack): restrict manifest endpoint exposure ([#1534](https://github.com/everruns/everruns/pull/1534)) by [@chaliy](https://github.com/chaliy)
- fix(server): keep auth rate limiter fail-open on valkey errors ([#1533](https://github.com/everruns/everruns/pull/1533)) by [@chaliy](https://github.com/chaliy)
- fix(auth): always revalidate API keys against DB ([#1532](https://github.com/everruns/everruns/pull/1532)) by [@chaliy](https://github.com/chaliy)
- fix(server): share LLM resolver with worker service ([#1531](https://github.com/everruns/everruns/pull/1531)) by [@chaliy](https://github.com/chaliy)
- fix(encryption): validate key_id in DEK cache lookup ([#1530](https://github.com/everruns/everruns/pull/1530)) by [@chaliy](https://github.com/chaliy)
- fix(server): preserve readonly guard in write_file race recovery ([#1529](https://github.com/everruns/everruns/pull/1529)) by [@chaliy](https://github.com/chaliy)
- fix(slack): skip bot replies in thread context injection ([#1528](https://github.com/everruns/everruns/pull/1528)) by [@chaliy](https://github.com/chaliy)
- fix(subagents): persist child session metadata ([#1527](https://github.com/everruns/everruns/pull/1527)) by [@chaliy](https://github.com/chaliy)
- fix(server): block virtual mount create-path writes ([#1526](https://github.com/everruns/everruns/pull/1526)) by [@chaliy](https://github.com/chaliy)
- fix(server): restrict client tool definitions to client_side ([#1525](https://github.com/everruns/everruns/pull/1525)) by [@chaliy](https://github.com/chaliy)
- fix(core): ignore untrusted metadata locale override ([#1524](https://github.com/everruns/everruns/pull/1524)) by [@chaliy](https://github.com/chaliy)
- fix(durable): enforce post-load event cap during replay ([#1523](https://github.com/everruns/everruns/pull/1523)) by [@chaliy](https://github.com/chaliy)
- fix(cli): block symlink traversal in file sync paths ([#1520](https://github.com/everruns/everruns/pull/1520)) by [@chaliy](https://github.com/chaliy)
- fix(api): avoid UTF-8 boundary panic in OAuth error truncation ([#1519](https://github.com/everruns/everruns/pull/1519)) by [@chaliy](https://github.com/chaliy)
- fix(cli): avoid API key in connections set args ([#1518](https://github.com/everruns/everruns/pull/1518)) by [@chaliy](https://github.com/chaliy)
- fix(cli): block hidden initial_files directories ([#1517](https://github.com/everruns/everruns/pull/1517)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): enforce policies for resources/read metadata ([#1516](https://github.com/everruns/everruns/pull/1516)) by [@chaliy](https://github.com/chaliy)
- fix(api-keys): restore per-user API key quota ([#1514](https://github.com/everruns/everruns/pull/1514)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): gate high-risk harness capabilities for members ([#1485](https://github.com/everruns/everruns/pull/1485)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): harden git credential file permissions ([#1509](https://github.com/everruns/everruns/pull/1509)) by [@chaliy](https://github.com/chaliy)
- fix(core): enforce web_fetch file-download runtime guard ([#1507](https://github.com/everruns/everruns/pull/1507)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): ignore disabled servers in prefix resolver ([#1504](https://github.com/everruns/everruns/pull/1504)) by [@chaliy](https://github.com/chaliy)
- fix(server): enforce Slack team/channel webhook scope ([#1501](https://github.com/everruns/everruns/pull/1501)) by [@chaliy](https://github.com/chaliy)
- fix(slack): scope recovery app lookup to session org ([#1502](https://github.com/everruns/everruns/pull/1502)) by [@chaliy](https://github.com/chaliy)
- fix(capabilities): restore high-risk levels for bash/fetch ([#1500](https://github.com/everruns/everruns/pull/1500)) by [@chaliy](https://github.com/chaliy)
- fix(server): cancel SSE pg_notify listener on disconnect ([#1510](https://github.com/everruns/everruns/pull/1510)) by [@chaliy](https://github.com/chaliy)
- fix(server): block built-in harness mutations in platform store ([#1508](https://github.com/everruns/everruns/pull/1508)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): validate persisted CDP reconnect endpoint ([#1505](https://github.com/everruns/everruns/pull/1505)) by [@chaliy](https://github.com/chaliy)
- fix(slack): validate attachment image URLs before LLM forwarding ([#1503](https://github.com/everruns/everruns/pull/1503)) by [@chaliy](https://github.com/chaliy)
- fix(server): scope global chat singleton by owner principal ([#1499](https://github.com/everruns/everruns/pull/1499)) by [@chaliy](https://github.com/chaliy)
- fix(core): stop logging full OpenResponses request bodies ([#1522](https://github.com/everruns/everruns/pull/1522)) by [@chaliy](https://github.com/chaliy)
- fix(gemini): move API key from URL to auth header ([#1511](https://github.com/everruns/everruns/pull/1511)) by [@chaliy](https://github.com/chaliy)
- fix(notifications): prevent SSE replay loop on cursor poll ([#1506](https://github.com/everruns/everruns/pull/1506)) by [@chaliy](https://github.com/chaliy)
- fix(scripts): verify doppler tarball checksum ([#1512](https://github.com/everruns/everruns/pull/1512)) by [@chaliy](https://github.com/chaliy)
- fix(ci): validate docker release dispatch tag ref ([#1498](https://github.com/everruns/everruns/pull/1498)) by [@chaliy](https://github.com/chaliy)
- fix(skills): bound prompt-time skill discovery scan ([#1497](https://github.com/everruns/everruns/pull/1497)) by [@chaliy](https://github.com/chaliy)
- refactor(session_resources): absorb SessionResourceService into queries ([#1496](https://github.com/everruns/everruns/pull/1496)) by [@chaliy](https://github.com/chaliy)
- refactor(services): drop deprecated shims for moved modules ([#1495](https://github.com/everruns/everruns/pull/1495)) by [@chaliy](https://github.com/chaliy)
- fix(auth): disable OAuth in external auth mode ([#1492](https://github.com/everruns/everruns/pull/1492)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): restrict git clone auth to github host ([#1491](https://github.com/everruns/everruns/pull/1491)) by [@chaliy](https://github.com/chaliy)
- fix(server): block cross-user GitHub installation linking ([#1490](https://github.com/everruns/everruns/pull/1490)) by [@chaliy](https://github.com/chaliy)
- fix(server): remove privileged tools from platform chat ([#1489](https://github.com/everruns/everruns/pull/1489)) by [@chaliy](https://github.com/chaliy)
- fix(server): scope session connection lookups to owner user ([#1487](https://github.com/everruns/everruns/pull/1487)) by [@chaliy](https://github.com/chaliy)
- fix(authz): restore missing view policy checks ([#1486](https://github.com/everruns/everruns/pull/1486)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): reject reserved internal tags on update ([#1484](https://github.com/everruns/everruns/pull/1484)) by [@chaliy](https://github.com/chaliy)
- fix(server): reject JWT auth for deleted users ([#1470](https://github.com/everruns/everruns/pull/1470)) by [@chaliy](https://github.com/chaliy)
- fix(core): cap persisted tool output to prevent storage DoS ([#1469](https://github.com/everruns/everruns/pull/1469)) by [@chaliy](https://github.com/chaliy)
- fix(session_sandbox): strip session-level Daytona base URL overrides ([#1458](https://github.com/everruns/everruns/pull/1458)) by [@chaliy](https://github.com/chaliy)
- fix(core): bound background output buffering memory ([#1456](https://github.com/everruns/everruns/pull/1456)) by [@chaliy](https://github.com/chaliy)
- fix(ui): redact timeline tool outputs for secret_store ([#1493](https://github.com/everruns/everruns/pull/1493)) by [@chaliy](https://github.com/chaliy)
- refactor(services): move single-owner services into their owning domains ([#1483](https://github.com/everruns/everruns/pull/1483)) by [@chaliy](https://github.com/chaliy)
- refactor(authz): retire #[policy] macro now that Command::run enforces ([#1482](https://github.com/everruns/everruns/pull/1482)) by [@chaliy](https://github.com/chaliy)
- fix(authz): enforce command policy on every caller via Command::run ([#1451](https://github.com/everruns/everruns/pull/1451)) by [@chaliy](https://github.com/chaliy)
- fix(harnesses): require HARNESS_VIEW for preview access ([#1478](https://github.com/everruns/everruns/pull/1478)) by [@chaliy](https://github.com/chaliy)
- fix(deno): bound sandbox stream buffer growth ([#1476](https://github.com/everruns/everruns/pull/1476)) by [@chaliy](https://github.com/chaliy)
- fix(subagents): enforce blueprint capability authorization ([#1475](https://github.com/everruns/everruns/pull/1475)) by [@chaliy](https://github.com/chaliy)
- fix(org): require admin for harness defaults updates ([#1481](https://github.com/everruns/everruns/pull/1481)) by [@chaliy](https://github.com/chaliy)
- fix(worker): exclude dependency blockers from LLM breaker ([#1480](https://github.com/everruns/everruns/pull/1480)) by [@chaliy](https://github.com/chaliy)
- fix(compaction): avoid UTF-8 panic in summarization truncation ([#1479](https://github.com/everruns/everruns/pull/1479)) by [@chaliy](https://github.com/chaliy)
- fix(server): enforce one-time CLI exchange code use ([#1477](https://github.com/everruns/everruns/pull/1477)) by [@chaliy](https://github.com/chaliy)
- fix(ui): harden mermaid rendering with strict security mode ([#1474](https://github.com/everruns/everruns/pull/1474)) by [@chaliy](https://github.com/chaliy)
- fix(server): harden API rate-limit client IP extraction ([#1471](https://github.com/everruns/everruns/pull/1471)) by [@chaliy](https://github.com/chaliy)
- fix(server): prevent max_iterations cast overflow ([#1467](https://github.com/everruns/everruns/pull/1467)) by [@chaliy](https://github.com/chaliy)
- fix(core): reapply read_file hard cap after outline append ([#1464](https://github.com/everruns/everruns/pull/1464)) by [@chaliy](https://github.com/chaliy)
- fix(sprites): validate sprite names when loading state ([#1473](https://github.com/everruns/everruns/pull/1473)) by [@chaliy](https://github.com/chaliy)
- fix(budgets): enforce manage policy for budget mutations ([#1468](https://github.com/everruns/everruns/pull/1468)) by [@chaliy](https://github.com/chaliy)
- fix(core): protect internal secret_store namespaces ([#1466](https://github.com/everruns/everruns/pull/1466)) by [@chaliy](https://github.com/chaliy)
- fix(core): enforce ACLs for blueprint sessions ([#1465](https://github.com/everruns/everruns/pull/1465)) by [@chaliy](https://github.com/chaliy)
- fix(evals): require session manage permission to run evals ([#1463](https://github.com/everruns/everruns/pull/1463)) by [@chaliy](https://github.com/chaliy)
- fix(auth): stop reseeding harnesses in public signup flows ([#1462](https://github.com/everruns/everruns/pull/1462)) by [@chaliy](https://github.com/chaliy)
- fix(container-sandbox): avoid sandbox name collisions ([#1461](https://github.com/everruns/everruns/pull/1461)) by [@chaliy](https://github.com/chaliy)
- fix(ci): remove unpinned cargo-binstall install script ([#1460](https://github.com/everruns/everruns/pull/1460)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): preserve session blueprint for act tools ([#1457](https://github.com/everruns/everruns/pull/1457)) by [@chaliy](https://github.com/chaliy)
- fix(core): gate Braintrust tool labels on args mode ([#1454](https://github.com/everruns/everruns/pull/1454)) by [@chaliy](https://github.com/chaliy)
- fix(commands): enforce session view policy on command execution ([#1453](https://github.com/everruns/everruns/pull/1453)) by [@chaliy](https://github.com/chaliy)
- fix(server): reject scoped MCP names with reserved delimiter ([#1455](https://github.com/everruns/everruns/pull/1455)) by [@chaliy](https://github.com/chaliy)
- fix(apps): prevent shared invocation session hijacking ([#1452](https://github.com/everruns/everruns/pull/1452)) by [@chaliy](https://github.com/chaliy)
- feat(multitenancy): auto-select owning org from direct resource links ([#1450](https://github.com/everruns/everruns/pull/1450)) by [@chaliy](https://github.com/chaliy)
- fix(ui): stop trusting forwarded headers for SSR API origin ([#1459](https://github.com/everruns/everruns/pull/1459)) by [@chaliy](https://github.com/chaliy)
- feat(openai): make gpt-image-2 image generation reliable by [@chaliy](https://github.com/chaliy)
- fix(auth): require CSRF-confirmed MCP OAuth authorization ([#1447](https://github.com/everruns/everruns/pull/1447)) by [@chaliy](https://github.com/chaliy)
- fix(mcp): enforce api key organization scope for overrides ([#1446](https://github.com/everruns/everruns/pull/1446)) by [@chaliy](https://github.com/chaliy)
- fix(skills): disable command placeholder execution in activation ([#1449](https://github.com/everruns/everruns/pull/1449)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): suppress interact content when secrets used ([#1448](https://github.com/everruns/everruns/pull/1448)) by [@chaliy](https://github.com/chaliy)
- fix(openai): prevent session base URL credential leak ([#1445](https://github.com/everruns/everruns/pull/1445)) by [@chaliy](https://github.com/chaliy)
- feat(api): add raw session file downloads ([#1443](https://github.com/everruns/everruns/pull/1443)) by [@chaliy](https://github.com/chaliy)
- refactor(server): move domain services into domains by [@chaliy](https://github.com/chaliy)
- feat(mcp): emit WWW-Authenticate on /mcp 401 responses (RFC 9728) ([#1441](https://github.com/everruns/everruns/pull/1441)) by [@chaliy](https://github.com/chaliy)

## [0.8.18] - 2026-04-22

### Highlights

- **App invocation channels** - Apps can now be invoked via schedules and webhooks, expanding deployment options beyond agents and chat channels ([#1431](https://github.com/everruns/everruns/pull/1431))
- **Draft apps** - Apps can be created and saved without committing to an agent or channel, enabling staged authoring ([#1415](https://github.com/everruns/everruns/pull/1415))
- **Budget usage journal & ledger** - New extensible budgeting backbone tracks LLM and tool usage with a journal and ledger for fine-grained cost accounting ([#1434](https://github.com/everruns/everruns/pull/1434))
- **MCP read-only query tool & metadata** - Standardized MCP server tool metadata and added a read-only query tool for safe data access ([#1435](https://github.com/everruns/everruns/pull/1435), [#1418](https://github.com/everruns/everruns/pull/1418))
- **Claude Code MCP plugin** - New Everruns MCP plugin and marketplace entry for direct integration with Claude Code ([#1406](https://github.com/everruns/everruns/pull/1406))
- **SWE-bench Lite eval harness** - Added evaluation harness for benchmarking against SWE-bench Lite ([#1394](https://github.com/everruns/everruns/pull/1394))
- **Prompt cache request metadata** - LLM driver now propagates prompt cache metadata for improved observability and tuning ([#1398](https://github.com/everruns/everruns/pull/1398))

### What's Changed

- feat(daytona): standardize exec output contract ([#1390](https://github.com/everruns/everruns/pull/1390)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): suffix sandbox names on create ([#1396](https://github.com/everruns/everruns/pull/1396)) by [@chaliy](https://github.com/chaliy)
- fix(integrations): scope sandbox resources to sessions ([#1397](https://github.com/everruns/everruns/pull/1397)) by [@chaliy](https://github.com/chaliy)
- fix(runtime): unify overlay capability execution path by [@chaliy](https://github.com/chaliy)
- chore(ci): codify integration live-test policy ([#1399](https://github.com/everruns/everruns/pull/1399)) by [@chaliy](https://github.com/chaliy)
- feat(evals): add SWE-bench Lite evaluation harness ([#1394](https://github.com/everruns/everruns/pull/1394)) by [@chaliy](https://github.com/chaliy)
- feat(llm): add prompt cache request metadata ([#1398](https://github.com/everruns/everruns/pull/1398)) by [@chaliy](https://github.com/chaliy)
- fix(ci): stop doc-only pushes from triggering paid live tests ([#1405](https://github.com/everruns/everruns/pull/1405)) by [@chaliy](https://github.com/chaliy)
- feat(embedding): add vendor-neutral error-reporting hooks for wrappers by [@chaliy](https://github.com/chaliy)
- fix(core): redesign Braintrust REST delivery ([#1403](https://github.com/everruns/everruns/pull/1403)) by [@chaliy](https://github.com/chaliy)
- fix(core): unify exec presentation contract ([#1402](https://github.com/everruns/everruns/pull/1402)) by [@chaliy](https://github.com/chaliy)
- test(integrations): add Gemini and Daytona regression coverage ([#1400](https://github.com/everruns/everruns/pull/1400)) by [@chaliy](https://github.com/chaliy)
- test(mcp): add argument and notification contract matrix by [@chaliy](https://github.com/chaliy)
- fix(ci): scope live jobs to real integration changes ([#1407](https://github.com/everruns/everruns/pull/1407)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): attach page target for CDP v2 ([#1410](https://github.com/everruns/everruns/pull/1410)) by [@chaliy](https://github.com/chaliy)
- feat(claude-code-plugin): add Everruns MCP plugin and marketplace ([#1406](https://github.com/everruns/everruns/pull/1406)) by [@chaliy](https://github.com/chaliy)
- test(scripts): formalize shell helper CI coverage ([#1409](https://github.com/everruns/everruns/pull/1409)) by [@chaliy](https://github.com/chaliy)
- fix(deno): resolve sandbox A records explicitly by [@chaliy](https://github.com/chaliy)
- chore(maintenance): require Claude Code plugin freshness review by [@chaliy](https://github.com/chaliy)
- refactor(errors): use structured runtime error metadata ([#1414](https://github.com/everruns/everruns/pull/1414)) by [@chaliy](https://github.com/chaliy)
- feat(apps): allow draft apps without agent or channel ([#1415](https://github.com/everruns/everruns/pull/1415)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): standardize server tool metadata ([#1418](https://github.com/everruns/everruns/pull/1418)) by [@chaliy](https://github.com/chaliy)
- fix(server): enable bashkit jq feature for MCP execute tool ([#1419](https://github.com/everruns/everruns/pull/1419)) by [@chaliy](https://github.com/chaliy)
- refactor(server): move request types from api/ to domains/*/types.rs ([#1416](https://github.com/everruns/everruns/pull/1416)) by [@chaliy](https://github.com/chaliy)
- refactor(server): use bashkit async_tool for MCP catalog callbacks ([#1420](https://github.com/everruns/everruns/pull/1420)) by [@chaliy](https://github.com/chaliy)
- feat(core): add observational bashkit hooks for virtual_bash ([#1421](https://github.com/everruns/everruns/pull/1421)) by [@chaliy](https://github.com/chaliy)
- feat(core): unify reading-tool truncation envelope ([#1422](https://github.com/everruns/everruns/pull/1422)) by [@chaliy](https://github.com/chaliy)
- chore(release): remove migration squash requirement ([#1423](https://github.com/everruns/everruns/pull/1423)) by [@chaliy](https://github.com/chaliy)
- fix(ci): pin deno live tests to ams ([#1417](https://github.com/everruns/everruns/pull/1417)) by [@chaliy](https://github.com/chaliy)
- fix(plugins): share everruns plugin root ([#1424](https://github.com/everruns/everruns/pull/1424)) by [@chaliy](https://github.com/chaliy)
- refactor(server): migrate remaining API domains to commands by [@chaliy](https://github.com/chaliy)
- fix(sprites): align live API and CI token checks ([#1426](https://github.com/everruns/everruns/pull/1426)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump astro from 6.1.3 to 6.1.8 in /apps/docs in the npm_and_yarn group across 1 directory ([#1427](https://github.com/everruns/everruns/pull/1427)) by [@dependabot](https://github.com/dependabot)
- fix(session-sandbox): harden managed sandbox e2e ([#1428](https://github.com/everruns/everruns/pull/1428)) by [@chaliy](https://github.com/chaliy)
- refactor(mcp): remove static catalog and handlers ([#1430](https://github.com/everruns/everruns/pull/1430)) by [@chaliy](https://github.com/chaliy)
- fix(api-keys): use expiry presets and drop key quota ([#1432](https://github.com/everruns/everruns/pull/1432)) by [@chaliy](https://github.com/chaliy)
- feat(server): add budget usage journal and ledger ([#1434](https://github.com/everruns/everruns/pull/1434)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): add read-only query tool ([#1435](https://github.com/everruns/everruns/pull/1435)) by [@chaliy](https://github.com/chaliy)
- fix(media): preserve image IDs across RPC and API ([#1438](https://github.com/everruns/everruns/pull/1438)) by [@chaliy](https://github.com/chaliy)
- fix(server): gate coding-container behind container sandbox flag by [@chaliy](https://github.com/chaliy)
- test(agents): add image generation artifact case ([#1439](https://github.com/everruns/everruns/pull/1439)) by [@chaliy](https://github.com/chaliy)
- feat(commands): add btw capability ([#1437](https://github.com/everruns/everruns/pull/1437)) by [@chaliy](https://github.com/chaliy)
- feat(apps): add schedule and webhook invocation channels ([#1431](https://github.com/everruns/everruns/pull/1431)) by [@chaliy](https://github.com/chaliy)

## [0.8.17] - 2026-04-19

### Highlights

- **Principal-based ownership** - Durable entities (sessions, schedules, apps) now track ownership via principals, with backfill from existing agent identities, users, and session metadata ([#1367](https://github.com/everruns/everruns/pull/1367))
- **Initial files editor** - Agents and harnesses can be configured with initial files through a new editor and preview flow ([#1380](https://github.com/everruns/everruns/pull/1380), [#1377](https://github.com/everruns/everruns/pull/1377))
- **Idempotent skill activation** - `activate_skill` is now idempotent within a session, eliminating duplicate skill registrations on repeated calls ([#1373](https://github.com/everruns/everruns/pull/1373))
- **UI route manifest** - Wrappers can consume the UI route manifest via a stable export, enabling downstream customization ([#1381](https://github.com/everruns/everruns/pull/1381))
- **Migration-history safety** - Restored `016_eval_case_result_metadata.sql` and `017_eval_artifacts.sql` to preserve compatibility with existing deployments; regression test locks filenames and SQL bodies ([#1382](https://github.com/everruns/everruns/pull/1382))

### What's Changed

- fix(evals): open session links in new tab ([#1365](https://github.com/everruns/everruns/pull/1365)) by [@chaliy](https://github.com/chaliy)
- test(platform_chat): add execute-discover and docs cases ([#1368](https://github.com/everruns/everruns/pull/1368)) by [@chaliy](https://github.com/chaliy)
- fix(ci): repair sprites live-test job-level if ([#1369](https://github.com/everruns/everruns/pull/1369)) by [@chaliy](https://github.com/chaliy)
- fix(ci): add missing container-sandbox live_api_test target ([#1370](https://github.com/everruns/everruns/pull/1370)) by [@chaliy](https://github.com/chaliy)
- test(integrations): fail closed on missing live-test credentials ([#1371](https://github.com/everruns/everruns/pull/1371)) by [@chaliy](https://github.com/chaliy)
- fix(cli): forward EVERRUNS_ORG_ID as X-Org-Id on agent import ([#1372](https://github.com/everruns/everruns/pull/1372)) by [@chaliy](https://github.com/chaliy)
- feat(skills): make activate_skill idempotent within a session ([#1373](https://github.com/everruns/everruns/pull/1373)) by [@chaliy](https://github.com/chaliy)
- feat(authz): make platform-user authz first-class ([#1367](https://github.com/everruns/everruns/pull/1367)) by [@chaliy](https://github.com/chaliy)
- ci: guard release-prep PRs from un-squashed migrations ([#1374](https://github.com/everruns/everruns/pull/1374)) by [@chaliy](https://github.com/chaliy)
- test(ci): add worker PR coverage for durable execution ([#1375](https://github.com/everruns/everruns/pull/1375)) by [@chaliy](https://github.com/chaliy)
- feat(ui): preview initial files for agents and harnesses ([#1377](https://github.com/everruns/everruns/pull/1377)) by [@chaliy](https://github.com/chaliy)
- test(ci): wire UI Playwright smoke into PR CI ([#1376](https://github.com/everruns/everruns/pull/1376)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove Azure OpenAI from org setup ([#1379](https://github.com/everruns/everruns/pull/1379)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add initial files editor ([#1380](https://github.com/everruns/everruns/pull/1380)) by [@chaliy](https://github.com/chaliy)
- feat(ui): expose route manifest for wrappers ([#1381](https://github.com/everruns/everruns/pull/1381)) by [@chaliy](https://github.com/chaliy)
- fix(ui): harden malformed tag rendering ([#1383](https://github.com/everruns/everruns/pull/1383)) by [@chaliy](https://github.com/chaliy)
- fix(server): restore v0.8.16 migration history ([#1382](https://github.com/everruns/everruns/pull/1382)) by [@chaliy](https://github.com/chaliy)
- test(auth): expand org-scoped integration matrix ([#1384](https://github.com/everruns/everruns/pull/1384)) by [@chaliy](https://github.com/chaliy)
- test(ci): wire runtime, CLI, and durable failpoint coverage ([#1385](https://github.com/everruns/everruns/pull/1385)) by [@chaliy](https://github.com/chaliy)
- test(ci): wire 12 server integration tests + fix EVE-195 cli no-org path ([#1378](https://github.com/everruns/everruns/pull/1378)) by [@chaliy](https://github.com/chaliy)
- chore(issue-tracking): tighten issue pickup ownership by [@chaliy](https://github.com/chaliy)
- fix(ui): position notification submenu flyout ([#1392](https://github.com/everruns/everruns/pull/1392)) by [@chaliy](https://github.com/chaliy)
- fix(server): use direct postgres listener urls ([#1389](https://github.com/everruns/everruns/pull/1389)) by [@chaliy](https://github.com/chaliy)
- chore(specs): document postgres listener deployment ([#1393](https://github.com/everruns/everruns/pull/1393)) by [@chaliy](https://github.com/chaliy)
- feat(authz): add principal ownership metadata by [@chaliy](https://github.com/chaliy)

## [0.8.16] - 2026-04-19

### Highlights

- **Data Analyst harness** - New built-in harness tuned for data-analysis workflows ([#1340](https://github.com/everruns/everruns/pull/1340))
- **Azure OpenAI provider** - First-class LLM driver for Azure OpenAI deployments ([#1339](https://github.com/everruns/everruns/pull/1339))
- **A2UI generative UI** - Google A2UI JSON added as a parallel generative-UI capability alongside OpenUI ([#1354](https://github.com/everruns/everruns/pull/1354))
- **Image generation** - New `gpt_image_gen` capability exposes OpenAI image generation to agents ([#1350](https://github.com/everruns/everruns/pull/1350))
- **Self-Budget capability** - Prompt-only `self_budget` teaches agents to reason about user-indicated budgets using cumulative usage from `get_session_info` ([#1342](https://github.com/everruns/everruns/pull/1342))

### What's Changed

- refactor(server): drop hardcoded built-in harness UUIDs ([#1360](https://github.com/everruns/everruns/pull/1360)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): expose command param schemas ([#1363](https://github.com/everruns/everruns/pull/1363)) by [@chaliy](https://github.com/chaliy)
- docs(docs): render notebooks as cookbook pages ([#1352](https://github.com/everruns/everruns/pull/1352)) by [@chaliy](https://github.com/chaliy)
- refactor(worker): unify platform CRUD via execute_command ([#1357](https://github.com/everruns/everruns/pull/1357)) by [@chaliy](https://github.com/chaliy)
- docs(test-cases): add Platform Chat create-and-run agent manual test ([#1362](https://github.com/everruns/everruns/pull/1362)) by [@chaliy](https://github.com/chaliy)
- chore(harness): scrub hardcoded UUID refs from specs and examples ([#1359](https://github.com/everruns/everruns/pull/1359)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): add A2UI as parallel generative-UI capability ([#1354](https://github.com/everruns/everruns/pull/1354)) by [@chaliy](https://github.com/chaliy)
- chore(release): document migration squashing in release process ([#1358](https://github.com/everruns/everruns/pull/1358)) by [@chaliy](https://github.com/chaliy)
- refactor(server): delete App/McpServer/Skill services ([#1356](https://github.com/everruns/everruns/pull/1356)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump rust from 1.92-slim-bookworm to 1.95-slim-bookworm in /docker ([#1347](https://github.com/everruns/everruns/pull/1347))
- chore(deps): bump rust from 1.92-slim to 1.95-slim in /crates/worker ([#1346](https://github.com/everruns/everruns/pull/1346))
- chore(deps): bump rust from 1.92-slim to 1.95-slim in /crates/server ([#1345](https://github.com/everruns/everruns/pull/1345))
- chore(deps): bump node from 22-alpine to 25-alpine in /apps/ui ([#1344](https://github.com/everruns/everruns/pull/1344))
- fix(mcp): return 202 for JSON-RPC notifications ([#1355](https://github.com/everruns/everruns/pull/1355)) by [@chaliy](https://github.com/chaliy)
- fix(gemini): strip additionalProperties recursively from tool schemas ([#1353](https://github.com/everruns/everruns/pull/1353)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): reset exec session after timeout ([#1351](https://github.com/everruns/everruns/pull/1351)) by [@chaliy](https://github.com/chaliy)
- feat(media): add gpt_image_gen capability ([#1350](https://github.com/everruns/everruns/pull/1350)) by [@chaliy](https://github.com/chaliy)
- fix(server): repair stale platform chat sessions ([#1349](https://github.com/everruns/everruns/pull/1349)) by [@chaliy](https://github.com/chaliy)
- ci(docker): publish on release only, gate PR builds by paths ([#1343](https://github.com/everruns/everruns/pull/1343)) by [@chaliy](https://github.com/chaliy)
- refactor(server): migrate audit_logs to domains/ pattern ([#1348](https://github.com/everruns/everruns/pull/1348)) by [@chaliy](https://github.com/chaliy)
- fix(docker): harden images against common Dockerfile footguns ([#1331](https://github.com/everruns/everruns/pull/1331)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): add prompt-only self_budget capability ([#1342](https://github.com/everruns/everruns/pull/1342)) by [@chaliy](https://github.com/chaliy)
- docs(docs): add notebook-backed tutorial pipeline ([#1341](https://github.com/everruns/everruns/pull/1341)) by [@chaliy](https://github.com/chaliy)
- feat(harness): add Data Analyst built-in harness ([#1340](https://github.com/everruns/everruns/pull/1340)) by [@chaliy](https://github.com/chaliy)
- feat(llm): add Azure OpenAI provider ([#1339](https://github.com/everruns/everruns/pull/1339)) by [@chaliy](https://github.com/chaliy)
- fix(server): accept positional id args on MCP execute commands ([#1338](https://github.com/everruns/everruns/pull/1338)) by [@chaliy](https://github.com/chaliy)

## [0.8.15] - 2026-04-18

### Highlights

- **Embeddable Runtime** - New example demonstrates embedding Everruns as an in-process runtime host ([#1332](https://github.com/everruns/everruns/pull/1332))
- **Scoped MCP Servers** - Remote MCP server configs can now be attached at harness, agent, or session scope and merge with precedence over org-scoped servers ([#1315](https://github.com/everruns/everruns/pull/1315))

### What's Changed

- fix(worker): preserve ActInput.org_id through durable act-task roundtrip ([#1330](https://github.com/everruns/everruns/pull/1330))
- feat(examples): add runtime host example ([#1332](https://github.com/everruns/everruns/pull/1332))
- chore(prompts): adopt Claude 4.7 prompting guidance in capability prompts ([#1329](https://github.com/everruns/everruns/pull/1329))
- feat(capabilities): allow capabilities to contribute skills ([#1328](https://github.com/everruns/everruns/pull/1328))
- feat(mcp): add scoped MCP servers ([#1315](https://github.com/everruns/everruns/pull/1315))
- feat(ui): abstract SSE transport for downstream auth ([#1327](https://github.com/everruns/everruns/pull/1327))

## [0.8.14] - 2026-04-17

### Highlights

- **Scheduled Monitors** - Monitors can now run on a cron schedule, enabling recurring background checks without manual trigger ([#1322](https://github.com/everruns/everruns/pull/1322))
- **Background Tool Execution** - New `spawn_background` meta-tool runs long-lived tools asynchronously with session-resource visibility and completion signalling ([#1308](https://github.com/everruns/everruns/pull/1308))
- **AG-UI App Channel** - Apps can now register against the AG-UI channel alongside Slack ([#1307](https://github.com/everruns/everruns/pull/1307))
- **Claude Opus 4.7** - Added Anthropic profile for Claude Opus 4.7 and promoted it to the seeded favorite Opus model ([#1323](https://github.com/everruns/everruns/pull/1323))
- **Correlation IDs** - Every HTTP request now carries `request_id` and `session_id` through async execution and durable workers for end-to-end log tracing ([#1320](https://github.com/everruns/everruns/pull/1320))

### What's Changed

- refactor(auth): unify login-page resume contract on return_to ([#1325](https://github.com/everruns/everruns/pull/1325))
- feat(runtime): add durable-agnostic host planning ([#1311](https://github.com/everruns/everruns/pull/1311))
- refactor(server): introduce domain modules and delete service layer duplication ([#1318](https://github.com/everruns/everruns/pull/1318))
- chore(deps): bump dompurify from 3.3.3 to 3.4.0 in /apps/ui ([#1312](https://github.com/everruns/everruns/pull/1312))
- feat(observability): add request_id, session_id correlation IDs ([#1320](https://github.com/everruns/everruns/pull/1320))
- feat(session): include usage in get_session_info ([#1324](https://github.com/everruns/everruns/pull/1324))
- feat(models): add Claude Opus 4.7 ([#1323](https://github.com/everruns/everruns/pull/1323))
- fix(worker): emit session.idled when act tasks hit DLQ ([#1321](https://github.com/everruns/everruns/pull/1321))
- feat(monitors): add scheduled monitor support ([#1322](https://github.com/everruns/everruns/pull/1322))
- fix(worker): preserve inner act activity failures ([#1319](https://github.com/everruns/everruns/pull/1319))
- feat(setup): add LLM provider configuration to org setup page ([#1317](https://github.com/everruns/everruns/pull/1317))
- feat(ui): add profile menu extension point ([#1316](https://github.com/everruns/everruns/pull/1316))
- chore(cli): adopt everruns-sdk 0.1.8 ([#1314](https://github.com/everruns/everruns/pull/1314))
- feat(cli): add agent.toml support ([#1313](https://github.com/everruns/everruns/pull/1313))
- feat(apps): add AG-UI app channel ([#1307](https://github.com/everruns/everruns/pull/1307))
- feat(core): add background tool execution ([#1308](https://github.com/everruns/everruns/pull/1308))

## [0.8.13] - 2026-04-15

### Highlights

- **Embedded Runtime** - Everruns can now run embedded in-process with shared turn context and shared host orchestration, which closes the gap between local runtime and worker execution ([#1304](https://github.com/everruns/everruns/pull/1304), [#1306](https://github.com/everruns/everruns/pull/1306), [#1309](https://github.com/everruns/everruns/pull/1309))
- **Managed Session Sandboxes** - Session sandboxes now have an explicit managed lifecycle, which gives runtime-owned sandbox resources the same durability model as other session resources ([#1305](https://github.com/everruns/everruns/pull/1305))
- **UI Flow Tightening** - List pages now hydrate on the server and the shell chrome got smaller cleanup passes around density, warnings, and notifications ([#1299](https://github.com/everruns/everruns/pull/1299), [#1300](https://github.com/everruns/everruns/pull/1300), [#1302](https://github.com/everruns/everruns/pull/1302), [#1303](https://github.com/everruns/everruns/pull/1303))

### What's Changed

- feat(runtime): share host orchestration with worker ([#1309](https://github.com/everruns/everruns/pull/1309))
- feat(runtime): expose shared turn context ([#1306](https://github.com/everruns/everruns/pull/1306))
- feat(session): add managed session sandbox lifecycle ([#1305](https://github.com/everruns/everruns/pull/1305))
- feat(runtime): add embedded in-process runtime ([#1304](https://github.com/everruns/everruns/pull/1304))
- fix(ui): move sidebar notifications into account menu ([#1303](https://github.com/everruns/everruns/pull/1303))
- fix(core): advertise bash help in virtual bash ([#1301](https://github.com/everruns/everruns/pull/1301))
- fix(ui): tighten app density ([#1302](https://github.com/everruns/everruns/pull/1302))
- fix(ui): reuse settings warning notice ([#1300](https://github.com/everruns/everruns/pull/1300))
- chore(specs): drop release migration notes ([#1298](https://github.com/everruns/everruns/pull/1298))
- feat(ui): hydrate list pages on the server ([#1299](https://github.com/everruns/everruns/pull/1299))

## [0.8.12] - 2026-04-14

### Highlights

- **API Keys Are Personal** - API keys are now user-scoped instead of org-scoped, which aligns key auth with session auth and removes org binding drift ([#1293](https://github.com/everruns/everruns/pull/1293))
- **Form Validation Tightening** - Core UI forms now use Zod validation, catching invalid input earlier and making client-side errors more consistent ([#1294](https://github.com/everruns/everruns/pull/1294))
- **Auth + MCP Cleanup** - Auth redirect proxying and MCP endpoint simplification reduce auth friction and remove duplicated endpoint logic ([#1295](https://github.com/everruns/everruns/pull/1295), [#1289](https://github.com/everruns/everruns/pull/1289))

### What's Changed

- chore(deps): bump bashkit to v0.1.18 ([#1296](https://github.com/everruns/everruns/pull/1296))
- fix(ui): add auth redirect proxy ([#1295](https://github.com/everruns/everruns/pull/1295))
- feat(ui): add zod validation to core forms ([#1294](https://github.com/everruns/everruns/pull/1294))
- refactor(auth): make API keys user-scoped instead of org-scoped ([#1293](https://github.com/everruns/everruns/pull/1293))
- refactor(mcp): simplify MCP endpoint, remove duplication ([#1289](https://github.com/everruns/everruns/pull/1289))
- docs: rename Capabilities tab to Built-ins, add harness pages ([#1292](https://github.com/everruns/everruns/pull/1292))
- feat(models): rename installed to enabled for LLM model visibility ([#1291](https://github.com/everruns/everruns/pull/1291))
- fix(ui): remove rounded-* class violations across 55 components ([#1290](https://github.com/everruns/everruns/pull/1290))
- fix(rate-limit): raise default API rate limit from 120 to 1200 req/min ([#1288](https://github.com/everruns/everruns/pull/1288))
- ci: reduce CI waste and improve cache sharing ([#1287](https://github.com/everruns/everruns/pull/1287))

### Migration Notes

**0.8.11 → 0.8.12:** Released `0.8.11` databases migrate forward normally with `013_v0.8.12.sql`. Fresh database required only if you already applied the unreleased `013_rename_installed_to_enabled.sql` and `014_api_keys_user_scoped.sql` migrations from `main`.

## [0.8.11] - 2026-04-13

### Highlights

- **Container Sandbox** — Built-in `coding-container` harness with Docker Engine client, capability/tools scaffold, threat model, docs, and full integration parity ([#1276](https://github.com/everruns/everruns/pull/1276), [#1278](https://github.com/everruns/everruns/pull/1278), [#1279](https://github.com/everruns/everruns/pull/1279))
- **MCP Resources & Multi-Org** — `resources/list` and `resources/read` methods, multi-org OAuth support, direct service call dispatch ([#1259](https://github.com/everruns/everruns/pull/1259), [#1271](https://github.com/everruns/everruns/pull/1271), [#1272](https://github.com/everruns/everruns/pull/1272))
- **Session Resource Registry** — Generic session-scoped resource tracking for sandboxes, subagents, and background work ([#1274](https://github.com/everruns/everruns/pull/1274))
- **Auth Hardening** — Scoped API key cache per org, Secure cookie flag, default org harness init ([#1282](https://github.com/everruns/everruns/pull/1282), [#1284](https://github.com/everruns/everruns/pull/1284), [#1275](https://github.com/everruns/everruns/pull/1275))

### What's Changed

- feat(mcp): replace HTTP/router dispatch with direct service calls ([#1272](https://github.com/everruns/everruns/pull/1272))
- feat(mcp): add multi-org support for OAuth MCP clients ([#1271](https://github.com/everruns/everruns/pull/1271))
- feat(mcp): implement resources/list and resources/read methods ([#1259](https://github.com/everruns/everruns/pull/1259))
- feat(container-sandbox): add Docker Engine REST API client ([#1276](https://github.com/everruns/everruns/pull/1276))
- feat(container-sandbox): add capability, tools, and crate scaffold ([#1278](https://github.com/everruns/everruns/pull/1278))
- feat(container-sandbox): harness, threat model, docs, and integration parity ([#1279](https://github.com/everruns/everruns/pull/1279))
- feat(capabilities): mount platform docs in chat via virtual filesystem ([#1273](https://github.com/everruns/everruns/pull/1273))
- feat(api): session resource registry ([#1274](https://github.com/everruns/everruns/pull/1274))
- feat(flags): enable notifications feature flag in dev ([#1283](https://github.com/everruns/everruns/pull/1283))
- fix(auth): ensure default org gets harnesses via init_org ([#1275](https://github.com/everruns/everruns/pull/1275))
- fix(auth): add missing Secure flag to switch-org cookie ([#1282](https://github.com/everruns/everruns/pull/1282))
- fix(auth): scope API key query cache per org ([#1284](https://github.com/everruns/everruns/pull/1284))
- revert(infra): remove sandbox VPS infra (belongs in SaaS repo) ([#1281](https://github.com/everruns/everruns/pull/1281))
- chore(specs): simplify specs - remove duplication and trim code-mirroring content ([#1285](https://github.com/everruns/everruns/pull/1285))

## [0.8.10] - 2026-04-11

### Highlights

- **MCP Endpoint Improvements** — In-process router dispatch replaces HTTP loopback, fuzzy search in discover, pagination in list tools, local `--help`, cleaner execute output ([#1269](https://github.com/everruns/everruns/pull/1269), [#1255](https://github.com/everruns/everruns/pull/1255), [#1260](https://github.com/everruns/everruns/pull/1260), [#1264](https://github.com/everruns/everruns/pull/1264), [#1265](https://github.com/everruns/everruns/pull/1265))
- **Evals Improvements** — Composable `EvalTarget` replaces fixed harness/agent pair, post messages for benchmark-style scoring, eval run workflow ([#1239](https://github.com/everruns/everruns/pull/1239), [#1248](https://github.com/everruns/everruns/pull/1248))
- **Virtual Readonly Mounts** — Session filesystem gains readonly mount support for injecting host-side content ([#1249](https://github.com/everruns/everruns/pull/1249))

### What's Changed

- feat(capabilities): gate Docker capability behind feature flag ([#1268](https://github.com/everruns/everruns/pull/1268))
- feat(mcp): replace HTTP loopback with in-process router dispatch ([#1269](https://github.com/everruns/everruns/pull/1269))
- feat(fs): add virtual readonly mounts for session filesystem ([#1249](https://github.com/everruns/everruns/pull/1249))
- feat(mcp): add local --help for all built-in commands ([#1265](https://github.com/everruns/everruns/pull/1265))
- feat(mcp): preserve self_url and view_url in execute tool summary output ([#1262](https://github.com/everruns/everruns/pull/1262))
- feat(mcp): simplify execute tool output to plain text ([#1264](https://github.com/everruns/everruns/pull/1264))
- feat(api): add url and view_url fields to all resource API responses ([#1261](https://github.com/everruns/everruns/pull/1261))
- feat(mcp): improve discover tool with fuzzy search, clean output, and --all flag ([#1260](https://github.com/everruns/everruns/pull/1260))
- feat(mcp): improve execute tool description for LLM consumers ([#1263](https://github.com/everruns/everruns/pull/1263))
- feat(mcp): add pagination and summary to all list built-in tools ([#1255](https://github.com/everruns/everruns/pull/1255))
- feat(evals): add post messages and implement eval run workflow ([#1248](https://github.com/everruns/everruns/pull/1248))
- feat(evals): replace harness_id/agent_id with EvalTarget ([#1239](https://github.com/everruns/everruns/pull/1239))
- feat(server): restructure routing and fix MCP OAuth end-to-end ([#1250](https://github.com/everruns/everruns/pull/1250))
- feat(harness): add coding-daytona built-in harness ([#1241](https://github.com/everruns/everruns/pull/1241))
- feat(ui): add org setup page shown after org creation ([#1257](https://github.com/everruns/everruns/pull/1257))
- feat(ui): add MCP connect button to sidebar header ([#1240](https://github.com/everruns/everruns/pull/1240))
- feat(ui): align harness display_name with agent pattern ([#1246](https://github.com/everruns/everruns/pull/1246))
- fix(auth): resolve org from DB instead of stale JWT in ResolvedOrg ([#1256](https://github.com/everruns/everruns/pull/1256))
- fix(ci): repair SDK compat, CLI E2E tests and build gate ([#1266](https://github.com/everruns/everruns/pull/1266))
- fix(ci): remove redundant version from generated Homebrew formula ([#1237](https://github.com/everruns/everruns/pull/1237))
- fix(ci): wrap linux url/sha256 in CPU conditional ([#1238](https://github.com/everruns/everruns/pull/1238))
- refactor(agents): use "import" verb and unify import endpoint ([#1243](https://github.com/everruns/everruns/pull/1243))
- refactor(core): extract AgentConfigOverlay for composable config merging ([#1244](https://github.com/everruns/everruns/pull/1244))
- refactor(auth): extract API key CRUD routes from auth_routes() ([#1253](https://github.com/everruns/everruns/pull/1253))
- refactor(ui): extract design-system.css from globals.css ([#1254](https://github.com/everruns/everruns/pull/1254))
- refactor(ui): redesign default tool result rendering ([#1245](https://github.com/everruns/everruns/pull/1245))
- test(durable): add agent execution reliability tests ([#1252](https://github.com/everruns/everruns/pull/1252))
- test(ui): add API key org binding test case ([#1258](https://github.com/everruns/everruns/pull/1258))
- test(ui): update test cases for addressable naming ([#1242](https://github.com/everruns/everruns/pull/1242))
- docs: redraw all diagrams as hand-authored SVGs per diagrams spec ([#1236](https://github.com/everruns/everruns/pull/1236))
- chore(specs): document migrations approach ([#1267](https://github.com/everruns/everruns/pull/1267))
- chore(specs): document eval post field and update run execution flow ([#1247](https://github.com/everruns/everruns/pull/1247))
- chore(deps): bump the npm_and_yarn group across 2 directories with 3 updates ([#1251](https://github.com/everruns/everruns/pull/1251))
- chore(deps): bump the npm_and_yarn group across 2 directories with 2 updates ([#1193](https://github.com/everruns/everruns/pull/1193))

### Migration Notes

Migrations squashed: `011_evals_target.sql` + `012_evals_post.sql` → `011_v0.8.10.sql`. In-place upgrade from 0.8.9 works — the squashed migration applies on top of existing `010_v0.8.9` as a normal incremental migration.

## [0.8.9] - 2026-04-08

### Highlights

- **Budgeting System** — Extensible metering, rules, soft enforcement, real `check_budget` tool via gRPC, CLI `--budget-limit`, and MCP support ([#1146](https://github.com/everruns/everruns/pull/1146), [#1208](https://github.com/everruns/everruns/pull/1208), [#1187](https://github.com/everruns/everruns/pull/1187))
- **NATS Pub/Sub for Event Delivery** — Ephemeral events skip PostgreSQL via push-based SSE, NATS pub/sub for task notifications, fire-and-forget gRPC with safe PG fallback ([#1147](https://github.com/everruns/everruns/pull/1147), [#1159](https://github.com/everruns/everruns/pull/1159), [#1161](https://github.com/everruns/everruns/pull/1161), [#1156](https://github.com/everruns/everruns/pull/1156))
- **Tool Output Optimizations** — Tree-sitter structural outlines, content-type-aware read defaults, output verbosity controls, priority-aware truncation, persistent exec output, and hard-limit safety net ([#1199](https://github.com/everruns/everruns/pull/1199), [#1196](https://github.com/everruns/everruns/pull/1196), [#1195](https://github.com/everruns/everruns/pull/1195), [#1197](https://github.com/everruns/everruns/pull/1197), [#1153](https://github.com/everruns/everruns/pull/1153))
- **Network Access Lists** — URL allowlist/blocklist per harness, agent, or session with Ed25519 request signing for HTTP-capable kits ([#1185](https://github.com/everruns/everruns/pull/1185), [#1172](https://github.com/everruns/everruns/pull/1172))
- **Daytona Integration Stabilization** — New `daytona_list_snapshots` and `daytona_api_call` tools, heartbeat fixes, diagnostic hints for signal exits, exec timeout bump to 5m ([#1202](https://github.com/everruns/everruns/pull/1202), [#1206](https://github.com/everruns/everruns/pull/1206), [#1207](https://github.com/everruns/everruns/pull/1207), [#1139](https://github.com/everruns/everruns/pull/1139))

### What's Changed

- feat(budgeting): extensible budgeting system with metering, rules, and agent awareness ([#1146](https://github.com/everruns/everruns/pull/1146)) by [@chaliy](https://github.com/chaliy)
- feat(budgeting): implement real check_budget tool via gRPC ([#1208](https://github.com/everruns/everruns/pull/1208)) by [@chaliy](https://github.com/chaliy)
- feat(cli): add --budget-limit to sessions create, budget support in MCP ([#1187](https://github.com/everruns/everruns/pull/1187)) by [@chaliy](https://github.com/chaliy)
- feat(server): EventDelivery abstraction — ephemeral events skip PG, push-based SSE ([#1147](https://github.com/everruns/everruns/pull/1147)) by [@chaliy](https://github.com/chaliy)
- feat(server): NATS pub/sub for task notifications (Phase 3) ([#1159](https://github.com/everruns/everruns/pull/1159)) by [@chaliy](https://github.com/chaliy)
- feat: NATS end-to-end operational readiness (Phase 3.5) ([#1161](https://github.com/everruns/everruns/pull/1161)) by [@chaliy](https://github.com/chaliy)
- feat(worker): fire-and-forget gRPC for ephemeral deltas, safe PG fallback ([#1156](https://github.com/everruns/everruns/pull/1156)) by [@chaliy](https://github.com/chaliy)
- feat(core): tree-sitter structural outlines for read_file ([#1199](https://github.com/everruns/everruns/pull/1199)) by [@chaliy](https://github.com/chaliy)
- feat(core): content-type-aware read defaults for read_file (EVE-249) ([#1196](https://github.com/everruns/everruns/pull/1196)) by [@chaliy](https://github.com/chaliy)
- feat(core): add output verbosity parameter to all exec tools ([#1195](https://github.com/everruns/everruns/pull/1195)) by [@chaliy](https://github.com/chaliy)
- feat(core): persist exec output to /.outputs/ with separate stdout/stderr (EVE-245) ([#1197](https://github.com/everruns/everruns/pull/1197)) by [@chaliy](https://github.com/chaliy)
- feat(core): add OutputHardLimitHook for tool result size safety net ([#1153](https://github.com/everruns/everruns/pull/1153)) by [@chaliy](https://github.com/chaliy)
- feat(core): add PostToolExecHook and tool output persistence (EVE-222) ([#1148](https://github.com/everruns/everruns/pull/1148)) by [@chaliy](https://github.com/chaliy)
- feat(core): add output-economy hints to exec tool system prompts (EVE-223) ([#1150](https://github.com/everruns/everruns/pull/1150)) by [@chaliy](https://github.com/chaliy)
- feat(core): add system prompt guidance for read_file economy ([#1186](https://github.com/everruns/everruns/pull/1186)) by [@chaliy](https://github.com/chaliy)
- feat(core): add offset/limit pagination to read_file ([#1184](https://github.com/everruns/everruns/pull/1184)) by [@chaliy](https://github.com/chaliy)
- feat(core): add tool output sanitizer for exec tools (EVE-221) ([#1138](https://github.com/everruns/everruns/pull/1138)) by [@chaliy](https://github.com/chaliy)
- feat(core): priority-aware truncation for exec output by [@chaliy](https://github.com/chaliy)
- feat(core): add network access list for harness, agent, session ([#1185](https://github.com/everruns/everruns/pull/1185)) by [@chaliy](https://github.com/chaliy)
- feat(web_fetch): add Ed25519 request signing and key discovery ([#1172](https://github.com/everruns/everruns/pull/1172)) by [@chaliy](https://github.com/chaliy)
- feat(server): add tool_output_persistence to Generic harness ([#1194](https://github.com/everruns/everruns/pull/1194)) by [@chaliy](https://github.com/chaliy)
- feat(core): capture bashkit ToolOutputMetadata for observability (EVE-240) ([#1182](https://github.com/everruns/everruns/pull/1182)) by [@chaliy](https://github.com/chaliy)
- feat(core): add bashkit native cancellation support by [@chaliy](https://github.com/chaliy)
- feat(core): wire session locale to bashkit builder by [@chaliy](https://github.com/chaliy)
- feat(core): operation-based tool narration via narration_noun hint ([#1221](https://github.com/everruns/everruns/pull/1221)) by [@chaliy](https://github.com/chaliy)
- feat(core): add loop detection capability via MessageFilterProvider ([#1154](https://github.com/everruns/everruns/pull/1154)) by [@chaliy](https://github.com/chaliy)
- feat(core): make max_iterations configurable per agent/session ([#1165](https://github.com/everruns/everruns/pull/1165)) by [@chaliy](https://github.com/chaliy)
- feat(compaction): lower keep_recent_tool_outputs default from 5 to 2 (EVE-224) ([#1152](https://github.com/everruns/everruns/pull/1152)) by [@chaliy](https://github.com/chaliy)
- feat(harness): add addressable name for harnesses ([#1209](https://github.com/everruns/everruns/pull/1209)) by [@chaliy](https://github.com/chaliy)
- feat(harness): expose stable name in API, CLI, and OpenAPI ([#1213](https://github.com/everruns/everruns/pull/1213)) by [@chaliy](https://github.com/chaliy)
- feat(harnesses): add interactive name availability check ([#1228](https://github.com/everruns/everruns/pull/1228)) by [@chaliy](https://github.com/chaliy)
- feat(harnesses): virtual default alias for harness lookup by [@chaliy](https://github.com/chaliy)
- feat(harnesses): reserve default in harness name validation by [@chaliy](https://github.com/chaliy)
- feat(agents): add addressable name for agents ([#1229](https://github.com/everruns/everruns/pull/1229)) by [@chaliy](https://github.com/chaliy)
- feat(agents): wire addressable names through UI ([#1231](https://github.com/everruns/everruns/pull/1231)) by [@chaliy](https://github.com/chaliy)
- feat(orgs): accept harness name when setting org default by [@chaliy](https://github.com/chaliy)
- feat(daytona): add daytona_list_snapshots tool ([#1202](https://github.com/everruns/everruns/pull/1202)) by [@chaliy](https://github.com/chaliy)
- feat(daytona): add opt-in daytona_api_call tool for direct API access ([#1206](https://github.com/everruns/everruns/pull/1206)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): add JSONL export endpoint, CLI command, and UI button ([#1181](https://github.com/everruns/everruns/pull/1181)) by [@chaliy](https://github.com/chaliy)
- feat(server): add audit logging for SaaS management ops ([#1176](https://github.com/everruns/everruns/pull/1176)) by [@chaliy](https://github.com/chaliy)
- feat(audit): add audit logging abstraction with domains and AOP macro (EVE-226) by [@chaliy](https://github.com/chaliy)
- feat(cli): add --secret flag for session-scoped secrets ([#1144](https://github.com/everruns/everruns/pull/1144)) by [@chaliy](https://github.com/chaliy)
- feat(cli): add connections command for headless API key management ([#1143](https://github.com/everruns/everruns/pull/1143)) by [@chaliy](https://github.com/chaliy)
- feat(cli): support initial_files glob patterns in agent frontmatter ([#1220](https://github.com/everruns/everruns/pull/1220)) by [@chaliy](https://github.com/chaliy)
- feat(ui): replace thinking indicator with combo wave bar ([#1201](https://github.com/everruns/everruns/pull/1201)) by [@chaliy](https://github.com/chaliy)
- feat(ui): expand Ctrl+K search with Evals, Apps, Agent Identities ([#1216](https://github.com/everruns/everruns/pull/1216)) by [@chaliy](https://github.com/chaliy)
- feat(events): emit file.written SSE event on session file create/update ([#1162](https://github.com/everruns/everruns/pull/1162)) by [@chaliy](https://github.com/chaliy)
- feat(browserless): persist cookies across REST-mode tool calls ([#1169](https://github.com/everruns/everruns/pull/1169)) by [@chaliy](https://github.com/chaliy)
- feat(browserless): configurable API and WebSocket base URLs ([#1166](https://github.com/everruns/everruns/pull/1166)) by [@chaliy](https://github.com/chaliy)
- feat(browserless): support returning both screenshot and content from browserless_interact ([#1163](https://github.com/everruns/everruns/pull/1163)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): use separate session for heartbeat probes (EVE-255) ([#1207](https://github.com/everruns/everruns/pull/1207)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): wrap exec commands in subshell to prevent session termination ([#1204](https://github.com/everruns/everruns/pull/1204)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): add diagnostic hints for signal-based exit codes ([#1205](https://github.com/everruns/everruns/pull/1205)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): bump default exec timeout from 2m to 5m ([#1139](https://github.com/everruns/everruns/pull/1139)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): auto-source shell profiles before every exec command ([#1142](https://github.com/everruns/everruns/pull/1142)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): increase stale-session threshold for long builds ([#1134](https://github.com/everruns/everruns/pull/1134)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): surface tool defaults in descriptions ([#1155](https://github.com/everruns/everruns/pull/1155)) by [@chaliy](https://github.com/chaliy)
- fix(ui): fix streaming cursor artifact rendering on own line ([#1234](https://github.com/everruns/everruns/pull/1234)) by [@chaliy](https://github.com/chaliy)
- fix(ui): fix list key props in agent pages ([#1233](https://github.com/everruns/everruns/pull/1233)) by [@chaliy](https://github.com/chaliy)
- fix(ui): fix streaming cursor artifact on next line ([#1230](https://github.com/everruns/everruns/pull/1230)) by [@chaliy](https://github.com/chaliy)
- fix(ui): fix chat message ordering and input typing performance ([#1222](https://github.com/everruns/everruns/pull/1222)) by [@chaliy](https://github.com/chaliy)
- fix(ui): show friendly label in parent harness select ([#1218](https://github.com/everruns/everruns/pull/1218)) by [@chaliy](https://github.com/chaliy)
- fix(ui): filter model selectors to only show installed models ([#1217](https://github.com/everruns/everruns/pull/1217)) by [@chaliy](https://github.com/chaliy)
- fix(agents): enforce addressable name validation across all creation paths ([#1232](https://github.com/everruns/everruns/pull/1232)) by [@chaliy](https://github.com/chaliy)
- fix(server): publish input.message events to shared EventDelivery ([#1225](https://github.com/everruns/everruns/pull/1225)) by [@chaliy](https://github.com/chaliy)
- fix(server): look up agents by public_id, not internal UUID ([#1178](https://github.com/everruns/everruns/pull/1178)) by [@chaliy](https://github.com/chaliy)
- fix(core): empty id/search crash in read_capabilities and tool error logging ([#1215](https://github.com/everruns/everruns/pull/1215)) by [@chaliy](https://github.com/chaliy)
- fix(core): skip AGENTS.md read on message-filter-only path ([#1164](https://github.com/everruns/everruns/pull/1164)) by [@chaliy](https://github.com/chaliy)
- fix(core): delegate bash tool input_schema() to bashkit by [@chaliy](https://github.com/chaliy)
- fix(tools): disambiguate session read_file from sandbox file tools ([#1203](https://github.com/everruns/everruns/pull/1203)) by [@chaliy](https://github.com/chaliy)
- fix(sessions): default to Generic harness when no harness_id specified ([#1179](https://github.com/everruns/everruns/pull/1179)) by [@chaliy](https://github.com/chaliy)
- fix(cli): replace raw reqwest budget calls with SDK ([#1200](https://github.com/everruns/everruns/pull/1200)) by [@chaliy](https://github.com/chaliy)
- fix(cli): use SDK for connections remove, document model gaps ([#1175](https://github.com/everruns/everruns/pull/1175)) by [@chaliy](https://github.com/chaliy)
- fix(cli): use SDK set_secrets instead of raw reqwest ([#1174](https://github.com/everruns/everruns/pull/1174)) by [@chaliy](https://github.com/chaliy)
- fix(llm-drivers): use model profile max_output_tokens instead of hardcoded defaults ([#1160](https://github.com/everruns/everruns/pull/1160)) by [@chaliy](https://github.com/chaliy)
- fix(worker): in-turn message steering for mid-turn user messages ([#1137](https://github.com/everruns/everruns/pull/1137)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): surface clear error when CDP returns 403 ([#1167](https://github.com/everruns/everruns/pull/1167)) by [@chaliy](https://github.com/chaliy)
- fix(scripts): set WORKER_GRPC_AUTH_TOKEN in start-all mode ([#1135](https://github.com/everruns/everruns/pull/1135)) by [@chaliy](https://github.com/chaliy)
- fix(example): use ADDR env var so server listens on correct port ([#1145](https://github.com/everruns/everruns/pull/1145)) by [@chaliy](https://github.com/chaliy)
- fix(ci): replace deprecated macos-13 runner with macos-latest ([#1214](https://github.com/everruns/everruns/pull/1214)) by [@chaliy](https://github.com/chaliy)
- fix(docs): fix code block background colors and upgrade deps ([#1177](https://github.com/everruns/everruns/pull/1177)) by [@chaliy](https://github.com/chaliy)
- fix(docs): improve code block syntax highlighting ([#1158](https://github.com/everruns/everruns/pull/1158)) by [@chaliy](https://github.com/chaliy)
- refactor(core): extract persist_large_output helper and annotate truncated output ([#1188](https://github.com/everruns/everruns/pull/1188)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): use shared selector components in form pages ([#1219](https://github.com/everruns/everruns/pull/1219)) by [@chaliy](https://github.com/chaliy)
- chore(migrations): squash migrations 010-014 into v0.8.9 ([#1212](https://github.com/everruns/everruns/pull/1212)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump bashkit v0.1.14 → v0.1.15, adopt max_memory ([#1210](https://github.com/everruns/everruns/pull/1210)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump sdk, bashkit, and fetchkit ([#1171](https://github.com/everruns/everruns/pull/1171)) by [@chaliy](https://github.com/chaliy)
- chore: add .npmrc with ignore-scripts for supply-chain hardening ([#1170](https://github.com/everruns/everruns/pull/1170)) by [@chaliy](https://github.com/chaliy)
- chore: add nats-server to just init (setup.sh) ([#1168](https://github.com/everruns/everruns/pull/1168)) by [@chaliy](https://github.com/chaliy)
- chore(build): remove sccache integration ([#1151](https://github.com/everruns/everruns/pull/1151)) by [@chaliy](https://github.com/chaliy)
- feat(examples): add VictoriaMetrics to full docker-compose example ([#1149](https://github.com/everruns/everruns/pull/1149)) by [@chaliy](https://github.com/chaliy)
- docs: advanced guide for read-category tools and context economy ([#1198](https://github.com/everruns/everruns/pull/1198)) by [@chaliy](https://github.com/chaliy)
- docs: update context management docs for Generic harness ([#1136](https://github.com/everruns/everruns/pull/1136)) by [@chaliy](https://github.com/chaliy)

### Migration Notes

**0.8.8 → 0.8.9:** Migrations squashed into v0.8.9 ([#1212](https://github.com/everruns/everruns/pull/1212)). Fresh database required.

## [0.8.8] - 2026-03-28

### Highlights

- **Everruns as MCP Server** — ScriptedTool-backed MCP endpoint with OAuth 2.1 PKCE authentication ([#1078](https://github.com/everruns/everruns/pull/1078), [#1092](https://github.com/everruns/everruns/pull/1092))
- **Persistent Memory Layer** — Cross-session memory capability for agents ([#1091](https://github.com/everruns/everruns/pull/1091))
- **New Sandbox Integrations** — Added E2B, Deno Deploy, Sprites, and PI sandbox providers ([#1038](https://github.com/everruns/everruns/pull/1038), [#1047](https://github.com/everruns/everruns/pull/1047), [#1076](https://github.com/everruns/everruns/pull/1076), [#1085](https://github.com/everruns/everruns/pull/1085))
- **API Hardening** — Per-IP rate limiting, configurable resource limits, error sanitization, and account deletion/export ([#1117](https://github.com/everruns/everruns/pull/1117), [#1119](https://github.com/everruns/everruns/pull/1119), [#1116](https://github.com/everruns/everruns/pull/1116), [#1123](https://github.com/everruns/everruns/pull/1123))
- **Prometheus /metrics** — Production-ready metrics endpoint with horizontal scaling support ([#1101](https://github.com/everruns/everruns/pull/1101), [#1106](https://github.com/everruns/everruns/pull/1106))
- **Started Work on Evals Subsystem** — User-facing eval system for agents and harnesses, gated behind experimental feature flag ([#1121](https://github.com/everruns/everruns/pull/1121), [#1122](https://github.com/everruns/everruns/pull/1122))

### What's Changed

- feat(mcp): ScriptedTool-backed MCP endpoint at /mcp ([#1078](https://github.com/everruns/everruns/pull/1078)) by [@chaliy](https://github.com/chaliy)
- feat(auth): add MCP OAuth 2.1 with PKCE for MCP client authentication ([#1092](https://github.com/everruns/everruns/pull/1092)) by [@chaliy](https://github.com/chaliy)
- feat(memory): add persistent cross-session memory capability ([#1091](https://github.com/everruns/everruns/pull/1091)) by [@chaliy](https://github.com/chaliy)
- feat(e2b): add cloud sandbox integration ([#1038](https://github.com/everruns/everruns/pull/1038)) by [@chaliy](https://github.com/chaliy)
- feat(deno): add Deno Deploy sandbox integration ([#1047](https://github.com/everruns/everruns/pull/1047)) by [@chaliy](https://github.com/chaliy)
- feat(deno): bring Deno integration to parity with Daytona ([#1052](https://github.com/everruns/everruns/pull/1052)) by [@chaliy](https://github.com/chaliy)
- feat(sprites): add Sprites sandbox integration ([#1076](https://github.com/everruns/everruns/pull/1076)) by [@chaliy](https://github.com/chaliy)
- feat(pi): add PI sandbox coding agent capability ([#1085](https://github.com/everruns/everruns/pull/1085)) by [@chaliy](https://github.com/chaliy)
- feat(server): add Prometheus /metrics endpoint ([#1101](https://github.com/everruns/everruns/pull/1101)) by [@chaliy](https://github.com/chaliy)
- feat(evals): add user-facing eval system for agents and harnesses ([#1121](https://github.com/everruns/everruns/pull/1121)) by [@chaliy](https://github.com/chaliy)
- feat(evals): gate evals behind experimental feature flag ([#1122](https://github.com/everruns/everruns/pull/1122)) by [@chaliy](https://github.com/chaliy)
- feat(server): add account deletion and data export endpoints ([#1123](https://github.com/everruns/everruns/pull/1123)) by [@chaliy](https://github.com/chaliy)
- feat(api): add global per-IP API rate limiting middleware ([#1119](https://github.com/everruns/everruns/pull/1119)) by [@chaliy](https://github.com/chaliy)
- feat(api): add configurable resource limits for orgs, members, API keys ([#1117](https://github.com/everruns/everruns/pull/1117)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add custom error pages (404, 500) ([#1118](https://github.com/everruns/everruns/pull/1118)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add mermaid diagram rendering to chat messages ([#1073](https://github.com/everruns/everruns/pull/1073)) by [@chaliy](https://github.com/chaliy)
- feat(cli): add --writable flag for initial-files-dir ([#1128](https://github.com/everruns/everruns/pull/1128)) by [@chaliy](https://github.com/chaliy)
- feat(cli): rename .syncignore to .everrunsignore ([#1104](https://github.com/everruns/everruns/pull/1104)) by [@chaliy](https://github.com/chaliy)
- feat(cli): add sessions watch command for real-time monitoring ([#1046](https://github.com/everruns/everruns/pull/1046)) by [@chaliy](https://github.com/chaliy)
- feat(cli): remove default timeout from chat command ([#1044](https://github.com/everruns/everruns/pull/1044)) by [@chaliy](https://github.com/chaliy)
- feat(harness): enable compaction by default on Generic harness ([#1126](https://github.com/everruns/everruns/pull/1126)) by [@chaliy](https://github.com/chaliy)
- feat(apps): support multiple channels per app ([#1088](https://github.com/everruns/everruns/pull/1088)) by [@chaliy](https://github.com/chaliy)
- feat(sessions): add session-level system_prompt and initial_files overrides ([#1095](https://github.com/everruns/everruns/pull/1095)) by [@chaliy](https://github.com/chaliy)
- feat(core): add multi-platform channel abstractions ([#1080](https://github.com/everruns/everruns/pull/1080)) by [@chaliy](https://github.com/chaliy)
- feat(core): add ToolHints to tool definitions ([#1074](https://github.com/everruns/everruns/pull/1074)) by [@chaliy](https://github.com/chaliy)
- feat(events): add tool.output.delta for streamed tool output ([#1086](https://github.com/everruns/everruns/pull/1086)) by [@chaliy](https://github.com/chaliy)
- feat(daytona): stream exec output in real time via tool.output.delta ([#1096](https://github.com/everruns/everruns/pull/1096)) by [@chaliy](https://github.com/chaliy)
- feat(browserless): add tool.progress streaming for status feedback ([#1051](https://github.com/everruns/everruns/pull/1051)) by [@chaliy](https://github.com/chaliy)
- feat(browserless): add secret references in interact steps ([#1042](https://github.com/everruns/everruns/pull/1042)) by [@chaliy](https://github.com/chaliy)
- feat(blueprints): implement agent blueprints infrastructure ([#1055](https://github.com/everruns/everruns/pull/1055)) by [@chaliy](https://github.com/chaliy)
- feat(agent-identities): add identity-scoped connections ([#1034](https://github.com/everruns/everruns/pull/1034)) by [@chaliy](https://github.com/chaliy)
- feat(server): resolve connections from agent identity on session ([#1039](https://github.com/everruns/everruns/pull/1039)) by [@chaliy](https://github.com/chaliy)
- feat(cli): restore --initial-files-dir flag for agents create/update ([#1064](https://github.com/everruns/everruns/pull/1064)) by [@chaliy](https://github.com/chaliy)
- feat(core): add link-following hint to agent_instructions prompt ([e6ac5e28](https://github.com/everruns/everruns/commit/e6ac5e28)) by [@chaliy](https://github.com/chaliy)
- feat(agent-identity): align edit page with agent edit patterns and centralize locale/timezone ([7564d59d](https://github.com/everruns/everruns/commit/7564d59d)) by [@chaliy](https://github.com/chaliy)
- feat(deno): support personal tokens (ddp_...) in generic connection flow ([#1063](https://github.com/everruns/everruns/pull/1063)) by [@chaliy](https://github.com/chaliy)
- feat(ci): build server and worker binaries for Linux releases ([#1120](https://github.com/everruns/everruns/pull/1120)) by [@chaliy](https://github.com/chaliy)
- feat(ci): auto-update Homebrew formula after CLI releases ([#1090](https://github.com/everruns/everruns/pull/1090)) by [@chaliy](https://github.com/chaliy)
- feat(ci): add Sprites integration workflow with live API tests ([#1077](https://github.com/everruns/everruns/pull/1077)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): detect dead session shell and auto-recover ([#1129](https://github.com/everruns/everruns/pull/1129)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): normalize session paths in download_workspace ([#1127](https://github.com/everruns/everruns/pull/1127)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): handle empty path/branch and quote shell args in git_clone ([#1125](https://github.com/everruns/everruns/pull/1125)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): use proper encoding for binary files in download_workspace ([#1124](https://github.com/everruns/everruns/pull/1124)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): migrate exec to Session API with unified streaming ([#1108](https://github.com/everruns/everruns/pull/1108)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): wrap exec polling commands in sh -c for shell redirection ([#1105](https://github.com/everruns/everruns/pull/1105)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): use snapshot-based sizing instead of ignored resource params ([#1099](https://github.com/everruns/everruns/pull/1099)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): auto-renew sandbox lease during long-running exec ([#1087](https://github.com/everruns/everruns/pull/1087)) by [@chaliy](https://github.com/chaliy)
- fix(api): sanitize error responses to prevent internal detail leaks ([#1116](https://github.com/everruns/everruns/pull/1116)) by [@chaliy](https://github.com/chaliy)
- fix(deno): force HTTP/1.1 ALPN and add proxy auth for WebSocket ([#1114](https://github.com/everruns/everruns/pull/1114)) by [@chaliy](https://github.com/chaliy)
- fix(auth): return clear error when CLI login user has no orgs ([#1115](https://github.com/everruns/everruns/pull/1115)) by [@chaliy](https://github.com/chaliy)
- fix(cli): allow .agents/ directory in --initial-files-dir ([#1110](https://github.com/everruns/everruns/pull/1110)) by [@chaliy](https://github.com/chaliy)
- fix(capabilities): resolve dependencies in collect_capabilities ([#1113](https://github.com/everruns/everruns/pull/1113)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): use /chromium path, force HTTP/1.1 ALPN, add proxy support for CDP WebSocket ([#1112](https://github.com/everruns/everruns/pull/1112)) by [@chaliy](https://github.com/chaliy)
- fix(server): make Prometheus metrics correct under horizontal scaling ([#1106](https://github.com/everruns/everruns/pull/1106)) by [@chaliy](https://github.com/chaliy)
- fix(cli): replace chat polling with SSE streaming and efficient snapshot ([#1094](https://github.com/everruns/everruns/pull/1094)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove duplicate Connections header on agent identity page ([#1109](https://github.com/everruns/everruns/pull/1109)) by [@chaliy](https://github.com/chaliy)
- fix(ui): improve code block styling in light theme ([#1072](https://github.com/everruns/everruns/pull/1072)) by [@chaliy](https://github.com/chaliy)
- fix(ui): widen API key dialog and inline copy button ([#1035](https://github.com/everruns/everruns/pull/1035)) by [@chaliy](https://github.com/chaliy)
- fix(ui,docs): fix code block empty header bar and background contrast ([#1083](https://github.com/everruns/everruns/pull/1083)) by [@chaliy](https://github.com/chaliy)
- fix(worker): prevent concurrent turn corruption (EVE-170) ([#1037](https://github.com/everruns/everruns/pull/1037)) by [@chaliy](https://github.com/chaliy)
- fix(durable): notify workflow when reclaimed tasks are marked dead ([#1061](https://github.com/everruns/everruns/pull/1061)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): add timeouts to CdpSession connect and send_command ([#1059](https://github.com/everruns/everruns/pull/1059)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): accept HTTP 204 from v2 /active endpoint ([#1036](https://github.com/everruns/everruns/pull/1036)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): use correct env var name BROWSERLESS_TOKEN ([#1068](https://github.com/everruns/everruns/pull/1068)) by [@chaliy](https://github.com/chaliy)
- fix(e2b): align response structs with current E2B API format ([#1054](https://github.com/everruns/everruns/pull/1054)) by [@chaliy](https://github.com/chaliy)
- fix(server): include initial_files in agent upsert SQL query ([#1069](https://github.com/everruns/everruns/pull/1069)) by [@chaliy](https://github.com/chaliy)
- fix(images): use SessionId instead of Uuid for upload query parameter ([#1049](https://github.com/everruns/everruns/pull/1049)) by [@chaliy](https://github.com/chaliy)
- fix(cli): robust event filtering in chat polling ([#1062](https://github.com/everruns/everruns/pull/1062)) by [@chaliy](https://github.com/chaliy)
- fix(scripts): remove invalid `local` outside function in setup.sh ([#1093](https://github.com/everruns/everruns/pull/1093)) by [@chaliy](https://github.com/chaliy)
- fix(docs): fix mermaid diagram rendering in docs site ([#1075](https://github.com/everruns/everruns/pull/1075)) by [@chaliy](https://github.com/chaliy)
- fix(core): install rustls CryptoProvider at startup for parallel tool execution ([b1c19357](https://github.com/everruns/everruns/commit/b1c19357)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): declare session_storage as dependency ([b2b360b4](https://github.com/everruns/everruns/commit/b2b360b4)) by [@chaliy](https://github.com/chaliy)
- fix: rustls CryptoProvider in e2b test + renumber duplicate migration ([#1067](https://github.com/everruns/everruns/pull/1067)) by [@chaliy](https://github.com/chaliy)
- fix(ci): replace deprecated macos-13 runner with macos-latest ([#1033](https://github.com/everruns/everruns/pull/1033)) by [@chaliy](https://github.com/chaliy)
- refactor(auth): decouple CLI auth routes from BuiltinAuthBackend (EVE-176) ([#1050](https://github.com/everruns/everruns/pull/1050)) by [@chaliy](https://github.com/chaliy)
- refactor(platform): split platform management tools into read/write ([#1070](https://github.com/everruns/everruns/pull/1070)) by [@chaliy](https://github.com/chaliy)
- refactor(seed): move multi-org harness reconciliation to non-blocking background task ([#1082](https://github.com/everruns/everruns/pull/1082)) by [@chaliy](https://github.com/chaliy)
- refactor(skills): remove redundant bundled_files from activate_skill result ([#1040](https://github.com/everruns/everruns/pull/1040)) by [@chaliy](https://github.com/chaliy)
- perf(core): cache compiled regexes in skill.rs with LazyLock ([ad5f11e4](https://github.com/everruns/everruns/commit/ad5f11e4)) by [@chaliy](https://github.com/chaliy)
- test(mcp): add integration tests for MCP endpoint ([#1100](https://github.com/everruns/everruns/pull/1100)) by [@chaliy](https://github.com/chaliy)
- test(e2b): add integration tests and CI for E2B cloud sandbox ([#1048](https://github.com/everruns/everruns/pull/1048)) by [@chaliy](https://github.com/chaliy)
- test(browserless): add CI jobs for browserless integration tests ([#1053](https://github.com/everruns/everruns/pull/1053)) by [@chaliy](https://github.com/chaliy)
- test(agent-chat): add multi-turn conversation UI test case ([#1097](https://github.com/everruns/everruns/pull/1097)) by [@chaliy](https://github.com/chaliy)
- chore(migrations): squash v0.8.8 SQL migrations ([#1131](https://github.com/everruns/everruns/pull/1131)) by [@chaliy](https://github.com/chaliy)
- chore(deps): fix npm vulnerabilities and update deps ([#1130](https://github.com/everruns/everruns/pull/1130)) by [@chaliy](https://github.com/chaliy)
- chore(deps): upgrade notify 7→8.2, reqwest 0.13.1→0.13.2 ([#1043](https://github.com/everruns/everruns/pull/1043)) by [@chaliy](https://github.com/chaliy)
- chore: remove protoc build dependency ([#1079](https://github.com/everruns/everruns/pull/1079)) by [@chaliy](https://github.com/chaliy)
- chore(specs): add Figma design system reference to brand spec ([#1111](https://github.com/everruns/everruns/pull/1111)) by [@chaliy](https://github.com/chaliy)
- chore(specs): merge mcp-oauth.md into mcp.md ([#1103](https://github.com/everruns/everruns/pull/1103)) by [@chaliy](https://github.com/chaliy)
- chore(specs): remove implementation details that duplicate code ([#1089](https://github.com/everruns/everruns/pull/1089)) by [@chaliy](https://github.com/chaliy)
- chore(specs): remove temporary analysis, clarify durable memory principle ([#1081](https://github.com/everruns/everruns/pull/1081)) by [@chaliy](https://github.com/chaliy)
- chore(test-cases): fix structure, numbering, and spec compliance ([#1098](https://github.com/everruns/everruns/pull/1098)) by [@chaliy](https://github.com/chaliy)
- docs(daytona): mention all autocleanup timeouts in system prompt ([#1084](https://github.com/everruns/everruns/pull/1084)) by [@chaliy](https://github.com/chaliy)
- docs(cli): add Homebrew installation instructions ([#1060](https://github.com/everruns/everruns/pull/1060)) by [@chaliy](https://github.com/chaliy)

## [0.8.7] - 2026-03-22

### Highlights

- **Agent Identities** — Virtual principals for unattended execution across backend, API, DB, and UI ([#1029](https://github.com/everruns/everruns/pull/1029))
- **CLI + Interactive Login** — Install script, interactive OAuth login, file sync commands, and pre-built release binaries ([#1013](https://github.com/everruns/everruns/pull/1013), [#969](https://github.com/everruns/everruns/pull/969), [#968](https://github.com/everruns/everruns/pull/968), [#1000](https://github.com/everruns/everruns/pull/1000))
- **Session Filesystem** — Git version control for session files with hash-gated edit_file tool ([#979](https://github.com/everruns/everruns/pull/979), [#942](https://github.com/everruns/everruns/pull/942))
- **Localization** — Full Ukrainian chat UI coverage ([#1005](https://github.com/everruns/everruns/pull/1005))

### What's Changed

- feat(agent-identities): add agent identities across backend, API, DB, and UI ([#1029](https://github.com/everruns/everruns/pull/1029)) by [@chaliy](https://github.com/chaliy)
- feat(worker): increase default max concurrent tasks from 10 to 1000 ([#1027](https://github.com/everruns/everruns/pull/1027)) by [@chaliy](https://github.com/chaliy)
- feat(daytona): expose cpu, memory, and disk resource options on sandbox creation ([#1024](https://github.com/everruns/everruns/pull/1024)) by [@chaliy](https://github.com/chaliy)
- feat(daytona): add auto-archive and auto-delete lifecycle settings ([#1026](https://github.com/everruns/everruns/pull/1026)) by [@chaliy](https://github.com/chaliy)
- feat(core): protect skill content from context compaction ([#1022](https://github.com/everruns/everruns/pull/1022)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): add auth modes and OAuth connection flow ([#1018](https://github.com/everruns/everruns/pull/1018)) by [@chaliy](https://github.com/chaliy)
- feat(cli): add agents update command and --initial-files-dir flag ([#1020](https://github.com/everruns/everruns/pull/1020)) by [@chaliy](https://github.com/chaliy)
- feat(core): implement SearchCapable for bashkit indexed search ([#1014](https://github.com/everruns/everruns/pull/1014)) by [@chaliy](https://github.com/chaliy)
- feat(cli): add install script and just recipe ([#1013](https://github.com/everruns/everruns/pull/1013)) by [@chaliy](https://github.com/chaliy)
- feat(agents): upsert on import when agent ID exists ([#1010](https://github.com/everruns/everruns/pull/1010)) by [@chaliy](https://github.com/chaliy)
- feat(ci): publish pre-built CLI binaries to GitHub releases ([#1000](https://github.com/everruns/everruns/pull/1000)) by [@chaliy](https://github.com/chaliy)
- feat(server): add git version control for session filesystems ([#979](https://github.com/everruns/everruns/pull/979)) by [@chaliy](https://github.com/chaliy)
- feat(server): seed example agents during org init ([#985](https://github.com/everruns/everruns/pull/985)) by [@chaliy](https://github.com/chaliy)
- feat(cli): interactive login with localhost OAuth callback ([#969](https://github.com/everruns/everruns/pull/969)) by [@chaliy](https://github.com/chaliy)
- feat(skills): add ${SESSION_ID} and ${SKILL_DIR} variable substitution ([#974](https://github.com/everruns/everruns/pull/974)) by [@chaliy](https://github.com/chaliy)
- feat(cli): add file sync commands and comprehensive test coverage ([#968](https://github.com/everruns/everruns/pull/968)) by [@chaliy](https://github.com/chaliy)
- feat(core): add client hints mechanism and gate setup_connection ([#b04d6e28](https://github.com/everruns/everruns/commit/b04d6e28)) by [@chaliy](https://github.com/chaliy)
- feat(server): implement 5-minute timeout for waiting_for_tool_results sessions ([#961](https://github.com/everruns/everruns/pull/961)) by [@chaliy](https://github.com/chaliy)
- feat(core): cap tool result size to 64 KiB before sending to LLM ([#953](https://github.com/everruns/everruns/pull/953)) by [@chaliy](https://github.com/chaliy)
- feat(apps): add slack report-progress reply mode ([#954](https://github.com/everruns/everruns/pull/954)) by [@chaliy](https://github.com/chaliy)
- feat(harness): add instruction hierarchy to Generic harness system prompt ([#950](https://github.com/everruns/everruns/pull/950)) by [@chaliy](https://github.com/chaliy)
- feat(session-file-system): add hash-gated edit_file tool ([#942](https://github.com/everruns/everruns/pull/942)) by [@chaliy](https://github.com/chaliy)
- feat(harness): add inheritance and effective previews ([#932](https://github.com/everruns/everruns/pull/932)) by [@chaliy](https://github.com/chaliy)
- feat(skills): add model frontmatter field for per-skill model override ([#934](https://github.com/everruns/everruns/pull/934)) by [@chaliy](https://github.com/chaliy)
- feat(permissions): add skill-scoped permission rules ([#931](https://github.com/everruns/everruns/pull/931)) by [@chaliy](https://github.com/chaliy)
- feat(embedding): add PlatformDefinition for embeddable runtimes ([#929](https://github.com/everruns/everruns/pull/929)) by [@chaliy](https://github.com/chaliy)
- feat(anthropic): adopt model metadata from /v1/models API ([#925](https://github.com/everruns/everruns/pull/925)) by [@chaliy](https://github.com/chaliy)
- feat(core): add GPT-5.4 mini/nano profiles and tiered pricing support ([#927](https://github.com/everruns/everruns/pull/927)) by [@chaliy](https://github.com/chaliy)
- feat(skills): add context: fork and agent frontmatter fields ([#926](https://github.com/everruns/everruns/pull/926)) by [@chaliy](https://github.com/chaliy)
- feat(skills): add dynamic context injection via !command syntax ([#923](https://github.com/everruns/everruns/pull/923)) by [@chaliy](https://github.com/chaliy)
- feat(skills): positional argument substitution ([#914](https://github.com/everruns/everruns/pull/914)) by [@chaliy](https://github.com/chaliy)
- feat(skills): add disable-model-invocation frontmatter field ([#913](https://github.com/everruns/everruns/pull/913)) by [@chaliy](https://github.com/chaliy)
- feat(skills): add manual-ui-testing skill ([#912](https://github.com/everruns/everruns/pull/912)) by [@chaliy](https://github.com/chaliy)
- feat(core): enable Opus 4.6 1M context and add max_media limit ([#890](https://github.com/everruns/everruns/pull/890)) by [@chaliy](https://github.com/chaliy)
- feat(compaction): multi-strategy context compaction ([#883](https://github.com/everruns/everruns/pull/883)) by [@chaliy](https://github.com/chaliy)
- feat(docs): add Twitter/OG social card preview metadata ([#886](https://github.com/everruns/everruns/pull/886)) by [@chaliy](https://github.com/chaliy)
- feat(server): seed admin user at startup in admin auth mode ([#882](https://github.com/everruns/everruns/pull/882)) by [@chaliy](https://github.com/chaliy)
- fix(durable): strip null bytes from JSON before PostgreSQL jsonb insert ([#1031](https://github.com/everruns/everruns/pull/1031)) by [@chaliy](https://github.com/chaliy)
- fix(worker): treat Pending workflow as takeover-safe and cancel stale tasks ([#1025](https://github.com/everruns/everruns/pull/1025)) by [@chaliy](https://github.com/chaliy)
- fix(core): add fallback parsing for malformed SKILL.md YAML frontmatter ([#1021](https://github.com/everruns/everruns/pull/1021)) by [@chaliy](https://github.com/chaliy)
- fix(localization): finish Ukrainian chat UI coverage ([#1005](https://github.com/everruns/everruns/pull/1005)) by [@chaliy](https://github.com/chaliy)
- fix(auth): support API keys via standard Bearer scheme ([#1016](https://github.com/everruns/everruns/pull/1016)) by [@chaliy](https://github.com/chaliy)
- fix(cli): simplify install-cli recipe, fix version parsing ([#1017](https://github.com/everruns/everruns/pull/1017)) by [@chaliy](https://github.com/chaliy)
- fix(cli): fix four CLI bugs — streaming, upsert, capabilities list, optional harness ([#1009](https://github.com/everruns/everruns/pull/1009)) by [@chaliy](https://github.com/chaliy)
- fix(cli): show credentials path in status and fix macOS path docs ([#1008](https://github.com/everruns/everruns/pull/1008)) by [@chaliy](https://github.com/chaliy)
- fix: remove automatic agent seeding to prevent duplicates with examples ([#1004](https://github.com/everruns/everruns/pull/1004)) by [@chaliy](https://github.com/chaliy)
- fix(grpc): replace 150MB gRPC message limit with presigned URLs for images ([#1001](https://github.com/everruns/everruns/pull/1001)) by [@chaliy](https://github.com/chaliy)
- fix(core): make session_interact schema OpenAI-compatible ([#996](https://github.com/everruns/everruns/pull/996)) by [@chaliy](https://github.com/chaliy)
- fix(core): add missing properties to object tool schemas ([#984](https://github.com/everruns/everruns/pull/984)) by [@chaliy](https://github.com/chaliy)
- fix(platform): default harness_id to Generic in manage_sessions ([#982](https://github.com/everruns/everruns/pull/982)) by [@chaliy](https://github.com/chaliy)
- fix(grpc): unify gRPC error handling across 3 crates ([#980](https://github.com/everruns/everruns/pull/980)) by [@chaliy](https://github.com/chaliy)
- fix(api): validate virtual capability references on write ([#981](https://github.com/everruns/everruns/pull/981)) by [@chaliy](https://github.com/chaliy)
- fix(ui): add informative tooltip to chat sidebar warning badge ([#973](https://github.com/everruns/everruns/pull/973)) by [@chaliy](https://github.com/chaliy)
- fix(worker): use per-provider circuit breaker keys ([#971](https://github.com/everruns/everruns/pull/971)) by [@chaliy](https://github.com/chaliy)
- fix(grpc): add GetMessage RPC to replace O(n) message lookup ([#970](https://github.com/everruns/everruns/pull/970)) by [@chaliy](https://github.com/chaliy)
- fix(ui): replace unsafe type casts with type guards ([#967](https://github.com/everruns/everruns/pull/967)) by [@chaliy](https://github.com/chaliy)
- fix(ui): prevent schedules table horizontal overflow at 1280px viewport ([#4b6fcf4f](https://github.com/everruns/everruns/commit/4b6fcf4f)) by [@chaliy](https://github.com/chaliy)
- fix(core): remove top-level oneOf from edit_file tool schema ([#966](https://github.com/everruns/everruns/pull/966)) by [@chaliy](https://github.com/chaliy)
- fix(ui): make org switching atomic with cookie sync and query invalidation ([#964](https://github.com/everruns/everruns/pull/964)) by [@chaliy](https://github.com/chaliy)
- fix(ui): deduplicate initial events REST fetch on chat page load ([#963](https://github.com/everruns/everruns/pull/963)) by [@chaliy](https://github.com/chaliy)
- fix(ui): unify API error handling through centralized client ([#962](https://github.com/everruns/everruns/pull/962)) by [@chaliy](https://github.com/chaliy)
- fix(security): encrypt app channel_config secrets at rest ([#960](https://github.com/everruns/everruns/pull/960)) by [@chaliy](https://github.com/chaliy)
- fix(auth-sync): support authoritative org membership updates and removals ([#952](https://github.com/everruns/everruns/pull/952)) by [@chaliy](https://github.com/chaliy)
- fix(ui): constrain ScrollArea max-height overflow ([#956](https://github.com/everruns/everruns/pull/956)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove chat picker inset chrome ([#947](https://github.com/everruns/everruns/pull/947)) by [@chaliy](https://github.com/chaliy)
- fix(api): return 404 for missing app harness and agent references ([#939](https://github.com/everruns/everruns/pull/939)) by [@chaliy](https://github.com/chaliy)
- fix(worker): skip InputAtom when resuming after connection_required ([#bdb47f47](https://github.com/everruns/everruns/commit/bdb47f47)) by [@chaliy](https://github.com/chaliy)
- fix(core): deduplicate tools by name in RuntimeAgentBuilder ([#946](https://github.com/everruns/everruns/pull/946)) by [@chaliy](https://github.com/chaliy)
- fix(worker): skip retries for non-retryable durable task errors ([#944](https://github.com/everruns/everruns/pull/944)) by [@chaliy](https://github.com/chaliy)
- fix(ui): deduplicate utility functions across frontend ([#941](https://github.com/everruns/everruns/pull/941)) by [@chaliy](https://github.com/chaliy)
- fix(api): return 404 for missing harness IDs in update and destroy ([#938](https://github.com/everruns/everruns/pull/938)) by [@chaliy](https://github.com/chaliy)
- fix(api): return empty results for unknown agent_id in session list ([#937](https://github.com/everruns/everruns/pull/937)) by [@chaliy](https://github.com/chaliy)
- fix(api): validate default_model_id in agent upsert ([#935](https://github.com/everruns/everruns/pull/935)) by [@chaliy](https://github.com/chaliy)
- fix(worker): track actual workflow iteration count ([#930](https://github.com/everruns/everruns/pull/930)) by [@chaliy](https://github.com/chaliy)
- fix(auth): resolve org cookie in no-auth mode for multi-org support ([#918](https://github.com/everruns/everruns/pull/918)) by [@chaliy](https://github.com/chaliy)
- fix(auth): update threat model for OAuth state validation ([#922](https://github.com/everruns/everruns/pull/922)) by [@chaliy](https://github.com/chaliy)
- fix(core): deduplicate ModelWithProvider type across crates ([#921](https://github.com/everruns/everruns/pull/921)) by [@chaliy](https://github.com/chaliy)
- fix(core): skip serializing default deferrable policy in tool types ([#920](https://github.com/everruns/everruns/pull/920)) by [@chaliy](https://github.com/chaliy)
- fix(worker): report actual load in heartbeat instead of default ([#919](https://github.com/everruns/everruns/pull/919)) by [@chaliy](https://github.com/chaliy)
- fix(server): downgrade temporary debug logging in event service ([#917](https://github.com/everruns/everruns/pull/917)) by [@chaliy](https://github.com/chaliy)
- fix(ui): show harness names instead of raw IDs in settings dropdowns ([#915](https://github.com/everruns/everruns/pull/915)) by [@chaliy](https://github.com/chaliy)
- fix(ui): fix schedule creation form silently failing ([#911](https://github.com/everruns/everruns/pull/911)) by [@chaliy](https://github.com/chaliy)
- fix(ui): add confirmation dialog for MCP server archive ([#906](https://github.com/everruns/everruns/pull/906)) by [@chaliy](https://github.com/chaliy)
- fix(ui): auto-switch to newly created org ([#910](https://github.com/everruns/everruns/pull/910)) by [@chaliy](https://github.com/chaliy)
- fix(ui): refresh org dropdown after creating new org ([#907](https://github.com/everruns/everruns/pull/907)) by [@chaliy](https://github.com/chaliy)
- fix(ui): redirect to setup page after org creation ([#905](https://github.com/everruns/everruns/pull/905)) by [@chaliy](https://github.com/chaliy)
- fix(scripts): handle empty ui_dev_args under set -u ([#902](https://github.com/everruns/everruns/pull/902)) by [@chaliy](https://github.com/chaliy)
- fix: resolve open Dependabot security alerts (Next.js + lodash) ([#899](https://github.com/everruns/everruns/pull/899)) by [@chaliy](https://github.com/chaliy)
- fix(ui): add missing SSE event types for connection setup and compaction ([#897](https://github.com/everruns/everruns/pull/897)) by [@chaliy](https://github.com/chaliy)
- fix(server): allow waiting_for_tool_results in gRPC set_session_status ([#893](https://github.com/everruns/everruns/pull/893)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove native picker chrome ([#894](https://github.com/everruns/everruns/pull/894)) by [@chaliy](https://github.com/chaliy)
- fix(docs): render correct sidebar on API reference pages ([#887](https://github.com/everruns/everruns/pull/887)) by [@chaliy](https://github.com/chaliy)
- fix(ui): align chat surface with runtime previews ([#885](https://github.com/everruns/everruns/pull/885)) by [@chaliy](https://github.com/chaliy)
- fix(core): default system_prompt on create and render links in platform chat ([#884](https://github.com/everruns/everruns/pull/884)) by [@chaliy](https://github.com/chaliy)
- refactor(cli): upgrade deps, drop serde_yaml, use server import API ([#1028](https://github.com/everruns/everruns/pull/1028)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): combine agents page into single view with links to full lists ([#1006](https://github.com/everruns/everruns/pull/1006)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): split monolith files (types.ts, settings, queues) ([#1002](https://github.com/everruns/everruns/pull/1002)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): extract magic values to named constants ([#999](https://github.com/everruns/everruns/pull/999)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): extract generic CRUD APIs and hooks ([#994](https://github.com/everruns/everruns/pull/994)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): decompose chat panel and sidebar ([#991](https://github.com/everruns/everruns/pull/991)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): extract QueryStateWrapper for list page boilerplate ([#945](https://github.com/everruns/everruns/pull/945)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): create centralized TOOL_REGISTRY for tool card polymorphism ([#943](https://github.com/everruns/everruns/pull/943)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): move inline CSS strings to dedicated CSS files ([#949](https://github.com/everruns/everruns/pull/949)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): extract useScrollManager and useImageDropZone hooks ([#936](https://github.com/everruns/everruns/pull/936)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): replace derived-state useEffects with inline computation ([#889](https://github.com/everruns/everruns/pull/889)) by [@chaliy](https://github.com/chaliy)
- refactor(api): add ApiResult type alias and impl_auth_state! macro ([#998](https://github.com/everruns/everruns/pull/998)) by [@chaliy](https://github.com/chaliy)
- refactor(store): add StoreResultExt trait and JSON helpers ([#997](https://github.com/everruns/everruns/pull/997)) by [@chaliy](https://github.com/chaliy)
- refactor(infra): replace Docker Compose with native pg_ctl + valkey-server ([#995](https://github.com/everruns/everruns/pull/995)) by [@chaliy](https://github.com/chaliy)
- refactor(llm): extract shared LLM driver helpers ([#993](https://github.com/everruns/everruns/pull/993)) by [@chaliy](https://github.com/chaliy)
- refactor: rename agent templates to examples, install to use ([#992](https://github.com/everruns/everruns/pull/992)) by [@chaliy](https://github.com/chaliy)
- refactor(worker): consolidate adapter wrappers ([#989](https://github.com/everruns/everruns/pull/989), [#990](https://github.com/everruns/everruns/pull/990)) by [@chaliy](https://github.com/chaliy)
- refactor(worker): extract domain logic from workers into atoms and shared modules ([#958](https://github.com/everruns/everruns/pull/958)) by [@chaliy](https://github.com/chaliy)
- refactor(grpc): decompose grpc_service.rs into submodules ([#988](https://github.com/everruns/everruns/pull/988)) by [@chaliy](https://github.com/chaliy)
- refactor(storage): split repositories.rs and memory.rs god objects into per-entity modules ([#986](https://github.com/everruns/everruns/pull/986), [#987](https://github.com/everruns/everruns/pull/987)) by [@chaliy](https://github.com/chaliy)
- refactor(core): simplify ReasonAtom by removing 6 generic type parameters ([#983](https://github.com/everruns/everruns/pull/983)) by [@chaliy](https://github.com/chaliy)
- refactor(durable): replace Option<Option<T>> with UpdateField<T> enum ([#933](https://github.com/everruns/everruns/pull/933)) by [@chaliy](https://github.com/chaliy)
- chore(migrations): squash 008-013 into 008_v0.8.7 ([#1030](https://github.com/everruns/everruns/pull/1030)) by [@chaliy](https://github.com/chaliy)
- chore(cli): bump everruns-sdk to v0.1.5 ([#1019](https://github.com/everruns/everruns/pull/1019)) by [@chaliy](https://github.com/chaliy)
- chore(config): add shared config crate, unify env-loading pattern ([#1007](https://github.com/everruns/everruns/pull/1007)) by [@chaliy](https://github.com/chaliy)
- chore(ship): add structured security review and enforce review comment resolution ([#1015](https://github.com/everruns/everruns/pull/1015)) by [@chaliy](https://github.com/chaliy)
- chore(skills): ship skill should analyze non-blocking review comments ([#1012](https://github.com/everruns/everruns/pull/1012)) by [@chaliy](https://github.com/chaliy)
- chore(core): audit and clean up #[allow(dead_code)] annotations ([#972](https://github.com/everruns/everruns/pull/972)) by [@chaliy](https://github.com/chaliy)
- chore(core): bump bashkit to v0.1.11 ([#940](https://github.com/everruns/everruns/pull/940)) by [@chaliy](https://github.com/chaliy)
- chore(maintenance): review stale in-progress linear issues ([#928](https://github.com/everruns/everruns/pull/928)) by [@chaliy](https://github.com/chaliy)
- chore(shipping): require final review sweep before merge ([#924](https://github.com/everruns/everruns/pull/924)) by [@chaliy](https://github.com/chaliy)
- chore(specs): enforce mandatory smoke testing in shipping requirements ([#903](https://github.com/everruns/everruns/pull/903)) by [@chaliy](https://github.com/chaliy)
- chore(skills): enforce /ship delegation in process-issues skill ([#904](https://github.com/everruns/everruns/pull/904)) by [@chaliy](https://github.com/chaliy)
- chore: convert process-issues command to goal-oriented skill ([#895](https://github.com/everruns/everruns/pull/895)) by [@chaliy](https://github.com/chaliy)
- chore: co-locate integration specs with their crates ([#896](https://github.com/everruns/everruns/pull/896)) by [@chaliy](https://github.com/chaliy)
- chore: add technical debt analysis to maintenance skill ([#891](https://github.com/everruns/everruns/pull/891)) by [@chaliy](https://github.com/chaliy)
- chore(maintenance): add GitHub security checks to maintenance requirements ([#898](https://github.com/everruns/everruns/pull/898)) by [@chaliy](https://github.com/chaliy)
- chore(ui): upgrade Next.js from 16.1.7 to 16.2.0 ([#977](https://github.com/everruns/everruns/pull/977)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump h3 from 1.15.6 to 1.15.9 ([#975](https://github.com/everruns/everruns/pull/975))
- chore(deps): bump rustls-webpki from 0.103.9 to 0.103.10 ([#976](https://github.com/everruns/everruns/pull/976))
- docs: extend all short meta descriptions to 150+ chars for SEO ([#900](https://github.com/everruns/everruns/pull/900)) by [@chaliy](https://github.com/chaliy)
- test(daytona): add UI test case for Daytona OpenUI connection flow ([#916](https://github.com/everruns/everruns/pull/916)) by [@chaliy](https://github.com/chaliy)
- test(ui): add global chat test cases for agent creation and execution ([#901](https://github.com/everruns/everruns/pull/901)) by [@chaliy](https://github.com/chaliy)
- test: add agent, session, and org creation test cases ([#892](https://github.com/everruns/everruns/pull/892)) by [@chaliy](https://github.com/chaliy)

### Migration Notes

**0.8.6 → 0.8.7:** Migrations have been squashed. Requires a fresh database if upgrading from pre-0.8.6.

## [0.8.6] - 2026-03-15

### Highlights

- **Multitenancy & Org Scoping** — Models, providers, capabilities, harnesses, and derived capabilities are now properly scoped to the owning organization with ownership validation on create ([#845](https://github.com/everruns/everruns/pull/845), [#850](https://github.com/everruns/everruns/pull/850), [#851](https://github.com/everruns/everruns/pull/851), [#852](https://github.com/everruns/everruns/pull/852))
- **Permissions Groundwork** — New permission resolver contract wired into AuthState and config endpoints, laying the foundation for fine-grained access control ([#836](https://github.com/everruns/everruns/pull/836), [#862](https://github.com/everruns/everruns/pull/862))
- **Durable Engine Improvements** — Pre-load count check, snapshot path limit, and continue-as-new for long-running workflows; partial output preserved on stream errors ([#839](https://github.com/everruns/everruns/pull/839), [#877](https://github.com/everruns/everruns/pull/877))
- **UI Polish** — Archive/delete entity states, filter dropdowns, model install/uninstall, org setup page, inline connection setup, tools list in LLM details ([#843](https://github.com/everruns/everruns/pull/843), [#814](https://github.com/everruns/everruns/pull/814), [#855](https://github.com/everruns/everruns/pull/855), [#865](https://github.com/everruns/everruns/pull/865))
- **Localization** — Started backend locale propagation support ([#830](https://github.com/everruns/everruns/pull/830))

### What's Changed

- feat(core): add permission resolver contract ([#836](https://github.com/everruns/everruns/pull/836)) by [@chaliy](https://github.com/chaliy)
- feat(server): wire PermissionResolver into AuthState and config endpoints ([#862](https://github.com/everruns/everruns/pull/862)) by [@chaliy](https://github.com/chaliy)
- feat(durable): pre-load count check, snapshot path limit, continue-as-new ([#839](https://github.com/everruns/everruns/pull/839)) by [@chaliy](https://github.com/chaliy)
- feat(session): add backend locale propagation ([#830](https://github.com/everruns/everruns/pull/830)) by [@chaliy](https://github.com/chaliy)
- feat(session): add initial files for agents and harnesses ([#832](https://github.com/everruns/everruns/pull/832)) by [@chaliy](https://github.com/chaliy)
- feat(connections): inline connection setup via client-side tool call ([#814](https://github.com/everruns/everruns/pull/814)) by [@chaliy](https://github.com/chaliy)
- feat(lifecycle): add archive and delete entity states ([#843](https://github.com/everruns/everruns/pull/843)) by [@chaliy](https://github.com/chaliy)
- feat(sdk): update SDK to v0.1.4 and add agents list pagination ([#846](https://github.com/everruns/everruns/pull/846)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add model install/uninstall toggle and org default model selector ([#868](https://github.com/everruns/everruns/pull/868)) by [@chaliy](https://github.com/chaliy)
- feat(ui): replace archive checkboxes with filter dropdown on all list pages ([#855](https://github.com/everruns/everruns/pull/855)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add tools list and copy button to LLM generation details ([#858](https://github.com/everruns/everruns/pull/858)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add org setup page after creation ([#865](https://github.com/everruns/everruns/pull/865)) by [@chaliy](https://github.com/chaliy)
- fix(api): validate provider ownership for model create ([#845](https://github.com/everruns/everruns/pull/845)) by [@chaliy](https://github.com/chaliy)
- fix(api): validate harness and model ownership on session create ([#850](https://github.com/everruns/everruns/pull/850)) by [@chaliy](https://github.com/chaliy)
- fix(api): scope agent and harness default model ids ([#844](https://github.com/everruns/everruns/pull/844)) by [@chaliy](https://github.com/chaliy)
- fix(api): query DB for org membership instead of stale auth context ([#857](https://github.com/everruns/everruns/pull/857)) by [@chaliy](https://github.com/chaliy)
- fix(api): bind session schedule routes to parent session ([#848](https://github.com/everruns/everruns/pull/848)) by [@chaliy](https://github.com/chaliy)
- fix(storage): scope llm model provider joins to org ([#851](https://github.com/everruns/everruns/pull/851)) by [@chaliy](https://github.com/chaliy)
- fix(session): scope derived capabilities to org-owned refs ([#852](https://github.com/everruns/everruns/pull/852)) by [@chaliy](https://github.com/chaliy)
- fix(org): add default and base harness settings ([#849](https://github.com/everruns/everruns/pull/849)) by [@chaliy](https://github.com/chaliy)
- fix(auth): query DB for org memberships in /v1/auth/me (none mode) ([#863](https://github.com/everruns/everruns/pull/863)) by [@chaliy](https://github.com/chaliy)
- fix(auth): grant admin users owner role in default org ([#873](https://github.com/everruns/everruns/pull/873)) by [@chaliy](https://github.com/chaliy)
- fix(worker): record circuit breaker failure on LLM errors ([#853](https://github.com/everruns/everruns/pull/853)) by [@chaliy](https://github.com/chaliy)
- fix(worker): prevent duplicate error events on transient LLM failures ([#869](https://github.com/everruns/everruns/pull/869)) by [@chaliy](https://github.com/chaliy)
- fix(worker): add connection_required handling to durable worker ([#871](https://github.com/everruns/everruns/pull/871)) by [@chaliy](https://github.com/chaliy)
- fix(core): revert tool_search auto-enable, keep capability-driven ([#860](https://github.com/everruns/everruns/pull/860)) by [@chaliy](https://github.com/chaliy)
- fix(core): auto-enable tool_search for GPT-5.4 and remove Daytona prompt duplication ([#859](https://github.com/everruns/everruns/pull/859)) by [@chaliy](https://github.com/chaliy)
- fix(reason): preserve partial output on trailing stream errors ([#877](https://github.com/everruns/everruns/pull/877)) by [@chaliy](https://github.com/chaliy)
- fix(protocol): include missing fields in proto session conversion ([#875](https://github.com/everruns/everruns/pull/875)) by [@chaliy](https://github.com/chaliy)
- fix(config): enforce real user git identity via SessionStart hook ([#861](https://github.com/everruns/everruns/pull/861)) by [@chaliy](https://github.com/chaliy)
- fix(browserless): block internal network targets ([#838](https://github.com/everruns/everruns/pull/838)) by [@chaliy](https://github.com/chaliy)
- fix(openui): add error boundary around Renderer for malformed ElementNode objects ([#835](https://github.com/everruns/everruns/pull/835)) by [@chaliy](https://github.com/chaliy)
- fix(ui-security): fail closed on auth bootstrap errors ([#840](https://github.com/everruns/everruns/pull/840)) by [@chaliy](https://github.com/chaliy)
- fix(ui): self-host Caveat font to avoid Google Fonts CSP drift ([#847](https://github.com/everruns/everruns/pull/847)) by [@chaliy](https://github.com/chaliy)
- fix(ui): always show session title edit button ([#856](https://github.com/everruns/everruns/pull/856)) by [@chaliy](https://github.com/chaliy)
- fix(ui): deduplicate single-row tool activity timeline display ([#864](https://github.com/everruns/everruns/pull/864)) by [@chaliy](https://github.com/chaliy)
- fix(ui): redirect to entity list page on org switch ([#866](https://github.com/everruns/everruns/pull/866)) by [@chaliy](https://github.com/chaliy)
- fix(ui): simplify archive filter label to "Show archived" ([#870](https://github.com/everruns/everruns/pull/870)) by [@chaliy](https://github.com/chaliy)
- fix(ui): match filter button size with sibling buttons ([#867](https://github.com/everruns/everruns/pull/867)) by [@chaliy](https://github.com/chaliy)
- fix(ui): prevent horizontal scroll on schedules page ([#854](https://github.com/everruns/everruns/pull/854)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove chat composer divider ([#842](https://github.com/everruns/everruns/pull/842)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove always-visible scroll buttons from select dropdowns ([#878](https://github.com/everruns/everruns/pull/878)) by [@chaliy](https://github.com/chaliy)
- fix(ui): improve connection-required banner readability ([#880](https://github.com/everruns/everruns/pull/880)) by [@chaliy](https://github.com/chaliy)
- refactor(core): remove system prompt duplication with tool definitions ([#879](https://github.com/everruns/everruns/pull/879)) by [@chaliy](https://github.com/chaliy)
- refactor(core): remove stream-level retry from ReasonAtom, classify LLM errors ([#872](https://github.com/everruns/everruns/pull/872)) by [@chaliy](https://github.com/chaliy)
- chore(core): bump bashkit v0.1.8 → v0.1.10 ([#876](https://github.com/everruns/everruns/pull/876)) by [@chaliy](https://github.com/chaliy)
- chore(server): squash post-0.8.5 migrations into single 0.8.6 migration ([#874](https://github.com/everruns/everruns/pull/874)) by [@chaliy](https://github.com/chaliy)
- chore(maintenance): add invokable maintenance skill ([#833](https://github.com/everruns/everruns/pull/833)) by [@chaliy](https://github.com/chaliy)
- chore(ship): move ship workflow into invokable skill ([#834](https://github.com/everruns/everruns/pull/834)) by [@chaliy](https://github.com/chaliy)
- chore(agents): require latest remote main in worktrees ([#837](https://github.com/everruns/everruns/pull/837)) by [@chaliy](https://github.com/chaliy)

### Migration Notes

**0.8.5 → 0.8.6:** Requires fresh database. Run migrations with `just migrate` or start with `just start-all`.

## [0.8.5] - 2026-03-12

### Highlights

- **Browserless Integration** — Browser automation for agents via Browserless ([#776](https://github.com/everruns/everruns/pull/776))
- **Slack Thread Context** — Bot receives full thread context when first mentioned mid-thread ([#768](https://github.com/everruns/everruns/pull/768))
- **Preview of OpenUI Generative UI** — Dynamic generative UI capability for agents ([#790](https://github.com/everruns/everruns/pull/790))
- **Global Search & Command Palette** — Cmd+K to search sessions, navigate, and run commands ([#767](https://github.com/everruns/everruns/pull/767))
- **Performance Improvements** — GIN-indexed tsvector event search, durable snapshot checkpointing, paginated event loading ([#787](https://github.com/everruns/everruns/pull/787), [#794](https://github.com/everruns/everruns/pull/794))

### What's Changed

- feat(durable): add snapshot checkpointing for workflow event replay ([#794](https://github.com/everruns/everruns/pull/794)) by [@chaliy](https://github.com/chaliy)
- feat(openui): implement OpenUI generative UI capability ([#790](https://github.com/everruns/everruns/pull/790)) by [@chaliy](https://github.com/chaliy)
- feat: paginated event loading for large sessions (EVE-82, EVE-83) by [@chaliy](https://github.com/chaliy)
- feat(ui): bottom-anchored chat scroll with new messages indicator ([#781](https://github.com/everruns/everruns/pull/781)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add exponential backoff to SSE reconnection ([#779](https://github.com/everruns/everruns/pull/779)) by [@chaliy](https://github.com/chaliy)
- feat(browserless): add Browserless browser automation integration ([#776](https://github.com/everruns/everruns/pull/776)) by [@chaliy](https://github.com/chaliy)
- feat(search): global search & command palette (Cmd+K) ([#767](https://github.com/everruns/everruns/pull/767)) by [@chaliy](https://github.com/chaliy)
- feat(daytona): add ownership metadata labels to sandbox creation ([#772](https://github.com/everruns/everruns/pull/772)) by [@chaliy](https://github.com/chaliy)
- feat(slack): inject thread context when bot is first mentioned mid-thread ([#768](https://github.com/everruns/everruns/pull/768)) by [@chaliy](https://github.com/chaliy)
- feat(core): set GPT-5.4 as default model ([#762](https://github.com/everruns/everruns/pull/762)) by [@chaliy](https://github.com/chaliy)
- feat(connections): add generic API key verification for connected accounts ([#760](https://github.com/everruns/everruns/pull/760)) by [@chaliy](https://github.com/chaliy)
- feat(ui): move MCP Servers from Settings to Building Blocks ([#761](https://github.com/everruns/everruns/pull/761)) by [@chaliy](https://github.com/chaliy)
- feat(core): add execution phases and iteration tracking ([#759](https://github.com/everruns/everruns/pull/759)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add durable queues management page ([#754](https://github.com/everruns/everruns/pull/754)) by [@chaliy](https://github.com/chaliy)
- feat(ui): collapse durable execution sidebar by default ([#756](https://github.com/everruns/everruns/pull/756)) by [@chaliy](https://github.com/chaliy)
- fix(server): log migration errors through tracing before propagating ([#800](https://github.com/everruns/everruns/pull/800)) by [@chaliy](https://github.com/chaliy)
- fix(ui): fix duplicate React key in command palette navigation ([#798](https://github.com/everruns/everruns/pull/798)) by [@chaliy](https://github.com/chaliy)
- fix(storage): clear existing default model before setting new one ([#797](https://github.com/everruns/everruns/pull/797)) by [@chaliy](https://github.com/chaliy)
- fix(ui): close global search on ESC and route navigation ([#795](https://github.com/everruns/everruns/pull/795)) by [@chaliy](https://github.com/chaliy)
- fix(storage): replace ILIKE event search with GIN-indexed tsvector ([#787](https://github.com/everruns/everruns/pull/787)) by [@chaliy](https://github.com/chaliy)
- fix(durable): use SELECT COUNT(*) for event counting ([#782](https://github.com/everruns/everruns/pull/782)) by [@chaliy](https://github.com/chaliy)
- fix(slack): ensure long_description meets Slack's 174-char minimum ([#780](https://github.com/everruns/everruns/pull/780)) by [@chaliy](https://github.com/chaliy)
- fix(ui): show completed turn duration in chat ([#778](https://github.com/everruns/everruns/pull/778)) by [@chaliy](https://github.com/chaliy)
- fix(docs): upgrade Astro docs site to v6 ([#777](https://github.com/everruns/everruns/pull/777)) by [@chaliy](https://github.com/chaliy)
- fix(slack): expose external_actor in API Message response ([#771](https://github.com/everruns/everruns/pull/771)) by [@chaliy](https://github.com/chaliy)
- fix(apps): auto-complete Slack setup checklist steps 4 and 5 ([#770](https://github.com/everruns/everruns/pull/770)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): use git clone via exec instead of broken /git/clone endpoint ([#766](https://github.com/everruns/everruns/pull/766)) by [@chaliy](https://github.com/chaliy)
- fix(worker): wire all stores into durable act_activity ([#763](https://github.com/everruns/everruns/pull/763)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): use /home/daytona as workspace path ([#765](https://github.com/everruns/everruns/pull/765)) by [@chaliy](https://github.com/chaliy)
- fix(daytona): remove API key prerequisite from Coder agent prompt ([#757](https://github.com/everruns/everruns/pull/757)) by [@chaliy](https://github.com/chaliy)
- fix(ui): simplify inline tool transcript ([#758](https://github.com/everruns/everruns/pull/758)) by [@chaliy](https://github.com/chaliy)
- fix(session-files): return 409 instead of 500 on duplicate file creation ([#755](https://github.com/everruns/everruns/pull/755)) by [@chaliy](https://github.com/chaliy)
- fix(server): increase session files upload body limit to 10MB ([#751](https://github.com/everruns/everruns/pull/751)) by [@chaliy](https://github.com/chaliy)
- fix(ui): render folder action icons inline with folder name ([#752](https://github.com/everruns/everruns/pull/752)) by [@chaliy](https://github.com/chaliy)
- fix(ui): fix code block rendering in chat messages ([#753](https://github.com/everruns/everruns/pull/753)) by [@chaliy](https://github.com/chaliy)
- fix(vfs): correct folder detection in stat() ([#749](https://github.com/everruns/everruns/pull/749)) by [@chaliy](https://github.com/chaliy)
- fix(ui): prevent workspace file tree from overflowing viewport ([#750](https://github.com/everruns/everruns/pull/750)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump fetchkit from 0.1.2 to 0.1.3 ([#802](https://github.com/everruns/everruns/pull/802))
- chore(migrations): squash post-0.8.4 migrations into 006_v0.8.5 ([#792](https://github.com/everruns/everruns/pull/792)) by [@chaliy](https://github.com/chaliy)
- test(slack): enforce credentials, add Slack integration tests to CI ([#789](https://github.com/everruns/everruns/pull/789)) by [@chaliy](https://github.com/chaliy)
- test(daytona): add live API integration tests ([#774](https://github.com/everruns/everruns/pull/774)) by [@chaliy](https://github.com/chaliy)

## [0.8.4] - 2026-03-08

### Highlights

- **Brave Search** — New connection provider and seed agent for Brave Search web search ([#716](https://github.com/everruns/everruns/pull/716))
- **Slack Bot** — Event-driven delivery dispatcher, file/legacy attachment support, per-app manifest generation ([#696](https://github.com/everruns/everruns/pull/696), [#717](https://github.com/everruns/everruns/pull/717), [#689](https://github.com/everruns/everruns/pull/689))
- **Performance Caching** — In-memory caches for encryption keys, model resolution, auth validation, skills, and agent capabilities ([#700](https://github.com/everruns/everruns/pull/700), [#701](https://github.com/everruns/everruns/pull/701), [#702](https://github.com/everruns/everruns/pull/702), [#705](https://github.com/everruns/everruns/pull/705), [#706](https://github.com/everruns/everruns/pull/706))
- **Valkey Rate Limiting** — Distributed rate limiting via Valkey replaces in-process limiters ([#690](https://github.com/everruns/everruns/pull/690))
- **Tool Search** — OpenAI GPT 5.4 tool_search capability for deferred tool loading ([#687](https://github.com/everruns/everruns/pull/687))

### What's Changed

- feat(brave-search): add connection provider, seed agent, and Doppler CI ([#716](https://github.com/everruns/everruns/pull/716)) by [@chaliy](https://github.com/chaliy)
- feat(slack): support file and legacy attachments in messages ([#717](https://github.com/everruns/everruns/pull/717)) by [@chaliy](https://github.com/chaliy)
- feat(ui): unify chat and shell slate styling ([#718](https://github.com/everruns/everruns/pull/718)) by [@chaliy](https://github.com/chaliy)
- feat(ui): show ngrok instructions when Slack webhook URL is localhost ([#714](https://github.com/everruns/everruns/pull/714)) by [@chaliy](https://github.com/chaliy)
- feat(ui): show display names instead of raw IDs in all select dropdowns ([#713](https://github.com/everruns/everruns/pull/713)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add title and experimental badge to Chat page ([#711](https://github.com/everruns/everruns/pull/711)) by [@chaliy](https://github.com/chaliy)
- feat(ui): pluggable logout and createOrganization via AuthContext ([#709](https://github.com/everruns/everruns/pull/709)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add sidebar navigation registry with extension points ([#707](https://github.com/everruns/everruns/pull/707)) by [@chaliy](https://github.com/chaliy)
- feat(build): add optional sccache integration with S3 backend ([#704](https://github.com/everruns/everruns/pull/704)) by [@chaliy](https://github.com/chaliy)
- feat(slack): event-driven delivery dispatcher replaces 120s polling ([#696](https://github.com/everruns/everruns/pull/696)) by [@chaliy](https://github.com/chaliy)
- feat(ci): add sccache S3 backend for shared Rust compilation cache ([#693](https://github.com/everruns/everruns/pull/693)) by [@chaliy](https://github.com/chaliy)
- feat(durable): add generic queue semantics for standalone tasks ([#691](https://github.com/everruns/everruns/pull/691)) by [@chaliy](https://github.com/chaliy)
- feat(server): add Valkey for distributed rate limiting ([#690](https://github.com/everruns/everruns/pull/690)) by [@chaliy](https://github.com/chaliy)
- feat(slack): per-app manifest generation and setup guide ([#689](https://github.com/everruns/everruns/pull/689)) by [@chaliy](https://github.com/chaliy)
- feat(core): implement OpenAI tool_search capability for deferred tool loading ([#687](https://github.com/everruns/everruns/pull/687)) by [@chaliy](https://github.com/chaliy)
- feat(core): add ExternalActor for channel-agnostic user identity ([#688](https://github.com/everruns/everruns/pull/688)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add experimental badge for Chat and Apps ([#684](https://github.com/everruns/everruns/pull/684)) by [@chaliy](https://github.com/chaliy)
- feat(core): add apps feature flag ([#685](https://github.com/everruns/everruns/pull/685)) by [@chaliy](https://github.com/chaliy)
- feat(ui): redesign app creation flow with non-modal Slack config ([#683](https://github.com/everruns/everruns/pull/683)) by [@chaliy](https://github.com/chaliy)
- fix(dev): restore stop-all cleanup and caddy validation ([#728](https://github.com/everruns/everruns/pull/728)) by [@chaliy](https://github.com/chaliy)
- fix(multitenancy): remove DEFAULT_ORG_ID fallbacks from worker runtime paths ([#727](https://github.com/everruns/everruns/pull/727)) by [@chaliy](https://github.com/chaliy)
- fix(dev-parity): implement grep_files in DirectWorkerAdapters by [@chaliy](https://github.com/chaliy)
- fix(dev): isolate worktree port layout ([#726](https://github.com/everruns/everruns/pull/726)) by [@chaliy](https://github.com/chaliy)
- fix(model-sync): use decrypted provider keys and sync across all orgs by [@chaliy](https://github.com/chaliy)
- fix(mcp): pass decrypted API keys to MCP tool execution by [@chaliy](https://github.com/chaliy)
- fix(auth): validate GitHub App installation callback state by [@chaliy](https://github.com/chaliy)
- fix(ui): simplify bash tool result details ([#725](https://github.com/everruns/everruns/pull/725)) by [@chaliy](https://github.com/chaliy)
- fix(ui): move Event Subscriptions card inside grid layout ([#715](https://github.com/everruns/everruns/pull/715)) by [@chaliy](https://github.com/chaliy)
- fix(slack): add missing users:read scope to bot manifest ([#712](https://github.com/everruns/everruns/pull/712)) by [@chaliy](https://github.com/chaliy)
- fix(ui): stop experimental badge overlapping chat content ([#699](https://github.com/everruns/everruns/pull/699)) by [@chaliy](https://github.com/chaliy)
- fix(scripts): prevent init-cloud-env hangs on downloads ([#698](https://github.com/everruns/everruns/pull/698)) by [@chaliy](https://github.com/chaliy)
- fix(core): move tool_search guard to RuntimeAgentBuilder ([#703](https://github.com/everruns/everruns/pull/703)) by [@chaliy](https://github.com/chaliy)
- fix(slack): correct answer mapping, dedup events, and stream progress ([#686](https://github.com/everruns/everruns/pull/686)) by [@chaliy](https://github.com/chaliy)
- fix(docs): correct Slack OAuth scope from app_mentions:events to app_mentions:read ([#682](https://github.com/everruns/everruns/pull/682)) by [@chaliy](https://github.com/chaliy)
- fix: deduplicate moka workspace dep + add sequential merge spec ([#708](https://github.com/everruns/everruns/pull/708)) by [@chaliy](https://github.com/chaliy)
- perf(ci): build all Rust Docker images in single builder stage ([#710](https://github.com/everruns/everruns/pull/710)) by [@chaliy](https://github.com/chaliy)
- perf(encryption): cache decrypted encryption keys in memory ([#706](https://github.com/everruns/everruns/pull/706)) by [@chaliy](https://github.com/chaliy)
- perf(server): deduplicate get_agent_capabilities() calls ([#705](https://github.com/everruns/everruns/pull/705)) by [@chaliy](https://github.com/chaliy)
- perf(skills): cache active skills list per org with 5-min TTL ([#702](https://github.com/everruns/everruns/pull/702)) by [@chaliy](https://github.com/chaliy)
- perf(llm): cache model/provider resolution with 1-hour TTL ([#701](https://github.com/everruns/everruns/pull/701)) by [@chaliy](https://github.com/chaliy)
- perf(auth): cache API key auth validation with 5-min TTL ([#700](https://github.com/everruns/everruns/pull/700)) by [@chaliy](https://github.com/chaliy)
- refactor(server): centralize runtime credential and grep resolution paths ([#731](https://github.com/everruns/everruns/pull/731)) by [@chaliy](https://github.com/chaliy)
- refactor: remove CodeSandbox integration ([#719](https://github.com/everruns/everruns/pull/719), [#720](https://github.com/everruns/everruns/pull/720)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): standardize page headers to inline pattern ([#694](https://github.com/everruns/everruns/pull/694)) by [@chaliy](https://github.com/chaliy)
- test(runtime): add adapter contract coverage and security-focused negative tests ([#730](https://github.com/everruns/everruns/pull/730)) by [@chaliy](https://github.com/chaliy)
- chore(server): squash v0.8.4 migration into 005_v0.8.4.sql ([#733](https://github.com/everruns/everruns/pull/733)) by [@chaliy](https://github.com/chaliy)
- chore(dev): remove Jaeger UI from local dev and example ([#729](https://github.com/everruns/everruns/pull/729)) by [@chaliy](https://github.com/chaliy)
- chore: reorganize Linear tickets to OSS project ([#695](https://github.com/everruns/everruns/pull/695)) by [@chaliy](https://github.com/chaliy)
- refactor(multitenancy): thread org_id through worker and image-resolution interfaces ([#732](https://github.com/everruns/everruns/pull/732)) by [@chaliy](https://github.com/chaliy)
- ci: optimize pipeline — pre-build test binary, 8-core runner, combine test invocations ([#697](https://github.com/everruns/everruns/pull/697)) by [@chaliy](https://github.com/chaliy)

## [0.8.3] - 2026-03-06

### Highlights

- **GPT-5.4 Support** — Full model profiles for GPT-5.4 and GPT-5.4 Pro with input token limits ([#653](https://github.com/everruns/everruns/pull/653), [#654](https://github.com/everruns/everruns/pull/654), [#657](https://github.com/everruns/everruns/pull/657))
- **Custom Commands** — Slash command system with UI autocomplete ([#667](https://github.com/everruns/everruns/pull/667))
- **Security Hardening** — Per-IP rate limiting, structured audit logging, mTLS, security headers, account enumeration prevention ([#627](https://github.com/everruns/everruns/pull/627), [#633](https://github.com/everruns/everruns/pull/633), [#634](https://github.com/everruns/everruns/pull/634), [#636](https://github.com/everruns/everruns/pull/636), [#641](https://github.com/everruns/everruns/pull/641))
- **Durable Engine Scaling** — Multi-instance control plane, capacity-aware fair-share claiming, worker backpressure ([#637](https://github.com/everruns/everruns/pull/637), [#638](https://github.com/everruns/everruns/pull/638), [#639](https://github.com/everruns/everruns/pull/639), [#640](https://github.com/everruns/everruns/pull/640))
- **DuckDuckGo Search** — DuckDuckGo Instant Answer search integration ([#663](https://github.com/everruns/everruns/pull/663))

### What's Changed

- feat(core): add GPT-5.4 and GPT-5.4 Pro model profiles ([#653](https://github.com/everruns/everruns/pull/653)) by [@chaliy](https://github.com/chaliy)
- feat(core): add GPT-5.4 model profiles and integration tests ([#654](https://github.com/everruns/everruns/pull/654)) by [@chaliy](https://github.com/chaliy)
- feat(core): add optional input token limit to LlmModelLimits ([#657](https://github.com/everruns/everruns/pull/657)) by [@chaliy](https://github.com/chaliy)
- feat(commands): add custom commands system with UI autocomplete ([#667](https://github.com/everruns/everruns/pull/667)) by [@chaliy](https://github.com/chaliy)
- feat(duckduckgo): add DuckDuckGo Instant Answer search integration ([#663](https://github.com/everruns/everruns/pull/663)) by [@chaliy](https://github.com/chaliy)
- feat(users): add profile page with full name editing ([#649](https://github.com/everruns/everruns/pull/649)) by [@chaliy](https://github.com/chaliy)
- feat(ui): Claude Code-style bash tool rendering ([#644](https://github.com/everruns/everruns/pull/644)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): add list_capabilities tool to platform management ([#642](https://github.com/everruns/everruns/pull/642)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): add risk level classification and admin approval ([#631](https://github.com/everruns/everruns/pull/631)) by [@chaliy](https://github.com/chaliy)
- feat(grpc): add mutual TLS (mTLS) support for worker-server communication ([#641](https://github.com/everruns/everruns/pull/641)) by [@chaliy](https://github.com/chaliy)
- feat(grpc): add gRPC support for sqldb_store in WorkerAdapters ([#645](https://github.com/everruns/everruns/pull/645)) by [@chaliy](https://github.com/chaliy)
- feat(durable): resource-based worker backpressure ([#638](https://github.com/everruns/everruns/pull/638)) by [@chaliy](https://github.com/chaliy)
- feat(durable): capacity-aware fair-share task claiming ([#639](https://github.com/everruns/everruns/pull/639)) by [@chaliy](https://github.com/chaliy)
- feat(durable): load-proportional claim jitter ([#640](https://github.com/everruns/everruns/pull/640)) by [@chaliy](https://github.com/chaliy)
- feat(server): multi-instance control plane support ([#637](https://github.com/everruns/everruns/pull/637)) by [@chaliy](https://github.com/chaliy)
- feat(server): structured audit logging for auth events ([#636](https://github.com/everruns/everruns/pull/636)) by [@chaliy](https://github.com/chaliy)
- feat(server): add security response headers ([#634](https://github.com/everruns/everruns/pull/634)) by [@chaliy](https://github.com/chaliy)
- feat(auth): add per-IP rate limiting on auth endpoints ([#627](https://github.com/everruns/everruns/pull/627)) by [@chaliy](https://github.com/chaliy)
- feat(storage): add encrypted system_prompt columns ([#630](https://github.com/everruns/everruns/pull/630)) by [@chaliy](https://github.com/chaliy)
- feat(chat): add run-agent, harness-avoidance, and confirmation guidelines to chat system prompt ([#648](https://github.com/everruns/everruns/pull/648)) by [@chaliy](https://github.com/chaliy)
- feat(docs): add horizontal navigation tabs ([#662](https://github.com/everruns/everruns/pull/662)) by [@chaliy](https://github.com/chaliy)
- feat: Slack bot integration with Apps abstraction ([#671](https://github.com/everruns/everruns/pull/671)) by [@chaliy](https://github.com/chaliy)
- fix(ui): provider icons invisible on light theme ([#670](https://github.com/everruns/everruns/pull/670)) by [@chaliy](https://github.com/chaliy)
- fix(ui): render plain URLs as links in chat markdown ([#646](https://github.com/everruns/everruns/pull/646)) by [@chaliy](https://github.com/chaliy)
- fix(ui): default to Generic harness in New Session dialog ([#632](https://github.com/everruns/everruns/pull/632)) by [@chaliy](https://github.com/chaliy)
- fix(vfs): block deletion of readonly files ([#669](https://github.com/everruns/everruns/pull/669)) by [@chaliy](https://github.com/chaliy)
- fix(capabilities): scope platform store to session org and fix public URL default ([#647](https://github.com/everruns/everruns/pull/647)) by [@chaliy](https://github.com/chaliy)
- fix(auth): prevent account enumeration via registration endpoint ([#633](https://github.com/everruns/everruns/pull/633)) by [@chaliy](https://github.com/chaliy)
- fix(api): add regex pattern length limit on grep endpoint ([#629](https://github.com/everruns/everruns/pull/629)) by [@chaliy](https://github.com/chaliy)
- fix(server): warn when DATABASE_URL lacks TLS in production ([#628](https://github.com/everruns/everruns/pull/628)) by [@chaliy](https://github.com/chaliy)
- fix(worker): enforce WorkerAdapters parity at compile time ([#643](https://github.com/everruns/everruns/pull/643)) by [@chaliy](https://github.com/chaliy)
- fix(docker): pin UI builder stage to amd64 to avoid QEMU SIGILL ([#652](https://github.com/everruns/everruns/pull/652)) by [@chaliy](https://github.com/chaliy)
- fix(ci): merge env-var SSE tests to prevent flaky race condition ([#656](https://github.com/everruns/everruns/pull/656)) by [@chaliy](https://github.com/chaliy)
- fix(ci): skip arm64 QEMU build for UI Docker image ([#651](https://github.com/everruns/everruns/pull/651)) by [@chaliy](https://github.com/chaliy)
- refactor(capabilities): adjust risk levels, rename capabilities, add Daytona docs ([#675](https://github.com/everruns/everruns/pull/675)) by [@chaliy](https://github.com/chaliy)
- refactor: rename GRPC_* env vars to WORKER_GRPC_* prefix ([#635](https://github.com/everruns/everruns/pull/635)) by [@chaliy](https://github.com/chaliy)
- revert(server): remove system_prompt_encrypted ([#659](https://github.com/everruns/everruns/pull/659)) by [@chaliy](https://github.com/chaliy)
- docs(capabilities): add Capabilities navigation tab with top 15 capability reference pages ([#672](https://github.com/everruns/everruns/pull/672)) by [@chaliy](https://github.com/chaliy)
- docs: add tutorial for building agents using the Everruns SDK ([#661](https://github.com/everruns/everruns/pull/661)) by [@chaliy](https://github.com/chaliy)
- docs: reduce duplication in building-agents-using-sdk tutorial ([#674](https://github.com/everruns/everruns/pull/674)) by [@chaliy](https://github.com/chaliy)
- docs: improve meta descriptions for SEO ([#660](https://github.com/everruns/everruns/pull/660)) by [@chaliy](https://github.com/chaliy)
- chore: pre-release maintenance — update dependencies ([#668](https://github.com/everruns/everruns/pull/668)) by [@chaliy](https://github.com/chaliy)
- chore(migrations): squash 005_apps into 004_v0.8.3 ([#678](https://github.com/everruns/everruns/pull/678)) by [@chaliy](https://github.com/chaliy)
- chore(db): squash migrations 004-006 into 004_v0.8.3 ([#673](https://github.com/everruns/everruns/pull/673)) by [@chaliy](https://github.com/chaliy)
- chore(deps): bump dompurify from 3.3.1 to 3.3.2 in /apps/docs ([#655](https://github.com/everruns/everruns/pull/655)) by [@dependabot](https://github.com/dependabot)
- chore(deps): bump svgo from 4.0.0 to 4.0.1 in /apps/docs ([#650](https://github.com/everruns/everruns/pull/650)) by [@dependabot](https://github.com/dependabot)
- chore(docs): add IndexNow verification key file ([#658](https://github.com/everruns/everruns/pull/658)) by [@chaliy](https://github.com/chaliy)

### Migration Notes

**0.8.2 → 0.8.3:** Requires fresh database (new migration squash). The `GRPC_*` environment variables have been renamed to `WORKER_GRPC_*` — update your configuration accordingly.

## [0.8.2] - 2026-03-01

### Highlights

- **Global Chat Page** — New global chat page and Chat harness for direct agent conversations ([#602](https://github.com/everruns/everruns/pull/602), [#608](https://github.com/everruns/everruns/pull/608))
- **Platform Management Capability** — New capability for platform operations, wired through Chat harness and gRPC workers ([#587](https://github.com/everruns/everruns/pull/587), [#608](https://github.com/everruns/everruns/pull/608), [#615](https://github.com/everruns/everruns/pull/615), [#622](https://github.com/everruns/everruns/pull/622))
- **SSE Reliability** — Periodic heartbeat comments, HTTP/2 flow control tuning, 1000-connection limit, reliable event ordering via sequence resolution ([#604](https://github.com/everruns/everruns/pull/604), [#584](https://github.com/everruns/everruns/pull/584), [#585](https://github.com/everruns/everruns/pull/585), [#597](https://github.com/everruns/everruns/pull/597), [#606](https://github.com/everruns/everruns/pull/606))
- **Durable Dashboard Metrics** — Time-series graphs, accurate worker counts, throughput rates, and dev-mode support ([#578](https://github.com/everruns/everruns/pull/578), [#590](https://github.com/everruns/everruns/pull/590), [#596](https://github.com/everruns/everruns/pull/596), [#610](https://github.com/everruns/everruns/pull/610))
- **OpenAI Context Caching** — Thread `previous_response_id` for server-side context caching across turns ([#594](https://github.com/everruns/everruns/pull/594))

### What's Changed

- fix(worker): wire platform_store in DurableWorker act_activity path ([#622](https://github.com/everruns/everruns/pull/622))
- chore: add /process-issues command for Linear issue processing ([#619](https://github.com/everruns/everruns/pull/619))
- chore(specs): security audit — 12 findings with threat model updates ([#618](https://github.com/everruns/everruns/pull/618))
- feat(ship): add code simplification and security review phases ([#616](https://github.com/everruns/everruns/pull/616))
- chore(ship): add impact awareness to Phase 5 quality gates ([#617](https://github.com/everruns/everruns/pull/617))
- fix(server): downgrade missing directory log from error to debug ([#614](https://github.com/everruns/everruns/pull/614))
- fix(worker): implement PlatformStore for gRPC workers ([#615](https://github.com/everruns/everruns/pull/615))
- chore(deps): upgrade bashkit v0.1.7 → v0.1.8 ([#613](https://github.com/everruns/everruns/pull/613))
- fix(example): always pull fresh images on start ([#612](https://github.com/everruns/everruns/pull/612))
- chore(deps): upgrade everruns-sdk v0.1.2 → v0.1.3 ([#611](https://github.com/everruns/everruns/pull/611))
- fix(durable): fix dashboard metrics for dev mode and show all statuses ([#610](https://github.com/everruns/everruns/pull/610))
- feat(ui): add preview tabs to harness detail and edit pages ([#607](https://github.com/everruns/everruns/pull/607))
- refactor(bench): always use llmsim-latency model in load tests ([#609](https://github.com/everruns/everruns/pull/609))
- feat(capabilities): register platform_management in Chat harness, rename to Platform Chat ([#608](https://github.com/everruns/everruns/pull/608))
- fix(server): resolve since_id to sequence for reliable event ordering ([#606](https://github.com/everruns/everruns/pull/606))
- chore(deps): bump the npm_and_yarn group across 1 directory with 1 update ([#605](https://github.com/everruns/everruns/pull/605))
- feat(sse): add periodic heartbeat comments to all SSE streams ([#604](https://github.com/everruns/everruns/pull/604))
- feat(ui,server): add global chat page and Chat harness ([#602](https://github.com/everruns/everruns/pull/602))
- fix(server): eliminate env var race in Http2FlowConfig tests ([#601](https://github.com/everruns/everruns/pull/601))
- fix(load-test): remove SSE retry cap to use SDK default unlimited reconnects ([#599](https://github.com/everruns/everruns/pull/599))
- chore(deps): upgrade bashkit v0.1.6 → v0.1.7 ([#598](https://github.com/everruns/everruns/pull/598))
- fix(sse): bump SDK with SSE disconnect fix, configurable cycling ([#597](https://github.com/everruns/everruns/pull/597))
- fix(durable): show workflow/task throughput rates instead of gauges ([#596](https://github.com/everruns/everruns/pull/596))
- fix(docs): block /cdn-cgi/ in robots.txt ([#595](https://github.com/everruns/everruns/pull/595))
- feat(core): thread previous_response_id for OpenAI server-side context caching ([#594](https://github.com/everruns/everruns/pull/594))
- fix(ci): stop cancelling in-progress CI runs on main ([#593](https://github.com/everruns/everruns/pull/593))
- chore: upgrade Node.js from 20 to 22 LTS ([#592](https://github.com/everruns/everruns/pull/592))
- chore(ui): update oxfmt to 0.35.0 ([#591](https://github.com/everruns/everruns/pull/591))
- fix(durable): fix dashboard worker count and metrics accuracy ([#590](https://github.com/everruns/everruns/pull/590))
- fix(docs): resolve SEO crawling issues (308 redirects, excluded pages) ([#589](https://github.com/everruns/everruns/pull/589))
- fix(bench): eagerly connect SSE stream before sending messages ([#588](https://github.com/everruns/everruns/pull/588))
- feat(core): add platform management capability ([#587](https://github.com/everruns/everruns/pull/587))
- fix(server): configure HTTP/2 flow control for high-concurrency SSE ([#584](https://github.com/everruns/everruns/pull/584))
- chore(specs): remove code-derivable content, link to source files ([#586](https://github.com/everruns/everruns/pull/586))
- fix(server): bump per-org SSE connection limit from 50 to 1000 ([#585](https://github.com/everruns/everruns/pull/585))
- fix(bench): use SDK EventStream for SSE reconnection in load test ([#582](https://github.com/everruns/everruns/pull/582))
- feat(server): add types positive filter to events endpoints ([#581](https://github.com/everruns/everruns/pull/581))
- feat(durable): add metrics time-series graphs to overview dashboard ([#578](https://github.com/everruns/everruns/pull/578))
- feat(fake_aws): autonomous Cost & Security Auditor with rich seed data ([#577](https://github.com/everruns/everruns/pull/577))
- feat(bench): replace polling with SSE for turn completion detection ([#580](https://github.com/everruns/everruns/pull/580))
- fix(durable): add summary to workers list response ([#579](https://github.com/everruns/everruns/pull/579))
- fix(server): use axum_extra::extract::Query for SSE exclude param ([#575](https://github.com/everruns/everruns/pull/575))
- chore(ship): expand /ship command to enforce full quality workflow ([#576](https://github.com/everruns/everruns/pull/576))
- feat(llmsim): add latency and streaming simulation for benchmarks ([#574](https://github.com/everruns/everruns/pull/574))
- fix(ui): merge orphan input.message into turn.started in trajectory view ([#573](https://github.com/everruns/everruns/pull/573))
- refactor(server): extract ServerAppBuilder, remove server::run() ([#572](https://github.com/everruns/everruns/pull/572))
- fix(durable): skip postgres-dependent tests without PostgreSQL ([#571](https://github.com/everruns/everruns/pull/571))

## [0.8.1] - 2026-02-22

### Highlights

- **Load Testing Infrastructure** — New load testing framework with llmsim mock LLM server and durable execution race condition fix ([#568](https://github.com/everruns/everruns/pull/568))
- **Dashboard Stats** — Total sessions count and improved session stats accuracy ([#564](https://github.com/everruns/everruns/pull/564))
- **CI & Docs Improvements** — Docker publish fix for release tags, SEO fixes, and bashkit docs ([#563](https://github.com/everruns/everruns/pull/563), [#566](https://github.com/everruns/everruns/pull/566), [#567](https://github.com/everruns/everruns/pull/567))

### What's Changed

- feat(load-test): add load testing infrastructure with llmsim and durable race fix ([#568](https://github.com/everruns/everruns/pull/568))
- docs: fix SEO issues across docs site ([#567](https://github.com/everruns/everruns/pull/567))
- docs(ecosystem): add bashkit overview and hide SRE sidebar ([#566](https://github.com/everruns/everruns/pull/566))
- chore(specs): add performance impact guidelines to pre-PR and maintenance checklists ([#565](https://github.com/everruns/everruns/pull/565))
- feat(dashboard): add total sessions count and fix session stats accuracy ([#564](https://github.com/everruns/everruns/pull/564))
- fix(ci): trigger Docker Publish for release tags via workflow_dispatch ([#563](https://github.com/everruns/everruns/pull/563))

## [0.8.0] - 2026-02-21

### Highlights

- **Built-in Skills Discovery** — Skills capability with system prompt integration and Generic harness support ([#516](https://github.com/everruns/everruns/pull/516), [#532](https://github.com/everruns/everruns/pull/532), [#543](https://github.com/everruns/everruns/pull/543))
- **Daytona Integration** — User connection with API key support and official branding ([#522](https://github.com/everruns/everruns/pull/522), [#533](https://github.com/everruns/everruns/pull/533))
- **Generic Harness Type** — New Generic harness with skills, agent_instructions, and copy endpoints ([#512](https://github.com/everruns/everruns/pull/512), [#518](https://github.com/everruns/everruns/pull/518), [#524](https://github.com/everruns/everruns/pull/524))
- **Claude Sonnet 4.6 & Opus 4.6** — New model profiles for latest Claude models ([#531](https://github.com/everruns/everruns/pull/531))
- **Session-Scoped Task Scheduling** — Cron-based scheduled tasks scoped to sessions ([#536](https://github.com/everruns/everruns/pull/536))

### What's Changed

- docs: fix Daytona integration image ([#561](https://github.com/everruns/everruns/pull/561))
- fix(bash): set executable file mode for script execution ([#559](https://github.com/everruns/everruns/pull/559))
- fix(durable): optimize slow claim_due_schedules scheduler query ([#558](https://github.com/everruns/everruns/pull/558))
- chore(deps): update bashkit v0.1.5 → v0.1.6 ([#556](https://github.com/everruns/everruns/pull/556))
- docs: fix duplicate titles, dark-mode logos, and add Braintrust icon ([#557](https://github.com/everruns/everruns/pull/557))
- docs: fix duplicate titles, logo visibility, and redesign home page ([#555](https://github.com/everruns/everruns/pull/555))
- fix(docs): correct edit page link URL for all doc pages ([#554](https://github.com/everruns/everruns/pull/554))
- chore(docs): add Google site verification meta tag ([#553](https://github.com/everruns/everruns/pull/553))
- refactor(migrations): squash post-0.7.0 migrations into single 003_v0.8.0 ([#552](https://github.com/everruns/everruns/pull/552))
- chore: pre-release maintenance — deps, specs, threat model, code cleanup ([#551](https://github.com/everruns/everruns/pull/551))
- feat(capabilities): add features() for UI-driven tab rendering ([#550](https://github.com/everruns/everruns/pull/550))
- fix(ui): fix llm.generation preview modal layout and rename button to View ([#549](https://github.com/everruns/everruns/pull/549))
- refactor(skills): separate AttachSkillCapability (mount-only) from SkillsCapability (discovery+tools) ([#548](https://github.com/everruns/everruns/pull/548))
- docs(skills): add overview video, split into skills + skills-registry ([#547](https://github.com/everruns/everruns/pull/547))
- feat(ui): add frontmatter support to markdown file preview ([#546](https://github.com/everruns/everruns/pull/546))
- chore(deps): bump devalue from 5.6.2 to 5.6.3 in /apps/docs ([#545](https://github.com/everruns/everruns/pull/545))
- fix(durable): gate postgres integration tests behind feature flag ([#544](https://github.com/everruns/everruns/pull/544))
- feat(skills): include first 15 skill descriptions in system prompt ([#543](https://github.com/everruns/everruns/pull/543))
- fix(ui): fix chat input panel and sidebar layout alignment ([#542](https://github.com/everruns/everruns/pull/542))
- feat: add `just start-production` command ([#541](https://github.com/everruns/everruns/pull/541))
- fix(llm): detect model-not-found errors and surface user-friendly message ([#540](https://github.com/everruns/everruns/pull/540))
- docs: add sitemap.xml with lastmod dates ([#539](https://github.com/everruns/everruns/pull/539))
- feat(docs): add Bing meta validation tag, robots.txt with AI crawler rules ([#538](https://github.com/everruns/everruns/pull/538))
- feat(ui): add drag-and-drop file upload to workspace ([#537](https://github.com/everruns/everruns/pull/537))
- feat(schedules): add session-scoped task scheduling ([#536](https://github.com/everruns/everruns/pull/536))
- fix(ui): rename Preview button to View and restore generation visualization ([#535](https://github.com/everruns/everruns/pull/535))
- fix(capabilities): respect /workspace prefix in skills agent-facing paths ([#534](https://github.com/everruns/everruns/pull/534))
- feat(daytona): add official Daytona logo icon and integration docs ([#533](https://github.com/everruns/everruns/pull/533))
- feat(harness): add skills capability to Generic harness ([#532](https://github.com/everruns/everruns/pull/532))
- feat(models): add Claude Sonnet 4.6 and Opus 4.6 model profiles ([#531](https://github.com/everruns/everruns/pull/531))
- refactor(capabilities): make Capability trait async for dynamic system prompt content ([#530](https://github.com/everruns/everruns/pull/530))
- feat(commands): add /ship command for automated ship flow ([#529](https://github.com/everruns/everruns/pull/529))
- fix(auth): auto-refresh expired tokens and preserve page on re-login ([#528](https://github.com/everruns/everruns/pull/528))
- fix(ui): render connection instructions as markdown ([#527](https://github.com/everruns/everruns/pull/527))
- feat(ui): add llm.generation filter to session events ([#526](https://github.com/everruns/everruns/pull/526))
- chore(agents): update pre-PR checklist and add shipping definition ([#525](https://github.com/everruns/everruns/pull/525))
- fix(harness): include agent_instructions in Generic harness ([#524](https://github.com/everruns/everruns/pull/524))
- fix(ui): fix workspace refresh button and auto-refresh on tab switch ([#523](https://github.com/everruns/everruns/pull/523))
- feat(connections): add Daytona user connection with API key support ([#522](https://github.com/everruns/everruns/pull/522))
- feat(ui): reorganize sidebar navigation ([#521](https://github.com/everruns/everruns/pull/521))
- fix(worker): increase control-plane connection timeout from 5s to 30s ([#520](https://github.com/everruns/everruns/pull/520))
- fix(ui): fix settings panel not filling full height ([#519](https://github.com/everruns/everruns/pull/519))
- feat(agents,harnesses): add copy endpoints ([#518](https://github.com/everruns/everruns/pull/518))
- fix(worker): register harness capability tools when agent_id is absent ([#517](https://github.com/everruns/everruns/pull/517))
- feat(capabilities): add built-in skills discovery capability ([#516](https://github.com/everruns/everruns/pull/516))
- feat(ui): add Schedules link to sidebar navigation ([#515](https://github.com/everruns/everruns/pull/515))
- chore(deps): update bashkit from v0.1.4 to v0.1.5 ([#514](https://github.com/everruns/everruns/pull/514))
- fix(seed): upsert seed data with change detection ([#513](https://github.com/everruns/everruns/pull/513))
- feat(harness): rename Default to Base, add Generic harness type ([#512](https://github.com/everruns/everruns/pull/512))
- test: remove 11 ineffective tests ([#511](https://github.com/everruns/everruns/pull/511))

### Migration Notes

**0.7.0 → 0.8.0:** This release includes database schema changes (session-scoped scheduling, Generic harness type, migration squash). A fresh database is required — no automatic migration is supported.

## [0.7.0] - 2026-02-13

### Highlights

- **Skills Registry** — Agent skills registry with top-level navigation and agentskills.io format ([#460](https://github.com/everruns/everruns/pull/460))
- **Harness Abstraction** — New Harness entity between Organization and Agent for flexible grouping ([#434](https://github.com/everruns/everruns/pull/434))
- **Google Gemini Support** — Native Gemini API driver with parametrized LLM integration tests ([#437](https://github.com/everruns/everruns/pull/437))
- **AGENTS.md Support** — New agent_instructions capability for dynamic project instructions ([#449](https://github.com/everruns/everruns/pull/449))
- **Client-Side Tool Calls & Native Images** — Support for client-side tool execution and native image support in tool results ([#443](https://github.com/everruns/everruns/pull/443), [#442](https://github.com/everruns/everruns/pull/442))

### What's Changed

- refactor(migrations): squash SQL migrations to base and durable ([#462](https://github.com/everruns/everruns/pull/462))
- fix: address 3 urgent Linear issues (EVE-5, EVE-6, EVE-8) ([#461](https://github.com/everruns/everruns/pull/461))
- feat(skills): add skills registry with top-level navigation ([#460](https://github.com/everruns/everruns/pull/460))
- fix: rename LINEAR_MCP_API_KEY to LINEAR_API_KEY ([#459](https://github.com/everruns/everruns/pull/459))
- chore: add Linear MCP server configuration ([#458](https://github.com/everruns/everruns/pull/458))
- docs(ui): remove dev-focused sections from Management UI doc ([#457](https://github.com/everruns/everruns/pull/457))
- docs: rename sidebar entries, promote Event Reference, clean up UI doc ([#456](https://github.com/everruns/everruns/pull/456))
- feat(core): wrap system prompt sections in XML tags ([#455](https://github.com/everruns/everruns/pull/455))
- feat(harness): add Harness abstraction between Organization and Agent ([#434](https://github.com/everruns/everruns/pull/434))
- chore(deps): update everruns-sdk to 0.1.2 ([#454](https://github.com/everruns/everruns/pull/454))
- chore(specs): add SDK doc check to maintenance checklist ([#453](https://github.com/everruns/everruns/pull/453))
- chore(deps): upgrade fetchkit to 0.1.1 from crates.io ([#452](https://github.com/everruns/everruns/pull/452))
- chore(specs): align provider type model with app-layer validation ([#451](https://github.com/everruns/everruns/pull/451))
- chore(build): reduce debug binary size and disable incremental in cloud ([#450](https://github.com/everruns/everruns/pull/450))
- feat(core): add agent_instructions capability (AGENTS.md support) ([#449](https://github.com/everruns/everruns/pull/449))
- chore(docs): remove redundant cloud legacy section ([#448](https://github.com/everruns/everruns/pull/448))
- chore(dev): clarify doppler cloud-secret workflow ([#447](https://github.com/everruns/everruns/pull/447))
- feat(test): add SKIP_LLM_INTEGRATION_TESTS_PROVIDERS env var ([#446](https://github.com/everruns/everruns/pull/446))
- feat(auth): pluggable auth backend for SaaS repo support ([#445](https://github.com/everruns/everruns/pull/445))
- fix(ci): handle multiline commit messages in release workflow ([#444](https://github.com/everruns/everruns/pull/444))
- feat(core): add client-side tool calls support ([#443](https://github.com/everruns/everruns/pull/443))
- feat(core): native image support in tool results ([#442](https://github.com/everruns/everruns/pull/442))
- feat(gemini): add Google Gemini API support and parametrize LLM integration tests ([#437](https://github.com/everruns/everruns/pull/437))
- docs: add concepts page with entity diagrams ([#441](https://github.com/everruns/everruns/pull/441))

### Migration Notes

**0.6.0 → 0.7.0:** This release includes database schema changes (Harness abstraction, migration squash). A fresh database is required — no automatic migration is supported.

## [0.6.0] - 2026-02-10

### Highlights

- **Session-Scoped SQL Databases** — Agents can create and query SQLite databases scoped to their session ([#425](https://github.com/everruns/everruns/pull/425))
- **OpenTelemetry Observability** — Full-featured OTel with 13 event types, span hierarchy, and content recording ([#427](https://github.com/everruns/everruns/pull/427))
- **Virtual Bash Capability** — Sandboxed bash execution for agents using bashkit ([#399](https://github.com/everruns/everruns/pull/399))
- **Scheduled Tasks** — Cron-based scheduled task execution for durable workflows ([#405](https://github.com/everruns/everruns/pull/405))
- **Agent Trajectory Visualization** — New UI for visualizing agent execution paths in sessions ([#436](https://github.com/everruns/everruns/pull/436))

### What's Changed

- chore(deps): pre-release maintenance — update deps, specs, and docs ([#439](https://github.com/everruns/everruns/pull/439))
- feat(examples): add HackerNews reader agent example ([#438](https://github.com/everruns/everruns/pull/438))
- feat(ui): agent trajectory visualization in session UI ([#436](https://github.com/everruns/everruns/pull/436))
- chore: add Doppler CLI for secrets management ([#435](https://github.com/everruns/everruns/pull/435))
- chore(deps): update everruns-sdk 0.1→0.1.1 and bashkit v0.1.2→v0.1.4 ([#433](https://github.com/everruns/everruns/pull/433))
- refactor(migrations): squash 6 migrations into 2 logical groups ([#432](https://github.com/everruns/everruns/pull/432))
- chore(specs): add comprehensive threat model with stable IDs ([#431](https://github.com/everruns/everruns/pull/431))
- fix(deps): upgrade llmsim from 0.2.0 to 0.2.1 ([#429](https://github.com/everruns/everruns/pull/429))
- fix(ui): fix workspace file browser display issues ([#428](https://github.com/everruns/everruns/pull/428))
- feat(otel): full-featured OTel with 13 event types, span hierarchy, content recording ([#427](https://github.com/everruns/everruns/pull/427))
- feat(agents): dual-ID pattern with public_id and upsert semantics ([#426](https://github.com/everruns/everruns/pull/426))
- feat(session-sqldb): session-scoped SQL databases ([#425](https://github.com/everruns/everruns/pull/425))
- fix(core): update bashkit to v0.1.2, fix file size in virtual bash ([#424](https://github.com/everruns/everruns/pull/424))
- feat(core): update model profiles for Claude 4.6 and GPT 5.2/5.3 ([#423](https://github.com/everruns/everruns/pull/423))
- feat(ui): replace FileBrowser with AI Elements FileTree ([#422](https://github.com/everruns/everruns/pull/422))
- fix(ci): suppress 'no jobs were run' notifications in release workflow ([#421](https://github.com/everruns/everruns/pull/421))
- fix(ui): remove duplicate Workspace label and fix breadcrumbs ([#419](https://github.com/everruns/everruns/pull/419))
- docs(features): add SDK documentation page ([#417](https://github.com/everruns/everruns/pull/417))
- feat(ui): improve Workspace breadcrumbs visibility ([#415](https://github.com/everruns/everruns/pull/415))
- refactor(test): restructure integration tests with in-process testing and CI optimization ([#395](https://github.com/everruns/everruns/pull/395))
- feat(ci): add UI Jest tests to CI pipeline ([#413](https://github.com/everruns/everruns/pull/413))
- feat(ui): add file previews for Workspace ([#410](https://github.com/everruns/everruns/pull/410))
- feat(durable): add scheduled tasks with cron-based execution ([#405](https://github.com/everruns/everruns/pull/405))
- feat(ui): implement Streamdown for streaming markdown in messages ([#408](https://github.com/everruns/everruns/pull/408))
- fix(api): handle /workspace prefix in filesystem API ([#407](https://github.com/everruns/everruns/pull/407))
- fix(api): accept prefixed EventId for since_id query parameter ([#406](https://github.com/everruns/everruns/pull/406))
- fix(durable): enforce max_attempts when claiming tasks ([#403](https://github.com/everruns/everruns/pull/403))
- test(capabilities): add security limit tests for virtual bash ([#401](https://github.com/everruns/everruns/pull/401))
- feat(capabilities): add virtual bash capability using bashkit ([#399](https://github.com/everruns/everruns/pull/399))
- feat(api): add session-level capabilities configuration ([#396](https://github.com/everruns/everruns/pull/396))
- feat(ci): add CLI e2e tests ([#394](https://github.com/everruns/everruns/pull/394))
- refactor(cli): migrate to everruns-sdk for API client ([#393](https://github.com/everruns/everruns/pull/393))
- fix(example): distinguish local vs example compose containers ([#392](https://github.com/everruns/everruns/pull/392))
- fix(durable): prevent draining workers from claiming new tasks ([#391](https://github.com/everruns/everruns/pull/391))
- fix(ui): remove redundant refresh button from Worker Pool page ([#388](https://github.com/everruns/everruns/pull/388))
- fix(ci): fix release workflow syntax and add manual trigger ([#390](https://github.com/everruns/everruns/pull/390))

### Migration Notes

**0.5.0 → 0.6.0:** This release includes database schema changes (session-scoped SQL databases, migration squash, dual-ID pattern). A fresh database is required — no automatic migration is supported.

## [0.5.0] - 2026-01-30

### Highlights

- **OpenResponses Support** - Added support for [OpenResponses](https://www.openresponses.org/) specification
- **Braintrust Integration** - LLM tracing and observability with Braintrust ([#340](https://github.com/everruns/everruns/pull/340))
- **Simplified API Structure** - Removed org from API paths, now automatically inferred from API key ([#363](https://github.com/everruns/everruns/pull/363))
- **Sessions as Top-Level Entities** - Reworked sessions to be top-level entities under organizations ([#351](https://github.com/everruns/everruns/pull/351))
- **Improved SSE Reliability** - Enhanced durability and graceful disconnect handling for SSE connections ([#387](https://github.com/everruns/everruns/pull/387), [#370](https://github.com/everruns/everruns/pull/370))
- **Automatic Compaction** - Support for `/v1/responses/compact` endpoint with reactive compaction ([#371](https://github.com/everruns/everruns/pull/371))
- **Extended Thinking for Anthropic** - Support for Claude's extended thinking mode with streaming budget tokens ([#338](https://github.com/everruns/everruns/pull/338))

### What's Changed

- fix(durable): graceful SSE disconnect on errors and add comprehensive tests ([#387](https://github.com/everruns/everruns/pull/387))
- chore(deps): update Rust dependencies to latest major versions ([#386](https://github.com/everruns/everruns/pull/386))
- chore(deps): update Rust and UI dependencies ([#385](https://github.com/everruns/everruns/pull/385))
- fix(example): export EVERRUNS_TAG in pull recipe ([#384](https://github.com/everruns/everruns/pull/384))
- fix(durable): populate worker stats in API response ([#383](https://github.com/everruns/everruns/pull/383))
- fix(examples): docker-compose YAML fixes and add image tag option ([#382](https://github.com/everruns/everruns/pull/382))
- feat(ui): adopt oxfmt for JS/TS formatting ([#381](https://github.com/everruns/everruns/pull/381))
- fix(durable): add Resume button for drained workers ([#380](https://github.com/everruns/everruns/pull/380))
- fix(durable): add index for stale task reclaim query ([#379](https://github.com/everruns/everruns/pull/379))
- fix(telemetry): switch from gRPC to HTTP OTLP to fix DNS errors ([#378](https://github.com/everruns/everruns/pull/378))
- fix(ui): wrap EventFilter menu content in DropdownMenuGroup ([#377](https://github.com/everruns/everruns/pull/377))
- feat(example): add pull command to update docker images ([#376](https://github.com/everruns/everruns/pull/376))
- feat(example): add logs command to listen to docker-compose logs ([#375](https://github.com/everruns/everruns/pull/375))
- feat(durable): add fail-rs failure injection testing ([#374](https://github.com/everruns/everruns/pull/374))
- feat(example): pass through OPENAI/ANTHROPIC API keys to docker compose ([#373](https://github.com/everruns/everruns/pull/373))
- feat(core): add comprehensive OpenResponses types module from OpenAPI spec ([#372](https://github.com/everruns/everruns/pull/372))
- feat(llm): add support for /v1/responses/compact endpoint with reactive compaction ([#371](https://github.com/everruns/everruns/pull/371))
- feat(sse): add connection cycling and retry hints for SSE endpoints ([#370](https://github.com/everruns/everruns/pull/370))
- refactor(migrations): squash migrations 003-007 into base schema ([#369](https://github.com/everruns/everruns/pull/369))
- chore(deps): bump next from 16.1.1 to 16.1.5 in /apps/ui ([#368](https://github.com/everruns/everruns/pull/368))
- feat(llm): add automatic retry for rate limit errors ([#367](https://github.com/everruns/everruns/pull/367))
- fix(auth): ensure org cookie is set on auth and UI waits for org initialization ([#366](https://github.com/everruns/everruns/pull/366))
- fix(durable): optimize task claiming query with better index order ([#365](https://github.com/everruns/everruns/pull/365))
- feat(server): auto-apply database migrations on startup ([#364](https://github.com/everruns/everruns/pull/364))
- refactor(api): remove org from API paths, derive from auth context ([#363](https://github.com/everruns/everruns/pull/363))
- refactor: rename MessageRole::Assistant to MessageRole::Agent ([#362](https://github.com/everruns/everruns/pull/362))
- feat(docker): add just example subcommand for docker-compose-full ([#361](https://github.com/everruns/everruns/pull/361))
- feat(ui): unify ID handling with copy buttons ([#360](https://github.com/everruns/everruns/pull/360))
- refactor: rename everruns-control-plane to everruns-server ([#359](https://github.com/everruns/everruns/pull/359))
- feat(ui): add organisation settings page ([#358](https://github.com/everruns/everruns/pull/358))
- feat(events): document events contract and add contract tests ([#357](https://github.com/everruns/everruns/pull/357))
- feat(events): add event filtering with exclude parameter ([#356](https://github.com/everruns/everruns/pull/356))
- feat(ui): implement Slate design system ([#355](https://github.com/everruns/everruns/pull/355))
- feat(core): add in-memory LLM integration tests ([#354](https://github.com/everruns/everruns/pull/354))
- refactor(events): rework event types for input/output symmetry ([#353](https://github.com/everruns/everruns/pull/353))
- feat(ui): show full agent_id instead of truncated version ([#352](https://github.com/everruns/everruns/pull/352))
- refactor(api): make sessions top-level entities under organizations ([#351](https://github.com/everruns/everruns/pull/351))
- fix(scripts): use robust PostgreSQL check instead of port-only check ([#350](https://github.com/everruns/everruns/pull/350))
- chore(ci): add workflow permissions blocks ([#349](https://github.com/everruns/everruns/pull/349))
- feat(core): add InMemoryAgenticLoop and TurnStateMachine ([#348](https://github.com/everruns/everruns/pull/348))
- docs: cleanup AGENTS.md and reorganize documentation ([#347](https://github.com/everruns/everruns/pull/347))
- fix(braintrust): convert message roles to OpenAI-compatible format ([#346](https://github.com/everruns/everruns/pull/346))
- refactor(worker): unify in-memory and durable worker implementations ([#345](https://github.com/everruns/everruns/pull/345))
- fix(observability): fix Braintrust timeline view for reason and act spans ([#344](https://github.com/everruns/everruns/pull/344))
- fix(ui): bypass Next.js proxy for image uploads ([#343](https://github.com/everruns/everruns/pull/343))
- fix(worker): add restart-on-crash logic for worker startup ([#342](https://github.com/everruns/everruns/pull/342))
- refactor(core): use typed IDs throughout codebase for type safety ([#341](https://github.com/everruns/everruns/pull/341))
- feat(observability): add Braintrust integration for LLM tracing ([#340](https://github.com/everruns/everruns/pull/340))
- fix(scripts): improve PostgreSQL detection with /dev/tcp ([#339](https://github.com/everruns/everruns/pull/339))
- feat(core): add extended thinking support for Claude models ([#338](https://github.com/everruns/everruns/pull/338))
- feat(db): add updated_at column to sessions table ([#337](https://github.com/everruns/everruns/pull/337))
- fix(core): isolate event listener errors to prevent crash propagation ([#336](https://github.com/everruns/everruns/pull/336))
- refactor(proto): make ResolveImageResponse and TaskNotification fields required ([#335](https://github.com/everruns/everruns/pull/335))
- fix(worker): add startup retry for control-plane connection ([#334](https://github.com/everruns/everruns/pull/334))
- refactor(core): remove CapabilityId constants and factory methods ([#333](https://github.com/everruns/everruns/pull/333))
- fix(ui): reorder session tabs to Chat, Files, Storage, Events ([#332](https://github.com/everruns/everruns/pull/332))
- fix(scripts): improve Ctrl+C signal handling in start-all/start-dev ([#331](https://github.com/everruns/everruns/pull/331))
- refactor(ui): split components and consolidate utilities ([#330](https://github.com/everruns/everruns/pull/330))
- docs: add OpenAI Platform Traces API to dismissed options ([#329](https://github.com/everruns/everruns/pull/329))
- fix(ui): shorten session ID display with copy button ([#328](https://github.com/everruns/everruns/pull/328))
- chore: code cleanup - centralize utilities, deps, and shared components ([#327](https://github.com/everruns/everruns/pull/327))
- docs(specs): fix API paths to include org prefix and correct event types ([#326](https://github.com/everruns/everruns/pull/326))
- feat(core): add metadata to LLM API requests for tracking ([#325](https://github.com/everruns/everruns/pull/325))
- chore: rename api service to control-plane in docker-compose-full ([#324](https://github.com/everruns/everruns/pull/324))
- docs: rebrand from platform to agentic harness engine ([#323](https://github.com/everruns/everruns/pull/323))
- feat(ui): move info icon to footer row in chat messages ([#322](https://github.com/everruns/everruns/pull/322))
- feat: simplify dev setup for cloud environments ([#321](https://github.com/everruns/everruns/pull/321))
- feat(core): standardize ID schema with Stripe-style prefixed IDs ([#320](https://github.com/everruns/everruns/pull/320))
- fix(scripts): fetch github remote main branch for gh pr merge ([#319](https://github.com/everruns/everruns/pull/319))
- feat(core): add composable message filter abstraction ([#318](https://github.com/everruns/everruns/pull/318))
- feat(ui): add capability settings editor for Docker custom image ([#317](https://github.com/everruns/everruns/pull/317))
- feat(capabilities): add session storage capability with UI ([#316](https://github.com/everruns/everruns/pull/316))
- feat(docker): add docker_logs tool to get container logs ([#315](https://github.com/everruns/everruns/pull/315))
- refactor(ui): rename File System tab to Files with subtitle ([#314](https://github.com/everruns/everruns/pull/314))
- chore: replace dev.sh with just command runner ([#313](https://github.com/everruns/everruns/pull/313))
- feat(ui): simplify chat UI with minimal + icon style ([#312](https://github.com/everruns/everruns/pull/312))
- fix(test): use std::time::Duration in cancel turn test ([#310](https://github.com/everruns/everruns/pull/310))
- fix(api): make cancel turn endpoint idempotent with response body ([#309](https://github.com/everruns/everruns/pull/309))
- feat(metrics): add time-to-first-token tracking for LLM calls ([#308](https://github.com/everruns/everruns/pull/308))
- feat(openai): adopt Open Responses API as default, remove Azure support ([#307](https://github.com/everruns/everruns/pull/307))
- feat(capabilities): add capability dependencies with automatic resolution ([#306](https://github.com/everruns/everruns/pull/306))
- fix(ui): use TooltipPrimitive.Provider for tooltips to work ([#305](https://github.com/everruns/everruns/pull/305))
- feat(session): add cancel turn functionality ([#304](https://github.com/everruns/everruns/pull/304))
- feat(dev): auto-check UI dependencies in start-all and start-dev ([#303](https://github.com/everruns/everruns/pull/303))
- feat(events): include system message in llm.generation event ([#302](https://github.com/everruns/everruns/pull/302))
- feat(capabilities): add experimental Docker container capability ([#301](https://github.com/everruns/everruns/pull/301))
- chore: update default model to gpt-5.2 ([#300](https://github.com/everruns/everruns/pull/300))
- feat(ui): add pagination and auto-refresh to session events ([#299](https://github.com/everruns/everruns/pull/299))
- fix(api): use cached tools when viewing MCP capability details ([#298](https://github.com/everruns/everruns/pull/298))
- fix(deps): update llmsim to 0.2.0 to fix dependency vulnerabilities ([#297](https://github.com/everruns/everruns/pull/297))
- feat(llm): add user-friendly error for request-too-large errors ([#296](https://github.com/everruns/everruns/pull/296))
- feat(models): add automatic model discovery from LLM provider APIs ([#295](https://github.com/everruns/everruns/pull/295))
- feat(ui): auto-focus message input when session loads ([#294](https://github.com/everruns/everruns/pull/294))
- feat(ui): add real-time streaming chat with thinking indicator ([#293](https://github.com/everruns/everruns/pull/293))
- ci: add lockfile check to verify Cargo.lock is up to date ([#292](https://github.com/everruns/everruns/pull/292))
- feat(ui): add LLM message history visualization component ([#291](https://github.com/everruns/everruns/pull/291))
- feat(ui): add markdown support for capability descriptions ([#290](https://github.com/everruns/everruns/pull/290))
- chore: update lock files and document release requirements ([#289](https://github.com/everruns/everruns/pull/289))
- fix(ci): quote if expression in release workflow ([#288](https://github.com/everruns/everruns/pull/288))
- refactor(capabilities): replace webfetch with fetchkit library ([#279](https://github.com/everruns/everruns/pull/279))
- feat(skill): update ui-screenshots to use agent-browser ([#197](https://github.com/everruns/everruns/pull/197))

### Migration Notes

**0.4.0 → 0.5.0:** No backward compatibility. This release includes schema changes (migrations squashed) and API path changes (org removed from paths). Export agents via API, reset database, re-import.

## [0.4.0] - 2025-01-17

### Highlights

- **Organization-scoped Multitenancy** - Full tenant isolation with organization-based resource scoping
- **MCP Support** - Model Context Protocol integration (without Auth)
- **Push-based Work Scheduling** - Real-time task distribution replacing polling for durable execution
- **DEV_MODE** - Run without PostgreSQL using in-memory storage for quick development
- **Multimodality support for images** - Attach and process multiple images in messages

### What's Changed

- fix(ci): update Docker tag strategy for stable latest ([#287](https://github.com/everruns/everruns/pull/287)) by [@chaliy](https://github.com/chaliy)
- refactor: remove outdated decision comments from Cargo.toml ([#285](https://github.com/everruns/everruns/pull/285)) by [@chaliy](https://github.com/chaliy)
- fix(deps): address security vulnerabilities ([#284](https://github.com/everruns/everruns/pull/284)) by [@chaliy](https://github.com/chaliy)
- refactor(db): squash migrations into two files ([#283](https://github.com/everruns/everruns/pull/283)) by [@chaliy](https://github.com/chaliy)
- feat(release): add automated release workflow with CHANGELOG.md as source of truth ([#282](https://github.com/everruns/everruns/pull/282)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): add capability mounting to session filesystem ([#281](https://github.com/everruns/everruns/pull/281)) by [@chaliy](https://github.com/chaliy)
- feat(tests): add agent integration tests for tool calls across providers ([#280](https://github.com/everruns/everruns/pull/280)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add agent preview mode to show final agent shape ([#276](https://github.com/everruns/everruns/pull/276)) by [@chaliy](https://github.com/chaliy)
- docs: refactor README for users, move dev setup to CONTRIBUTING ([#278](https://github.com/everruns/everruns/pull/278)) by [@chaliy](https://github.com/chaliy)
- feat: implement organization-scoped multitenancy ([#277](https://github.com/everruns/everruns/pull/277)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): add MCP agent support with virtual capabilities ([#275](https://github.com/everruns/everruns/pull/275)) by [@chaliy](https://github.com/chaliy)
- feat(images): add multi-image attachment support for messages ([#274](https://github.com/everruns/everruns/pull/274)) by [@chaliy](https://github.com/chaliy)
- refactor: remove database trigger, implement usage tracking in Rust ([#273](https://github.com/everruns/everruns/pull/273)) by [@chaliy](https://github.com/chaliy)
- fix: remove outdated Temporal reference from dev.sh ([#272](https://github.com/everruns/everruns/pull/272)) by [@chaliy](https://github.com/chaliy)
- feat(worker): implement push-based task notifications ([#270](https://github.com/everruns/everruns/pull/270)) by [@chaliy](https://github.com/chaliy)
- feat(durable): add PostgreSQL-backed load test benchmarks ([#268](https://github.com/everruns/everruns/pull/268)) by [@chaliy](https://github.com/chaliy)
- fix(worker): reduce poll interval from 1s to 100ms ([#262](https://github.com/everruns/everruns/pull/262)) by [@chaliy](https://github.com/chaliy)
- feat(models): add favorite LLM models support ([#265](https://github.com/everruns/everruns/pull/265)) by [@chaliy](https://github.com/chaliy)
- feat(durable): integrate circuit breaker for LLM provider protection ([#263](https://github.com/everruns/everruns/pull/263)) by [@chaliy](https://github.com/chaliy)
- feat(ui): update session status and usage via SSE in real-time ([#258](https://github.com/everruns/everruns/pull/258)) by [@chaliy](https://github.com/chaliy)
- feat(dev): add llmsim provider support and seed data ([#261](https://github.com/everruns/everruns/pull/261)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): add per-agent capability configuration ([#260](https://github.com/everruns/everruns/pull/260)) by [@chaliy](https://github.com/chaliy)
- fix(dev): fix dev mode LLM errors and improve DX ([#259](https://github.com/everruns/everruns/pull/259)) by [@chaliy](https://github.com/chaliy)
- fix(ui): remove max-width constraint from agent edit page ([#256](https://github.com/everruns/everruns/pull/256)) by [@chaliy](https://github.com/chaliy)
- fix(ui): maintain input focus after sending chat message ([#257](https://github.com/everruns/everruns/pull/257)) by [@chaliy](https://github.com/chaliy)
- refactor(ui): replace durable polling with SSE streaming ([#254](https://github.com/everruns/everruns/pull/254)) by [@chaliy](https://github.com/chaliy)
- feat: add LLM token usage tracking and visualization ([#250](https://github.com/everruns/everruns/pull/250)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add SessionCard component with status display and info button ([#247](https://github.com/everruns/everruns/pull/247)) by [@chaliy](https://github.com/chaliy)
- feat(mcp): add MCP server registration and management ([#246](https://github.com/everruns/everruns/pull/246)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add message info icon with metadata tooltip ([#243](https://github.com/everruns/everruns/pull/243)) by [@chaliy](https://github.com/chaliy)
- feat(api,ui): add pagination to sessions API ([#244](https://github.com/everruns/everruns/pull/244)) by [@chaliy](https://github.com/chaliy)
- feat(ui): add centralized capability icons ([#237](https://github.com/everruns/everruns/pull/237)) by [@chaliy](https://github.com/chaliy)

### Migration Notes

**0.3.x → 0.4.0:** No automatic migration. This release includes schema changes for multitenancy and capabilities. Export agents via API, reset database, re-import.

## [0.3.0] - 2025-01-09

### Highlights

- **Durable Execution Engine** - Custom PostgreSQL-backed workflow engine replacing Temporal
- **CLI Tool** - Command-line interface for agent and session management
- **OpenTelemetry Integration** - Distributed tracing with gen-ai semantic conventions
- **SSE Events** - Real-time session status updates replacing polling

### What's Changed

- feat(durable): add custom durable execution engine (Phases 1-4) ([#154](https://github.com/everruns/everruns/pull/154)) by [@chaliy](https://github.com/chaliy)
- refactor(telemetry): implement event-listener-based OTel with gen-ai semantic conventions ([#161](https://github.com/everruns/everruns/pull/161)) by [@chaliy](https://github.com/chaliy)
- feat(cli): add everruns CLI for agent and session management ([#163](https://github.com/everruns/everruns/pull/163)) by [@chaliy](https://github.com/chaliy)
- feat(docs): add auto-generated API Reference from OpenAPI spec ([#164](https://github.com/everruns/everruns/pull/164)) by [@chaliy](https://github.com/chaliy)
- feat(capabilities): add fake demo tools and agents for warehouse, AWS, CRM, and financial operations ([#168](https://github.com/everruns/everruns/pull/168)) by [@chaliy](https://github.com/chaliy)
- feat(api): add agent import/export endpoints ([#172](https://github.com/everruns/everruns/pull/172)) by [@chaliy](https://github.com/chaliy)
- feat(api): add input validation for agent create/update/import ([#173](https://github.com/everruns/everruns/pull/173)) by [@chaliy](https://github.com/chaliy)
- feat(dev): add seed agent markdown files and upload-agents command ([#176](https://github.com/everruns/everruns/pull/176)) by [@chaliy](https://github.com/chaliy)

### Migration Notes

**0.2.x → 0.3.0:** No automatic migration. Export agents via API, reset database, re-import.

## [0.2.0] - 2024-12

### Highlights

- **Temporal Integration** - Workflow orchestration via Temporal
- **PostgreSQL Storage** - Database layer with SQLx
- **Management UI** - Next.js dashboard for agent management

### What's Changed

- Initial implementation with Temporal-based workflow orchestration
- Complete rewrite from early POC architecture

### Migration Notes

**0.1.x → 0.2.0:** Complete rewrite. Manual migration required.

## [0.1.0] - 2024-11

### Highlights

- Initial proof-of-concept release
- Basic agent execution with simple message handling

---

## Versioning Policy

- **Major versions** (1.0, 2.0): Breaking API changes, architectural shifts
- **Minor versions** (0.3, 0.4): New features, schema changes requiring fresh DB
- **Patch versions** (0.3.1): Bug fixes, no schema changes
