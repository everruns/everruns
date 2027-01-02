# Everruns Knowledge Update Log

## 2027-01-01

- [ACP Support](integrations/acp.md): the Framework serves agents over the Agent Client Protocol, and
  Yolop uses the same implementation. Hosts opt into file previews, conversation forks,
  checkpoint rewind and child activity.

## 2026-12-31

- [Shell Code Mode](execution/shell-code-mode.md): tool help shows declared output schemas, and scripts
  get an MCP tool's structured result. Bound credentials are redacted there too, TM-TOOL-029.
- [Stuck agents](runtime-resources/stuck-agents.md): an agent that waits for a permission, stopped on
  something only a person can fix, or recorded nothing for 30 minutes gets one message in the Slack
  conversation its work came from, with buttons. TM-SLACK-018.
- [File system tools](execution/capabilities.md#filesystem): `write_file` replaces a file with content
  only when given its current hash.
- [Native custody](execution/data-plane-v2/replay-reference-custody.md): explicit stopped-stock migration preserves the witnessed historical closure, cache/reservation identities and unchanged PITR window; managed cold recovery publishes a new physical domain and sealed host cache. TM-FS-030. Default legacy behavior is unchanged. An explicit Zstd option keeps the managed publication path; plain remains refused.
- [CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md#endpoints): the server serves no
  `/dp/v1` routes. Nodes deliver feed, Health and spend questions to their own install on
  cluster-internal `/install/v1` routes, and a node takes `AGENTD_CONTROL_PLANE` only with
  `AGENTD_INSTALL`. TM-API-034 retired; TM-DOS-062 and TM-AUTH-042 updated.
- [Security testing](security/security-testing.md): server-sent events are read by our own parser,
  bounded per event; the `eventsource-stream` exception now covers only the published SDK in a load test.
- [Data plane design](execution/data-plane-v2/design.md) and [release process](project/release-process.md#how-images-are-built):
  the platform edge is its own `everruns-edge` binary again, built in the agentd group; the data
  plane image carries `agentd` and `everruns-edge`, no server binary. Replaces the 2026-12-16
  one-binary decision for the edge only.
- [Error handling](foundations/error-handling.md): logs print an error with all its causes, credentials
  removed, and error answers carry the request ID ([Correlation IDs](operations/correlation-ids.md)).
- [Error handling](foundations/error-handling.md#actionable-errors): one list of error codes with next
  steps behind the API, CLI, MCP and agentd; the server no longer classifies errors by their words.
- [Error Disclosure](execution/error-disclosure.md): a failed run keeps the kind the driver gave its
  error up to the final event, and the catch-all message carries a reference and whether a retry can help.

## 2026-12-30

- [CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md#org-tokens): org tokens are ES384 (P-384)
  and internal [session tokens](execution/injected-capabilities.md#session-tokens) HS256, after the
  NIST and CISA request to leave P-256 and Ed25519. TM-AUTH-042.
- [Personal agents](runtime-resources/personal-agents.md): the agent is a shared base; what a person
  changes in chat is a layer of their own, with skills they teach it and approved plugins they add. [User MCP servers](integrations/user-mcp-servers.md) now
  also join the schedules a person made. Threats TM-AGENT-042 and TM-AGENT-043.
- [Memory](runtime-resources/memory.md): in a channel, `/memory/user` is the store of the only person
  in the conversation, not of the channel's owner. TM-TENANT-013.
- [Personal browser](integrations/personal-browser.md): an agent works in a Chrome window on the
  person's own machine through relayed actions. Threat TM-AGENT-044.

## 2026-12-29

- [Permissions](execution/permissions.md): agents ask in chat for what they may not do yet; one schema for
  GitHub merges, MCP servers, role changes and any declared tool, with grants for once, this chat or
  always. [Roles](runtime-resources/roles.md) gain `can_approve`. Threat model: TM-TOOL-072.
- [GitHub model](integrations/github-model.md): an agent that may merge lands its branch directly
  where the repository has pull requests turned off; no agent config names a repository.
  Threat TM-GHAPP-016.
- [Durable execution guarantees](framework/durable-execution-guarantees.md): a test loses the executor
  at every stored write of a turn and checks the outcome of the resumed turn.
- [agentd namespaces](execution/data-plane-v2/namespaces.md): model providers are a namespace object of
  their own, with key-only overrides and model listing on an executor.
  [Threat model](security/threat-model.md): TM-API-037.

- [Archived snapshot readers](execution/data-plane-v2/archived-restore.md): an explicit local-only compressed archive writer stages and verifies before durable create-only publication; plain defaults and Raft checkpoint encoding stay unchanged.

- [Archived snapshot readers](execution/data-plane-v2/archived-restore.md): verify streaming input before use, preserve seed bytes, and distinguish bounded transport buffers from whole-state memory.
- [Chat mode](ui/chat-mode.md): the selected chat and open thread are remembered per organization,
  so a switch no longer bounces back (EVE-1368).

## 2026-12-28

- [Session sandbox](runtime-resources/session-sandbox.md): every sandbox request and start has a time
  limit, and a data plane session reads as running while its shard is at work.
- [CI build time](project/ci-build-time.md): closed-PR cache cleanup runs when main moves;
  GitHub blocks `pull_request_target` by default in public repositories.
- [Provider egress](security/threat-model.md) covers the native Anthropic Messages proxy path under TM-API-013.
- [Execution backends](framework/execution-backends.md): a trusted host can run a session's turns on
  a loop of its own (`TurnLoop`), settled by the same code as the built-in one.
  [Threat model](security/threat-model.md): TM-TOOL-071.

## 2026-12-27

- [Wake checks](runtime-resources/wake-checks.md): triggers and schedules decide with a script,
  a built-in condition or one decision question whether to wake the agent.
- Mirrored the [agentd subsystem layout](execution/data-plane-v2/module-layout.md) and preserved adapter imports.
- [Unit-test quality](evaluation/unit-test-quality.md): the per-test review ledger and its tool are
  removed; nearly every decision was for code that has since changed. The review standard stays.
- [Integrations](integrations/integrations.md): the Cursor Cloud Agents integration is removed (owner
  decision). Its threat section `TM-CURSOR` and test case are gone, and seed id `0x115` stays retired.
- [A2UI](ui/a2ui.md): static gallery captures are removed; the public gallery renders live.
- [Namespaces](execution/data-plane-v2/namespaces.md): schedule triggers in pushed definitions
  run in agentd (directory shard leader, replicated marks, protocol 6, exactly once per scheduled
  time); webhook, GitHub and MCP event triggers stay with a controller. `agentd push` reads
  agent package folders and pushes each `team/` member as its own agent.

## 2026-12-26

- [Operations](execution/data-plane-v2/operations.md): installs accept task push configs again;
  the controller opens their secrets by the org key, not the key's id.
- [Testing](execution/data-plane-v2/testing.md): the data plane image starts plain `agentd`; `agentd edge`
  hands over to the server binary beside it, so Compose and Helm keep naming roles.
- [Namespaces](execution/data-plane-v2/namespaces.md): the edge calls a node's session API over
  HTTP with the caller's namespace token instead of embedding agentd's gateway; fleet nodes take
  namespace tokens on session routes only. MCP OAuth refresh stays in agentd (reverses the
  November plan to move it to the control plane).
- [Control plane and data plane protocol](execution/data-plane-v2/cp-dp-protocol.md) and
  [all-in-one mode](execution/data-plane-v2/all-in-one.md) say the same.

## 2026-12-25

- [Retiring data plane v1](execution/data-plane-v2/v1-retirement.md): the automatic v1 move is
  removed after 0.55; an install still on v1 upgrades through 0.55. The v2 parity verifier drops
  its move points and the production `check-orgs` gate ([verifiers](operations/verifiers.md)).
- [Control plane and data plane protocol](execution/data-plane-v2/cp-dp-protocol.md): the private
  `/dp/v1/orgs/...` routes on agentd are gone; the namespace API carries config, sessions and
  session commands, and a namespace create can pin its shard. The link keeps capabilities, feed,
  allowances and feed replay.
- [Injected capabilities](execution/injected-capabilities.md): the `agentd-hosted` companion is
  folded into plain `everruns-agentd`. A linked agentd loads the controller's runtime catalog
  itself, before argument parsing, and needs its link token for that; a local catalog wins.

## 2026-12-23

- [All-in-one mode](execution/data-plane-v2/all-in-one.md) shares single-node
  startup and recovery with standalone agentd. The image carries `fsdmount`,
  and the split edge leaves the store connection to the file service.
- [Models](foundations/models.md): direct-provider role recommendations follow the provider's
  active catalog independently of aggregator availability.
- [Chat experience](ui/chat-experience.md): uncertain delivery is labeled separately from an
  explicit rejection, and safe API errors carry their request ID into the retry row.
- [Control plane and data plane protocol](execution/data-plane-v2/cp-dp-protocol.md): command-based
  messages with uploaded images or files route through the control plane for attachment staging.
- Retired Boxd, E2B and Modal and documented [sandbox migration checks](runtime-resources/session-sandbox.md).
- Retired the [experimental Serve framework](framework/serve.md) and its standalone examples.
- Retired Public Chat from [channels](integrations/ag-ui.md), removed Lua and the self-hosted Docker sandbox from [capabilities](execution/capabilities.md), and moved the Durable Object reference to `examples/durable-object`.

## 2026-12-21

- [LLM drivers](foundations/llm-drivers.md) and [models](foundations/models.md): Claude Opus 5.6
  and Sonnet 5.6 join the always-thinking, append-only Claude families. The Claude API rejects
  `speed` on Opus 5.6, so its profile offers no fast mode; threshold compaction stays off until
  it is live-verified.

## 2026-12-19

- [Documentation](ui/documentation.md) and [public skills](project/public-skills.md): the public demo instance is gone from the docs, README and skill. Everruns runs three ways (Framework, agentd, self-hosted Platform); the CLI and the OpenAPI server default to a local Platform at `http://localhost:9300/api`.

## 2026-12-18

- [Session sandbox](runtime-resources/session-sandbox.md#following-the-agent): sessions follow
  their agent's harness and a dropped Sandbox unless they chose their own; older sessions catch up
  with `dataplane follow-agents`.

- Data plane v2 reads: a newest-first events read (`limit`, `messages`) starts with a 32-event window and grows fourfold to 2,000, so a newest read of a long session touches only its tail instead of paging a large stored segment.

- [Slack integration](integrations/slack-integration.md): an explicit post no longer jumps to the newest Slack thread: a turn holding messages from two threads must name the one it answers, and thread results, continuations and reactions in channel-bound sessions answer in the newest thread instead of top-level.

- [Slack integration](integrations/slack-integration.md): the Slack capability contributes a `slack-cards` skill, so any Slack agent can write reports and decisions as native cards without that guidance in its own instructions.

- [Slack integration](integrations/slack-integration.md): `send_message` accepts `reply_to: "channel"` to post at the top of a channel-bound conversation, so a report that comes due mid-thread still starts new talk.

## 2026-12-17

- [Segment packs](execution/data-plane-v2/segment-packs.md): a new turn reads whole only the
  open turn's events, not everything since the last finished turn; a 40,000-event test
  session bounds what a turn decodes from the store.

- [Decisions service](operations/decisions-service.md): Jev 1.16, TypeSafe's first long-term
  support model, joins the decision catalog with explicit OpenRouter wire aliases; catalog cost
  uses the standard rate rather than the December introductory price.

- [Native async tools](execution/native-async-tools.md) can use local Messages
  compaction between completed turns. Fenced epoch admission, tool-free summary
  requests and terminal tombstones preserve pending-work and replay boundaries.

- [Plugins](integrations/plugins.md) accept Agent Plugins 1.1.0 manifests, per-server
  `mcp.json` extensions and `hooks.json`. [User hooks](runtime-resources/user-hooks.md#portable-plugin-hooks-agent-plugins-11)
  documents how portable hooks map onto Everruns hook points; TM-PLUGIN-011 in the
  [threat model](security/threat-model.md) covers them. agentd now wires the bashkit hook
  dispatcher, so user hooks run on data plane v2.

## 2026-12-16

- [Documentation](ui/documentation.md): the server's OpenAPI document is built only with the
  `openapi` feature (`export-openapi`, the document's tests); the running server serves the
  committed `docs/api/openapi.json`. Schema derives stay, since command schemas use them at runtime.

- [Progress guard](execution/capabilities.md#progressguard) can opt in to session-local validation exit status and staleness after observed workspace writes, without changing tool gates.

- Lifted the publication holds for Dreaming and [Engine-owned durable
  execution](framework/engine-durable-sessions.md), including Cloudflare
  Durable Objects and celld. Both now follow the regular
  [changelog policy](docs/changelog.md).

- [Turn state](foundations/sans-io-turn-state.md) documents model policy,
  finishers and end listeners. [Tool execution](execution/tool-execution.md)
  covers shared admission, [detachment](execution/detached-tool-calls.md)
  follows the actor, and [TM-DOS-015](security/threat-model.md) covers
  concurrency across native jobs and tool batches.

- [Release process](project/release-process.md), [data plane v2 design](execution/data-plane-v2/design.md)
  and [injected capabilities](execution/injected-capabilities.md): every product role runs from
  the server binary (`everruns-server agentd <role>`, `agentd edge`, `everruns-server dataplane`,
  `everruns-server migrate` and `reencrypt-secrets`); `agentd-hosted`, `everruns-edge`,
  `everruns-dataplane`, `everruns-migrate` and `reencrypt-secrets` are no longer binaries, so an image
  build compiles the server once. The server binary moves from mimalloc to jemalloc, the
  allocator agentd was measured with.

- [Tool execution](execution/tool-execution.md) defines opt-in validation of final
  arguments against full tool schemas, with value-free diagnostics and offline
  schema resolution.

- [Turn state](foundations/sans-io-turn-state.md) describes typed transitions,
  shared replay accounting and turn-owned async jobs. [Tool execution](execution/tool-execution.md)
  explains why a policy gate cannot change the authorized call.

- [ATIF adoption](evaluation/atif-adoption.md) records the portable converter shared
  by embedded hosts and server exports, with access and response limits owned by hosts.
  The [Framework application boundary](framework/application-api.md) keeps its adapter on curated session events.

## 2026-12-15

- [Turn state](foundations/sans-io-turn-state.md) explains when steering can close,
  how retries keep the turn open and which exits consume the lease cursor.

- [Conversation checkpoints](framework/local-authority-cutover.md#conversation-checkpoints)
  retain caller restore/redo intent and selection plans for retries after reopen;
  the [threat model](security/threat-model.md) records operation binding and plan bounds.

- [Coordination](runtime-resources/coordination.md) records durable Framework thread
  delivery and host-restart recovery with original session/assignment identity,
  settlement and Linux command ownership; the [threat model](security/threat-model.md)
  records cleanup isolation under TM-BASH-035.

- [Data plane file system](execution/data-plane-v2/fs.md) records mount generation
  checks, protected paths, atomic replacement, bounded caching and recovery,
  and how sandbox tools search local checkouts. The [threat model](security/threat-model.md)
  covers retired mount grants and host-owned paths under TM-FS-027.

- [Decision Service](operations/decisions-service.md) adds Gemini Decision 2 on Gemini and
  OpenRouter. The Gemini driver and [preset](foundations/model-presets.md) default to Decision 2.

- [Managed workload identity](execution/injected-capabilities.md#workload-identity-for-remote-mcp) adds self-service organization keys, approval management, rotation and activity history.

- [Threads](runtime-resources/threads.md) adds opt-in host-provisioned isolated
  workspace heads for local children, durable reopening and session-attributed
  shell approvals.

- [Injected capabilities](execution/injected-capabilities.md) serve approved remote MCP tools under the agent service identity.

- [Session filesystem](runtime-resources/file-store.md) separates incremental
  disk grep memory, result and work budgets; [TM-DOS-008](security/threat-model.md)
  records bounded reads, explicit incomplete-scan refusals and cancellation.

- [Runtime MCP](integrations/runtime-mcp.md) adds opt-in outbound workload
  authorization for trusted hosts, including policy and credential boundaries.

- [Session tasks](runtime-resources/session-tasks.md) requires confirmed,
  same-session monitor disarming, retryable failures and explicit separation
  between future schedule runs and already admitted work.

## 2026-12-12

- [LLM drivers](foundations/llm-drivers.md) records the OpenAI Research
  recommendation and speed options for GPT-6.3 Astra.

## 2026-12-10

- [LlmSim](foundations/llm-drivers.md) keeps scripted tool retries distinct
  from calls already recorded before a restart.

- [CI build time](project/ci-build-time.md) records separate mixed-version build
  directories and the persisted trigger check under server-owned background jobs.

- [Injected capabilities](execution/injected-capabilities.md) makes concurrent
  refresh claimers observe committed receipts before selecting their own batch.

- [All-in-one mode](execution/data-plane-v2/all-in-one.md) composes the product
  host and its authenticated control-plane capability catalog in process.

- [Retiring data plane v1](execution/data-plane-v2/v1-retirement.md): the worker turn loop, the
  trusted worker gRPC link and the worker binary are removed; the control plane's background jobs
  run on the server and a single-process install is `everruns-server all-in-one`. Architecture,
  threat model, durable engine and deployment concepts drop the worker process.

- [Retiring data plane v1](execution/data-plane-v2/v1-retirement.md) becomes a decision: installs
  still on v1 are moved by a server cluster job (stranded turns ended first), `to-v1` and the v1
  opt-outs are gone, and the worker turn loop goes in a second PR.

- [Native async tools](execution/native-async-tools.md) adds a separate
  Messages-style coordinator at shared turn boundaries, with authority-backed
  protocol state, source validation, original-call results and bounded progress.

- [CI build time](project/ci-build-time.md) gives production tools the server
  build's bounded headroom and process telemetry after a cold tools build
  exhausted its deadline without a compiler diagnostic.

- [Channel handoff](integrations/channels.md#scheduled-delivery-handoff) separates
  stable admission identity from email intake authority; prepared Slack inputs
  retain their real ids, actors and provenance through the production port.

- [Injected capabilities](execution/injected-capabilities.md) preserves the host
  egress service through domain, MCP and internal command contexts, preventing
  injected provider actions from silently selecting a direct transport.

- [Data plane testing](execution/data-plane-v2/testing.md) separates exact private
  canonical inputs for CP authorization from projected public events, messages
  and SSE; the dedicated read retains bounded, tenant-checked journal access.

- [Data plane testing](execution/data-plane-v2/testing.md) keeps managed-model
  fixtures on their real credential path and preserves the hosted entry point's
  established allocator policy during catalog composition. Detached authority
  qualification explicitly composes the native delegate below the retired
  model-tool syntax while retaining the real input and CP budget authority.

## 2026-12-09

- [Claude asynchronous tools implementation plan](execution/claude-async-tools-plan.md)
  records the current provider and runtime gaps, transcript and steering
  requirements, host durability boundaries and staged acceptance gates.

- [Engine sessions](framework/engine-durable-sessions.md) requires recovery
  fixtures to end the old writer before abandoning its epoch; mock phases are
  bounded so an invalid process-death simulation cannot hang the whole suite.

- [CI build time](project/ci-build-time.md) exports a valid process-test
  executable after ordinary producer tests fail, preserving exact same-run
  inventory and the required failing unit result.

- [Data plane testing](execution/data-plane-v2/testing.md) distinguishes the
  upstream actor rename cutover from the current actor-aware rolling proof;
  pre-rename protocol3 evidence does not cover its changed principal writer.

- [Threat model](security/threat-model.md) records credential-free durable
  channel preparation, current authority checks and atomic producer custody.

- [Data plane testing](execution/data-plane-v2/testing.md) requires the same-run
  authenticated task worker to execute a first durable channel occurrence,
  preserving its stable input, committed binding and provider delivery evidence.

- [Engine sessions](framework/engine-durable-sessions.md) retains dispatched
  appends through interrupted waits and settles them before cancellation reads
  the journal, preventing competing terminal events within one valid epoch.

- [Agent triggers](runtime-resources/agent-triggers.md) commits credential-free
  v2 channel intent and conversation before remote admission, reuses the original
  input on retry, and commits its completed receipt with host reply custody.

- [CI build time](project/ci-build-time.md) preserves independent process
  qualification after an unrelated unit failure while keeping both results
  required and their artifacts bound to the same run.

- [Injected capabilities](execution/injected-capabilities.md) retains each CP input's
  exact encrypted provenance stamp before remote admission, preserving concurrent
  retries through request rollback and KEK rotation without changing Raft identity;
  its CP intent projection ignores only the shared causal telemetry hints.

- [CI build time](project/ci-build-time.md) reserves server-only PostgreSQL
  completion headroom after steady repository-test progress reached the old
  deadline; all persistence suites and other shard budgets remain required.

- [Channels](integrations/channels.md) atomically hand scheduled occurrences
  into reply delivery before provider work starts, preventing stale retries from
  reopening completed output while retaining uncertain admissions for retry.

- [CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md) retains channel
  schedule occurrences across rolling readers, flag-only session images and
  missing projections, with custody and its receipt in the same transaction.

- [Data plane testing](execution/data-plane-v2/testing.md) retains owned child
  exit statuses and reserves normal-scenario handoff headroom before requiring
  both actual direct-threshold controlled restarts; the stalled-peer pressure
  interval and all load, memory, ledger and no-overlap requirements remain.

- [Data plane testing](execution/data-plane-v2/testing.md) stages and verifies
  the old executable before retiring only its workspace build artifacts, keeping
  mixed-version builds from reusing old same-version contract metadata.

- [Injected capabilities](execution/injected-capabilities.md) keeps product image
  role commands compatible with older published images while generic binaries
  remain neutral, and scopes typed runtime payloads to the contracts runtime feature.

- [Data plane testing](execution/data-plane-v2/testing.md) distinguishes
  hydration/acquisition wait from apply timing and lock-held duration, so
  throughput changes cannot be mistaken for a uniform queue-wait improvement.

- [Data plane testing](execution/data-plane-v2/testing.md) gates generic and
  hosted executable composition on same-run inventories, nineteen native cases,
  mocked harness controls and edge CLI help, reusing existing CI binary builds.

- [Data plane testing](execution/data-plane-v2/testing.md) requires both history
  custody and Runtime5 process cases from the same inventoried executable in CI,
  with selected-case, revision, digest and positive-execution checks.

- [Data plane testing](execution/data-plane-v2/testing.md) drives the Emergency
  fixture from actual product pressure feedback rather than fractional VmRSS,
  retaining its real pending timer, below-98% pause bound and both restart gates.

- [CI build time](project/ci-build-time.md) requests additional SDK-cleanup
  headroom for broad focused foundation tests after a restored Rust cache and
  selected target graph exhausted disk during linking; other groups retain their
  existing preparation threshold and all tests remain required.

- [CI build time](project/ci-build-time.md) gives the broad llm-core unit leg a
  bounded sixty-minute budget after its build and passing serial suites exhausted
  forty minutes before qualification artifact packaging; other unit legs keep
  their existing budget and the cancelled run remains incomplete.

- [Injected capabilities](execution/injected-capabilities.md) carries native role
  authority through the typed credential port while preserving the [Roles](runtime-resources/roles.md)
  exact-turn speaker and verified one-off approver rules.

- [Data plane testing](execution/data-plane-v2/testing.md) asks the caught-up prior
  binary to campaign during real mixed-version leader deaths, while retaining
  the bounded elections and actual old-leader turn requirement.

- [Data plane testing](execution/data-plane-v2/testing.md) settles all previous
  restart recoveries before classifying new exits, retaining readiness evidence
  without a replica-id ordering bias in the no-overlap check; unchecked startup
  pressure remains behind until the catch-up observation is available, and zero-RSS
  peers cannot authorize a restart or receive a leadership handoff.

- [Data plane testing](execution/data-plane-v2/testing.md) distinguishes the normal
  Raft stop during an enabled memory restart from genuine storage failures and
  panics, preserving fatal-fence priority over a controlled exit.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) follows the existing
  Emergency hysteresis when selecting an announced stalled-restart candidate,
  and releases synthetic peer ballast only after the complete pressure hold.

- [Immutable event custody](execution/data-plane-v2/event-custody.md) distinguishes
  an absent manifest from a storage outage, refusing unknown digests promptly
  while preserving retries and fail-closed reads for referenced payloads.

- [Virtual users](runtime-resources/virtual-users.md): "Naming: actors": API,
  commands, CLI and schema types say actor; the list shows people only.

- [Virtual users](runtime-resources/virtual-users.md): "Who speaks": each agent
  key has an application identity that speaks its key-only turns without being
  a person; GitHub trigger deliveries record the sender as an end user with
  their `author_association`.

## 2026-12-08

- [Roles](runtime-resources/roles.md) adds org role sets on actors and agents:
  steer gate, per-agent restricted tools held for role holders, role-checked
  one-off approvals and recursive assignment.

- Runtime5 conversation delivery uses a neutral exact-input sender and the current
  CP dispatcher, with CP-only authenticated canonical-input envelopes; qualification
  adds local-provider earlier-thread/wake delivery and direct-DP/copy forgery cases.
  See [injected capabilities](execution/injected-capabilities.md#conversation-sender).

- [Virtual users](runtime-resources/virtual-users.md): every agent has exactly
  one service identity, created with it, never shared or rebound, archived and
  restored with it; channels and triggers act as the agent's live identity
  instead of a snapshot.
- [Data plane testing](execution/data-plane-v2/testing.md) waits for bounded, fleet-authenticated applied tap snapshots on every replica before exercising deferred observer custody; desired directory policy alone is not propagation readiness.

- [Standalone lifecycle](execution/data-plane-v2/standalone-lifecycle.md) binds its node and executor worker lifetime to an owned runtime and exclusive local data-directory lease, preventing overlapping WAL writers during restart or cancellation.

- [Disaster recovery](execution/data-plane-v2/design.md#disaster-recovery) preserves bootstrap membership and current-entry replay positions, backfills only actual WAL authority, and refuses modern replay without a provable base.
- [Applications](integrations/applications.md) defines per-host PWA installation,
  capability-detected native prompts, bounded offline chat text and durable drafts,
  explicit online sends, login-scoped clearing and mobile qualification across themes,
  chat modes and view placements, with production-build offline cold launches in CI.
- Standalone discovery has one authenticated route owner; archive-backed multipart Health closes oversized feed delivery without a hosted inbox database.

- [Collection calibration](execution/data-plane-v2/design.md) now uses one stable applied-event sampling path across roles, with monotonic serialized EMA publication and unchanged sampling rate/weight/factor; bounded contention still permits dropped observations.
- [Live stream buffer lifetime](execution/data-plane-v2/design.md) releases unused delta-channel backing when its last subscription exits; generation-safe cleanup preserves reconnects without relying on future traffic.

- [Injected capabilities](execution/injected-capabilities.md) now separate the
  portable runtime from hosted composition, freeze per-turn credentials to the
  admitted input, and require protocol 5 plus fresh executor capacity before
  durable conversion. Control-plane producers deploy first; monotonic floors
  and pre-mutation downgrade guards protect required definitions and policy.

- [Data plane v2 design](execution/data-plane-v2/design.md) and
  [testing](execution/data-plane-v2/testing.md) separate nominal collection
  capacity/slack from sampled event attribution, preserve those diagnostics in
  soak samples, and reclaim oversized drained Event vector backing with bounded
  moves/headroom. The original remainder target and gate formula stay unchanged;
  sampled jemalloc profiling is an explicit diagnostic run.

- [Runtime authority and typed policy](execution/data-plane-v2/cp-dp-protocol.md#runtime-authority-and-typed-policy) separate fixed delegation decisions and pushed policy from platform command transport; protocol5 negotiation installs policy before runtime definitions.
- [Mutable projections](execution/data-plane-v2/mutable-projections.md) now
  authorize opaque restore branches through current registered fleet quorum
  proof, fence slow probe tickets and invalidate CP PIT proofs using the live
  PostgreSQL database identity. The [operations contract](execution/data-plane-v2/operations.md)
  includes same-database logical restore invalidation.

- [Mutable projections](execution/data-plane-v2/mutable-projections.md) fence
  resource and lease mirrors with session revisions, durable snapshot floors
  and bounded receipts. [Schedule quota](execution/data-plane-v2/schedule-quota.md)
  reserves organization capacity in the directory and reauthorizes restored
  schedules before resuming their pending trigger.

- [Data plane v2 design](execution/data-plane-v2/design.md) and
  [testing](execution/data-plane-v2/testing.md) give Everruns-specific edge
  routing/token exchange/command envelopes their own `everruns-edge` process,
  retain native agentd independence and preserve a fixed-sibling legacy launcher.
  Local startup, packaging and qualification follow the new binary boundary.

- [Budgeting](security/budgeting.md) and
  [data plane testing](execution/data-plane-v2/testing.md) compare-and-set
  period resets against their observed policy snapshot, preserving new-window
  debits and operator edits when a stale checker retries.

- [Event custody](execution/data-plane-v2/event-custody.md) specifies bounded
  offworker read/resolve/pack/calibration admission, logarithmic immutable index
  seeks, and active4 stale-flush branch fencing; [testing](execution/data-plane-v2/testing.md)
  records the actual jumbo/timer, cancellation, delayed-Revert and index-count
  contracts awaiting combined qualification. Memory thresholds remain unchanged.

- [CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md) and
  [testing](execution/data-plane-v2/testing.md) distinguish durable asynchronous
  feed custody from transactional per-org core work and bounded external effects,
  with capacity budgets, wake isolation and absolute fenced lease deadlines.
- [CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md) separates logical
  summary receipts from latest projections, preserves accepted mutable inbox
  order, locks mirrors against CP deletion and fences older CLI return-to-v1.
- [CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md) binds deferred event
  reads to the original plane/history tuple, withholds legacy prefix Ack until
  bounded effects finish, retains completed receipts and spools valid jumbo pages.

- [Immutable feed event custody](execution/data-plane-v2/event-custody.md) binds
  branch-specific event ranges to retained checked packs before fast feed Ack,
  fences destructive history changes until custody seals, and requires legacy
  pointers to drain before finalizing protocol four.

- [Data plane v2](execution/data-plane-v2/design.md) records authenticated
  controller handoff and private fleet recovery, preserving group state and
  refusing stale ownership changes; [testing](execution/data-plane-v2/testing.md)
  covers restart, protocol gating, local recovery, and private token storage.
- [Standalone session lifecycle and feed history custody](execution/data-plane-v2/standalone-lifecycle.md)
  defines atomic record updates, irreversible identifiers, resumable deletion,
  scoped credential cleanup, and private retained history with explicit pack custody.

- [Data plane v2 design](execution/data-plane-v2/design.md),
  [testing](execution/data-plane-v2/testing.md) and the
  [threat model](security/threat-model.md) describe bounded standalone forks,
  consistent source capture, child-bound credentials, exactly-once scoped setup
  and a durable closed-to-ready transition with same-id retry recovery.

- [CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md),
  [testing](execution/data-plane-v2/testing.md) and the
  [threat model](security/threat-model.md) serialize allowance cap reads with
  financial exposure under locked organization ownership and preserve
  exhausted/paused caps through existing period rollover.

- [CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md) binds cached
  allowance retries to the authenticated organization and rejects cross-org
  identity collisions without committing grants or settlements.

- [Data plane v2 design](execution/data-plane-v2/design.md) bounds concurrent
  WAL decoding separately from mutation ordering. Cancellation keeps blocking
  read slots owned, pinned views survive concurrent purge/rewrite, and final
  health checks preserve corruption fencing; deterministic tests cover each.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) bounds replication
  reads from encoded WAL locations before decoding, preserves full apply reads,
  and removes the extra network sizing serialization. Soak summaries retain
  the driver's measured throughput and latency quantiles.

- [Committed shard event batches](execution/data-plane-v2/event-batches.md) removes
  predicted journal sequences, bounds atomic commands by encoded bytes and count,
  retains canonical retry receipts with semantic terminal identity, and keeps
  cancellation-safe ownership until commitment and materialization. Legacy writes
  stay awaited until the protocol-4 all-member ratchet.

- [Data plane v2 design](execution/data-plane-v2/design.md) and
  [testing](execution/data-plane-v2/testing.md) page archived feeds through
  bounded range reads and ordered overlap merging, cap standalone stream
  scanning/expansion, and stream oversized Health populations through
  digest-bound parts and explicit authenticated public references without
  inventing feed ordinals or truncating populations.

  [monitoring](operations/monitoring.md) retain one Health primary identity
  through bounded negotiated population custody, explicit root finalization,
  original-shape legacy transport and idempotent fragment recovery. Persisted
  monitoring and detail queries distinguish independent plane authorities from
  their shared local shard labels.

- [CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md) and
  [testing](execution/data-plane-v2/testing.md) distinguish durable feed custody
  from independently retried per-org billing/projections and external effects,
  with transactional monetary receipts, backlog budgets, fenced leases, bounded
  event-page checkpoints and historical pointer ownership through deletion.

- [Data plane v2 design](execution/data-plane-v2/design.md) and
  [testing](execution/data-plane-v2/testing.md) keep buffered group flushes,
  commit-index hints and WAL diagnostic/snapshot-spacing mutex waits off
  heartbeat workers, while retaining concurrent append batching and error
  fencing for every group callback.

- [Data plane v2 file system](execution/data-plane-v2/fs.md) records the
  as-built mount mode (fsd, fsdmount, which sandboxes mount, `/repos`), the
  live Daytona check, idle workspace lists leaving shard memory behind
  protocol 3, and per-org blob keys.

- [Providers](foundations/providers.md) keeps Ember 1.1 as the Meta small-model
  recommendation while preserving explicit Ember 1.0 and gateway alias pricing.

## 2026-12-07

- [Data plane v2 design](execution/data-plane-v2/design.md) and
  [testing](execution/data-plane-v2/testing.md) retain a disk index instead of
  parsed WAL payloads, keep disk backlog separate from resident accounting,
  and test read corruption, pinned purge reads and partial EIO/ENOSPC writes.

- [CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md),
  [injected capabilities](execution/injected-capabilities.md) and the
  [threat model](security/threat-model.md) bind encrypted link credentials and
  JWT verification to each registered plane's organizations, preserve live rename
  aliases, and isolate feed cursors, usage identities and summary updates.

- [CI build time](project/ci-build-time.md) caches the actual Cargo target
  used by both binaries in the agentd mixed-version proof, preserving compiled
  dependencies instead of caching an unused repository target directory.

- [CI build time](project/ci-build-time.md) removes the core crate's unused
  documentation-presence build script, avoiding rebuilds on unrelated docs edits.

- [CI build time](project/ci-build-time.md) gives the foundation test group
  bounded cold-build headroom after its forty-minute limit cancelled a run
  during documentation tests with no reported test failures.

- [Data plane v2 design](execution/data-plane-v2/design.md) and
  [threat model](security/threat-model.md) require the private fleet token on
  standalone node-side gateway routes and an install caller on standalone
  storage values, closing a loopback bypass of public install authentication.

- [Data plane v2 design](execution/data-plane-v2/design.md) and
  [threat model](security/threat-model.md) sign recorded session labels into
  injected capability tokens, with a 4 KiB JSON limit.

- [Threat model](security/threat-model.md) hydrates the private code
  journal's settled-result byte total while decoding legacy snapshots, before
  Raft apply takes the state write lock.

- [Data plane v2 design](execution/data-plane-v2/design.md) exposes
  standalone single-key session storage reads, writes, and deletes through
  the shard's existing authority storage.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) extends the
  three-node Raft simulation with session creation, input, claim, and fenced
  writes, checking acknowledged records after rejoin and store-only restore.

- [Data plane v2 design](execution/data-plane-v2/design.md) batches attachment
  staging through the move/fork file seeder, bounded by encoded bytes and
  file count while retaining org-scoped reads and shard refusal handling.

- [Data plane v2 design](execution/data-plane-v2/design.md) and
  [CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md) batch move and
  fork storage imports, retain destination-bound secret sealing and older
  gateway compatibility, and use existing Raft commands under byte/count limits.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) waits for
  terminal events in follower views after a successful turn wait, preserving
  outcome assertions when consecutive requests reach different replicas.

- [CI build time](project/ci-build-time.md) scopes local Clippy to changed
  packages and their reverse Cargo dependencies, keeps both rename owners,
  and retains full-workspace fallbacks and the full CI lint gate.

- [Data plane v2 design](execution/data-plane-v2/design.md) pages org export
  session ids and events, streams tar/zstd through temporary files, and
  uploads the archive in multipart chunks instead of retaining it in RAM.

- [Data plane v2 design](execution/data-plane-v2/design.md) makes a person's
  MCP grants activation-owned, with only weak references in the session
  lookup, so a high session count cannot erase another active turn's grant.

- [Data plane v2 design](execution/data-plane-v2/design.md) leaves personal
  MCP setup routes and missing-model presentation to the control plane,
  while the shard returns the typed subject and model error classification.

- [Data plane v2 design](execution/data-plane-v2/design.md) resolves
  operator-named HTTP(S) service roots in MCP URLs at hydration, including
  standalone `serve`, node and executor deployments.

- [Data plane v2 CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md)
  resolves feed batch org membership in one query while keeping shard health
  reports best-effort.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) and
  [threat model](security/threat-model.md) put proposal timestamps under the
  shard leader's clock so executor clock skew cannot change lease fencing;
  [design](execution/data-plane-v2/design.md) records the leader scheduler's
  own due-work discovery time for schedule attribution.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) keeps the shard
  wiring check independent of live Parallel MCP tool discovery while retaining
  its local capability and service checks.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) replay
  session value take replies by request id across lost responses and lease
  expiry, without consuming a later write.
- [Data plane v2 testing](execution/data-plane-v2/testing.md) tightens the
  shard soak's unaccounted-memory gate to 45% after two green load runs.

- [Data plane v2 design](execution/data-plane-v2/design.md) discovers due
  provider leases from shard leaders rather than executor mirrors, retaining
  the atomic Raft claim before cleanup.
- [Data plane v2 CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md)
  adds authenticated feature discovery to both planes and gates new secret
  source kinds before sending them to an older data plane.

- [Data plane v2 design](execution/data-plane-v2/design.md) lets an
  authenticated install gateway run read-only shard inspection for
  `agentd inspect --url`.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) checks control-plane
  execution events and actor leases instead of session records in published
  install smoke, and uses LlmSim for standalone turns so the provider SSRF
  guard continues to block private-network model URLs.

- [Data plane v2 design](execution/data-plane-v2/design.md) and
  [threat model](security/threat-model.md) distinguish HA standalone install
  nodes from externally hosted nodes for JWKS startup requirements; the fleet
  link and data-plane identity remain required in both modes.

- [Data plane v2 operations](execution/data-plane-v2/operations.md) shares
  terminal presentation through an optional `everruns-cli-contract` module
  instead of a cross-crate source include.

- [Data plane v2 design](execution/data-plane-v2/design.md) serves the
  standalone session resources list from the shard's registered resources.

- [Data plane v2 CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md)
  bounds the edge's credential exchange and missing-session caches to 10,000
  recently used entries each.

- [Data plane v2 design](execution/data-plane-v2/design.md) caps executor
  provider, MCP and sandbox credential caches at 10,000 entries each.

- [Data plane v2 design](execution/data-plane-v2/design.md) transfers Raft
  snapshots through temporary files and moves install parsing and persistence
  off the heartbeat runtime; [testing](execution/data-plane-v2/testing.md)
  covers the stream and checksum boundary.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) route
  secret resolver calls through DNS-pinned egress and bound their responses
  and cache; [TM-API-036](security/threat-model.md) records the SSRF boundary.

- [Data plane v2 CP/DP protocol](execution/data-plane-v2/cp-dp-protocol.md)
  bounds subagent message and idle-outcome reads to shard event pages.

- [Data plane v2 workspaces](execution/data-plane-v2/fs.md) roll back only
  paths touched by a refused file commit, removing whole-workspace cloning
  from the shard state lock; [testing](execution/data-plane-v2/testing.md)
  covers multi-change rollback and accounting.

- [Data plane v2 design](execution/data-plane-v2/design.md) shares one
  gateway across standalone serve's node, executor, and public listener.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) adds a scheduled
  ten-minute S3-compatible store-outage proof, with a shorter PR run, and
  saves catch-up and store-only rebuild results.

- [Data plane v2 design](execution/data-plane-v2/design.md) serves tenant
  authorization and placement queries through a Raft read index, with a
  proposal fallback during mixed-version rollout; [threat model](security/threat-model.md)
  TM-TENANT-023 records the linearizable authorization boundary.

- [Data plane v2 design](execution/data-plane-v2/design.md) bounds standalone
  cross-shard session listings with per-shard pages and a stable cursor.

- [Data plane v2 design](execution/data-plane-v2/design.md) moves WAL disk
  mutations off Raft's async threads while preserving their order after a
  cancelled waiter; the [storage proofs](execution/data-plane-v2/testing.md)
  cover runtime responsiveness and vote persistence.
- [Data plane v2 design](execution/data-plane-v2/design.md) records the
  member-checked Raft protocol ratchet and its remaining mixed-release gate.
- [Data plane v2 testing](execution/data-plane-v2/testing.md) adds a
  pre-ratchet WAL and snapshot compatibility fixture and a live ratchet test.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) runs a
  mixed-binary rolling-upgrade proof on each agentd PR and checks that an old
  follower blocks finalization until upgraded.

- [Data plane v2 operations](execution/data-plane-v2/operations.md) adds
  standalone `agentd run` and `agentd chat` clients for the install's
  existing session API.

- [Data plane v2 design](execution/data-plane-v2/design.md) freezes gateway
  session detail and wait responses in an explicit v1 DTO, preserving existing
  diagnostics without exposing future internal shard fields automatically.

## 2026-12-06

- [Threat model](security/threat-model.md) TM-TENANT-027: sessions bound
  under pre-SHA-256 definition keys are re-keyed from their own definition
  and their missing-build suspension lifted, instead of staying suspended.

- [Data plane v2 design](execution/data-plane-v2/design.md) stops snapshot
  archive retries and releases queued copies when a replica loses leadership.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) runs the
  follower-rejoin proof during S3-backed load in the scheduled recovery
  workflow and saves its catch-up and turn-completion results.

- [Data plane v2 design](execution/data-plane-v2/design.md) requires a live
  execution holder and fence for new detached-call records while preserving
  replay of older committed detach commands.

- [Security threat model](security/threat-model.md) records the stale agentd
  executor detach risk and the rolling-upgrade boundary of its mitigation.

## 2026-12-05

- [Data plane v2 design](execution/data-plane-v2/design.md) bounds and expires
  gateway placement hints while preserving directory lookup and move correction.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) exercises
  directed Raft network partitions in the seeded shard simulation.

- [Data plane v2 design](execution/data-plane-v2/design.md) returns pages
  freed by unloading and log purging through jemalloc's all-arena purge.

- [Data plane v2 operations](execution/data-plane-v2/operations.md) bounds the
  leader's pending proposal queue and backpressures senders during a Raft stall.

- [Data plane v2 operations](execution/data-plane-v2/operations.md) serialize
  shard membership changes through learner catch-up and voter promotion, and
  treat completed add/remove retries as successful.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) let
  release and forgiveness reach Raft after an epoch's background write pipe
  fails, allowing lease cleanup and recovery.

- [Data plane v2 design](execution/data-plane-v2/design.md) shares one cached
  count of running holders and tenants across scheduler candidates, removing
  the per-candidate session scan under tenant turn limits.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) adds ordered
  object-store 503, 429, and lost-PUT-reply faults to test-node builds and
  verifies retry, persistence, and shard-log recovery in tests.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) write
  versioned SHA-256 snapshot headers, reject corrupt local and archived
  snapshot metadata or bodies, and continue to read legacy metadata-only
  snapshots.

- [Data plane v2 operations](execution/data-plane-v2/operations.md) keeps a
  restarting shard node unavailable until it checks against a leader's
  committed index or becomes leader, closing a stale-read window.

- [Data plane v2 design](execution/data-plane-v2/design.md) requires a
  surviving replica's newer snapshot to overlap the shipped log at its tip
  before restore accepts that snapshot.

- [Data plane v2 operations](execution/data-plane-v2/operations.md) let a
  source shard's leader finish delayed directory slot cleanup after the
  assigning leader restarts, using a fresh registry view and grace period.

- [Data plane v2 design](execution/data-plane-v2/design.md) exposes shard
  protocol readiness and committed version in inspection, preserves the
  active version through snapshots, and refuses unsupported future snapshots.

- [Segment packs](execution/data-plane-v2/segment-packs.md) seed pack and
  restore-pin IDs randomly per process, avoiding object-name reuse after a
  restart with a backward clock while preserving the existing ID format.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) sync the
  WAL commit hint's file and directory off the Raft runtime thread so a
  restart is less likely to replay a large committed batch at once.

- [Data plane v2 design](execution/data-plane-v2/design.md) calibrates the
  resident-event size estimate on followers using sparse applied-event
  samples outside the state lock.

- [Python Code Mode](execution/python-code-mode.md) keeps an incremental
  settled-result size for agentd's private code journal quota and computes it
  once when loading an older snapshot.

- [Control/data plane protocol](execution/data-plane-v2/cp-dp-protocol.md)
  refreshes held-session budgets after an allowance answer in one bounded
  background task per org, so a slow shard does not delay grants.

- [Data plane v2 operations](execution/data-plane-v2/operations.md) keeps
  memory restarts behind voter readiness and the shard-wide restart order
  even after the emergency wait, and excludes learners from that gate.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) use SHA-256
  keys for shared agent definitions, verify exact equality before interning,
  and continue to read older snapshot reference keys.

- [Data plane v2 design](execution/data-plane-v2/design.md) counts inline
  workspace content in the memory ledger and rebuilds its counter after
  snapshot restore.

- [Segment packs](execution/data-plane-v2/segment-packs.md) let the pack sweep
  pass a snapshot thinned after listing its sidecar while still stopping
  deletion for a live snapshot with missing pack references.

- [Segment packs](execution/data-plane-v2/segment-packs.md) record SHA-256 for
  each new events and context range and verify ranged reads before decoding;
  older references remain readable.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) fence a
  live WAL after failed persistence so Raft and the shipper cannot read
  speculative in-memory entries; storage proofs inject fsync failure.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) retain
  bounded lease-claim replies by retry id so lost acknowledgements cannot
  change the returned epoch or create a second one.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) retain
  bounded lease-release replies by retry id so a late retry cannot unset a
  newer holder or repeat turn-completion side effects.

- Refresh the chat-ui and docs Mermaid DOMPurify overrides and lock resolutions
  to 3.5.0, the first release outside GHSA-hrxw-jjj6-2g2j and
  GHSA-qm7q-q8h9-jg8q. Same shape as the earlier apps/ui fix; the advisory alone
  does not prove app reachability. See
  [maintenance](project/maintenance.md).

- [Data plane v2 operations](execution/data-plane-v2/operations.md) measures
  memory pressure and reports node limits from the process's own cgroup v2
  hierarchy; RSS converts pages using the host page size.

- [Data plane v2 operations](execution/data-plane-v2/operations.md) sweeps
  local session touch and change indexes for sessions that leave a shard,
  retaining publications newer than the sweep's state view.

- [Control/data plane protocol](execution/data-plane-v2/cp-dp-protocol.md)
  refuses hosted node, edge, and install-gateway startup when their required
  link or org-token configuration is absent.

- [Control/data plane protocol](execution/data-plane-v2/cp-dp-protocol.md)
  requires the link bearer token on internal shard, Raft, and metrics routes and
  sends it on fleet HTTP requests, including standalone's generated token.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) verify
  versioned shipped-log length and SHA-256 before restore replay while still
  reading legacy JSON log objects.

- [Data plane v2 design](execution/data-plane-v2/design.md) reuses event
  ranges fetched for feed listeners during warehouse export, avoiding a
  second shard fetch for the same feed position.

- [Data plane v2 operations](execution/data-plane-v2/operations.md) unloads
  event history for a pressure or snapshot pass in bounded batches rather
  than reacquiring the shard state lock for each session.

- [Data plane v2 testing](execution/data-plane-v2/testing.md) runs the shard
  recovery drill against SeaweedFS S3 with a stopped survivor alongside the
  2,000-session file-store recovery mode, including on drill changes. The
  fleet nodes use per-process memory limits so one CI cgroup does not make
  all nodes report emergency memory pressure at once.
- [Data plane v2 design](execution/data-plane-v2/design.md) advertises each
  Raft node's readable protocol range on requests and responses, preparing
  capability observation before a future shard ratchet.

## 2026-12-04

- Preserve driver request and history-summary policy through the opt-in
  [logical call observer](operations/observability.md#logical-provider-call-attribution),
  and keep summary attribution separate from arbitrary request metadata.

- [Daytona execution](runtime-resources/session-sandbox.md) now gates the
  entire command on a valid working directory and keeps shell syntax within the
  per-call wrapper. See [threat model](security/threat-model.md).

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) keep an
  installed snapshot invisible until its local file is durable; session
  change waiters use each change's applied log index. The state-machine
  regression tests cover failed persistence and batched entries.

- [Data plane v2 guarantees](execution/data-plane-v2/guarantees.md) treat a
  sealed turn as terminal for message waits, cancellation, streaming and
  the control plane feed.

- [Voice agents](framework/voice-agents.md) route OpenAI Realtime WebSockets
  through configured HTTP CONNECT proxies, preserving provider credentials
  inside TLS. An opt-in live speech check verifies audio output.

- Refresh the UI's transitive DOMPurify override and lock resolution to 3.5.0
  after a production advisory gate rejected 3.4.17. Keep Mermaid rendering
  covered by UI tests; the advisory alone does not prove app reachability. See
  [maintenance](project/maintenance.md).

## 2026-12-03

- Preserve first-send text and attachments while Work Chat selects its initial
  conversation or prepares files; explicit Retry keeps the original request and
  newer unsent edits. See [Work Chat recovery](integrations/work-chat.md#browser-recovery).

- [Overview](ui/org-home.md) treats MCP sign-in as a warning and supports personal,
  persistent warning dismissal, review and restoration without changing canonical
  [Health state](operations/health-issues.md).

- [Cost accounting](security/budgeting.md) withdraws unverified sandbox estimates and restores applicable policy debits. [Agent Stats](ui/agent-stats.md) reports recorded service costs, unknown components and coverage limits.

- [Compaction](runtime-resources/compaction.md#active-worker-continuity): rebuild active worker identity from the session task registry during recovery; preserve fixed context and the latest correction at zero ordinary carryover. Scripted recovery evidence does not establish model judgment.
- [Compaction](runtime-resources/compaction.md): same-model local summaries preserve typed data-handling policy through the configured driver, with offline wire evidence and explicit model/provider isolation.
- Bound org signing-key cache lifetime and add emergency revocation. See
  [Control plane and data plane protocol](execution/data-plane-v2/cp-dp-protocol.md#org-tokens).

## 2026-12-01

- [Slack integration](integrations/slack-integration.md): user edits become correction inputs in the original conversation, with per-edit retry deduplication and display-only updates suppressed.
- Add [Amazon Ergo support](foundations/llm-drivers.md#amazon-ergo-on-bedrock):
  shared model identity, cross-region pricing, required reasoning, opaque replay,
  system prompt caching, offline catalog review, and live tool-loop qualification.

- [Agent packages](runtime-resources/agent-packages.md) and
  [Agent sources](runtime-resources/agent-sources.md): portable template inputs,
  resumable paused adoption, explicit activation and reviewed GitHub snapshots.
  Public skills document template authoring and the Housekeeping example.

## 2026-11-30

- [Agent packages](runtime-resources/agent-packages.md) and
  [Agent sources](runtime-resources/agent-sources.md): packages carry named triggers and
  `requires`; two-way sources carry every channel and trigger, adopting derived names.

- [Agents using agents](runtime-resources/agents-using-agents.md): bundled team agents live in a
  visible top-level `team/<name>/` folder instead of `.agents/agents/<name>/`, so a synced
  repository shows the team beside the lead agent's files.

- Add [Discord channels](integrations/discord.md) on the shared host using
  published Channelkit. Server-owned Gateway lifecycle and fenced ownership
  preserve scope; text delivery retains confirmed parts without retrying
  uncertain acceptance.
- Moved the original console composer, reply layout, work-log disclosure, attachment and copy interactions into the shared library, with thin host adapters. Added scoped autocomplete/IME coverage and an independent private ESM/declaration/CSS build.

- Extracted shared Chat, Room and Memory presentation into `@everruns/workspace-ui`; both hosts now consume the same components and Markdown engine through separate API adapters. Added an authority-boundary check and a console Memory Files tab.

- [Work Chat](integrations/work-chat.md) and [Applications](integrations/applications.md):
  move appearance to publisher configuration, ignore visitor appearance cookies,
  distinguish Everruns and ChatGPT layouts, unify resource navigation and chat history,
  and separate Memory preview/source from authorized editing.

## 2026-11-29

- [Unit-test quality](evaluation/unit-test-quality.md): isolate Slack mock-provider
  origins across test runtimes; preserve protocol assertions and single-send
  checks after reproducing intermittent transport failures in the delivery suite.

- [CI build time](project/ci-build-time.md): extend the server compiler-memory
  bound to Clippy after repeated hosted runner shutdowns; retain all targets and
  features with bounded cold-build headroom.

- [Data plane tests](execution/data-plane-v2/testing.md): bound cross-shard
  completion checks by the child's event evidence, rather than assuming a settled
  parent assignment makes that evidence immediately visible.

- [Knowledge pages](ui/knowledge-pages.md): redirect the retired indexes entry point
  before page rendering so old bookmarks reliably reach Knowledge.
- [Model jobs](foundations/model-presets.md#reasoning-defaults): bind independent reasoning defaults to each organization job, carry them through Framework, worker and Engine execution, preserve explicit controls, and retain helper bindings across recovery.

- [Localization](operations/localization.md#catalog-structure): type the interface
  locale-map constructor and keep Ukrainian monitoring copy inside its catalog;
  guard the registry shape and message-chunk coverage.
- [Agent sources](runtime-resources/agent-sources.md): a first two-way sync into a folder absent from the branch or an empty repository commits the current package there, then binds to what GitHub serves; occupied locations are only read.
- [Models and Providers](ui/models-and-providers.md): offer additive provider
  connections throughout onboarding, review discovered models and explicitly save
  the selected default before completing setup. Bind the
  [provider OAuth return](foundations/providers.md#oauth-provider-connection) to
  the signed organization and a bounded destination.

- [Navigation](ui/information-architecture.md): keep Build ordered Agents, Applications,
  Playground; start Blocks and Observability closed, with accessible independent
  toggles and unchanged command-search availability.
- [Applications](integrations/applications.md#ownership-and-publication): scope URL slugs to organizations, assign random-suffixed stable default addresses, and retain previous addresses as publication-gated aliases. Keep worker and channel-ownership queries usable across the schema cutover. Custom domains remain a future feature.

- [Applications](integrations/applications.md): align the authoring list with shared page controls and entity cards, including search, lifecycle filters, resource/audience details and separate open/edit actions.

- [Work Chat](integrations/work-chat.md#browser-host): use Chat/Chats consistently in published browser navigation, actions, sharing, customizations and recovery messages, including Application placements and external MCP App controls.

- [Application collaboration](integrations/application-collaboration.md): Applications own runtime room collections, scoped external-agent installations and participants. HTTP/MCP share room admission; idempotent creation, versioned files and durable delivery support agents across runtimes. API-only publication needs no browser domain. Owner purges remove collaboration work while retaining shared rooms when only their creator is erased.

- [Slack agent actions](integrations/slack-agent-actions.md#generative-ui-buttons): generative UI replies reach Slack as native Block Kit through Channelkit alpha.8 `Content::Ui`; buttons post their message as the clicker, bound to the session and channel. Scheduled and trigger turns that end without a reply stay quiet.

- [Published browser appearance](integrations/work-chat.md#appearance-and-interface-language): Applications and Work Chats share three themes, independent system/light/dark modes, host-local preferences and browser-driven interface localization.

- Record the maintainer-approved [Curve25519 security exception](security/security-testing.md):
  update fixed releases immediately, retain only the unreachable stable-toolchain
  legacy advisory, and guard its scope across all committed lockfiles.

- [Native submission idempotency](framework/engine-durable-sessions.md): opaque,
  session-scoped keys reuse transactional admission receipts. Concurrent and
  restarted retries return the first insertion's identity and outcome without
  storing the raw key in conversation history.

## 2026-11-27

- [Channelkit migration](integrations/channelkit-migration.md): share the published alpha.7 core and Slack pin with the server's email adapter after merging current main; Slack provider source is unchanged from alpha.6. No additional upstream release is required.
- Add opt-in live bridge contracts for file byte/limit verification, reaction readback and DM stream replacement/closure, with explicit workspace fixtures and owned-resource cleanup.
- Framework channels retain snapshot Agents' Environment factories when registering their builds, so incoming files survive the session reopen used by channel intake.
- [Slack actions](integrations/slack-agent-actions.md): model instructions recognize explicitly host-bound standalone conversations as well as Slack-created sessions; the invoker remains the authorization authority.

- Share provider-owned request projection between compaction budgets and wire
  serialization, including arbitrary Framework provider keys and configured
  wrappers. Persist declaration epoch resets through transcript reloads. Keep
  reduction telemetry outside provider options and require typed complete summary
  outcomes before installing continuity. See [Compaction](runtime-resources/compaction.md)
  and [Provider extension](framework/provider-extension.md).

## 2026-11-26

- [Memory](runtime-resources/memory.md) v2 replaces v1: stores under `/memory` (agent, team, parent, user, org, named), each a switch on `agent_memory`; typed Markdown entries; memory card as a context update; every file version kept. The v1 `memory` capability, source-backed memories, the `memory` flag and the Memory Model note are removed.

- Added existing-domain investigation reads: frozen episode evidence, attributable
  trigger history, joint cost filters and session cost windows, with schedule and
  cost reads respecting each session's data-plane authority. See [Platform Chat](harnesses/platform-chat.md).

- Raise the Bashkit dependency floor to 0.22.0 (resource bounds, `rm` preserve-root, empty-operand errors, file ownership in `Metadata`). See [Dependency Surface](project/dependency-surface.md).

- [Email inbox channels](integrations/email.md): qualified real v2 fresh plus-address polling intake and backlog execution, scoped MCP reads, separate send approval and AgentMail threaded text/HTML readback. Recorded inbox-versus-session retention and the remaining live automatic-gate/provider-webhook qualification boundaries.

## 2026-11-25

- Trace layout follows pane width beside Chat; narrow timelines use
  turn/detail drawers and collapsible filters. See [Session Trace](ui/session-trace.md).

- OpenRouter request budgeting excludes unused inline tool epochs;
  tool-only refresh markers are distinguished from history compaction. See
  [Compaction](runtime-resources/compaction.md).

- [Python Code Mode](execution/python-code-mode.md): separate Server workers use the private session-scoped journal transport; hosted qualification requires executor replacement, approval recovery, effect read-back and cluster leader movement without file fallback.
- Health and System issues can continue as scoped, editable drafts in Main chat; narrow conversation panes wrap identifiers and reports, with browser coverage for phone, docked and floating layouts.

- Platform Chat provisions the Caretaker portrait in every organization; shared agent packages and GitHub sources preserve root and team portraits. Agent views are available without rollout opt-in. Slack manifest diagnostics distinguish synthetic compatibility warnings from actual agent failures.

- [Health issues](operations/health-issues.md): select issues beside their details, hide unnecessary pagination, dismiss advisory alerts with a reason, and explain unattended spend with a bounded session drill-down and recurrence after recovery.

- [MCP Events](integrations/mcp-events.md): final SEP-3415 discovery, routing, errors, delivery-local 410, independent message IDs, cached callback consent, omitted-cursor parity, and isolated conformance evidence.
- Added the Applications publication, audience, resource ownership, browser and Kubernetes contracts.
- Removed the retired App aggregate and its compatibility routes. Agent exposure and channel invocation now document structural attribution, stable channel identities, and the coordinated schema cutover.
- [Python Code Mode](execution/python-code-mode.md): shared native/Bashkit/Monty eval arms, real approval-pause scoring, replay and fallback checks, and separately scoped hosted boundary evidence.

- [Python Code Mode](execution/python-code-mode.md): optional Monty execution on Framework, Server and agentd; private snapshots and nested-effect records, kernel restrictions, public selection guidance and runtime qualification.

- [Email inbox channels](integrations/email.md): AgentMail, plus addressing, durable batch intake, clean/full views, templates, runtime tool policy and immutable reply review. Qualification and source-only dependency rollout are tracked explicitly.

- [Markdown Messages Rendering](ui/markdown-messages.md): Pele renders Mermaid diagrams across the shared UI renderer and Markdown file previews.

- [Channelkit migration](integrations/channelkit-migration.md): channel approval claims follow canonical session authority; v2 atomically consumes checked log positions and retains claims through offload and restart, using the existing matched control-plane/shard upgrade contract.

## 2026-11-24

- [Session Spend](execution/session-spend.md): tool-less completions retain bounded, payload-free usage on both hosting lanes, including portable authority profiles, streaming and unreadable reviews; [Application API](framework/application-api.md) preserves query isolation.

- [LLM drivers](foundations/llm-drivers.md): real Slack file qualification exposed rejected Responses attachment encoding; share native file serialization across messages, tool results, compacted history and compatible providers.

- [Channelkit migration](integrations/channelkit-migration.md): adopt verified registry alpha.6 after real private-file intake exposed a host/download-budget mismatch; bounded caller ceilings preserve the default intake policy.

- [Channelkit migration](integrations/channelkit-migration.md): opt-in Framework channels enable policy-aware host egress by default; real-model qualification exposed replies blocked by an offline service despite completed generation.

- [Channelkit migration](integrations/channelkit-migration.md): new public approval cards retain their original reply destination and reject redirected callbacks before consuming the durable decision; legacy signed cards remain compatible.

- [Slack modernization](integrations/slack-modernization.md): Socket Mode follows host HTTP proxy/TLS settings through a validated upgrade, bounds provider frames and omits ticket-bearing URLs from connection diagnostics.

- [Channels](integrations/channels.md#output-delivery-checkpoints): protocol-marked pending rows survive the pre-intent crash window under legacy adapters; missing channels retain reconciliation evidence. Deploy the shared-host compatibility baseline before rolling the Channelkit bridge.
- [Agents using agents](runtime-resources/agents-using-agents.md): name the agent roster Team, link created children to their parent in breadcrumbs, and make ZIP exports bundle linked team agents for fresh-destination imports. Keep source links and credential isolation.

- [Channelkit migration](integrations/channelkit-migration.md): pin verified Rust alpha.5 and move shared/server Slack ingress, history, delivery, media and actions through the scoped bridge; retain host egress, native file references, durable approvals and action receipts. Preserve legacy pending deliveries for reconciliation during cutover.

- [Channels](integrations/channels.md#output-delivery-checkpoints): structured provider outcomes, fenced write-ahead output intents, restartable native handles and split receipts, persistent retry advice, and retained uncertainty for the Channelkit migration. Slack transport cutover follows separately.

## 2026-11-23

- [Channelkit migration](integrations/channelkit-migration.md): Slack parity analysis, provider/host ownership, implemented Channelkit prerequisites, delivery ambiguity and recovery gates, staged cutover, and subsequent provider qualification. The Everruns migration remains a proposal; no Everruns channel implementation or deployment changed.

## 2026-11-22

- [Tool execution](execution/tool-execution.md): targeted mid-batch redirection, paired skipped results, unchanged ordinary FIFO and approval behavior, and journal-backed replay boundaries.

- Keep legacy management URLs as compatibility aliases with the same auth and throttles; announce deprecation for December 22, 2026 without automatic removal. See the [API contract](execution/apis.md).

- Platform REST API moves to `/api/v1/platform/`, including console, CLI and SDK clients. Published agent execution and protocol URLs stay stable; operator session calls still route through the edge to their data plane. See the [API contract](execution/apis.md).

## 2026-11-21

- Replace the lifetime session count cap with an organization-configurable monthly creation allowance. [Resource Limits](execution/apis.md#resource-limits).

## 2026-11-20

- [Local setup and Kubernetes](operations/local-setup.md): enabling Helm Ingress routes directly to the app Services by default. The UI retains Markdown discovery at the root. The CLI saves the public URL even when it signs in through a temporary port-forward.
- Retire the Dreaming, Monitoring, and Knowledge rollout flags. Existing overrides are ignored, and resource permissions continue to govern access. [Feature Flags](security/feature-flags.md).

## 2026-11-19

- [Runtime MCP](integrations/runtime-mcp.md): the MCP client mirrors `x-mcp-header` tool parameters as `Mcp-Param-*` headers, drops tools with invalid annotations, and retries once after a HeaderMismatch rejection. [Threat Model](security/threat-model.md) TM-TOOL-068.

## 2026-11-17

- Remove Reports: the Reports page, `/v1/reports` API, `everruns reports` CLI, `reports` feature flag, report permissions and the reporting projector are gone, and a migration drops the reporting outbox, saved reports and fact tables. The relaxed-commit database pool, which only the projector used, goes with it. The Reporting specification and the backends evaluation are deleted.
- [Load Testing](operations/load-testing.md): the llmsim driver simulates long-session and provider realism: a per-session prompt cache with prefill time, compaction summaries sized from their input, sized reasoning replay payloads, and the `-storm-`, `-busy-` and `-tpm-` markers for provider conditions shared by every session.
- [Load Testing](operations/load-testing.md): the load driver can soak sessions with log-normal gaps and history reloads, herd idle sessions, mix client behavior (tabs, abandons, Poisson arrivals, model switches), verify persisted history, and compare against a saved baseline; the `subagent-fanout` scenario exercises subagents.

## 2026-11-16

- [Serve](framework/serve.md): declare sandbox selection and workspace policy on each agent; preserve the app-wide sandbox fallback and host resource bindings.

## 2026-11-15

- [MCP Apps](ui/mcp-apps.md): separate data tools from explicit session rendering, preserve drafts and navigation on repeated entry results, version shell resources, and bound bridge lifecycles with connection recovery.
- [Isolated Sandboxes (Kubernetes)](integrations/kubernetes-sandbox.md): new managed target run by the deployment itself, one pod per sandbox with the provider-neutral sandbox guest, VM isolation by runtime class, NetworkPolicy egress (domain allowlists refused), published sandbox images and a Dev Container Feature; the X11 desktop session is shared with E2B.
- [Shell Code Mode](execution/shell-code-mode.md): rename the Tools in Shell capability to Shell Code Mode (`shell_code_mode`). `tools_in_shell` stays a registry alias, so saved agents keep working without a migration.
- [Framework application API](framework/application-api.md): promote application-owned integration credentials, MCP OAuth, Slack affordances, durable triggers, local SQL/knowledge, named memory, and shared trace/evaluation logic with real-model examples and Engine acceptance tests.
- [Session SQL](runtime-resources/session-sqldb.md): share the authorizer/executor while retaining separate host persistence; local quotas use cross-process locking.
- Consolidate outbound MCP OAuth protocol operations for Framework and Server, retaining host-specific egress, encrypted persistence and replica locking; qualify both adapters and document the [service sharing boundaries](framework/application-api.md#application-owned-services). Share file-content evaluation scoring as well.

## 2026-11-12

- [Decisions service](operations/decisions-service.md): Gemini providers answer decisions on Gemini Decision 1 through Google's Decisions API (translated envelope, positional question keys, System One validation); OpenRouter serves it as `google/gemini-decision-1`.
- [Decisions service](operations/decisions-service.md): decision requests can attach media; only drivers that declare it (Gemini) accept it, and `jev_decision` attaches session files by path. `UTILITY_DECISION_DRIVER=gemini` makes Gemini Decision 1 a deployment default.

## 2026-11-11

- Raise the Bashkit dependency floor to 0.21.0 (Monty 1.4 forks, bounded tree walks, HTTP Host/encoded-slash hardening). Bashkit's Monty `python3` now fails closed unless `bashkit::MeteredAllocator` is the global allocator; Everruns' shells use CPython, and the server's scripted command surface drops its unused `python` feature, so Monty is no longer compiled in. See [Dependency Surface](project/dependency-surface.md).

## 2026-11-10

- [Durable sessions](framework/engine-durable-sessions.md): migrate earlier per-session directories using canonical SQLite backup under family leases, preserving WAL state and registrations.
- Expose read-only journal inspection for hosts that do not maintain JSONL exports.
- [Tool execution](execution/tool-execution.md): use visible `background/` artifacts while retaining old hidden-root policy aliases for saved task paths.

- [Public skills](project/public-skills.md): `skills/` is the single source of truth for public agent skills; plugins and landing carry generated copies, a workflow opens auto-merging sync PRs, and both consumers fail CI on drift. Getting-started pages lead with an example prompt that links the skill.
- [Engine durable sessions](framework/engine-durable-sessions.md): code-registered SQLite hosts can use a database per session, with parent-owned child registries, routed tasks and schedules, and lossless shared-authority transfer under host session leases.

## 2026-11-09

- The OpenAI Agents API runtime backend is removed: the capability, the
  `openai_agents_api` flag, its checkpoint journal, provider-session lifecycle
  and late-usage reconciliation, and threat-model entries TM-TOOL-051,
  TM-LLM-043, TM-LLM-044 and TM-LLM-046. Its tables stay in the database,
  unused, because records are never purged
  ([dismissed options](project/dismissed-options.md#openai-agents-api-runtime-backend)).
- Deleting a session is a soft delete: the row and everything it owns stay,
  `sessions.deleted_at` hides it from every API read, and only erasing a user
  or an organization removes session rows
  ([session deletion](runtime-resources/session-deletion.md)).
- Framework hosts get a local control socket so a second process of the same
  user can list, watch, drive and cancel running sessions
  ([attached control](framework/attached-control.md)); threat model gains
  TM-AUTH-040 and TM-DOS-056.
- Framework conversation checkpoints: `Engine::checkpoints` creates, lists,
  previews, restores and redoes checkpoints over the branch-aware SQLite
  journal; a truncating restore drops the undone branch from the catalog
  without rewriting the journal
  ([conversation checkpoints](framework/local-authority-cutover.md#conversation-checkpoints)).

- Data plane v2 (cells, 75 000 agents) is approved and its design moved into
  the bundle ([data plane v2](execution/data-plane-v2/)). First
  protocol models for moves, spend grants and the feed are checked by TLC in
  CI; the move model found a hole in placement generations, now fixed in the
  design ([models](execution/data-plane-v2/models.md)).
- `cancel_task` returns the task as read after the executor's wind-down,
  with the same `task` snapshot and message tail as `get_task`
  ([session tasks](runtime-resources/session-tasks.md#state-machine)).

## 2026-11-08

- The worker holding a session's lease answers the turn's later session reads
  from its own copy, and event listeners take a session's org and an org's
  active observers from memory (observers kept exact by a trigger). About 20
  fewer statements per turn ([event listeners](execution/event-listeners.md#session-reads)).
- The budget and sandbox listeners read a session's configuration columns
  from memory, kept exact by a trigger that ignores a turn's status and
  counter updates ([event listeners](execution/event-listeners.md#session-reads)).
- Live session events use plain NATS publish/subscribe; the JetStream stream
  that kept every event for an hour is gone, and an SSE stream that sees a
  durable event past the next sequence reads the gap from PostgreSQL
  ([architecture](foundations/architecture.md#event-delivery)).

## 2026-11-07

- Define opt-in [interactive MCP readiness](integrations/runtime-mcp.md#interactive-readiness): one wait budget, bounded background discovery, shared cross-turn cache and explicit pending/error states.

- Preserve legacy session deletion during rolling FK removal with a prerequisite
  cleanup trigger. Keep the successor migration immutable and verify missing-older
  migration adoption and the append-only purge guard. See
  [running instances](operations/migrations.md#running-instances).

- The stress bench grades every run against a per-turn budget for 8k agents on
  today's production. Agent token totals are written once a second, turn
  latency and the session trace are computed from the listener feed instead
  of rereading each turn, and the hottest tables dropped their keys on
  `sessions` and `organizations`.
- Grouped event appends are one statement instead of a transaction of five,
  which also ends a foreign-key check per append (event-log-group-commit).

## 2026-11-06

- Hosted container-tool live tests require observations from the execution environment;
  completed-call and usage-count assertions still reject answers without tool execution.

## 2026-11-05

- MCP OAuth changes select worker gRPC identity contracts before merge, covering
  current resource-bound refresh grants and legacy reconnection without network calls.
- MCP OAuth retains validated resource binding across persistence and token
  rotation. Legacy grants reauthorize at refresh; web grants reject changed
  OAuth configuration before exchanging secrets.
- Local compaction preserves source attribution, scoped user adoption, and claim status through repeated summaries; documented its semantic evaluation and model-dependent limits.

## 2026-11-03

- Add bounded immutable trace index caching, planner-free session/locator reads,
  shared DataFusion execution and equivalent-window cold/warm/stage measurements.
  Preserve per-read source visibility and deletion guards. See
  [Trace Storage](operations/trace-storage.md).

- Adopt the patched spreadsheet parser for [Knowledge extraction](runtime-resources/knowledge.md), retain stable warning codes and resource limits, and version subsequent text views without rewriting originals.

- Add credit shortfall handling: a provider refusal for lack of credits retries once with fewer max output tokens, or waits up to an hour on durable schedule checks that read the balance without spending tokens. See [Credit Shortfall](execution/credit-shortfall.md).

## 2026-11-02

- Add agents that hand work to other agents: the Agents capability lists linked or created-here members by agent, packages bundle agents in `.agents/agents/`, and runs, approvals, costs and traces are planned. See [Agents That Use Other Agents](runtime-resources/agents-using-agents.md).
- Add optional DataFusion trace storage with object-backed segments, resumable retained-history backfill, shared-boundary shadow comparisons, private metrics and guarded publication/deletion. See [DataFusion Trace Storage](operations/trace-storage.md).

## 2026-11-01

- Add the `completion_check` agent setting: a finishing unattended turn is reviewed on its own model and an announced but unfinished one continues within a durable budget. See [Turn Completion Check](execution/turn-completion-check.md).

- Reveal bidi/control characters in tool approval displays without changing approval authority or arguments. See [Tool Approval](execution/tool-approval.md#approval-display).
- Stage a weekly/manual Rust CodeQL migration while preserving default scans; document activation prerequisites and native/WASM evidence limits. See [CodeQL](security/codeql.md).

- Require hosted and embedded session cron triggers to advance in UTC through
  repeated daylight-saving hours. See [Runtime](foundations/runtime.md).

## 2026-10-31

- Preserve cached prompt prefixes during skill installation with recorded inventory updates, bounded stable discovery, explicit removals and transcript-based replay. See [Skills Registry](project/skills-registry.md#cache-stable-inventory-disclosure).

- Add bounded exact-edit recovery hints from the authorized read snapshot, with conservative per-hunk already-applied evidence and unchanged atomic editing. See [Session Filesystem](runtime-resources/file-store.md#exact-edit-recovery-diagnostics).
- Normalize canonical Unicode and segment multilingual words in the shared scoped discovery index. See [Tool Search](execution/tool-search.md).

- Added opt-in local skill inspection with content- and origin-bound reports, revalidated activation receipts, and explicit heuristic limits. See [Skills Registry](project/skills-registry.md#opt-in-persistent-instruction-inspection).
- Extended the shared inspector into Yolop's approved memory writes and selected recalls, with title-only automatic disclosure and no body-derived disclosure. Hosted memory mount integration remains separate.
- Added Jev 1.14 to the decision catalog with explicit provider wire aliases and text-only default limits.

- Close the admission/idempotency crash gap with one transaction for the claim, operation and replay response; preserve legacy in-flight claims during upgrades. See [Agent API admission retries](integrations/agent-execution-api.md#admission-retries) and [Load Testing](operations/load-testing.md).

- Preserve saved answer identity and workload counters when a worker resumes between the answer and turn completion. See [Sans-IO Turn State](foundations/sans-io-turn-state.md).

- Resolve MCP tenant-isolation test commands by exact name and execute the MCP endpoint contracts in focused PR validation. See [CI Build Time](project/ci-build-time.md).

- Add the captioned Cloudflare chat recording to its walkthrough and example README. See [Product Video Knowledge](docs/product-videos.md).

## 2026-10-30

* **Chat pre-merge security pins.** Carry the latest ZIP and Undici fixes into
  the example's independent lockfiles while retaining its qualified Worker
  toolchain. See [The isolate host](framework/wasm-kernel.md).

* **Chat dependency advisory coverage.** Refresh the example's separately pinned
  TLS verifier/root data and record that standalone lockfiles need their own
  RustSec pass, independently of the workspace lock. See
  [The isolate host](framework/wasm-kernel.md).

* **Navigation loading**: Keep the displayed page during route transitions and
  show pending sidebar feedback instead of replacing static page chrome with
  generic skeletons. See [Navigation Information Architecture](ui/information-architecture.md).

- Separate configured forward proxies from provider destinations in the shared
  HTTP transport, retaining destination validation and assigning outbound DNS
  enforcement to the trusted proxy. See [LLM Drivers](foundations/llm-drivers.md#host-owned-transport).

- Use standard OpenAI endpoint settings in [Serve](framework/serve.md), with
  provider-scoped routing and endpoint-visible model IDs; simplify the Bashkit
  example's first-run instructions.
* **Chat tutorial visuals.** Add real Cloudflare demo screenshots for shared
  conversation, forks and cited history search, plus desktop/mobile architecture
  diagrams and the reminder wakeup flow. Share the curated assets between
  the walkthrough and example README. See [The isolate host](framework/wasm-kernel.md).

* **Chat rebase qualification.** Adopt Framework 0.50 dependencies and the
  maintained isolate build's minification/debug-section stripping. Add an
  optional workerd upgrade mode that creates old-Engine journals and switches
  artifacts during interrupted child recovery. See
  [The isolate host](framework/wasm-kernel.md).

- Raise the Bashkit dependency floor to 0.20.2 for Wasmtime 48.0.8 security fixes without advisory exceptions. See [Bashkit requirements](execution/bashkit-requirements.md) and [Dependency Surface](project/dependency-surface.md).

* **MCP resource continuations.** HTTP resource reads share tool-call input
  handling, preserve method/URI and connection identity, isolate consent scope,
  and bound negotiation and all continuation rounds by one deadline. See
  [MCP Server Specification](integrations/mcp-servers.md).

- Add outbound MCP client metadata-document negotiation with existing-client precedence and capability-based DCR fallback. See [Runtime MCP](integrations/runtime-mcp.md).

- Added the [Serve Bashkit workspace walkthrough](framework/serve.md), checking
  shell output, files across turns and a graceful restart, and session isolation.

## 2026-10-29

- Add an unmounted [bounded managed host-dispatch component](foundations/managed-dispatch.md): host admission and preallocated identity, immutable supplier requests, canonical receipt review and explicit transactional journaling. Preserve worker/isolation boundaries and require supplier/host qualification before activation.
- Split the public generative UI gallery into eight Reference category pages, with a short overview, cross-links, and redirects for the original gallery URL.

- Made the public generative UI gallery interactive using the shared chat renderer, with local action previews, reset, theme sync, and opt-in external media.

- Give the cost-planner drawer isolated local Chat drafts, bounded displayed totals and guarded Undo, preserving host price and inference boundaries. See [Agent Cost Estimation](ui/agent-cost-estimation.md).
- Preserve protected worker ingress for customer HTTPS execution: reject unsupported registration, retain revocation, and prove dispatch discloses no input. See [Custom workers](operations/custom-workers.md).

- Remove the narrated Sandbox Builder video from Git and the docs player; keep the approved cut outside Git until its YouTube publication and verified embed. See [Product Videos](docs/product-videos.md).

- Keep channel drafts unavailable while the type chooser is visible, and expire bindings when changing types. See [Chat mode](ui/chat-mode.md).

- Fixed host-priced monthly capacity estimates so their usage units remain independent of task volume.
- Patch the libz-sys build-script disclosure and retire affected Rust target caches without weakening advisory checks. See [CI Build Time](project/ci-build-time.md).

- Keep external-worker secret setup outside agent command catalogs while retaining status and revocation commands. See [Custom workers](operations/custom-workers.md).

- Publish the approved [Sandbox Builder walkthrough](docs/product-videos.md) in its feature guide and existing changelog, with English captions.

- Give the main PostgreSQL server shard bounded cold-build headroom after compilation exhausted its test budget; retain all selected tests and other shard budgets. See [CI Build Time](project/ci-build-time.md).

- Extend [Agent Cost Estimation](ui/agent-cost-estimation.md) with explicit resource costs, fixed fees, cache/retry assumptions and a host pricing seam that separates prepaid credits from external bills.
- Added a public searchable component gallery with production-renderer captures in both themes and A2UI source examples. See [A2UI](ui/a2ui.md).

- Excluded permanently redirected announcements from the canonical docs sitemap while preserving their inbound links. See [Documentation Site](ui/documentation.md#sitemap-requirements).

- Bounded Work Chat upstream setup without aborting an established SSE response at 30 seconds. See [Work Chat](integrations/work-chat.md).

- Added first-class authenticated Console, Agent API and Work Chat capacity qualification with simulated models, durable delivery oracles and independent resource sampling. See [load testing](operations/load-testing.md).

- Route shell and embedded-interpreter directory renames through atomic workspace metadata moves, preserving file identities and rejecting protected trees, mount crossings and destination collisions. See [File Store](runtime-resources/file-store.md).

## 2026-10-28

- Preserve provider attribution for Knowledge embeddings and retain deployment-owned index operation receipts separately from host pricing. See [Knowledge Indexing and Storage](runtime-resources/knowledge-indexing.md).
- Unified console and Work Chat generative UI on a shared 69-component A2UI 1.0 catalog, with generated prompts, message actions, legacy compatibility and browser qualification. See [A2UI](ui/a2ui.md).

- Made single-message retrieval independent of the history window and indexed embedded message IDs for turn-start and input-provenance lookups. See [Architecture](foundations/architecture.md) and [ID Schema](foundations/id-schema.md).

- Implemented the [generic Sandbox snapshot builder](harnesses/sandbox-builder.md): authored install scripts, Daytona filesystem snapshots, guarded revisions, cleanup reconciliation and readable provenance. Walkthrough publication awaits user approval.

- Clarified custom-worker Agent identity, operator provisioning, inline tool code, ordinary API invocation and the Slack Direct-reply boundary, including unqualified live Slack behavior. See [Custom workers](operations/custom-workers.md).

- Clarified unreleased Framework batch installation and pinned its source revision in the [public guide](../docs/framework/batch-model-requests.md).
- Expanded [Work Chat](integrations/work-chat.md) with structured widgets, per-reply work logs, artifact previews, conversation organization, curated model controls and revocable read-only conversation links.

- Move console and Work Chat type checks to pinned `tsrs`, with route generation and a mandatory build gate. Retain TypeScript for API consumers. See [Code Organization](foundations/code-organization.md).

- Added [tab-local Chat recovery and shared SSE subscriptions](ui/chat-recovery.md), using atomic, time-bounded send identities and preserving independent transcript replay cursors.

- Added explicit shared-message request lists to the [Framework batch API](framework/batch-model-requests.md), preserving builder validation, scoped tickets and uncertainty handling.

- **Completed-output execution.** Explicit agents, child sessions and completion-only consumers omit note/thinking deltas; supported drivers use native whole responses where request semantics allow. Subagent waits use server-side lifecycle notifications with durable reconciliation. See [Explicit Communication](integrations/explicit-communication.md), [LLM drivers](foundations/llm-drivers.md) and [durable execution](operations/durable-execution-engine.md).

- Required short, compilable Rust API examples for Framework changelog entries and updated the batch entry to demonstrate submission and ticket serialization. See [Public Changelog](docs/changelog.md).

- Extended interface, built-in resource display and deterministic backend localization
  with French, German, Spanish, Simplified Chinese and British English. Browser
  preference negotiation and regional formatting remain separate from execution locale.

- Qualified page-aware Chat against the new language catalog and Tracing surfaces.
  Fixed collection saved-state comparisons and selected-field history inverses
  retaining unrelated replacement settings. See [Chat mode](ui/chat-mode.md) and
  [Knowledge pages](ui/knowledge-pages.md).

- Kept tall page dialogs scrollable within the split pane so schedule previews
  and Chat draft diffs cannot hide Save controls. See [Chat mode](ui/chat-mode.md).

- Added plain-language [Agent Cost Estimation](ui/agent-cost-estimation.md) in the agent page header, with task and monthly costs and optional advanced assumptions.

- Added agent-aware cost planning with bounded utility inference, editable task mix, user/task projections and a permanent redirect from the original shared announcement.
- Added opt-in self-service HTTPS worker registration, response-stream execution through the restricted worker validator, and a Cloudflare/private-D1 example. See [Custom workers](operations/custom-workers.md).

## 2026-10-27

- Shell filesystem checks now use metadata to recognize empty workspace directories across the command-backed worker transport. Recursive copy preserves destination directory layout before any child is written. See [Bashkit requirements](execution/bashkit-requirements.md).

- Session trace messages render Markdown by default with a shareable plain-text view. See [Session Trace](ui/session-trace.md).
- Extended [page-aware Chat](ui/chat-mode.md) coverage to the tabbed Knowledge UI, Agent/Harness translations, interface language, trigger quick edits and manager notes. Added an authenticated-route inventory gate, field-level permission/conflict fixtures and protected drawer masking; [Knowledge pages](ui/knowledge-pages.md) now adapt to the split pane.
- Unified resource pickers, form controls, page layouts and action feedback; expanded the public Slate component and layout guidance.

- Added full real-model custom-worker smoke qualification, process/container credential and routing checks, public deployment/walkthrough navigation, and agent/UI acceptance cases. See [custom workers](operations/custom-workers.md).

- Added [customer-hosted custom workers](operations/custom-workers.md): a separate scoped worker protocol, persistent agent routing, fenced canonical event ingestion and a Framework data-agent example.

- Bounded native search keeps full schemas in the function projection and returns only operation summaries, so current Agent write schemas fit without raising either byte budget. Added regression coverage for complete schema delivery and hosted native grading. See [Tool search](execution/tool-search.md).

- Rebased native Platform discovery onto the current public inventory (350 operations), preserving live authorization and documenting the portable catalog’s feature-independent metadata boundary. See [Platform Chat](harnesses/platform-chat.md) and the [threat model](security/threat-model.md).

- Added [Slate Design System Pages](ui/design-system.md): Slate published at everruns.com/docs/design-system/ from the app's own tokens and Facet icons, replacing the retired design tool export as the starting point for redesigns.
- Added [Knowledge Pages](ui/knowledge-pages.md): the tabbed Knowledge landing (collections and search accounts) and collections browsed with the shared session file browser over a one-level folder listing.

- Added [Framework provider-native batches](framework/batch-model-requests.md): explicit offline completions, scoped resumable tickets, uncertain submission reconciliation, and native Anthropic lifecycle support.

- Mounted the page-review metadata routes and selected the production-router scope sweep for API and command changes, including structured missing-resource checks for both read and write routes. See [CI Build Time](project/ci-build-time.md).

- History and manager-context changes now select their REST/command integration contract before merge, including the first mutation's restorable baseline. See [CI Build Time](project/ci-build-time.md).

- Added the [System Doctor](operations/system-doctor.md): platform-wide checks with plain-language fixes over `/v1/system/doctor` and `everruns system doctor`, and a `/health/ready` readiness probe.

- Attested short provider retries retain their own verified invocation without granting ordinary schedules personal authority. Added bounded proof and membership checks plus native MCP continuation coverage; clarified automatic question-default attribution and incomplete work reports. See [runtime identity](runtime-resources/virtual-users.md), [Ask User](execution/ask-user.md) and [work reports](execution/work-reports.md).

## 2026-10-26

- Recorded that HTTP credential bindings inject on `web_fetch` and Bashkit only. Daytona, E2B, and Modal commands stay outside that contract. See [Bound Secrets](security/bound-secrets.md).
* **Binding-only chat internals.** Remove the example-only internal bearer
  secret and trust native DO bindings, with workerd coverage that the public
  gateway rejects internal tool/session routes and forged credentials. Shared
  HTTP authority authentication stays enabled. See
  [The isolate host](framework/wasm-kernel.md).

- Added persistent Ukrainian interface selection and generic agent/harness display
  localization, including the portable agent-file contract and revision restore.

## 2026-10-26

- Chat now treats subchats as independent instances, renders one active conversation,
  scopes Work to its originating Chat, and proposes independent workspace/background-work flags.

- Bounded the automatic-title listener future after reproducing a default-thread stack overflow; title admission and ownership behavior are unchanged. See [Session titles](runtime-resources/session-titles.md).

- Bound server test compilation to avoid concurrent heavy codegen on hosted runners; retained the full selected test inventory and execution concurrency. See [CI Build Time](project/ci-build-time.md).

- Added bounded, read-only organization catalog discovery to [User MCP servers](integrations/user-mcp-servers.md), preserving verified initiating-person management authorization and removing credentials from display endpoints.

* **Shared Chat review.** Adoption uses shared draft diffs, revision-guarded saves,
  saved review and inverse Undo across supported page editors. Model selections
  use atomic batches; account history is owner-only and global; schedule inverses
  share the PostgreSQL transaction. See [Chat mode](ui/chat-mode.md) and
  [Change history](execution/change-reasons-and-manager-context.md). Shared review commands also carry worked CLI examples and synchronized terminal/evaluation catalogs.

## 2026-10-25

* **Public chat demo access.** Remove the shared browser key and cookie gate;
  keep internal authority authentication and clarify that its secret is
  application-generated, not a Cloudflare API credential. See
  [The isolate host](framework/wasm-kernel.md).

- Added opt-in two-way Agent source synchronization with durable conditional GitHub commits, conflict retention, source-path preservation and explicit direction changes. See [Agent sources](runtime-resources/agent-sources.md).

* **Helm chart.** `charts/everruns` installs the self-hosted Platform on
  Kubernetes: one server replica, KEDA-scaled workers, the Compose Caddy
  routes, external PostgreSQL by default and secrets kept across upgrades. See
  [Local Setup and Kubernetes](operations/local-setup.md).
* **Local setup.** `everruns docker up` runs the self-hosted Platform through
  Docker Compose with a converging, re-runnable setup and a sign-in question;
  Kubernetes gets a Helm chart rather than an operator. `upgrade` backs up the
  database before migrations; `reset` is the only command that deletes data. See
  [Local Setup and Kubernetes](operations/local-setup.md).

* **Native Platform Chat operations.** Documented the managed agent's prefixed
  native operation surface, bounded schema discovery, shared dispatch authority,
  and retained shell aggregation path. Search includes declared capability
  context, with source-only refinement and the same authorization-scoped index
  for native and CLI lookup. Added a production qualification procedure while
  preserving the historical offline comparison's catalog and provider
  limitations. See [Platform Chat](harnesses/platform-chat.md),
  [tool search](execution/tool-search.md),
  [tool surfaces](execution/tool-surfaces.md), and
  [TC006](test-cases/agents/platform_chat/TC006_matched_platform_surfaces.md).

## 2026-10-24

* **Chat across app pages.** Bind every adopted app page to explicit context, live
  filters and bounded loaded-record summaries. Share strict form adapters, guarded
  draft Undo, named independent forms and stable page-scoped dialogs beyond Agents.
  Immediate actions and credentials retain their existing controls. See
  [Page-aware Chat mode](ui/chat-mode.md).

* **Chat navigation discovery.** Explain rail icons on hover and focus, and expose
  the same permitted destinations in a labeled Pages menu for keyboard and touch.
  See [Page-aware Chat mode](ui/chat-mode.md).

* **Knowledge adoption.** Promote unified Knowledge to organization Adoption opt-in
  across development and hosted deployments. Clarify org-owned collections/indexes
  and harness → agent → session attachment precedence. See
  [Unified Knowledge](runtime-resources/knowledge.md) and [Feature Flags](security/feature-flags.md).

* **Knowledge configuration history.** Collection settings and source attachments
  use shared entity history and manager context; configuration restore preserves
  retained files and source progress. Operational counts, jobs and serving
  generations do not create revisions. See [Unified Knowledge](runtime-resources/knowledge.md).
* **Work reports reach the Agent Execution API.** A public view of the report
  (counts, facts, the agent's summary and links; no step labels or prompts) is
  the session read's `work` field outside `full` visibility; Slack, AG-UI and
  A2A get no projection. See [Work reports](execution/work-reports.md#public-view).

* **Corrected surface qualification.** Recorded the final matched Muse/Luna
  matrices, separate large-result tasks, and a clean-source Framework MCP smoke
  after field-aware ranking and bounded omission-name refinement. Retained all
  diagnostic and failed trials; the bounded platform search-budget miss remains
  visible. Runtime dynamic-plugin/cache-prefix tests and offline stress complement
  the model checks rather than claiming hosted or vendor cache qualification.
  See [Platform Chat](harnesses/platform-chat.md) and the
  [MCP follow-up](../evals/mcp-scale/README.md#final-source-follow-up-2026-10-24).

* **Schema-independent lexical ranking.** Authentic platform evals exposed large
  schemas drowning name matches and common wrapper fields diluting pooled IDF.
  Shared retrieval now scores names, descriptions and schemas independently,
  retains scoped server ranking, and recognizes complete names written as words.
  Native eval envelopes also make implied object types explicit after Muse sent
  stringified update payloads; canonical validation still rejects those strings.
  See [large MCP catalogs](execution/large-mcp-catalogs.md) and
  [tool search](execution/tool-search.md).

* **Matched platform invocation and discovery.** Corrected the offline comparison
  to separate payloads from invocation metadata, reject missing reasons/stale
  revisions, and grade exact mutation targets, ordered reads and unchanged state.
  Added bounded native discovery over the same platform catalog, Rust report
  replay and separate large-result diagnostics. Its HTTP fallback remains
  distinct from Framework inline disclosure and hosted policy qualification.
  See [Platform Chat](harnesses/platform-chat.md) and the
  [manual evidence case](test-cases/agents/platform_chat/TC006_matched_platform_surfaces.md).

* **Platform surface comparison review.** Marked the experimental eager-native
  comparison provisional after trace review found omitted invocation metadata,
  simulator metadata stored as entity fields, and incomplete state-preservation
  assertions. Raw traces and original fixture scores remain historical evidence;
  production-equivalent mutation behavior needs a corrected matched matrix.
  See [Platform Chat](harnesses/platform-chat.md) and the
  [eval findings](../evals/platform-capability/README.md#follow-up-findings-2026-10-24).

## 2026-10-23

* **Chat adopts retained Engine registrations.** Rebase the Cloudflare demo on
  current Framework, keep immutable Agent identity across compatible runtime
  upgrades, retain the verified earlier live/review keys, and show compatibility
  suspensions. Preserve the historical model for pre-pinning memberships when
  the new-session default changes. Reuse command exports from one Engine Wasm
  instead of uploading
  a second reducer. Correct the obsolete Workers compressed-size restriction.
  See [The isolate host](framework/wasm-kernel.md).

* **Chat mode trust boundaries:** Record browser-owned draft bindings, guarded
  inverses, and bounded untrusted page context in the [threat model](security/threat-model.md).
* **Knowledge shipping qualification.** Session-scoped mounts preserve attachment
  authority in shared workspaces; Git pack downloads stream, jobs renew leases,
  exact grep reports incomplete scans, and folder uploads preserve OKF trees.
  Added paginated OKF metadata validation and updated the
  [threat model](security/threat-model.md) for retrieval, BYOK and extraction.
  See [Unified Knowledge](runtime-resources/knowledge.md).
* **Work reports.** One runtime-built record of what a turn is doing now and
  what it got done, computed on read from the turn's events by a single
  reducer and served at `GET /v1/sessions/{id}/work`. See
  [Work reports](execution/work-reports.md).
- Added the Work Chat channel contract, consumer authority boundaries and standalone browser host.

* **Narration says what came out.** Finished shell steps report the test
  tally or a non-zero exit code, file search reports matches and files, and
  `tool.progress` can carry a count. See
  [Tool narration](execution/tool-narration.md#saying-what-came-out).

* **Sparse tool sessions and accurate evaluation.** Exact authorized operation
  search avoids incidental schema padding; CLI browsing has a separate bounded
  output budget. Shared Rust event accounting excludes repeated rollups and
  retains cache/cost coverage. Platform evals compare the CLI with all captured
  operations exposed as eager native functions over matched fixture tasks.
  See [large MCP catalogs](execution/large-mcp-catalogs.md),
  [Platform Chat](harnesses/platform-chat.md), and
  [sparse-session acceptance](test-cases/agents/large_mcp_catalogs/TC007_sparse_session_context.md).

## 2026-10-21

* **Large-catalog shipping contracts.** Custom egress adapters support bounded
  streaming discovery for JSON replies; generated API contracts retain MCP
  server descriptions. Bashkit uses an immutable upstream security fix across
  active workspaces, and archived probe manifests remain snapshots. See
  [large MCP catalogs](execution/large-mcp-catalogs.md) and
  [dependency surface](project/dependency-surface.md#bashkit-security-source-pin).
* **Unified Knowledge implementation.** One file collection API, UI and capability
  now own optional indexing, immutable object-backed originals, GitHub/public Git
  intake, Markkit extraction, frontmatter/annotations, lazy mounts, exact grep and
  Bashkit retrieval. Jobs fence publication and retain old citations; automatic
  retrieval caches bounded evidence by input. Organization indexer credentials use
  existing write-only service bindings. Target design and delivery gaps remain
  explicit in [Unified Knowledge](runtime-resources/knowledge.md) and
  [indexing/storage](runtime-resources/knowledge-indexing.md).

* **Agent source acceptance.** Record the browser acceptance contract for continuous
  GitHub package sync, denied mutations, failed-revision retention and disconnect.
  See [Agent source test cases](test-cases/ui/agent_sources/).

## 2026-10-20

* **Conversation branches.** SQLite hosting owns the active conversation
  branch over an immutable journal: a shared `SelectBranch` command, retained
  branches for redo/fork, lineage-scoped compaction checkpoints and a portable
  `ConversationLineage` cutover import. The rewind row of the retirement gate
  passes. See [Local authority cutover](framework/local-authority-cutover.md).

## 2026-10-19

* **Agent Chat walkthrough coverage:** Split the real-model draft scenario,
  overlapping edits and Undo, page/org/browser binding, permissions and saved
  conflicts, and responsive Adoption rollout into focused
  [manual test cases](test-cases/ui/agent_chat/index.md). The real-model walkthrough
  also established transport preservation of client tools, live pause projection,
  and independent transcript scrolling as [Chat mode](ui/chat-mode.md) invariants.

* **Chat edits the live Agent form:** Connect browser-bound client tools to
  unsaved Agent drafts, with atomic version-checked patches, separate draft
  markers, guarded local Undo, and retry-safe result delivery. Save and Discard
  retain their existing persistence contract. See [Chat mode](ui/chat-mode.md).

* **Chat adopts the public hosting SPI and transactional commands.** Build the
  authority-side Rust reducer alongside the Engine module and exercise the full
  chat bundle in dedicated CI. Pin each session's model across host configuration
  changes and restart. Clarify that the single-build demo cannot upgrade
  existing Framework sessions without retained-build routing or migration. See
  [The isolate host](framework/wasm-kernel.md).

* **Large MCP catalogs implemented.** Everruns now paginates and bounds
  per-server plus aggregate session discovery, caches complete catalogs within
  a weighted runtime budget, and shares authorized server-aware search between
  bounded native `tool_search` and the Tools in Shell CLI. Bounded native
  disclosure remains opt-in; CLI mode is default and hybrid preserves both
  routes. The canonical Rust/Mira study passed all 54 synthetic Muse trials at
  600 and 2,000 tools; earlier provider failures remain separate evidence.
  Ten-thousand-tool stress and lifecycle/cache-prefix regressions passed.
  Older Python/gateway findings are historical prototype evidence. Yolop adoption
  remains future work. See [Large MCP Catalogs](execution/large-mcp-catalogs.md),
  [Tool Search](execution/tool-search.md), and
  [Native and CLI Tool Surfaces](execution/tool-surfaces.md).

* **Hosted MCP discovery and replay.** Native disclosure accepts DB-restored
  JSON-text results. Attached and preset source descriptions survive eager and
  deferred discovery, worker transport, and deferred CLI child loading.
  Retrieval metadata remains separate from current execution authority.
  Hosted validation and its synthetic coverage limits are recorded in the
  [qualification report](../evals/mcp-scale/HOSTED_QUALIFICATION.md) and
  [evidence manifest](../evals/mcp-scale/results/hosted-manual-2026-10-19.manifest.json).

* **Server-aware tool search.** Made MCP server descriptions an explicit signal
  shared by native and CLI discovery. Extended the catalog prototype and tests
  for identical tools on different servers, metadata refresh and scoped
  visibility. See [Large MCP Catalogs](execution/large-mcp-catalogs.md).
* **Unified Knowledge proposal.** Revisit the two undeployed knowledge features
  as one versioned file collection with optional indexing, Markkit extraction,
  lazy mounts, exact grep, Bashkit retrieval, OKF metadata, progressive disclosure
  and predefined Everruns docs. Specify incremental publication, object-backed
  content, org indexer BYOK and large-source qualification. See
  [Unified Knowledge](runtime-resources/knowledge.md) and
  [Knowledge Indexing and Storage](runtime-resources/knowledge-indexing.md).

* **Continuous GitHub Agent sources.** Reviewed repository packages become read-only Agent sources, reconciled through durable jobs and signed pushes with generation fencing and last-good retention. See [Agent sources](runtime-resources/agent-sources.md).

* **serve moves legacy child sessions.** Children found from the legacy
  journal move with their parent; the pre-authority build is registered under
  the microVM adapter too. See
  [Local authority cutover](framework/local-authority-cutover.md).

* **serve moves pre-authority sessions.** A session an older serve kept under
  `data_dir/everruns` is cut over to the native authority on first access;
  only rewind/redo remains in the retirement gate. See
  [Local authority cutover](framework/local-authority-cutover.md).

* **Hosted AG-UI threads.** `AgUiThreads::hosted` serves threads from a
  coherent authority; threads of cut-over sessions keep their sessions. See
  [Local authority cutover](framework/local-authority-cutover.md).

* **Sessions overview and legacy deprecation.** A one-page plain-language map
  of the agent, Engine and hosting layers; `AgentBuilder::local` and
  `AgentBuilder::backends` are deprecated in favour of Engine hosting; the
  recovery workflow runs nightly and adds the real Cloudflare service. See
  [How sessions run](framework/engine-overview.md).

* **Authority schedules.** Imported and native schedules of coherent SQLite
  sessions fire from the supervisor as admissions; the rewind proposal awaits
  an owner decision. See
  [Local authority cutover](framework/local-authority-cutover.md).

* **Authority task services.** Coherent SQLite sessions get the durable task
  registry, child sessions and coordination wakes; cutover carries tasks, and
  lost executions are re-attached or settled on activation. See
  [Local authority cutover](framework/local-authority-cutover.md).

* **Durable causal observability.** Input causes, child messages and task wakes
  retain bounded OTel links through canonical journals and recovery outboxes.
  Turns keep independent traces and application sampling. See
  [Framework observability](framework/observability.md#durable-causal-context).

* **Native authority secrets.** `SqliteHosting` stores session secrets sealed
  with the platform envelope scheme when given secret keys, and cutover moves
  legacy secrets under them. See
  [Local authority cutover](framework/local-authority-cutover.md).

* **Provider retry hibernation.** Park safe provider recovery under the session
  authority, retain policy and wall-clock budgets across Engine replacement, and
  observe object events without periodic SSE polling. See
  [Engine sessions](framework/engine-durable-sessions.md) and
  [object hibernation](framework/durable-object-native.md#hibernation-and-passive-observation).

* **Legacy session cutover.** Legacy local/custom-backend sessions import into
  the SQLite authority in one transaction with a recorded source boundary and
  ownership decision; the legacy executor is frozen, never a fallback. Custom
  backends now keep workspace bindings themselves. The gate for retiring the
  facade lane lists rewind, background/child obligations and secrets as open;
  JSONL is rebuilt from the authority as an export. See [Local authority cutover](framework/local-authority-cutover.md).

* **Session commands and live controls.** Sessions run capability commands,
  activate Engine-registered capabilities and switch model, effort and MCP
  servers without a runtime handle; coherent hosting commits them through
  `configure`, the legacy lane states weaker semantics. See
  [Application API](framework/application-api.md#session-commands-and-live-controls).

* **Engine keeps session capability overlays.** Runtime reconstruction no longer
  reseeds the session layer from the Agent; hot-enabled capabilities and
  session-owned fields survive restart. See
  [Capabilities](execution/capabilities.md#live-session-reconfiguration).

* **Retained Engine deployments.** Separate Agent identity from compatible runtime
  deployments, validate persisted runtime format before execution and provide
  transactional retry after restoring code. Enforce the complete isolate upload
  budget without duplicating command Wasm. See
  [Engine sessions](framework/engine-durable-sessions.md) and
  [Wasm artifacts](framework/wasm-kernel.md).
* Added the dreaming contract: authorized Memory destinations, bounded background consolidation, recovery, and hosting requirements. Worker inheritance requires organization Adoption opt-in; legacy authority cutover refuses maintenance it cannot transfer. Key rotation covers maintenance without overwriting concurrent writes; internal maintenance stays outside entity snapshots. Internal maintenance also declares session-management policy behind the worker identity fence.

* **Generated E2B descriptors are outputs.** Cargo tracks source proto and
  decoder settings instead of the generated descriptor, avoiding self-invalidating
  warm builds. See [CI build time](project/ci-build-time.md).

* **Scoped credentials implementation.** Implement typed ownership and explicit
  grants, one binding domain, invocation-based HTTP/MCP use, bounded atomic
  response capture and exact-request consent, and shared credential UI. Keep
  GitHub's provider shape and memory's existing behavior. Qualification is in
  progress. See [Resource access](security/resource-access.md) and
  [Bound secrets](security/bound-secrets.md).

## 2026-10-18

* **Page-aware Chat mode:** Record the Adoption-gated shell, per-send context,
  Agent attribution and guarded field undo, manual-draft conflict handling, and
  the remaining granularity, navigation and entity migration decisions. See
  [Chat mode](ui/chat-mode.md).

* **Memory deferred.** Remove memory adoption, compatibility migration, and mount
  authorization changes from the scoped-resource implementation. Memory needs a
  separate design and rebuild from scratch; current behavior and data stay
  unchanged. The active plan has six stages. See
  [Scoped Resources Implementation Request](security/scoped-resources-implementation-request.md).

* **GitHub compatibility constraint.** Stage 5 preserves the recently refactored
  GitHub identities, explicit org-installation choices, narrowed token requests,
  setup surfaces, and webhook routing. Integrate shared access through adapters;
  do not redesign GitHub or absorb its unfinished roadmap. See
  [Scoped Resources Implementation Request](security/scoped-resources-implementation-request.md).

* **Scoped resources implementation request.** Record the seven-stage delivery
  order, migration and authority constraints, adapter dependencies, and acceptance
  bar. See [Scoped Resources Implementation Request](security/scoped-resources-implementation-request.md).

* **web_fetch credential implementation request.** Define the stage-4 boundary
  between raw HTTP/capture processing, shared credential authorization/storage,
  egress, and durable consent; require bounded reading, atomic capture, redaction,
  and end-to-end acceptance tests. See
  [Secure web_fetch Credentials](execution/web-fetch-credentials-request.md).

* **Scoped resource access proposal.** Define common org, virtual-user, agent,
  and session ownership, explicit sharing grants, invocation-based authorization,
  and revocation for connections, credential bindings, memory, and GitHub uses.
  Design only; implementation awaits approval. See
  [Scoped Resource Ownership and Access](security/resource-access.md).

* **Tenant egress proxy in OSS.** The proxy moves from SaaS into the server
  crate as `everruns-egress-proxy`; core owns the token on both sides; caps are
  off unless configured; hosts plug in limits and usage over two traits or an
  HTTP control endpoint. See [System allowlist](operations/system-allowlist.md#tenant-egress-proxy).

- Framework hosts execute shared Rust session commands at the authority transaction;
  object hosting invokes the same reducer as Wasm and the platform reuses its
  client-result validation. Default embedding remains in-memory. See
  [Engine-owned durable sessions](framework/engine-durable-sessions.md).
* **Native and CLI surfaces.** Extended the large-MCP proposal with a capability-
  readable surface plan, shared operation adapters, hybrid discovery and reuse
  of implemented prompt-cache transitions. Verified Codex's client Code Mode,
  Cloudflare's individual-endpoint mode and Yolop's attached CLI integration
  point. See [Native and CLI Tool Surfaces](execution/tool-surfaces.md).

* **Large MCP catalogs.** Added a design for paginated discovery, indexed retrieval,
  bounded disclosure and Yolop adoption, with a runnable fake platform MCP and
  separate retrieval and execution evidence. See
  [Large MCP Catalogs](execution/large-mcp-catalogs.md).

* **MCP OAuth consent redirects.** Let the browser complete client-controlled
  callback chains after approval and require a browser check with a second
  callback hop. See [MCP](integrations/mcp.md).

* **Framework-hosted multiplayer chat.** Replace the demo's custom runner and protocol driver with Engine/ObjectHosting and shared OpenRouter execution. Room services retain durable delivery intents, stable tool ownership and a legacy-history migration. See [The isolate host](framework/wasm-kernel.md). The durable architecture publication hold remains in force.

## 2026-10-17

* **Automatic session titles and Small model.** Add opt-in naming outside the turn path, sparse persistent admission, explicit-title priority, and an independent organization small-model selection. See [Session titles](runtime-resources/session-titles.md).

* **PostgreSQL archive compatibility patch.** Select patched ZIP9 through a
  checksum-attributed upstream copy while the published PostgreSQL dependency
  still selects ZIP8. Preserve extraction policy and ordinary advisory/license
  gates without ZIP exceptions; consumers with separate workspace roots select
  the patch explicitly.
  See [Security Testing](security/security-testing.md).

* **ChatGPT Plan UI removal.** Remove the provider and its models from Platform
  setup and selection until a suitable web OAuth client and callback exist;
  retain the framework driver and server connection APIs. See
  [Providers](foundations/providers.md) and [Models and providers](ui/models-and-providers.md).

* **Engine session hosting implementation.** Default memory, native SQLite and
  Durable Object profiles now share Framework admission, lifecycle receipts,
  exact-turn approvals/client results, authority queries and actor execution.
  serve and celld use ordinary registered Agents and the same Engine. Recover
  native containers and replicated authority owners without client requests;
  distinguish journal durability from explicit workspace/compute services.
  Scope declared secret names to app discovery so retained build hashes cannot
  change when unrelated code declares a secret. Interruption queries and resume
  handles now use authority ownership and the original admission; transport
  qualification includes mixed wait resolution and opaque cursor routes. Preserve
  memory session workspace bindings and the AgentCore adapter’s mounted workspace
  independently of SQLite journal placement. See
  [Engine-Owned Durable Sessions](framework/engine-durable-sessions.md) and
  [Durable Object qualification](framework/durable-object-native.md).
  The announcement publication hold remains in force.

## 2026-10-16

- Added a standalone Cloudflare multiplayer chat host with no celld runtime or sibling-example dependency; recorded its atomic room state, execution-keyed search children, and alarm delivery boundary, explicit OpenRouter credentials, and deployer access responsibilities in [the isolate decision](framework/wasm-kernel.md) and [threat model](security/threat-model.md).

* **Platform operating skills.** Share product, CLI, and agent-authoring skills
  through the Platform capability; publish the general and CLI guides alongside
  MCP workflows. Move Rust development guidance to `everruns-framework`. Distribute the five
  shared skills through the coding-agent plugin and keep the general guide
  independent of its host, with an index of companion workflows. See
  [Capabilities](execution/capabilities.md), [Platform Chat](harnesses/platform-chat.md),
  and [MCP](integrations/mcp.md).

* **Durable Object announcement withdrawn.** Remove the premature public entry.
  Engine-owned Framework/serve/celld implementation and qualification must finish
  before explicit user approval of a replacement announcement. The publication
  hold is recorded in root `AGENTS.md` and honored by the ship workflow.

* **Documentation diagrams.** Mermaid fences render in the Everruns diagram
  palette with readable source fallback. The Durable Object authority flow uses
  responsive hand-authored SVGs and one colocated Mermaid source to keep its
  return paths clear at desktop and mobile sizes.
  See [Diagram Specification](docs/diagrams.md).

* **Engine-owned durable sessions proposed.** Require the Framework Engine path
  for DO, with coherent session hosting, durable admission/outcome handles, shared
  lifecycle execution and serve integration. Include the celld examples, hosting
  crate and recovery CI migration. Distinguish this target from the
  implemented core-host proof. See
  [Engine-Owned Durable Sessions](framework/engine-durable-sessions.md).

* **Chaos actor log boundaries.** Include the shared core driver in the harness debug
  filter so lease releases and completed activations remain visible to overlap checks.
  See [Load Testing](operations/load-testing.md#chaos-harness).

* **Coding-agent dialog finalized.** Focus setup on one copyable prompt and
  supported agent marks; keep approval management in Settings. The public
  changelog describes only the approved final design. See
  [Coding Agent Onboarding](ui/coding-agent-onboarding.md).

* **Public changelog eligibility.** Require meaningful user impact; exclude cosmetic
  polish, typo fixes, and routine docs upkeep. Apply significance only after eligibility
  and record a reason when skipping a visible change. See [Public Changelog](docs/changelog.md).

* **Agent failure investigation.** Added failure-time filtering, recovered-session history,
  outcome badges and terminal-event links into Trace. See [Agents Home](ui/agents-home.md).

* **Provider drivers through host fetch.** Shared OpenAI-compatible and
  OpenRouter chat protocols run in WASM with host HTTP, portable deadlines and
  workerd Worker/Durable Object tool-round-trip coverage. See
  [The Execution Kernel in a JavaScript Isolate](framework/wasm-kernel.md).

* **Coding-agent onboarding.** One setup prompt from the user menu, Agents empty
  state and onboarding Done, with deployment-aware MCP instructions and explicit
  provider prerequisites. See [Coding Agent Onboarding](ui/coding-agent-onboarding.md).

* **User MCP approval policy.** Add and enable follow shared Tool Approval modes;
  management adds no hard gate when approval is absent or off. See
  [User MCP servers](integrations/user-mcp-servers.md) and
  [Tool Approval](execution/tool-approval.md).

* **Shipping completes follow-ups.** Require implementation of work needed for
  the requested outcome before shipping; defer only for concrete blockers or
  explicit user exclusions. See [Shipping](project/shipping.md).

* **Portable Durable Object execution.** Share the session actor driver across native
  workers, HTTP executors and Wasm isolates, expose Framework/serve host seams,
  and qualify alarm-driven recovery on workerd and the Cloudflare service. See
  [Shared Execution with Durable Object Authority](framework/durable-object-native.md).

* **Portable durable execution investigation.** Add proposals for a shared Rust
  execution host across native actors and Durable Objects, with deployment
  alternatives, failure semantics and qualification gates. See
  [Portable Durable Agent Execution](framework/durable-execution-portability.md)
  and [Durable Execution Guarantees](framework/durable-execution-guarantees.md).

* Agent Sessions includes archived history to match its count; session cards show channel,
  creation time and the last conversational-message timestamp.

## 2026-10-15

* **Optional idle session following.** Client-driven UI embeddings can suspend
  settled event streams and replay on activity while continuous following remains
  the default. See [Events](execution/events.md).

## 2026-10-14

* **PACT account walkthrough.** Published the scoped-consent demo and added it to
  the PACT/Poppy pages and changelog. MCP discovery uses a matching session grant's
  user identity. See [Product Video Knowledge](docs/product-videos.md).

* **Slack landing page**: Added the integration overview with English conversation
  examples, the public demo, Agent-building steps and links to the detailed reference.

* **Server-owned PostgreSQL and tiered CI.** Remove the private PostgreSQL utility
  crate; server storage owns native dev/test support. CI uses focused PR tests,
  coalesced main batches, nightly feature/provider coverage, and exact-revision
  release validation. See [CI Build Time](project/ci-build-time.md) and
  [Embedded PostgreSQL](project/embedded-postgresql.md).

* **Product videos**: Linked the canonical landing-repo recording and publication
  guide and the dedicated Everruns channel; added the public Slack walkthrough
  to the existing DM and scheduled-briefing changelog entries.

* **Hosted search permits.** Add lazy per-call financial admission with stable
  engine identity, fenced start, sanitized outcome callbacks, replay and a
  bounded journal receipt. Keep billing metadata on the hosted invocation;
  ordinary provider drivers retain their existing contract. See
  [Web Search](integrations/web-search.md).

## 2026-10-13

* **Embedded PostgreSQL uses the lifecycle library.** Dev mode and tests use
  `postgresql_embedded`; the local adapter retains process-wide sharing, owner-exit
  cleanup, and template copies. Embedded callers run as non-root users. See
  [Embedded PostgreSQL](project/embedded-postgresql.md).

* **Feature announcement copy.** Recorded the headline rule in
  [Brand Specification](ui/brand.md#feature-announcement-copy) and linked it
  from the public changelog's visual guidance.

* **Web search: the deployment's own search.** A host can offer one search
  provider it pays for to every organization (`HostedWebSearch`), under the
  plan id `hosted`: in Automatic after the organization's accounts and before
  free search, movable in the Automatic order, refusable per search through a
  gate. See [Web Search](integrations/web-search.md).
* **Actor-based design: the old turn model is a dismissed option.** Dismissed
  Options records turns as queued, checkpointed steps (`everruns-durable-engine`,
  the facade `durable` feature) with why session actors replaced it, and Load
  Testing's AG-UI latency notes name the actor pickup instead of the deleted turn
  workflow logs. See [Dismissed Options](project/dismissed-options.md) and
  [Load Testing](operations/load-testing.md).
* **Web search providers eval.** `evals/web-search-providers` grades every
  provider's results for 59 agent-style queries through the shipped drivers.
  Ceramic answers 49% (none time-sensitive) and is ruled out as the hosted
  default; Brave, Parallel and Exa answer 98 to 100%. The run also found a
  panic in the HTML entity decoder Brave and free search share, on text with
  an `&` a few characters before a multibyte character; fixed. See
  [Web Search](integrations/web-search.md).

## 2026-10-12

* **Actor-based design step 7: the per-step turn path is gone.** Platform
  turns run only as session actors. `everruns-durable-engine` (DurableRunner,
  the turn task driver, the turn workflow) is deleted, along with the turn-only
  worker RPCs, the legacy turn sweep, the reaper's stranded-workflow requeue,
  durable signals (store, API route, UI button) and activity-id dedupe; a
  migration drops `durable_signals` and the dedupe index. The durable queue
  carries only cleanup, the session task reaper, schedules and triggers. The
  crash cases the old recovery tests pinned that actors lacked were ported to
  the worker's actor tests. See
  [Execution Backends](framework/execution-backends.md),
  [Durable Execution Engine](operations/durable-execution-engine.md) and
  [Agent Reliability Tests](runtime-resources/agent-reliability-tests.md).
* **Web search: Cloudflare Web Search accounts.** A `cloudflare_web_search`
  connection (account id, token, index, gateway, optional key alias) is a
  search account on Ceramic, Exa or Linkup; non-secret settings travel as the
  search account's `options`. See [Web Search](integrations/web-search.md).
* **PAT scopes step 6: read-only callers.** `Caller` and `ResolvedOrg` carry
  `read_only`, set from the token's scope, and `Command::run` refuses a
  non-read command for such a caller with `insufficient_scope`, behind the
  route, `/v1/commands` and `/mcp` checks. A refusal there counts as
  `class="caller"` and marks a misclassified route. The rollout is complete.
  See [Personal Access Token Scopes](security/pat-scopes.md).
* **Native web search for external drivers.** `NativeWebSearchDriver`
  (inventory) lets a driver outside the built-in provider types declare which
  models search natively, so the search provider catalog and plan preview list
  it; `OpenRouterNativeWebSearchExtension` exposes only OpenRouter's native
  search swap. See [Web Search](integrations/web-search.md).
* **Web search step 7: Parallel Search API driver.** Parallel is a search
  account provider and a `parallel` provider setting (session, user or
  application key, else the organization's first Parallel account); the
  driver uses `fast` mode. See [Web Search](integrations/web-search.md).
* **PAT scopes step 5: CLI.** `everruns whoami` asks `GET /v1/auth/me` and
  shows a token's access (`full` or `read-only`) from `token_scope`;
  `login --token` accepts a read token. Every failed CLI request keeps its
  status and body as a typed error, and `main` turns a `403
  insufficient_scope` into one line saying the token is read-only.
  `login --read-only` is not built. Only optional step 6 remains. See
  [Personal Access Token Scopes](security/pat-scopes.md).
* **Session attachments.** Stored history keeps attachments, but compaction
  drops them from the request with no trace, most surfaces (Slack files, AG-UI
  inline parts, A2A file parts, the execution API) never deliver them, and
  file resolution fails all PDFs past 8 files or 11 MiB. Accepted design: one
  intake path storing bytes in session file storage under `/attachments`, a
  label with that path on every attachment, a deterministic attachment list
  after compaction, one-at-a-time resolution. See
  [Session Attachments](runtime-resources/session-attachments.md).
* **Local profile task recovery.** Atomic task updates and guarded ownership
  checks settle orphaned local attempts without replaying commands. Terminal wakes
  survive interrupted delivery; owner-process loss remains an unverified execution
  outcome rather than proof of cancellation. See
  [Session Tasks](runtime-resources/session-tasks.md) and
  [Background Execution](execution/background-execution.md).
* **Local session reliability.** MCP authentication rejections pause discovery;
  failed calls recover schemas from the transcript; strict provider omissions
  round-trip before approval; daily usage limits preserve their reset time.
  See [Runtime MCP](integrations/runtime-mcp.md),
  [Tool Search](execution/tool-search.md), [LLM Drivers](foundations/llm-drivers.md)
  and [Error Disclosure](execution/error-disclosure.md).

* **PAT scopes step 4: read-only tokens can be created.** Creation accepts
  `[]`, `["*"]` or `["read"]` and nothing else; the token page has a Full
  access / Read-only picker and shows each token's scope; `GET /v1/auth/me`
  reports `token_scope`; the creation audit event records `scopes`. Threat
  model gains TM-AUTH-037 (mitigated) and TM-AUTH-038 (accepted). See
  [Personal Access Token Scopes](security/pat-scopes.md).
* **PAT scopes step 3: enforced on `/mcp` and the execution API.** A
  read-only token lists and calls only the read-only MCP tools (an explicit
  list kept equal to the `readOnlyHint` annotations by a test) and is refused
  the rest with an `insufficient_scope` tool error; state-changing JSON-RPC
  methods are refused too. `GET /v1/commands` lists only the commands a token
  can run, and only a `*` token counts as an org member on an API channel.
  See [Personal Access Token Scopes](security/pat-scopes.md).
* **GitHub connection model design (awaiting approval).** One `github`
  connection per virtual user with a kind (agent App, shared Everruns app,
  person); every use declares how it acts, its repositories and permissions,
  and gets a token cut down to that; the shared app becomes an org-level
  opt-in; mentions become a GitHub channel beside triggers. See
  [GitHub Connection Model](integrations/github-model.md).
* **Cache-stable tool changes design.** The tool list
  sent to the provider is fixed per session; reveals, MCP attaches and
  refreshes, capability switches and client tools become recorded tool
  changes in the conversation, sent as Anthropic `tool_addition` blocks or
  OpenAI `additional_tools` items, with today's behavior as the fallback. See
  [Cache-Stable Tool Changes](execution/cache-stable-tool-changes.md).
  Accepted; step 1 (sticky deferral, sorted MCP tools, order-stable AG-UI
  frontend tools) and step 2 (changes recorded on assistant messages and
  replayed before each request; requests unchanged) implemented. Step 3:
  Opus 5.5 and Sonnet 5.5 on the Claude API send the baseline as `tools` and
  each change inline (`inline_tool_changes` profile parameter);
  Session Trace lists each call's tool change.
* **PAT scopes step 2: enforced on REST and `/v1/commands`.** The auth
  extractor refuses a narrow token on any route outside its scope, including
  unclassified ones, with `403 insufficient_scope`; `POST /v1/commands/{name}`
  checks the named command. Embedders classify their own routes through
  `ServerAppBuilder::classify_pat_routes`. A migration deletes legacy tokens
  whose stored scopes are not exactly `["*"]` (owner decision). See
  [Personal Access Token Scopes](security/pat-scopes.md).
* **Docs moved to everruns.com/docs.** The docs Worker serves the Starlight
  build on the `everruns.com/docs*` route beside the landing site, with
  Markdown negotiation like landing; docs.everruns.com 301s every path there
  and a daily check guards pages, agent files and redirects. The docs wear the
  everruns.com header and footer (synced from landing) and their search merges
  the landing index. See [Documentation Site Specification](ui/documentation.md).

## 2026-10-11

* **PAT scopes step 1: classification, no enforcement.** Stored scopes parse
  fail-closed onto `AuthUser`, and a layer tags every `/v1` route `Read`,
  `Write`, `Never` or `PerCommand` from the command inventory or one table.
  The MCP `query` toolset and PAT classification share one read-only
  predicate. Nothing is refused yet. See
  [Personal Access Token Scopes](security/pat-scopes.md).
* **Personal access token scopes design (awaiting approval).** Two scopes,
  `*` and `read`; routes classified `Read`, `Write` or `Never` (command-backed
  routes from `Command::read_only()`, hand-written ones in one table); checked
  once in the auth extractor, fail-closed for unclassified routes; creation of
  `read` opens last. See [Personal Access Token Scopes](security/pat-scopes.md).
* **Public changelog.** One compact entry per completed
  user-facing feature or significant incident across every product, on
  docs.everruns.com with product, surface and significance filters, HTML,
  Markdown, RSS and search; releases link their entries and maintenance keeps
  them current. See [Public Changelog](docs/changelog.md).
* **The builder wires up triggers, catalog servers and the model.** Drafts can
  carry a GitHub trigger (finished on a prefilled form after Connect), org
  catalog MCP servers, and a pinned model when the org default has no working
  key; a described agent lands on a dry Test run. See
  [Proactive Agents in Minutes](runtime-resources/proactive-agents.md).
* **CI enforces migration ordering.** Sequential migration validation now runs
  on PRs and main and gates the required Build Check. See
  [Migrations](operations/migrations.md).
* **Cascaded voice mode.** Framework and serve voice channels can use separate
  speech-to-text and text-to-speech models, with audio passing through the
  host (in-process PCM, or serve's WebSocket). Core presents the two services
  to the voice loop as one connection; the platform server still runs
  delegated channels only. See [Voice Agents](framework/voice-agents.md).
* **Load tests use llmsim scenarios.** A `[[llmsim:<name>]]` marker per user
  message picks the turn shape, and `scripts/load-test.py` sends a weighted
  mix. See [Load Testing](operations/load-testing.md).
* **Dry run and Test run.** A `dry_run` session capability runs read-only
  tools and simulates every other call; the agent page's Test run opens a
  Playground chat with it on, and the trace marks simulated calls. See
  [Proactive Agents in Minutes](runtime-resources/proactive-agents.md).
* **Session SQL databases persist to PostgreSQL.** Each process keeps an
  in-memory SQLite cache and commits only the pages a write changed, guarded by
  a generation compare-and-set; forks copy the pages. See
  [Session SQL Database](runtime-resources/session-sqldb.md).
* **Notify me descoped; catalog hosts reachable.** Agents keep notifying
  through a catalog MCP service (Visti) instead of a built-in in-app
  capability. The seeded GitHub and Linear presets' hosts are on the system
  allowlist, and a blocked host offers the org allowlist fix. See
  [Proactive Agents in Minutes](runtime-resources/proactive-agents.md).
* **Proactive agents design (proposed).** Building the Main CI Watcher exposed
  five gaps: polling instead of CI events, no way to notify the owner, blocked
  catalog MCP hosts, unsafe test runs, and a builder that stops short of
  triggers. See [Proactive Agents in Minutes](runtime-resources/proactive-agents.md).
* **Load testing has baselines.** The local bench, local stack and hosted
  deployment layers, with October 2026 numbers to compare against, and the
  method's known gaps. See
  [Load Testing](operations/load-testing.md#load-testing-a-hosted-deployment-and-baselines).
* **Platform turns run as session actors.** The server's turn backend is now
  `ActorTurnBackend` (production and DEV_MODE): intake marks the session's
  actor runnable in the transaction that stored the input, and a worker leases
  it and runs the whole turn with core's `drive_turn`, renewing every third of
  the lease life and releasing with the input it consumed. A crashed worker's
  turn is resumed from the log by the next lease; a lost lease stops all
  writes; cancel has a single writer (the live holder, otherwise the server);
  a turn that keeps killing its worker is sealed after
  `DURABLE_NO_PROGRESS_SEAL_THRESHOLD` leases. Resolutions now write under the
  open turn's id. Migration 20261012014120 adds the inbox cursor, the fresh-turn input
  pointer and the lease count; migration 20261012014121 moves in-flight sessions onto
  actors and cancels old-path turn tasks and runs, so the cutover wants a
  recreate deploy. The worker no longer claims `process_input`, `reason` or
  `act`, and the reaper no longer sweeps stranded `turn_workflow` runs; the
  per-step code is removed in step 7. See
  [Durable Execution Engine](operations/durable-execution-engine.md#session-actors-turn-execution)
  and [Execution Backends](framework/execution-backends.md#the-platform-sessions-as-actors-on-workers).
* **Session actor writes are fenced; rolling deploys are bridged.** Every
  event a leased turn appends carries its holder and fence, and the control
  plane refuses a stale one in the insert's transaction, so a write in flight
  when the lease was lost no longer lands (TM-DOS-047). A cancel answers only
  after the holder recorded it, also inside a command transaction. A temporary
  sweep hands old-path turn tasks that a previous release creates during a
  rolling deploy to session actors (removed in step 7). See
  [Durable Execution Engine](operations/durable-execution-engine.md#session-actors-turn-execution).

## 2026-10-10

* **MCP servers show the title and icon they publish.** The catalog, connections
  list, and a person's own servers keep the operator slug and description, and
  fill a separate presentation from the server card, protected-resource
  `resource_name`, and a later handshake `serverInfo`. Icons stay on the
  server's origin. See [MCP Servers](integrations/mcp-servers.md#ui-integration)
  and TM-TOOL-062.

* **Web search design proposed.** One `web_search` capability and tool; search
  providers (free, model provider native, Brave, Parallel) chosen per agent with
  organization defaults and an Automatic order that follows the turn's model.
  See [Web Search](integrations/web-search.md).
* **`api_endpoint` channels are now `api` channels.** The server converts each
  one in place at startup: its `evr_app_` key becomes an imported agent key
  with the same hash, its sessions follow the key, and old-shaped requests get
  a `400` that points to the Agent API. The frozen handler, the
  `api_endpoint` type and the Legacy App API Keys concept are gone; TM-APIKEY
  is retired into TM-AGENTKEY. See
  [Agent Execution API](integrations/agent-execution-api.md) phase 6.
* **Slack app icons follow avatar changes.** One-click apps get `apps.icon.set`
  at create, again after install, and on every avatar change. A public API
  origin is fetched by Slack; a local one is uploaded. See
  [Agent Avatars](ui/agent-avatars.md).
* **The turn loop is host-generic; resume is a log fold.** `drive_turn` runs a
  whole turn over any `RuntimeHostAdapter` through a `TurnInbox` port, and
  `resume_plan_from_log` resumes an open (cut-off or parked-then-answered)
  turn from the log tail, so platform workers can run turns on a session lease.
  See [Execution Backends](framework/execution-backends.md#one-turn-loop-resumed-by-folding-the-log).

* **The control plane has a runnable index for session actors.** Migration
  215 adds `session_actors` (runnable marker, inbox sequence, fenced lease,
  pending cancel) and the worker link gains `LeaseActors`, `RenewActorLease`,
  `ReleaseActor` and `ReadActorJournal`, over gRPC and in-process. Nothing
  calls them yet; the worker cuts over next. See
  [Durable Execution Engine](operations/durable-execution-engine.md#session-actors-turn-execution).
* **A serve daemon can keep its data in a bucket.** `start --store
  s3://bucket/prefix` takes the bucket's lease, rebuilds the data directory
  from it, and copies every change back (databases by changed pages, other
  files whole); a daemon started elsewhere waits out a dead one's lease and
  takes over, and a daemon that was taken over is fenced out by the manifest.
  See [Serve](framework/serve.md).
* **The replayed workflow engine is gone from `everruns-durable`.** The
  `workflows` feature (`Workflow`/`Activity` traits, `WorkflowExecutor`,
  timers, child workflows, `TimeoutManager`) and its example and suites are
  removed. Nothing ran it in production, and the actor-based design retires
  it. The crate is now the task queue, signals, event log, schedules, worker
  pool and reliability toolkit that the turn driver and cluster jobs use. See
  [Durable Execution Engine](operations/durable-execution-engine.md#no-replayed-workflow-engine).
* **serve apps can require a credential; the channel verifier lives in core.**
  OIDC/JWKS, OAuth 2.0 introspection and claim requirements moved from the
  server into `everruns_core::channel_auth` (feature `channel-auth`), which the
  server's channels and serve both use. serve enforces static keys and token
  methods on its agent routes once any is configured, and stays open
  otherwise. See [Agent Execution API](integrations/agent-execution-api.md)
  and [Serve](framework/serve.md).

* **Framework sessions run as leased actors; the facade's `durable` feature is
  gone.** Every facade session's turns run on core's `ActorRunner`: in
  process, holding the session's lease while a turn runs. Leases live in
  `HostBackends::session_leases` (in memory by default, in the local SQLite
  database with `LocalConfig`), so processes sharing a data directory never
  run one session at once. `durable::Backend` and `EngineBuilder::backend`
  are removed; durability comes from the session log. See
  [Execution Backends](framework/execution-backends.md).

* **Timers are session log entries.** Local schedules record `timer.set`,
  `timer.fired` and `timer.cancelled` in their session's log, and the schedule
  runner rebuilds its index from the logs at start, so a lost or stale index
  neither drops nor repeats an occurrence. serve's app schedules record each
  occurrence and run one missed while the host was down. The never-emitted
  `schedule.triggered` type is gone. See [Runtime](foundations/runtime.md) and
  [Serve](framework/serve.md).

* **A personal connect puts the catalog server on My MCP servers.** Signing in
  to a catalog MCP server as yourself adds a user-owned row for it, once, so an
  agent with the User MCP servers capability gets every server you connected;
  migration 206 backfills existing sign-ins. Removing a server signs you out of
  it, and Settings shows one list instead of a separate sign-ins table. See
  [User MCP servers](integrations/user-mcp-servers.md#d8-a-personal-connect-to-a-catalog-server-puts-it-on-the-persons-list).

* **Budgets stop the native loop.** Each reason atom now reads the session's
  budgets first; an exhausted or paused budget ends the turn before the
  provider call with `budget_exhausted` / `budget_paused`, and the gate emits
  `budget.exhausted` / `budget.paused` (and `budget.warning` once per turn).
  Checker errors fail open. See [Budgeting](security/budgeting.md).

* **Resume follows what each tool declares.** After a process exit, a cut-off
  turn re-runs only calls that are safe to run twice (`Pure`/`Idempotent`
  tools, calls that waited on a person); every other unfinished call is
  settled as `interrupted` and the turn carries on. A turn cut off between
  steps reasons again, and serve resumes recently active sessions at boot. See
  [Serve](framework/serve.md).

* **Calls to finish as an eval number.** The platform-capability study now
  classifies every shell call as a help read, a rejected guess or a real
  command, and writes a friction report a help-tuning loop reads. A new Tools
  in Shell study measures finding hidden tools through `tools --help` and
  `tools search`, counted the same way. See
  [Command tree](execution/command-tree.md) and
  [Tools in Shell](execution/shell-code-mode.md#discovery-eval).

* **Connection, MCP grant and session secret worker operations are internal
  commands.** The eight connection-token RPCs and the four session secret
  RPCs are gone; the worker reads tokens and secrets through org-scoped
  `worker_*` commands in `user_connections`, `mcp_servers` and
  `session_storage`, shared with the in-process worker. A foreign session or
  virtual user is `NotFound`, values are never logged or kept in history, and
  `connection_resolver` now takes the org. `GetDefaultProviderCredentials`
  (per reason step, deployment-level keys) and `GetMcpServerByPrefix` (per MCP
  call) stay RPCs. See
  [Internal worker commands](foundations/domains.md#internal-worker-commands).

* **No feature flag on an existing opt-in.** A platform feature someone already has to
  turn on by adding a capability or a channel gets no feature flag. Removed
  `agent_coordination` (custom agents' `coordination`; Platform Chat still rides on
  `chat_threads`), `agent_api`, `channel_budgets`, `notifications` (the bell is always on),
  and the integration flags `ard`, `tools_in_shell` and `agentid`. Third-party
  integrations and `agent_delegation` keep their Adoption flags on purpose. Stored org
  overrides for removed names are ignored. See [Feature Flags](security/feature-flags.md).

* **Managed vs own-key spend on every generation.** `llm_generations` records the
  provider account that served each call and whether it was host-managed, so usage,
  budgets and reports can tell host-billed spend from BYOK. See
  [Usage tracking](security/usage-tracking.md#llm_generations-table-llm-analytics-projection).

* **Poppy channel.** A `poppy` channel serves the Personal Agent Protocol
  (draft 0.1) for an agent: discovery, Sessions started with the personal
  agent's own keys and DPoP-bound Session Tokens, and conversations over the
  agent. PACT's routes move to `/v1/channels/{channel_id}/a2a/pact`. See
  [Poppy Channel](integrations/poppy-channel.md).

* **Agents home graduates.** The `agents_home` flag is gone: the Agents page, New agent
  page and Channels view are the only versions, and the old registry, single-form New agent
  page and Exposures page are deleted (`/exposures` redirects). See [Agents Home](ui/agents-home.md).

* **Unused image artifact info worker operation removed.** Nothing in the
  runtime read image metadata alone, so `ImageArtifactStore::get_image_info`
  and the `GetImageArtifactInfo` RPC are gone rather than converted to an
  internal command. The image and file byte RPCs (`CreateImageArtifact`,
  `GetImageArtifact`, `ResolveImage(s)`, `ResolveFiles`) stay gRPC by design:
  they carry bytes up to 100 MiB, past an internal command's 1 MiB JSON. See
  [Internal worker commands](foundations/domains.md#internal-worker-commands).

## 2026-10-09

* **Agents home: New agent page and channel audience.** Behind `agents_home`, the
  New agent page opens on an agent builder that edits a draft (Describe it,
  From an example, Blank, Import), the channel strip shows people reached and
  fastest first reply, and an adopted guided example without a trigger shows
  as unfinished setup. See [Agents Home](ui/agents-home.md).

* **Microsoft-Decision-1.** Microsoft Foundry's decision model joins the
  decisions service on the existing MAI provider, over System One at
  Foundry's resource-root route. Tenants pick it as a decision model (model id
  = deployment name); a live smoke runs on main and in the weekly sweep. See
  [Decision Service](operations/decisions-service.md).

* **Facet iconography.** Original Intent becomes the shared Agent fallback; custom domain outlines connect navigation, search, Settings, and entity identities. Vector masters, SVG export, a development gallery, and an extension workflow preserve the design grammar. See [Facet Iconography](ui/iconography.md).

* **Org egress allowlist extensions.** A platform user can grant an org the
  right to extend the curated system allowlist; the org's admins then keep up
  to 50 validated public host patterns that widen the allowlist for that org's
  runtime egress only. The deny list still wins, lookups happen only for
  requests the policy would otherwise refuse, and answers are cached for 60
  seconds. See [System-wide Outbound Allowlist](operations/system-allowlist.md#org-extensions)
  and TM-AGENT-036.

* **Plugins: coding-agent plugin moved to everruns/plugins.** The `everruns`
  plugin for Claude Code, Codex, Cursor and Gemini CLI now lives in
  [everruns/plugins](https://github.com/everruns/plugins), which is also the
  default marketplace for every organization (migration 196 repoints existing
  rows). See [Plugins](integrations/plugins.md).

* **Explicit Communication built (phases 1 and 2, partly).** Agents have a
  `communication: direct | explicit` setting (API, agent package, Framework
  builder, web UI). Explicit agents keep assistant text as notes and talk
  through `send_message` and `no_reply`; each sent message is a
  `conversation.message` event, and every surface reads replies through one
  shared reader. Slack's per-endpoint `reply_mode`, `channel_post_message` and
  the automatic `On it.` are gone; tool-only endpoints migrated onto their
  agents. The mode is read from the agent's execution snapshot, not stored on
  the session, and ships without an Adoption flag. Reminder, `final`, inbound
  envelope and phase 3 tools are not built. See
  [Explicit Communication](integrations/explicit-communication.md).

* **Proposal: Explicit Communication.** An agent setting
  (`communication: direct | explicit`) where assistant text stays private and
  the agent talks only through `send_message` and related tools, with every
  inbound message framed by sender, surface and origin. Generalizes Slack's
  agent-controlled replies; one shared "what was said" reader ships first.
  See [Explicit Communication](integrations/explicit-communication.md).

* **Proposal: Agent Execution API.** Expose one agent to code through a new
  `api` channel at `/v1/channels/{channel_id}`: org-owned agent keys, the
  customer's own OAuth tokens (validated only), session routes only (a durable
  task API is left for its own design), and the same contract served by `serve`. The SDK becomes the agent client and
  its management clients are deprecated. Several agents per key is deferred.
  See [Agent Execution API](integrations/agent-execution-api.md).

* **Internal worker commands.** Worker operations that are neither hot nor
  streaming become internal domain commands (`/internal/` path, off every
  public surface, internal caller only), served to gRPC and in-process workers
  through one store in `everruns_worker::internal_commands`. Session schedules
  moved first and their five RPCs are gone. See
  [Internal worker commands](foundations/domains.md#internal-worker-commands).

* **Session resource registry as internal worker commands.** The four
  registry RPCs became internal `worker_*_session_resource(s)` commands and
  are gone. The worker's registry is now built per org, and every call checks
  that the session belongs to that org; the RPCs took the session alone. See
  [Internal worker commands](foundations/domains.md#internal-worker-commands).

* **Leased resources as internal worker commands.** The tool-side upsert,
  release, and list RPCs became internal `worker_*_leased_resource(s)`
  commands and are gone; the store is built per org and checks the session
  belongs to it (the RPCs took the session alone). The cross-org cleanup
  sweeper keeps its claim and mark RPCs. See
  [Internal worker commands](foundations/domains.md#internal-worker-commands).

* **Session storage values as internal worker commands.** The five key/value
  RPCs (set, get, take, delete, list keys) became internal
  `worker_*_session_storage_value` / `worker_list_session_storage_keys`
  commands and are gone; each checks the session belongs to the worker's org
  (the RPCs took the session alone). Secrets keep their RPCs for now. The
  cross-org storage store went with them: the cleanup sweeper's claims and the
  reaper's orphan scan now carry each item's org, and they use that org's
  store. See
  [Internal worker commands](foundations/domains.md#internal-worker-commands).

* **Session tasks as internal worker commands.** The seven task registry
  RPCs (create, update, get, list, request cancel, record and list messages)
  became internal `worker_*_session_task(s)` /
  `worker_*_session_task_message(s)` commands and are gone, with the EVE-642
  native-proto task payloads and their conversions. The registry is built per
  org (`session_task_registry(org_id)`) and checks the session belongs to it;
  the RPCs took the session alone. The reaper reconciles each orphan through
  the registry of the org its scan reports; its scan and prune RPCs stay. See
  [Internal worker commands](foundations/domains.md#internal-worker-commands).

* **Voice in the Framework and serve (phase 2).** `everruns::voice` (feature
  `voice`) puts a voice channel in front of any session, on the same core
  voice loop as the platform; serve's `voice` feature gives every top-level
  agent browser calls, a test page and a `[voice]` section in `serve.toml`.
  See [Voice Agents](framework/voice-agents.md).

* **Voice channels (phase 1).** The platform server has a `voice` channel type
  and runs calls on the shared core voice loop: streamed speech, fillers and
  barge-in, with the agent writing every answer. The `voice` flag moves to
  Adoption. Session-only client-secret and attach routes are gone. See
  [Voice Channels on the Platform Server](operations/voice.md).

* **Agents home.** Behind the `agents_home` flag, the Agents page shows each
  agent's current load, 24-hour runs, channels and setup problems, and a
  Channels view replaces the Exposures page. See [Agents Home](ui/agents-home.md).

* **Integration-catalog retired.** The complete 0.45.0 crate release was verified
  before source removal, including the deprecated forwarding package's archive
  and provenance. The 0.46 publish set drops to 21 crates. Hosted integration
  composition stays in capabilities with the same registration API and gates;
  see [Hosted Integration Composition](foundations/architecture.md#hosted-integration-composition).

* **Proposed: Voice Agents.** Voice is a channel type, so one agent can be
  exposed over text and voice at once. One voice loop in core (delegated
  default, plus cascaded and native modes) serves the Framework, serve and the
  platform server; realtime, speech-to-text and text-to-speech become provider
  services, OpenAI first. Phone is a follow-up transport on the same channel. See
  [Voice Agents](framework/voice-agents.md).

* **Server specs moved into the knowledge bundle.** `crates/server/specs/` is gone:
  [Slack Bot Integration](integrations/slack-integration.md),
  [User Connections](integrations/user-connections.md),
  [Virtual Users API](runtime-resources/virtual-users-api.md) and
  [Caching and Distributed Rate Limiting](operations/cache.md) are now concepts
  here, so design intent has one home.

## 2026-10-08

* **Accepted: Tools in Shell.** A `tools_in_shell` capability will expose
  every tool an agent has as a `tools` command in the Bashkit shell (JSON in,
  JSON out, `tools search` and `--help` for discovery), including MCP servers
  loaded on demand. Risky calls stop the script and report what happened, so
  the agent writes a new one; it replaces tool search (an agent check flags
  both together). Saved scripts are agent-owned tools, and triggers run them
  without a model.
  See [Tools in Shell](execution/shell-code-mode.md).

## 2026-10-07

* **The org MCP catalog moved to Settings > Organization > MCP catalog.** The
  main-navigation MCP entry is gone; the Settings entry shows only to people
  who manage MCP servers, old `/mcp-servers` URLs redirect, and the personal
  MCP sign-ins list moved to My agent experience. See
  [User MCP servers](integrations/user-mcp-servers.md#plan) step 8.

* **One session record for MCP servers added mid-conversation.** ARD
  attachments and servers a person adds "for this chat only" (`user_mcp` add
  with `scope: "chat"`) write the same `session_mcp:<name>` record, folded into
  session `mcpServers` from the next turn; removing it drops the tools. Every
  turn-context and MCP prefix path now folds it, which also makes ARD MCP
  attachments work on the in-process worker. See
  [User MCP servers](integrations/user-mcp-servers.md#plan) step 7b.

* **MCP servers can load their tools on demand.** A server marked `deferred`
  is not listed at turn start (no `tools/list`); the model sees one
  placeholder line per server and reveals it through `tool_search` (or by
  calling the placeholder), after which the session lists it through the
  ordinary discovery and tool cache from the next step on. A person's own
  servers are always deferred; agent attachments opt in. See
  [User MCP servers](integrations/user-mcp-servers.md#plan) step 7a and
  [tool search](execution/tool-search.md).

* **Agent MCP servers can opt out of in-chat Connect cards.** An attachment
  with `connectInChat: never` reports a missing sign-in as a tool error naming
  the server and its settings link instead of pausing the turn on a card, and
  `connect_mcp_server` returns that link too. `ask` stays the default. See
  [User MCP servers](integrations/user-mcp-servers.md#plan) step 6 and
  [agent MCP attachments](integrations/agent-mcp-attachments.md) D2.

* **Agent MCP servers can act as the user with the agent as a fallback.**
  `user_or_service` uses the person's own grant when they have one and the
  agent's otherwise; unattended runs always use the agent's, and every MCP
  call records which one it used. Catalog presets can take the agent's
  credential from a host-pinned connection, and the seeded GitHub preset uses
  the agent's GitHub App. Agents with a server acting as the person get
  `connect_mcp_server` on its own. See
  [User MCP servers](integrations/user-mcp-servers.md#plan) step 5,
  [agent MCP attachments](integrations/agent-mcp-attachments.md) D2 and
  TM-TOOL-059.

* **Agents can finish other apps' AgentID sign-ins.** The experimental
  `agentid` capability's `agentid_authorize` tool approves an app's AgentID
  waiting page with the agent's own AgentMail inbox, read only from the
  agent's service account (TM-TOOL-058). See
  [AgentID](integrations/agentid.md#outbound-authorize-helper).

* **An organization can answer its own system decisions.** The org setting
  `system_decisions` (`deployment` by default, or `organization`) picks who
  answers guardrail `jev` checks and the Slack relevance check. With
  `organization` they run on the org's default decision model through the Jev
  path; a missing or failing model fails open or stays silent and never falls
  back to deployment keys. Slack messages that would start a session are
  decided session-less and logged, not budgeted (TM-LLM-049). See
  [Decisions Service](operations/decisions-service.md#organization-choice-for-deployment-owned-checks).

* **Change reasons and manager context are recorded as built.** The phased
  design became a specification of the final state: reasons on every surface,
  entity history with revisions, restore and secret markers, manager-only
  context, the atomic write with after-commit effects and its opt-outs, agent
  versions retired into history, and the `⋯` menu, with the limits that remain.
  See [Change Reasons and Manager Context](execution/change-reasons-and-manager-context.md).

* **OpenAI's GPT-6 Luna is a tenant decision model.** An OpenAI provider
  now offers `gpt-6-luna-decisions` in its catalog, so an organization can
  pick it as its decision default or bind it to the Jev capability. It runs on
  the Decisions API through the same egress, budget and usage path as Jev. See
  [Decisions Service](operations/decisions-service.md#decision-drivers).

* **Decision-driver selectors take the utility prefix.** `DECISIONS_DRIVER`
  and `DECISIONS_MODEL` became `UTILITY_DECISION_DRIVER` and
  `UTILITY_DECISION_MODEL`, next to `UTILITY_LLM_MODEL`: both pick what the
  deployment's own utility checks call, not what tenants call. The old names
  stop startup with the new one. See
  [Decisions Service](operations/decisions-service.md#deployment-authority).

## 2026-10-06

* **Agent removal cleans up managed Slack apps.** Channel deletion and Agent
  archive/delete remove managed apps with durable progress and installation
  serialization. Confirmations explain removal, reinstallation after restore,
  and the manual-app limit. See [Slack One-Click Install](integrations/slack-one-click-install.md).

* **OpenAI's Decisions API driver leaves preview.** The API reached public
  beta with a published reference, and our key is enabled. The guessed wire
  shape was replaced by the real one (one call carries every question;
  predicate, choice and score are native and calibrated; refusals fail the
  request), the `DECISIONS_OPENAI_PREVIEW` opt-in is gone, and a live smoke
  runs in CI. It stays non-default: `DECISIONS_DRIVER=openai` selects it. See
  [Decisions Service](operations/decisions-service.md#decision-drivers).

* **Agent versions retired.** Entity history replaces them: migration 184
  copies every version into the agent's history as a revision (reason from
  its summary, `system` actor) in one created_at-ordered timeline, records
  `agent_revision` on sessions, and drops the pins on channels, triggers,
  apps and participants, `default_version_id`, `forked_from_version_id` and
  the table. Version commands, the `agent_versions` flag, the version UI and
  the Agent Versions concept are gone; fork lineage stays. See
  [Change Reasons and Manager Context](execution/change-reasons-and-manager-context.md#runtime-binding-without-versions).

* **Cut-off tool calls never run, and the turn decides what next.** OpenAI
  Responses and Bedrock drop a call whose arguments never finished or do not
  parse instead of running it with `{}`, like the other drivers. A generation
  that lost calls to the output limit goes through the `output_truncation`
  policy: `continue` (default) tells the model and retries up to twice in a
  row, `fail` ends the turn, `off` keeps the old behaviour. `llm.generation`
  records `truncation_gate`. See
  [Capabilities](execution/capabilities.md#outputtruncation) and
  [Observability Providers](operations/observability.md#llm-edge-case-telemetry).

* **Decision: user MCP servers.** Virtual users own MCP servers, agents opt
  in to use or manage them through a `user_mcp` capability, and agent servers
  gain a `user_or_service` auth mode. Accepted, implementation in progress.
  See [User MCP servers](integrations/user-mcp-servers.md).

* **No database-utilities crate.** The embedded SQLite wrapper left
  `everruns-durable` for the `everruns` facade (`everruns::sqlite`, behind
  `local`), so the facade's `local` feature and the serve hosts no longer
  compile the durable engine. A short-lived `everruns-db` leaf crate was
  removed before release: the project keeps the crate count down, and copying
  small utility code beats a new published crate. `UpdateField` is back in
  durable, and server storage uses it from there. The facade joins the database-driver guard's owners,
  and durable again has no `everruns-*` dependency. See
  [Crate Layout](project/crate-layout.md#only-the-server-durable-and-the-facade-touch-a-database).

* **One turn entry point for server and framework.** The server's
  `AgentRunner` shim is gone: the server persists input, then starts,
  continues and cancels turns through `TurnBackend` on `DurableRunner`, as the
  facade does. The doc-hidden `TurnInput::Persisted` gave way to two documented
  inputs every backend serves, `StoredMessage` (with an optional `TurnScope` on
  the request) and `RecordedToolResults`, so a framework host that records
  input through its own store uses the same path. See
  [Execution Backends](framework/execution-backends.md).
* **LLM edge cases are measured before they are fixed.** Drivers report the
  provider's raw stop reason (Bedrock now normalizes `max_tokens` to `length`)
  and count tool calls discarded or run from a truncated response;
  `llm.generation`, `turn.completed`, OTel, Braintrust and Prometheus carry
  them, and overflow classifier gaps and retry exhaustion are logged. See
  [Observability Providers](operations/observability.md#llm-edge-case-telemetry).

* **AG-UI streams the todo list as shared state.** The shared projector sends
  the agent's `write_todos` list as `STATE_SNAPSHOT`, then `STATE_DELTA`
  patches, and opens a run on a session that has one with its snapshot.
  Server endpoints opt in with `state_visible` (default off, off for Public
  Chat); client `state` is still not read. See
  [AG-UI Channel](integrations/ag-ui.md#shared-state).
* **One store trait for turns.** durable-engine's runner store
  (`DurableStoreBackend`) and task store (`TaskStore`) merged into
  `TurnStore`, which every `everruns-durable` store gets by a blanket impl and
  the worker implements for its gRPC client; the `DurableExecution` newtype is
  gone and turn steps checkpoint `TurnExecution` directly. See
  [Execution Backends](framework/execution-backends.md).

* **Durable tasks have named queues.** `ActivityOptions::queue` (the
  `durable_task_queue.queue` column, server migration 178) names the queue a
  task goes to, and a claim takes one queue's tasks only. A PostgreSQL
  `DurableBackend` routes its sessions' steps through a queue of its own
  instead of tagging their activity type. See
  [Execution Backends](framework/execution-backends.md).

## 2026-10-05

* **The generic workflow engine is an opt-out feature.** `everruns-durable`'s
  `Workflow`/`Activity` traits, `WorkflowExecutor`, `WorkerPool` and
  `TimeoutManager` sit behind the experimental `workflows` feature, on by
  default for crates.io users and off for every workspace crate, none of which
  runs it. `examples/order_pipeline.rs` is its isolated consumer and runs in
  CI. See [Durable Execution Engine](operations/durable-execution-engine.md#workflow-engine-feature).

* **Maintenance sweeps run once per cluster.** Blob GC, event and Sandbox
  history retention and the Memory and Knowledge index source syncs moved from per-replica
  interval loops to durable `@every` schedules served by a server-side job
  pool. See [Scheduled Tasks](operations/scheduled-tasks.md#cluster-once-maintenance-jobs).

* **Stale-task reaping and schedule bootstrap moved into durable.** The
  reclaim loop and dead/sealed-task terminalization the server ran inline
  are now `everruns_durable::maintenance`, with a `ReapHandler` for the turn
  lifecycle, and system schedules are declared once through
  `ensure_schedule`, which also accepts fixed `@every` periods. See
  [Durable Execution Engine](operations/durable-execution-engine.md#stale-task-reaping)
  and [Scheduled Tasks](operations/scheduled-tasks.md#system-schedules).

* **Modal sandboxes, in a new everruns-integrations crate.** The `modal`
  capability runs agent code in Modal VM sandboxes (own kernel) or gVisor
  containers over Modal's gRPC API, with files, snapshots and tunnels.
  It is the first module of `everruns-integrations`, which folds vendor
  integrations behind per-vendor features like `everruns-drivers`.
  Experimental (dev grade only). See [Modal Sandboxes](integrations/modal.md).

* **Durability concepts point at the durable-engine crate.** Turn-driver
  ownership (`DurableExecution`, `TurnTaskDriver`, turn conventions) is
  recorded in `everruns-durable-engine` rather than the worker, the crate is
  recorded as published, the durable schema's hash-marker skip and `connect`
  are noted, and the crate dependency graph shows durable-engine between the
  worker or facade and the generic engine. See
  [Durable Execution Engine](operations/durable-execution-engine.md) and
  [Execution Backends](framework/execution-backends.md).

* **Durable PostgreSQL tests run in CI and cannot skip there.** The durable
  shard now runs durable-engine's PostgreSQL backend tests and the facade's
  backend conformance suite against its database, with
  `EVERRUNS_REQUIRE_POSTGRES_TESTS` turning a missing `DATABASE_URL` into a
  failure. Before, both skipped in every CI job. See
  [Execution Backends](framework/execution-backends.md#success-bars).

* **Turns use no circuit breaker.** Corrected the provider rate-limiting
  dismissal, which claimed the durable worker wrapped reason with
  `DistributedCircuitBreaker`. Breakers exist in `everruns-durable` and the
  server exposes them over gRPC and the admin API, but no turn step uses
  them; provider failures are absorbed only by per-call retry in the drivers.
  The worker's unused breaker client methods were removed. See
  [Dismissed Options](project/dismissed-options.md#process-level-llm-provider-rate-limiting-eve-7).

* **Proposed: one entity actions menu.** Every entity page gets one header
  overflow menu with fixed groups (entity actions, Record, Lifecycle) for
  secondary functions such as History and Manager notes. See
  [Entity Actions Menu](ui/entity-actions-menu.md).

* **Proposed: entity history replaces agent versions.** Every change stores a
  secret-free snapshot (secrets as keyed fingerprints), any point can be
  restored, and public versions, semver and pinning are retired. See
  [Change Reasons and Manager Context](execution/change-reasons-and-manager-context.md).

* **The durable framework backend runs on PostgreSQL.**
  `durable::Backend::postgres(store)` runs facade turns on a shared
  `everruns-durable` PostgreSQL store. Each backend instance claims only the
  steps it routed to itself (its own key in the activity type, no schema
  change), since a step needs a runtime only the attaching engine has; a
  session attached again ends the workflow a gone process left running for it,
  and an interrupted turn continues from the session log as on every backend.
  The conformance suite passes on it with `DATABASE_URL` set. See
  [Execution Backends](framework/execution-backends.md#postgresql).

* **Durable turn tickets wake on completion.** A `DurableRunner` ticket over
  the memory store waits on a workflow-end signal the store fires at every
  terminal status write, with a 1 s poll as the fallback, instead of a 50 ms
  poll: a facade durable turn's single-session p50 drops from ~52 ms to
  2.3 ms text and 5.7 ms tool (in process: 2.0 and 5.0). PostgreSQL tickets
  still poll. See
  [Execution Backends](framework/execution-backends.md#benchmark).

* **Turn backend benchmark.** `crates/everruns/benches/turn_backends.rs`
  measures per-turn latency and throughput of the in-process and the durable
  memory backend with llmsim at zero model latency; the facade CI job runs its
  smoke. The 50 ms ticket poll is the durable backend's single-session
  latency (~52 ms p50 against ~2 ms in process; ~1.7 ms of real overhead with
  the poll at 1 ms). See
  [Execution Backends](framework/execution-backends.md#benchmark).

* **Lua code-mode calls pass the target tool's policy.** `tools.<name>(...)`
  runs the act phase's pre-tool chain and the target's schema as the nested
  tool before running it, and the post-tool hooks on its result, and refuses
  without the turn's policy. See Lua Execution (retired) and
  [Threat Model](security/threat-model.md) TM-LUA-009.

* **Proposed: change reasons and manager context.** Every mutating command
  takes a `reason` from any surface, recorded by `Command::run` in a generic
  entity history; every managed entity can carry manager-only notes its own
  runtime never sees. Design, contracts and test plan in
  [Change Reasons and Manager Context](execution/change-reasons-and-manager-context.md).

* **The durable backend continues parked and interrupted turns.** Facade
  sessions on `durable::Backend` now resume turns parked on client-side tool
  calls and turns a process exit cut off mid-act, with in-process semantics
  and results, and see parked calls as in process. The cross-backend
  conformance suite (`crates/everruns/tests/backend_conformance/`) replaces
  the parity tests and passes on both backends; `TurnBackend` still has no
  `recover()`. See [Execution Backends](framework/execution-backends.md).

* **Facade sessions can run on the durable backend.** The `everruns`
  `durable` feature (opt-in, experimental) adds `durable::Backend`, selected on
  the engine builder: turn steps run as queued, checkpointed tasks on an
  in-memory store, driven by in-process workers over the session's runtime,
  with in-process steering and cancellation semantics. PostgreSQL waits on
  session routing across processes. See
  [Execution Backends](framework/execution-backends.md).

* **Integrations ship against contracts alone.** The runtime SPI (capability,
  tool, tool context, session, message, event) moved from core into
  `everruns_contracts::runtime` behind a `runtime` feature; core re-exports each
  module at its old path. The provider isolation guard now rejects a normal or
  build edge from any integration to core. See [Crate Layout](project/crate-layout.md).

* **The durable backend is a published crate.** `everruns-durable-engine`
  (`DurableRunner` as an experimental `TurnBackend`, `TurnTaskDriver`, the
  in-memory and Postgres-direct stores) joins the crates.io publish set; the
  worker keeps the gRPC transport. See
  [Crate Layout](project/crate-layout.md) and
  [Execution Backends](framework/execution-backends.md).

* **Turns run through one execution backend seam.** Core's host defines the
  experimental `TurnBackend`; the facade session actor runs every turn through
  its in-process default with no behavior change. `everruns-durable-engine` is
  planned as the published durable backend, keeping queue plus per-step
  checkpoint rather than `Workflow` replay. See
  [Execution Backends](framework/execution-backends.md),
  [Crate Layout](project/crate-layout.md) and
  [Dismissed Options](project/dismissed-options.md).

## 2026-10-04

* **Sandbox Template is the hosted configuration resource.** A Sandbox Template
  has immutable revisions; an Agent version owns `sandbox_policy`; a Session
  pins one resolved primary Sandbox that can replace physical provider compute.
  Framework `Environment` remains an internal execution context, not a hosted
  product resource. Legacy Environment routes, keys, and ID prefixes are
  input-only compatibility aliases. See [Sandbox Platform Architecture](harnesses/sandbox-abstraction.md)
  and [Sandbox Templates](harnesses/sandbox-templates.md).

* **Decision models share provider authentication.** Direct TypeSafe and OpenRouter use the same neutral System One contract. Tenant models retain service/profile identity, support an explicit decision default, and bind Jev through host credential, egress, budget and usage boundaries. Utility guardrails remain deployment-owned. See [Decision Service](operations/decisions-service.md).

* **Sandbox platform proposal separates configuration, primary execution, and
  fleets.** Sandbox Template is reusable versioned configuration; a Session owns at
  most one recoverable primary Sandbox over a durable Workspace; agent-managed
  Sandboxes are explicit resources. Harnesses may seal execution, with Bashkit
  Worker as the fixed Bashkit child of Worker. See
  [Sandbox Platform Architecture](harnesses/sandbox-abstraction.md).

* **Browserless browsers have no network of their own.** Pages run in a context
  with a dead proxy and Everruns performs every request they make, so redirects
  and DNS answers to private, loopback, link-local, or metadata addresses are
  refused per hop. Stateless tools use one-shot CDP browsers; REST is only a
  fallback for Browserless cloud tokens without CDP. See
  [Threat Model](security/threat-model.md) TM-TOOL-056.

* **Background runs pass the target tool's policy.** `spawn_background` puts its
  target call through the act phase's pre-tool chain and the target's schema
  before scheduling or starting it, runs only the authorized arguments, and runs
  the post-tool hooks on the result before it is persisted or signalled. See
  [Tool Execution](execution/tool-execution.md) and
  [Threat Model](security/threat-model.md) TM-TOOL-055.

* **MCP server card version is the platform release.** The card's `version` and
  `serverInfo.version`, and the server info on `initialize` and `server/discover`,
  are the running package version. A release tag updates them; they are not a
  separately edited string. See [MCP](integrations/mcp.md).

* **Client-side tools pass server pre-tool policy.** Approval, guardrail, and
  user hooks run before a client execution request, including mixed batches. A
  denial is a tool result and is absent from the request; an allowed call keeps
  the hook's arguments. See [Client-Side Tools](execution/client-side-tools.md)
  and [Threat Model](security/threat-model.md) TM-CLIENT-005.

* **Browserless tools honor the session network ACL.** Screenshot, content, scrape,
  interact, navigate, and persistent browsers reject hosts the session excludes,
  including redirects and discovered requests on transports that can pause them.
  See [Threat Model](security/threat-model.md) TM-TOOL-053.

* **Portable agents share one contract.** File/folder/ZIP loading, legacy Markdown,
  validation and semantic diffs reuse one codec across Platform and Framework
  hosts. See [Portable Agent Packages](runtime-resources/agent-packages.md).

* **Playground list is dense rows.** The library groups the current page by day,
  agent, or none, filters by agent, and opens a chat from the row. Agent and
  virtual-user chips still link to their pages. See
  [Information Architecture](ui/information-architecture.md).

## 2026-10-03

* **Agent testing belongs to Playground.** The Agent masthead opens Playground setup with the
  Agent preselected; personal Chats remain bound to the managed Platform Chat Agent and its fixed
  runtime. Playground owns Agent, harness, virtual-user, and Environment selection. See
  [Agent Page](ui/agent-page.md) and [Sandbox Templates](harnesses/sandbox-templates.md).

* **Hosted feature enrolment names and defaults.** Internal features require
  platform enrolment; adoption remains organisation opt-in. The seven features
  already offered for SaaS opt-in now use adoption defaults, preserving that
  behavior without enabling every organisation. See [Feature Flags](security/feature-flags.md).

* **Paid CI coverage follows provider/model changes and a nightly sweep.**
  Ordinary Rust merges retain llmsim workflows without provider credentials.
  Scheduled and manual live coverage still runs only trusted main-branch code.
  See [Threat Model](security/threat-model.md) TM-CI-001 through TM-CI-003.

* **Actionable health issues.** Add persistent Slack permission and credential
  issues, existing notification delivery, contextual warnings, guided reconnect
  and verified recovery for existing installations. See
  [Actionable Health Issues](operations/health-issues.md).

* **Agent page tabs stay in the address.** Switching Agent, Preview,
  Integrations, Stats, or Sessions writes `?tab=` (the Agent tab omits it), so
  a refresh or a shared link reopens the same tab. See
  [Agent Page](ui/agent-page.md).

* **Feature rollout grades.** Per-feature grades now own deployment availability,
  organisation defaults, and tenant versus platform configuration authority.
  Environment overrides select grades; explicit false organisation overrides
  preserve production opt-outs. See [Feature Flags](security/feature-flags.md).

* **Personal ChatGPT plan drivers.** Shared OAuth, Responses transport, and
  legacy Codex drivers live in `everruns-drivers`; host adapters supply storage
  and browser navigation. Self-hosted account connections require deployment
  enablement plus org opt-in and exact personal runtime ownership. See
  [Providers](foundations/providers.md#personal-chatgpt-plan-connections).

* **Session storage reads require session view.** Listing key/value entries
  or secret names now evaluates `SESSION_VIEW` before the store is read, so a
  same-org caller a custom resolver denies cannot see plaintext values or
  secret names (EVE-1180). Writes stay on `SESSION_MANAGE`. See
  [Threat Model](security/threat-model.md) TM-AUTHZ-023.

* **Image provider egress.** `gpt_image_gen` sends generation and edit
  requests through the host egress boundary with DNS pinning, the session
  network ACL, and no redirects, so an org-configured base URL cannot reach
  internal addresses or carry the provider key to another origin (EVE-1174).
  See [Capabilities](execution/capabilities.md) and TM-LLM-047.
* **Untrusted host shell no longer trusts a program name.** `rg --pre` and the
  other options that start a program ask for approval, including when
  containment is already `danger-full-access`. `git status` asks unless the
  command disables repository fsmonitor and hooks. See
  [Threat Model](security/threat-model.md) TM-BASH-028.

* **A2A outbound SSRF hardening.** External A2A delegation DNS-pins discovery
  and every AgentCard interface URL, disables redirects, keeps the merged
  network ACL, and rejects `allow_local_urls` outside `DEPLOYMENT_GRADE=dev`
  (EVE-1173). See [A2A Capability](integrations/a2a-capability.md) and
  TM-AGENT-024.

* **Anonymous PAT mode transition closed.** Leaving `AUTH_MODE=none` revokes
  PATs owned by the seeded anonymous admin, and PAT validation rejects that
  identity even if a stale row remains (EVE-1153). See
  [Authentication](security/authentication.md) and TM-AUTH-032.

* **Sandbox secret forgery closed.** Capability-owned sandbox secret prefixes
  (`container_sandbox:`, `daytona_sandbox:`, `e2b_sandbox:`, `deno_sandbox:`,
  `sprites_sprite:`) are reserved from user-facing `secret_store`, and
  container-sandbox tools re-inspect Docker `managed-by`/`session` labels
  before every op that uses a stored ID (EVE-1151). See
  Container Sandbox (retired) and
  TM-SANDBOX-004.

* **Time-annotation echo cleanup.** `message_metadata` also strips echoed
  `<facts>` blocks and whole-message degenerate `time <junk>` lines from
  assistant text, and ReasonAtom applies the same filters to `reason.item`
  summaries so the work log does not show annotation junk. See
  [Capabilities](execution/capabilities.md#messagemetadata).

* **Crate layout target.** Published crates go from 52 to about 37 in seven
  release-sized steps: `everruns-contracts` absorbs provider, capability, and
  model profiles plus platform's extension traits; `everruns-platform` splits
  into `everruns-capabilities` and server-owned records; engine, host,
  builtins, MCP, and AG-UI fold into core behind features; the worker gets a
  private `everruns-durable-engine`. Only the server and durable open a
  database. See [Crate Layout](project/crate-layout.md).

## 2026-10-02

* **Platform Chat replaces its preview and legacy implementation.** The shell,
  docs, and durable-memory composition is the canonical chat surface for every
  org, without an opt-in flag. Reconciliation preserves canonical IDs, moves
  preview bindings, and retires the preview; resumed chats restore docs and
  shared memory. See [Platform Chat](harnesses/platform-chat.md).

* **Seeded Agents API sessions.** A turn that creates an OpenAI Agents API
  provider session after one was replaced, released, or lost sends a bounded
  transcript of the earlier turns (user and assistant text, completed tool
  call/result pairs; newest 200 entries, 32 KiB) as a fenced user message ahead
  of its input, since create `input` takes user-role messages only (verified
  live). See OpenAI Agents API Runtime;
  TM-LLM-046.

* **Agents API live conformance passed.** With the OpenAI organization funded,
  `live_conformance_one_client_function_and_one_allowed_mcp_tool` completed a
  turn with one client function and one allowed MCP tool (EVE-1144). See
  OpenAI Agents API Runtime.

* **Memory model moves into knowledge.** The design note on how the
  per-session Workspace and the durable org Memory tiers relate left the public docs Advanced group
  and is now [Memory Model](runtime-resources/memory.md). The user-facing
  part stays in the docs Memory Scopes page.

* **Parked approvals and questions survive a restart.** A turn waiting on a
  person blocks inside its act, so a killed process leaves it in the log
  without an end. `Session::interrupted_turn` reports such a turn from the
  log, and `Session::resume_interrupted_turn` runs its unfinished calls again
  in the same turn, which asks again under the same tool call ids. serve
  resumes it when a session comes back, only when every unfinished call waits
  on a person, so an ungated tool is never re-run. See
  [serve](framework/serve.md) and [AG-UI Channel](integrations/ag-ui.md).

* **`everruns-durable` is a generic engine.** It no longer depends on any
  `everruns-*` crate or knows about agents and turns. `DurableExecution` and
  the turn conventions (`user_message` signal, idempotent waiting-turn
  resolution tasks) moved to the worker; the store's new-run claim is
  `EventLog::try_start_new_run`; dedupe is the generic
  `ActivityOptions::dedupe_by_activity_id`. Wire strings, SQL effects and task
  ids are unchanged. See
  [Durable Execution Engine](operations/durable-execution-engine.md).
* **`everruns-durable` joins the crates.io publish set.** The crate ships its
  own idempotent PostgreSQL schema, applied by
  `PostgresWorkflowEventStore::migrate`, so it no longer depends on the server
  migrations to be usable; a CI drift test keeps the two identical for the
  durable tables. Bench support moved behind a `bench` feature. See
  [Durable Execution Engine](operations/durable-execution-engine.md#persistence).
* **Ready-made AG-UI route.** The facade's `ag-ui-axum` feature adds
  `everruns::ag_ui::AgUiHandler`: a required pluggable authorizer
  (`StaticToken`, `Unauthenticated`, closures), thread resolution through
  `AgUiThreads` scoped to the caller, and SSE with the server's framing and
  15-second keepalive; serve frames its route with the shared
  `sse_response`. See [AG-UI Channel](integrations/ag-ui.md#framework) and
  TM-AUTH-030.
* **AG-UI threads in the framework.** `everruns::ag_ui::AgUiThreads` maps
  `threadId` to a session through a pluggable `ThreadStore` (in-memory, or
  SQLite behind `local`), so a host keeps a thread across restarts, and a
  thread's first run seeds the client's earlier user and assistant messages
  as history (`AgUiOptions::seed_history`, also used by serve). See
  [AG-UI Channel](integrations/ag-ui.md#framework); TM-TENANT-017 and
  TM-DOS-045.
* **Opt-in Responses WebSocket transport.** The OpenAI driver can stream a
  call over OpenAI's Responses WebSocket mode (`openai/websocket` driver
  option, or `OpenAIChatDriver::with_websocket_transport`) on `api.openai.com`,
  reusing one socket across the turns of a tool loop and falling back to SSE
  when the socket fails before the first event. SSE stays the default. The wire
  contract, including what was inferred from the official SDK, is pinned in
  [OpenAI Responses WebSocket Transport](foundations/openai-responses-websocket.md);
  threat-model entry TM-LLM-045.
* **PR Reviewer and Security Scanner templates.** Two agent examples carry a
  guided setup (connect the agent's GitHub App, pick a repository, choose
  settings, create the trigger) on the existing import path. The `github`
  capability gains `submit_github_pull_request_review` (inline comments,
  cannot approve, deterministic repeat suppression), `upsert_github_issue`
  (fingerprint-keyed findings) and the opt-in `create_github_pull_request`,
  with `allow_pull_requests` and `private_issues_only` settings the tools
  enforce. See [GitHub review and security agent
  templates](integrations/github-agent-templates.md) and TM-GHAPP-008 to 011.

## 2026-10-01

* **Everruns agents can delegate to external AG-UI agents.** The
  `ag_ui_delegation` capability (behind `everruns-platform`'s `ag-ui` feature,
  on in the product build) adds `spawn_agent` target `external_ag_ui` for agents
  listed in its config. Each delegation is an `external_ag_ui` session task: a
  remote interrupt parks it in `awaiting_input`, `message_task` answers with a
  resuming run, `cancel_task` closes the stream, and a stream lost with its
  worker fails as orphaned. Recorded in
  [AG-UI Capability](integrations/ag-ui-capability.md), threat-model entries
  TM-AGENT-030 to TM-AGENT-032.
* **Everruns can consume AG-UI streams.** `everruns-ag-ui` gained a consumer
  pipeline (1.0 processing model, sequencing rules, chunk expansion, result
  assembly, the resume coverage rule) and an HTTP/SSE client behind the
  `client` feature, held to upstream's client conformance corpus. Recorded in
  [AG-UI Channel](integrations/ag-ui.md#consumer-rules).
* **AG-UI subagents, run metadata and capabilities.** With `subagents_visible`
  (default off) subagent tasks stream as `SUBAGENT_*` keyed by task id, their
  posted text and summary attributed by `subagentRunId`; segments still open
  when a run ends close as `suspended`. Run events carry `metadata.everruns`
  (turn, model with usage, session id for identified callers), and
  `GET /v1/e/{endpoint_id}/ag-ui/capabilities` serves a 1.0
  `AgentCapabilities` derived from the endpoint config. Recorded in
  [AG-UI Channel](integrations/ag-ui.md#subagents) and threat-model entry
  TM-API-026.
* **serve speaks AG-UI.** `serve`'s `ag-ui` feature mounts
  `POST /v1/e/{agent}/ag-ui`, the server's channel route shape, as a thin layer
  over `Session::ag_ui_with`. The facade gained `InterruptSource`, so serve's
  existing parked approvals and questions become interrupts and either API
  answers them; `examples/serve/ag-ui` drives it with `@ag-ui/client`. See
  [AG-UI Channel](integrations/ag-ui.md#serve).
* **The framework serves AG-UI.** The `everruns` facade's `ag-ui` feature
  answers an AG-UI 1.0 request from any session with the shared projection,
  and an in-memory `InterruptGate` turns in-process `ask_user` and approval
  waits into interrupts that `RunAgentInput.resume` answers. See
  [AG-UI Channel](integrations/ag-ui.md#framework).
* **AG-UI frontend tools.** `RunAgentInput.tools` become the session's
  client-side tools; a parked call to one streams to the consumer and ends the
  run in success with `pendingToolCallIds`, and the next run's trailing `tool`
  messages resume the turn. Recorded in
  [AG-UI Channel](integrations/ag-ui.md#frontend-tools), threat-model entry
  TM-DOS-044 and the updated TM-LLM-020.
* **Agents can wake on MCP events (EVE-1121, inbound half).** An `mcp_event`
  trigger subscribes, through MCP Events, to an event on one of the agent's own
  MCP servers with that attachment's credential, and keeps the subscription in
  step with the trigger: a fresh encrypted secret on create, enable and change,
  a periodic refresh before `refreshBefore`, unsubscribe on disable and delete.
  Signed deliveries to `/v1/e/{ingress_id}/mcp-events` feed the shared trigger
  event pipeline; anything not live answers `410`. Behind `mcp_events`.
  TM-TRIGGER-005. See [MCP Events](integrations/mcp-events.md#inbound-mcp-event-triggers).
* **Computer use phase 2 (EVE-1133).** [Computer use](execution/computer-use.md)
  now swaps the `computer` function tool for OpenAI's native `computer` tool
  and Anthropic's `computer_toolset_20260801` on models that have them,
  through a provider-neutral driver option, with execution unchanged. Calls
  that type, press Enter, navigate, or carry provider safety checks pass a
  hard per-call approval gate in hosted sessions, built on the
  [tool approval](execution/tool-approval.md) gate; one answer carries a call
  through both gates. The session UI shows result screenshots as thumbnails.
* **AG-UI runs interrupt and resume.** A turn parked on `ask_user` or a tool
  approval ends its AG-UI run with the 1.0 interrupt outcome, and
  `RunAgentInput.resume` answers it through the shared resolvers. Approvals
  are answerable by the client only on endpoints that opt in, and token usage
  is reported only when the endpoint enables it. Recorded in
  [AG-UI Channel](integrations/ag-ui.md#interrupts-and-resume), threat-model
  entries TM-TENANT-016 and TM-TOOL-052.
* **The OpenAI Agents API backend enforces Everruns policy at its tool and
  output boundaries (EVE-1124).** A call the tool pipeline parks (an approval,
  a client-side tool, a connection setup) parks the Everruns turn while the
  provider's required action stays open; only a recorded approval runs it
  again, and a rejection or expiry submits a failure. Budgets stop the turn
  before more tools run, output guardrails judge every remote message, and
  configurations with provider-run tools or MCP credentials are refused.
  TM-LLM-043 is mitigated. See OpenAI Agents API Runtime
  Backend.
* **The OpenAI Agents API backend is durable and opt-in (EVE-1123).** A session
  selects it with the `openai_agents_api_runtime` capability, which the
  `openai_agents_api` org flag gates. One encrypted, lease-fenced checkpoint per
  session holds the provider session id, stream cursor, item correlations, and
  input and tool-result outboxes, written ahead of every provider call and local
  effect. Recovery adopts an uncertain create by session metadata (creates are
  not idempotent at OpenAI), retries input under its idempotency key (which
  OpenAI honors), and reconciles from saved items after a disconnect. Tools run
  only as client functions through the Act pipeline. Threat-model entries
  TM-TOOL-051 and TM-LLM-043. See OpenAI Agents API Runtime
  Backend.
* **Hosted sessions have a hard tool-approval gate (EVE-1140).** [Tool Approval](execution/tool-approval.md)
  records how `tool_approval` works where a turn cannot block on a human: the
  gate defers an undecided call, the turn parks on an `approve_tool_call`
  request, a person answers through `POST /v1/sessions/{id}/tool-approvals`, and
  the retried call finds the decision in session storage on whichever worker
  runs it. One-off approvals bind to the exact arguments; unanswered requests
  expire as not approved. TM-TOOL-008 is mitigated.
* **AG-UI channel moved to 1.0.** The endpoint now uses the in-repo
  `everruns-ag-ui` types instead of the pre-1.0 community crate, streams
  `REASONING_*`, reports cancelled runs as a `cancelled` outcome, answers the
  `protocolVersion` handshake, and closes every open message before the
  terminal event. The projection moved into the crate so framework and `serve`
  can share it. Recorded in [AG-UI Channel](integrations/ag-ui.md).

## 2026-09-30

* **Virtual users now own runtime profiles, preferences, and connections.** [Virtual Users and Everruns Users](runtime-resources/virtual-users.md) separates organization-scoped agent consumers and service accounts from management users. Chats and personal connection settings use the console default runtime account. Per-input authority replaces historical-owner credential resolution; ambiguous global grants require an explicit destination.

* **Computer use**: Added the provider-neutral [computer use](execution/computer-use.md)
  contract and its first backend on Browserless, with threat-model entries
  TM-TOOL-048 to TM-TOOL-050.

* **Decisions are now answered by pluggable decision drivers (EVE-1117).** The
  service was hard-wired to TypeSafe; OpenAI's Decisions API made "there will
  be other classifiers" concrete. A `DecisionDriver` declares capabilities and
  calibration, a host registry routes by model id (`driver/model`, `jev-*`,
  else the default), and the router is the `DecisionsService` callers already
  hold. The first vendor-free driver, `llm`, answers through the utility model
  and reports `calibrated: false` rather than inventing probabilities, which
  needed a new `DecisionOutcome::calibrated` flag. `DECISIONS_DRIVER` and
  `DECISIONS_MODEL` select the default; a TypeSafe-only deployment behaves as
  before. Recorded in [Decisions Service](operations/decisions-service.md#decision-drivers).
* **OpenAI's Decisions API is a preview decision driver (EVE-1118).** Its wire
  shape is unpublished and our account is not enabled yet, so the driver ships
  opt-in (`DECISIONS_OPENAI_PREVIEW`), unpublished, with the inferred shape
  isolated in one module. It never spreads the API's single confidence into a
  distribution. The Jev comparison waits for access.

* **OpenAI's Agents API can be wrapped only behind a constrained runtime boundary.**
  Function required actions preserve Everruns approvals and guardrails, but direct
  MCP and OpenAI built-ins do not expose an equivalent interception point. The
  recommended first slice keeps the native runtime as default, maps provider
  events into the existing session protocol, and treats Everruns as the product
  ledger while OpenAI owns live loop state. A feature-gated
  prototype covers one function tool, one MCP tool, event projection, and config
  import. It ran end to end against the live API on 2026-09-30 with one
  function and one MCP tool; the recorded stream is the test fixture. See OpenAI Agents API Runtime Backend.
## 2026-09-29

* **Virtual users have a proposed replacement design for the runtime identity
  paths.** [Virtual Users and Everruns Users](runtime-resources/virtual-users.md)
  separates management accounts from agent consumers, generalizes agent identities
  into one runtime aggregate, unifies connection ownership, and makes invocation
  authority explicit. It covers external identity binding, console proxying,
  Platform Chat management authorization, and cutover. Organization scope is
  accepted: virtual users and their connections are org-scoped, with explicit
  destinations for migrating existing multi-org grants. UI and API proposals
  map console self-service, virtual-user management, and verified external
  consumer access onto the same model. No product behavior changes.

## 2026-09-28

* **Inbound MCP form mode elicitation now has a design, and the blocker that
  held it turned out to be sharper than recorded.** EVE-1068 framed the open
  question as attribution: a third-party server authoring a question that renders
  in Everruns' chrome. The deeper reason form mode was left undeclared is in
  `protocol.rs` — a form answer is carried by a tool result, so it lands in the
  event log and permanently in model context, which is what URL mode exists to
  avoid. That forces a conclusion the issue did not anticipate: `ask_user`'s
  `Secret` kind cannot serve this path at all, because its `session:{name}`
  reference is meaningless to a remote server, so the only behaviors available
  are refuse or leak. The design refuses credential-shaped properties and names
  URL mode back to the server. It also specifies the per-server
  `elicitation_policy` that `mcp-servers.md` listed as not built, defaulting to
  URL-mode-only so existing configuration is unchanged. Recorded in [inbound form
  mode elicitation](integrations/mcp-form-elicitation.md), threatened as
  TM-TOOL-043 through TM-TOOL-047. No product code changes.

## 2026-09-24

* **serve now speaks the everruns server's `/v1` API and is a thin layer over
  `everruns::Engine`.** Sessions, messages, `/sse` (`since_id` or
  `after_sequence`), `/events`, cancel and `/question-answers` match the
  server's shapes, so the official Rust SDK drives a serve app (tested
  end to end). The eve-style wire API and serve's own event log are gone: the
  durable log, approvals and `ask_user` are the runtime's, and serve keeps only
  a session catalog. eve stays the ergonomics reference, not the wire shape.
  Recorded in [serve](framework/serve.md).
* **An experimental app framework, serve, pairs Topcoat's API shape with eve's
  hosting model on the existing runtime.** Attribute macros register agents,
  tools, channels, schedules, connections and evals at link time. The built
  binary emits a manifest that is the whole contract with a host. One `/v1`
  wire API resumes by event-log cursor instead of a continuation token. Because
  the binary is the behavior, a restart no longer needs the application to
  reattach agents by hand. It is a proof of concept, published as
  `everruns-serve` (plus `-macros` and `-build`, since crates.io `serve` is
  taken) but outside the stability policy. Recorded as
  [serve](framework/serve.md).
* **Anthropic Infinity Context now has an append-only design target instead of
  a notice-only cache fix.** Stabilizing `[N earlier messages ...]` would still
  move the recent window, so it cannot preserve the full prompt prefix. The
  selected design keeps the prior wire-level `messages` array unchanged on
  explicitly supported direct Anthropic models, uses threshold server-side
  compaction to reduce the model-visible context, and uses automatic top-level
  prompt caching so cache markers do not edit prior message blocks. Raw history
  remains lossless and checkpoints store only an encrypted replay optimization;
  unsupported or rewrite-unsafe configurations retain the legacy window.
  Recorded in [Anthropic Infinity Context
  Compaction](runtime-resources/anthropic-infinity-context-compaction.md).
* **Framework observability has a design: listeners on the Engine, OTel and
  Braintrust as opt-in values.** The `everruns` crate could only be observed by
  pulling `Session::events()` per session, and the existing OTel and Braintrust
  exporters were wired only by the server. The proposal registers push listeners
  once on `Engine::builder()`, so new, resumed and spawned sessions are all
  covered; app listeners see the reviewed `SessionEvent` while the built-in
  exporters get the lossless core event internally. Each listener drains its own
  bounded queue in commit order, so an observer can drop events but never slow a
  turn, and `Engine::shutdown` flushes what short-lived programs would otherwise
  lose. The framework never installs global tracing state. Tracked as EVE-1100
  and EVE-1101. See [Framework Event Listeners and
  Observability](framework/observability.md).

## 2026-09-19

* **A live PoC settled how far Slack one-click install can go, and disproved two
  assumptions on the way.** `apps.manifest.create` accepts the manifest we
  already generate — whole, `agent_view` and all — and returns the signing
  secret with it, so three of the four fields an operator types today can be
  obtained without a human. It does not verify `request_url` at save time. It
  cannot, however, install without a consent screen. So the target is one
  consent per agent, not zero, and a Slack Marketplace listing turns out not to
  be on the critical path at all. Disproved: that one-click and per-agent bot
  identity were in tension (they are not), and that the app cannot exist before
  the endpoint is live (the API path does not check). Also surfaced a real
  defect — the generated manifest declared no `oauth_config.redirect_urls`, so
  no generated app could ever be OAuth-installed; invisible until now because
  the copy-paste flow never runs OAuth. Recorded as [Slack One-Click
  Install](integrations/slack-one-click-install.md).

## 2026-09-19

* **The utility LLM picks its backend from which key you set, and the model is
  now an env var.** `UTILITY_OPENROUTER_API_KEY` routes internal model work
  (Analyze, Health, `llm_judge` guardrails) through OpenRouter,
  `UTILITY_OPENAI_API_KEY` keeps calling OpenAI directly, and
  `UTILITY_LLM_MODEL` overrides the model on whichever backend was selected. A
  separate `UTILITY_LLM_PROVIDER` variable would have been a second thing to
  keep in sync with the secret that has to be rotated anyway, so presence of
  the key *is* the selection; OpenRouter wins when both are set, with a startup
  warning, because the key an operator just added is the deliberate one.
  Defaults stay one model named two ways: `gpt-5.6-luna` on OpenAI,
  `openai/gpt-5.6-luna` on OpenRouter. The deployment-owned contract is
  unchanged — `UtilityLlmRequest` still carries no model and no credential, so
  the new knob is unreachable from agent, session, or API input (TM-LLM-021).
  See [Utility LLM Service](operations/utility-llm.md).

## 2026-09-18

* **Platform Chat v2 measured against v1, and the shell surface holds: 48/63 to
  43/63 on 4.47 tool calls against 5.02.** Three trials per case against
  `meta/muse-spark-1.3-contributor`, same dataset, same in-process control
  plane, same model, differing only in the harness the offline eval subject
  reproduces. Only one case moved for a reason rather than by noise:
  `cli-tree-help-instead-of-guessing` went 0/3 to 3/3, because on v1 the model
  has `discover` and reaches for it, while on v2 `--help` is the only route and
  the prompt says so. Two percentage points over three trials is not a win, so
  the reading is "at least as good, on fewer calls", and the two shared failures
  (`agents-find-by-purpose`, `plugin-agent-connection-preflight`) find the right
  commands on both arms and then exceed their tool-call budget, which is the
  model's problem and not the surface's. See
  [Platform Chat v2](harnesses/platform-chat.md).

* **v2's prompt was instructing the model to use tools v2 had already given up.**
  Moving `platform` to the shell surface stopped it contributing `discover`,
  `query` and `execute`, but the harness prompt still said to pass loops to
  `execute` and to verify with `query`. A prompt naming an absent tool is worse
  than silence: the model spends a turn discovering the gap. The passages are
  shell-native now, and a test holds that v2's prompt names no tool it does not
  ship, which is the kind of drift only a test catches, since neither half is
  wrong on its own.

* **The eval now runs the model's shell script instead of splitting it by hand.**
  The offline subject's v1 path approximated bash: statements were split on
  newlines and `;`, so `for … do … done` never ran as a loop, and pipelines were
  truncated at the first `|`. The v2 arm hands the script to a real bashkit
  interpreter with `everruns` as a builtin, so a failure there is the model's or
  the contract's rather than the splitter's. `--help` is the shipped rendering
  on both arms too: it travels as a generated artifact from the real `CliTree`,
  descriptions included, because the hand-rolled version listed bare nouns and
  in v2 `--help` is nearly the whole discovery story.

* **One dataset grades two surfaces by reading a role, not a tool name.** The
  cases name v1's `query` and `execute`; v2 has one `bash` for both. Rather than
  fork the dataset, the scorers classify a `bash` call by what its script runs:
  `execute` when it invokes an operation the catalog marks as a mutation,
  `query` otherwise. Help probes are excluded, because `everruns agents create
  --help` names a mutation and performs none, and a classifier that cannot tell
  those apart fails a read-only case for the behaviour the CLI cases reward:
  reading the help before guessing a flag.

## 2026-09-17

* **Framework APIs gain stability tiers: LLM surface stable, classifier alpha.** Rust's `#[stable]` / `#[unstable]` are nightly-only, so `crates/everruns` marks stability with one-line rustdoc banners defined in the new `crates/everruns/src/stability.rs` helper, recorded in `knowledge/framework/api-stability.md`. First pass marks `llm` stable and `classifier` alpha; unmarked items stay provisional (treat as alpha).

* **Two crates for TypeSafe became one, by removing the constraint instead of
  working around it.** The vendor client sat in `crates/drivers/typesafe` only
  because `everruns-host` held the classifier, and a host dependency
  cannot point at an integration crate without closing the loop
  (integration → platform → host). Moving the service into
  `crates/integrations/src/typesafe` inverts that: `crates/server` and `crates/worker`
  already depend on integrations, so they compose it into `HostComposition`
  from above. Host no longer knows TypeSafe exists, and the client has one
  home.

* **Classifications got the same promoted surface direct model calls got.** `Classifier`
  and `Classifier::about` mirror `Model::complete` and `Model::completion` over the
  `ClassifierService` contract core already owned — state plus typed questions in,
  calibrated numbers out, and the threshold that decides an outcome staying in
  the caller's code. No streaming, because a classification is one round trip. The
  facade names no vendor: `Classifier::new` takes any service the way `Model::new`
  takes any provider, and `Classifier::simulated` keeps tests offline.
* **A model id was promoted without the catalog behind it.** Applications could
  select a model and call it through the facade, but not ask a provider which
  models it serves: discovery, the profile registry, and driver-kind identity
  sat in `everruns-provider`, so any model picker took a second crate and
  provider-owned types. `everruns::models` promotes listing and metadata on the
  same value-first terms as direct model calls, and a `Provider` now carries the
  driver kind it speaks so profiles resolve for a provider keyed by an
  application name. See
  [Framework Application API Boundaries](framework/application-api.md).

* **A default a caller never sees is worse than an argument they must write.**
  `Classifier::new` took only a service, letting the service's own `jev-latest`
  stand in when no model was named — which read as convenience but meant a
  calibrated threshold could move under a caller who never chose a version.
  It now takes the model up front, exactly as `Model::new` does, so the pair
  reads as one shape: the service is transport, the model is what answers.
  `ClassificationRequest::model` stays optional, because the platform composes
  requests that deliberately name none (THREAT[TM-LLM-037]). See
  [Classifier Service](operations/decisions-service.md).

* **A vendor name can collide with the host language.** The provider type was
  `TypeSafe`, which is the company — but in Rust `TypeSafe` reads as a marker
  about type safety, and `TypeSafeClient` reads as "a type-safe client". The
  vendor never has this problem; we do, because the name landed in a type
  position. `TypeSafeAI` is the company's own full name, cases like the
  neighbouring `OpenAI`, and can only be read as a company. Type names moved;
  the `TYPESAFE_API_KEY` variables, the `typesafe` feature and crate, and the
  stored `typesafe` connection provider did not — they are not type positions,
  and the provider string is persisted. See
  [Classifier Service](operations/decisions-service.md).

* **The agent-facing surface is named for the model, the credential surface for
  the vendor.** The capability is `jev` and its tool is `jev_evaluate`, matching
  the guardrail engine value: an agent author is choosing the thing that
  answers. The connection, the crate, the session secret, and the docs page stay
  TypeSafe, because that is the account the key belongs to. Renamed before
  anything shipped, so no stored config carries the old ids.

* **The guardrail engines were shipped without anyone knowing how well they
  work.** Unit tests proved the plumbing and the fail-open contract; nothing
  measured block rate against false-positive rate, which is the number that
  decides whether a guardrail is usable. The new
  [guardrail-calibration study](../evals/guardrail-calibration/README.md) runs a
  labeled corpus through the shipped decision path across both engines and a
  threshold sweep. Its first run found neither engine dominates at the default:
  `jev` caught every violation but over-blocked a benign staging-table deletion,
  `utility_llm` never over-blocked but missed a path-traversal read. `jev` at
  threshold 70 shed the false positive without losing a violation — evidence
  that the default of 50 is worth revisiting, on a corpus far too small to
  revisit it with.

* **The guardrail engine value now names the model, and the deployment key names
  its role.** The engine value is `jev`, not the service behind it: an agent
  author is choosing between prose a parser has to trust and a calibrated
  number from a specific model, so the config says which model. If the
  classifier is
  ever backed by something else, the value gains a sibling rather than changing
  meaning. The deployment credential became `UTILITY_TYPESAFE_API_KEY`, mirroring
  `UTILITY_OPENAI_API_KEY` — both are platform-owned credentials for internal
  model work, and the name now keeps them visibly distinct from the
  `TYPESAFE_API_KEY` session secret the agent-facing capability falls back to.
  Everything that spends the deployment credential is gated on it: unset means a
  disabled service, jev checks are skipped with a log line naming the variable,
  and the turn proceeds.

* **Model-backed guardrails had a fail-open that read as allow.** `llm_judge`
  and `moderation` prompted the utility model for a JSON verdict and parsed it
  back, so a missing fragment, a parse error, or an unrecognized verdict
  silently downgraded a block to an allow - and moderation simulated a
  probability by asking a text model to write 0-100 per category. Both check
  types now take an `engine`: the new `jev` engine asks a typed question and
  gets a calibrated probability, so the configured `threshold` decides in code
  and there is nothing to misparse. It also answers every check on a stage
  in one request instead of one per check. `utility_llm` stays the default, so
  existing configs are unchanged and the two are directly comparable on the same
  agent. Recorded in [Guardrails](execution/guardrails.md) and the new
  [Classifier Service](operations/decisions-service.md), with the egress and
  steering analysis in TM-LLM-037/038.

* **Operators had no single place to learn what the system model keys do.**
  `UTILITY_OPENAI_API_KEY` was mentioned only in passing on a feature page, and
  the new `TYPESAFE_API_KEY` had nowhere at all. Both are now documented
  together in the public environment-variables reference, including the point
  that a missing key fails open — a guardrail whose engine is unconfigured
  weakens policy silently rather than wedging traffic.

* **Eval coverage gaps are now written down.** Model-backed guardrails have no
  calibration coverage, and typed-judgment tool *use* is unmeasured; both are
  recorded in [Evals](evaluation/evals.md#known-coverage-gaps) with the shape
  each one needs.

* **Typed judgments are now an agent-facing capability too.** The `typesafe`
  integration contributes `jev_evaluate`, so an agent can verify or rate
  something and get numbers back instead of forming a second impression in
  prose. Its user connection is deliberately separate from the deployment key
  that backs the classifier.
* **Integration registration was a linker side effect.** Integration crates
  submitted their capabilities and connectors through `inventory::submit!`, and
  `crates/server/src/lib.rs` and `crates/worker/src/lib.rs` each carried an
  `extern crate` block so the linker kept those crates and their link-section
  submissions. A registry's contents therefore depended on what a binary
  happened to link: dropping a line removed an integration with no compile
  error, the set was maintained in four places (two manifests, two `extern
  crate` blocks), and `everruns-platform`'s own tests saw a different registry
  than production because platform does not depend on the integration crates.
  Each crate now publishes `CAPABILITY_PLUGINS` / `CONNECTOR_PLUGINS` consts and
  the new `crates/integrations-catalog` names every one, with
  `scripts/lib/check-integration-catalog.sh` failing a crate that publishes
  plugins without a catalog entry. Embedders filter or extend `CATALOG`.
  `SessionSandboxProviderPlugin` and the `CommandDescriptor` catalog still use
  inventory and are unaffected — every catalog entry references its crate by
  path, so the crate stays linked.

* **Which identity an MCP server acts under was a side effect of its auth mode,
  not a stated property.** `api_key` happened to be org-wide, `oauth` happened to
  be per-user, and `agent_identity_connections` silently shadowed
  `user_connections` whenever a session carried an identity - so the account a
  write landed under could change with session wiring, with no config change and
  no event saying so. There was also no way to express "the agent itself", which
  is what scheduled work and the Linear case need. `agent-mcp-attachments.md`
  proposes `actsAs` (`none`/`service`/`user`) as an explicit, fail-closed
  property of each attachment, demotes org MCP servers to presets that supply
  transport and OAuth client registration only, and restricts unattended runs to
  `service` so they stop borrowing whichever human the session resolved to.

* **The Framework had no harness, so every embedding application rebuilt one by
  hand and no two agreed.** `everruns` collapses harness, agent, and session into
  one builder and synthesizes an anonymous harness per session, so a built-in
  world such as `generic` exists once for the platform and again as an ad-hoc
  builder chain in each application, and an agent carries its own shell and
  filesystem capabilities, which means moving it to a container edits the agent.
  A proposal promotes the harness to an application-facing value holding a
  required environment, a capability set, and model defaults, with no base prompt
  and no starter files: a written world-description drifts from the world, and the
  preamble should derive from `ComputeCapabilities` instead. Requirements are
  checked against the environment at session creation rather than discovered by
  the model at the first tool call. The name was re-examined against the prior art
  and kept; no other product has this middle layer, because no other product
  treats capabilities as composable modules.
* **Nothing made an agent stop before a consequential action, and the one gate
  that could was opt-in and unusable by default.** `tool_approval` blocks per
  call and needs a host that can service an interactive prompt, so a hosted
  session had no confirmation layer at all and Platform Chat's confirmation
  rules were prose with no way to actually pause. The new `soft_approval`
  capability is the other shape of the problem: prompt guidance that asks the
  model to batch safe work and stop only at destructive or outward-facing
  actions, with the pause expressed as a `request_approval` tool call so it is
  renderable and auditable rather than a turn that appears to have died. It is
  on by default at `normal` for the `generic` and `platform-chat` harnesses,
  shares the `ApprovalMode` vocabulary with the hard gate, and takes its level
  from a host-supplied store when the host owns one, which is the seam a
  terminal host needs to adopt it without losing its own setting. See
  [Soft Approval](execution/soft-approval.md).

* **A granted approval said what was approved but never who approved it.** The
  grant was a tool call in the session event log, which is the right record of
  the conversation and the wrong thing to answer to: it is scoped to one
  session, and nothing in it names a person. Having the model write an
  `approved_by` would have been worse, an identity claim by the thing being
  governed. The tools now stamp only the turn and input message the consent was
  spoken in, and the server resolves the approver from the authenticated
  initiator it already writes onto that message, emitting
  `agent.approval.requested` / `agent.approval.granted` to the org audit log. A
  turn with no human initiator is recorded as unattributed rather than dropped,
  because an approval nobody granted is the finding. See
  [Soft Approval](execution/soft-approval.md).

* **Two audit variants no consumer could observe were classified as a breaking
  release.** `AgentAction` is public in the published `everruns-platform`, and at
  `0.x` the minor is the breaking slot, so adding `ApprovalRequested` /
  `ApprovalGranted` demanded `0.24.1 -> 0.25.0` plus patch re-pins for thirteen
  published dependants that changed nothing. Single-versioning has since removed
  that bookkeeping, so the cascade is no longer the reason to care. The enum is
  `#[non_exhaustive]` for the reason that outlived it: an external `match` on it
  cannot be broken by a future audit action, which is the break `LlmErrorKind`
  inflicted twice. No `_` arm was needed, since every match on `AgentAction`
  lives in the defining crate. See
  [Release Process](project/release-process.md).

## 2026-09-16

* **Demo screenshots are maintained product assets, not disposable PR evidence.** The canonical set
  now covers Platform Chat, Sessions, Agents, Harnesses, and Durable Execution in matching light and
  dark frames. Captures preserve a 1440-by-900 CSS viewport while rendering 2880-by-1800 HiDPI
  assets. Their scene data, framing constraints, refresh policy, and reproducible capture entry point
  are recorded in [Demo Screenshot Set](ui/demo-screenshots.md); transient UI review evidence remains
  upload-only.

* **Blueprint config schemas were hand-written JSON that nothing validated.**
  Each blueprint carried a `json!` schema duplicating the shape, bounds, and
  defaults its Rust code already knew, and the spawn path only checked whether
  config was present when the schema had required properties - so a declared
  bound was advice to the model, not a constraint on the host. Schemas are now
  derived from a typed config struct through the same derivation that backs
  typed capability tool schemas, and the spawn path validates host config
  against the derived schema before creating a child session. The bounds reuse
  the constants the blueprint's tools already clamp against, so schema and
  runtime cannot drift.

* **Slack approvals, task progress, and the second-token problem are one
  missing capability, not three features.** All three reduce to an agent being
  unable to act on its own Slack channel with that channel's identity. The
  approval half needs no new protocol: `setup_connection` and `url_elicitation`
  already establish pause-and-consent via [Client
  Hints](runtime-resources/client-hints.md), and Slack becomes a third client of
  it — including the degradation path, which is exactly today's behaviour when a
  surface cannot draw the card. Task state is already on `ToolContext`; the gap
  is rendering, and it belongs in the delivery adapter rather than in model
  narration. Recorded as [Slack Agent
  Actions](integrations/slack-agent-actions.md), which also settles that an
  approval click binds to both the pending tool call and an identified Slack
  user, defaulting to the requester.

## 2026-09-15

* **Platform Chat v2 is behind an org-opt-in feature flag.** It is a different way
  to do what the current surface already does, not a deployment capability an
  operator runs, so `platform_chat_v2` is `experimental` and not
  `platform_managed`: an org admin turns it on, and `for_org` keeps it off until
  they do even where the deployment allows it. The gate reads on list and on
  session creation rather than at provisioning, because built-ins are seeded by
  name when an org is created and gating there would leave an org that enables
  the flag later without the harness until something re-provisioned. Hiding is
  not a control on its own — a harness id is stable and guessable — so selecting
  a gated harness is rejected as well. See
  [Platform Chat v2](harnesses/platform-chat.md).

* **Per-crate versioning was bumping more crates per release, not fewer, and the
  cause was additive change being classified as breaking.** At `0.x` the minor is
  the breaking slot, so adding an enum variant or a struct field to a base crate
  forces a minor bump, which no dependant's caret admits, which republishes the
  whole publish cone - 41 of 41 published crates in `0.27.0`, only 8 of them
  carrying a real contract change. The churn-prone public types now carry
  `#[non_exhaustive]`, which makes those additions patch-sized and, separately,
  stops them hard-breaking external consumers' `match`es. The measured limit is
  recorded too: replayed over `0.19.0`-`0.27.0` this avoids one cascade outright
  and shrinks one, because the rest came from genuine API removals. See
  [Release Process](project/release-process.md).

* **Slack had no manual test cases, and it is the reference messaging
  integration.** Four cases covered what the integration suite could not reach:
  Slack manifest acceptance, progressive pane replies, safe status lines,
  Markdown rendering, and terminal notices. The cases depended on the retired
  App setup UI and were removed with that surface. See
  [Messaging Integrations](integrations/messaging-integrations.md).
* **The command line is one contract, shared by the CLI and the agent-facing
  tree.** Deriving the agent-facing parser from each command's JSON Schema
  produced a parallel contract, not the same one: `--system_prompt` where the
  CLI ships `--system-prompt`, no short options where it ships `-f -H -t -a -s
  -o`, a different positional shape. `everruns-cli-contract` now holds the
  grammar as data and owns the one `clap::Command` builder both surfaces call; a
  command declares the part a schema cannot know (short options, bare words,
  worked examples) beside itself, and the rest comes from the schema. The
  shipped CLI's spellings are pinned by a golden snapshot, so where the two
  disagree the surface with users does not move. Turning on the guard that
  parses every documented example found that most of them did not run. The CLI
  mounts the contract commands it does not hand-write, dispatching them through
  the method and path each already declares, so it grew from 44 to 82 commands
  without a hand-written implementation for any of them and without a single
  shipped spelling changing. See [Command tree](execution/command-tree.md).

* **A leaf's flags are parsed by clap, compiled from the schema the command
  already publishes.** The tree hand-parsed `--flag value` pairs, which kept an
  unknown flag as a string property and passed it on, so `--limti 10` became a
  silently dropped argument; required fields surfaced as deserialization errors
  from the far side of a dispatch; and a positional had to be faked by rewriting
  the command string before the interpreter saw it. `CliCommandSpec` now carries
  the command's JSON Schema, a leaf compiles into a `clap::Command`, and the
  parse and the `--help` are generated from that one declaration. `crates/cli`
  cannot lend its definition: it is clap derive over the SDK with client-side
  work of its own. What is shared is the parser and its conventions. Note that
  `clap::Command` is a runtime builder over owned strings, which is why a tree
  assembled from specs fetched at runtime is possible where `CliRoute`, being
  `&'static`, is not. See [Command tree](execution/command-tree.md).

* **`everruns` is a builtin of the agent's own shell, by forwarding rather than a
  local tree.** The tree in `crates/integrations/src/bashkit/src/cli.rs` resolves in-process,
  and a hosted worker cannot do that: `CliRoute` is `&'static`, so a tree cannot
  be rebuilt from specs fetched at runtime, and the commands live behind the
  control plane. A tool that already accepts a script now declares a
  `CliSpelling` and the shell installs a builtin that hands it the rendered
  command line, keeping grammar, help, authorization, and error shaping where
  they already are. The builtin is installed from the session's tool registry, so
  it re-spells a surface the session already has rather than granting one: a
  harness that withholds the capability withholds the command, with no capability
  list to keep in sync. See [Platform Chat v2](harnesses/platform-chat.md).

* **Memory mounts are live, not snapshots.** `memory.md` always specified
  write-through, but the implementation copied a Memory's files into
  `session_files` at session creation, so every session was a private fork: a
  note written in one was invisible to the next and died with the session. The
  server-managed mounts (`/memory/agent`, `/memory/user`, and the new
  `/memory/shared`) now resolve per access against `memory_files`. Resolution is
  derived from the session row, so it survives a restart with no mount table and
  a workspace without a session row of its own resolves to no mounts, which is
  the privacy boundary for `/memory/user`. Capability-configured `mounts[]` still
  snapshot. See [Memory](runtime-resources/memory.md).

* **Proposed Platform Chat v2: one Bashkit shell instead of three bespoke tools.**
  v1 runs bash without a filesystem, so its `discover`/`query`/`execute` split is a
  toolset boundary rather than a permission one, and its rules live in ~4 KB of prompt
  prose. v2 composes what already exists — `bashkit_shell` over the session filesystem,
  the `everruns` command tree, the virtual `/docs` mount, and a Memory mounted
  read-write at `/memory`. Two real gaps block it: no host inserts the
  `CliCommandSourceHandle` that installs the CLI builtin, and Memory mounts are
  snapshots copied into `session_files` at session creation rather than the
  write-through the spec promises, so concurrent chat threads cannot share memory at
  all. Proposed, not implemented. See [Platform Chat v2](harnesses/platform-chat.md).

* **Platform Chat memory is both shared and private, as sibling mounts.**
  The two are not alternatives: the runtime already mounts `/memory/agent` beside
  `/memory/user`, and the private path's boundary is already enforced end to end.
  v2 reuses `/memory/user` verbatim and adds `/memory/shared`, one memory per
  (org, surface), resolved by reserved name so no new scope or migration is
  needed. They are siblings rather than overlays because the spec rejects
  overlapping mounts; precedence is resolved in the disclosed index instead.
  Writes default to private, and promotion to shared is an explicit user act,
  because a shared note has been read by other people's threads and cannot be
  taken back. See [Platform Chat v2](harnesses/platform-chat.md).

## 2026-09-14

* **Decided to retire the App abstraction in favor of agent-owned exposure.**
  App's required `harness_id` duplicates the agent's, its `agent_id` is nullable only to
  grandfather pre-agent rows, and its publish switch is wider than any single exposure —
  while everything App genuinely contributes is contributed by its channel rows. The
  proposal re-homes channels as agent-owned Endpoints, folds webhook invocation into the
  existing Agent Triggers, unifies the two session-routing enums, and moves ingress URLs
  onto the endpoint id so nothing installed breaks. App is hidden from the product
  surface first and its table deleted last. Accepted, not implemented; the phases are
  tracked as separate OSS issues. See [Agent Exposure](integrations/agent-exposure.md).

* **The Slack channel is now a Slack agent app, not a classic Events API bot.**
  Slack had shipped a dedicated agent surface — split-view container, app threads,
  native streaming, session status, suggested prompts — plus manifest fields that
  carry the event subscription URL, and we used none of it. Eleven changes closed
  most of that gap. The load-bearing decision: the surface is chosen per inbound
  event, not by configuration, so one app serves both the assistant pane and channel
  threads, `report_progress_only` is scoped to channels rather than retired, and the
  pane forces per-thread routing while channels keep their configured strategy.
  Streaming made the delivery dispatcher stateful and clocked, which is why correct
  terminal-state handling had to land first: an unstopped stream is worse than the
  silence it replaces. Reasoning in
  [Slack Integration Modernization](integrations/slack-modernization.md).

* **An issue that links to unmerged context has no context.** Thirteen issues for the
  Slack work were filed pointing at a knowledge concept that had not been merged, so
  every `Context:` link 404d for the whole time the work was being picked up. The
  concept lands first, or in the same change, or the reasoning goes in the issue body.
  Recorded as a filing rule in [Issue Tracking](project/issue-tracking.md).

## 2026-09-11

* **Session schedules are now safe to poll from more than one server
  instance.** `claim_due_session_schedules` selected due rows with
  `FOR UPDATE SKIP LOCKED` but ran the statement on the pool, so the implicit
  transaction committed and released the row locks before the caller advanced
  `next_trigger_at`, and nothing recorded that a row had been picked up. Two
  instances both saw the same schedules as due and both fired them: duplicate
  agent turns, duplicate monitor probes, duplicate model spend. `mark_triggered`
  was no backstop either, being an unguarded read-then-write with no
  compare-and-swap. The claim is now a single atomic statement that stamps
  `claimed_by`/`claimed_at`, the shape `durable_schedules` already used, and it
  is a lease so an instance that dies mid-fire does not strand its schedules.
  Both storage backends implement it. Found while validating a downstream
  zero-downtime rollout that wanted two server replicas.

* **Test fixtures live with the crate that owns them, and never ship.** The
  root `testdata/` and `tests/` trees each held a single fixture set. Plugin
  marketplace fixtures moved to `crates/core/testdata/plugins/` (core owns the
  plugin file set and compiler; host and server tests reach it through
  `../core/testdata/plugins`), and the downstream-consumer workspace moved to
  `crates/everruns/tests/fixtures/external-consumer/`, still its own cargo
  workspace outside the repository workspace. Both crates now declare `exclude`
  so neither fixture tree inflates a published package. The vestigial
  `proposals/` relocation stub was removed; migration
  `087_eval_external_runs.sql` is immutable, so its comment link to the old
  path is left dangling on purpose, and the canonical design is
  [External results publishing](evaluation/external-results-publishing.md).

* **Manual test cases became knowledge.** `test_cases/` moved to
  `knowledge/test-cases/`, so cases are OKF concepts reached by the same
  progressive disclosure as every other concept: domain index, target index,
  feature index, case. Each case carries `type: Test Case` frontmatter with its
  title and a one-sentence description, and every folder has an index. The
  format specification moved from `evaluation/test-cases.md` to
  [Test Cases Specification](test-cases/format.md). Manual run results now land
  outside the bundle, in `.local/test-results/`.

## 2026-09-09

* **Where commands run, and what they may touch.** Everruns' sandbox providers
  answered only the first question and Yolop's only the second, so neither could
  express "run on this machine but deny the network" or "no sandbox at all". The
  proposed environment model makes target and containment orthogonal fields of
  one profile, keeps a single model-facing toolset across Bashkit, Daytona,
  Docker, a registered machine, and the host, and lets an agent pick among
  preapproved environments rather than authoring one. Named Environment on both
  surfaces, with a domain model separating the pinned profile from the durable
  Environment row and its disposable instances. The Framework's existing
  `Environment` seam is the anchor: it already carries a workspace head and an
  extension point documented for compute. Includes proposed Framework and HTTP
  API shapes. See
  [Sandbox Templates](harnesses/sandbox-templates.md).

* **One command grammar, several hosts.** Operations reached through the
  scripted MCP surface, a session's shell, and (eventually) the external CLI had
  drifted into two spellings. The `everruns <noun> <verb>` tree is declared once
  per command and rendered by every host, with the flat wire name kept as the
  identity so dispatch, schema coercion, policy, and error handling are
  unchanged. A tree also makes `--help` affordable where a flat namespace of
  hundreds of commands had to forbid it. See
  [Command Tree](execution/command-tree.md).

## 2026-09-08

* The Framework live-session example now offers offline and live OpenAI modes,
  configurable corrections, and transcript inspection. Its iteration-boundary
  `Session::send` behavior remains distinct from the isolated WebSocket steering
 experiment. See [the steering boundary](execution/openai-steering-prototype.md).

## 2026-09-05

* Astra reasoning changes preserve the initial request effort, persist effective
  effort through stream recovery and checkpoints, and use explicit Responses
  compaction so configuration updates do not break long conversations. See
  [Compaction](runtime-resources/compaction.md).

* Integration capabilities can share their protocol and vendor operation across
  Framework and hosted execution while binding credentials in each context.
  Brave Search establishes the application adapter pattern and separates hosted
  connector registration from the Framework dependency graph. See
  [Framework application boundaries](framework/application-api.md).
* Connected opt-in native async tools to normal Reason/Act execution with shared
  encrypted journals, worker ownership fencing, transcript retention, cancellation,
  and original-call continuation gating. Live Astra function/custom acceptance
  passed on 2026-09-06; ambiguous receipt recovery remains fail-closed. See
  [Native asynchronous tool calls](execution/native-async-tools.md).

* **Mid-turn correction justifies revisiting socket ownership.** The isolated
  OpenAI steering prototype uses a durable inbox and explicit single-host owner.
  Acceptance remains queued until a successor is created; ambiguous disconnects
  block replay until history proves commitment. Normal workers continue over
  HTTP. See `knowledge/execution/openai-steering-prototype.md`.

## 2026-09-01

* **A model switch is a conversation event, not a setting.** Changing the model
  mid-session silently changes every answer after it, but the only record was
  `llm.generation`, which is diagnostic and off the reading path.
  `session.model.changed` now marks the switch in the transcript, carrying names
  captured at emission time so an old session stays readable after a rename.
  Only explicit override → explicit override transitions are reported: an
  inherited default cannot be named against capability-filtered history, and
  guessing it would produce phantom switches. See
  `knowledge/execution/events.md`.

* **A conversation event belongs where the runtime decides, not where one API
  writes.** The first cut emitted the model switch from the server's
  message-create path, which left the in-process framework runtime — a peer host
  that writes its own `input.message` — silent. Detection moved to the host's
  reason path, the single place both hosts resolve a turn's model. The cost is
  ordering: the marker now follows the input message instead of preceding it.
  See `knowledge/execution/events.md`.

## 2026-08-25

* **A projection applied at one read boundary is not applied at the others.**
  Reasoning replay state (`signature`, `encrypted`) was stripped from
  `GET .../messages` but not from `GET .../events`, which serves the same
  message inside `output.message.completed` — so one endpoint withheld what the
  other published. The projection now lives on `EventData` and is applied on both
  the list and SSE paths. Storage keeps the state: replay rebuilds the message
  from the event log, so the projection belongs at the API edge, not at write
  time. See `knowledge/execution/events.md`.

* **A singleton session is a surface, not a capability.** `POST /v1/sessions/chat`
  and `POST /v1/sessions/chat/voice` existed to resolve one Platform Chat session
  per user by tag. Chats binds each thread to an agent through the ordinary
  session routes, which left both endpoints without a caller — and a per-user
  singleton is a shape the rest of the API does not have. Retired with the
  command, service method and harness-name plumbing they were the only readers
  of. The Platform Chat harness and the `global-chat` tag on existing sessions
  are unchanged. See `knowledge/execution/apis.md`.

* **Reasoning is a list of provider artifacts, not text on the message.** The
  flat `thinking` / `thinking_signature` pair could not express what providers
  actually emit: Anthropic signs each thinking block separately and interleaved
  thinking produces several per response, OpenAI keys reasoning items by an id it
  issues, and Gemini binds a thought signature to one function call. All three
  requirements are about *position and identity*, which a single per-message
  field erases. Reasoning is now `ContentPart::Reasoning`, ordered in
  `Message.content`. See `knowledge/foundations/llm-drivers.md`.

* **A reasoning summary is reasoning, not commentary.** OpenAI's summary stream
  was mapped to assistant text, which persisted it as the model's answer and
  replayed it as the model's own prior output. Channel assignment is not
  cosmetic: it decides what gets stored and what the model is told it said. See
  `knowledge/execution/events.md`.

* **Two provider opt-ins are silent when missing.** OpenAI returns
  `encrypted_content` only when the request asks for it via `include`, and Gemini
  returns thought parts only when `thinkingConfig` sets `includeThoughts`.
  Without them the model still reasons and nothing errors, but nothing is
  replayable and nothing reaches the reasoning channel. Advertising reasoning
  support in a model profile is a claim about the driver, not the model.

* **`phase` needs a source.** For every provider without native phase support,
  "commentary" is computed from tool-call presence and carries no independent
  meaning, so a text-only preamble is classified as a final answer. Consumers
  cannot see that from the value alone, so the completed message now publishes
  `phase_source` (`provider` or `derived`) beside it.

## 2026-08-24

* **Output retention is not a recovery affordance.** Persistence-enabled tools
  retain non-empty output in the session filesystem, but expose model-facing
  recovery paths only for content absent from the inline result. Complete output
  must not induce a redundant file-tool round.

* **Filesystem discovery has one batch owner.** The filesystem capability can
  read a bounded ordered set of independent known paths in one structured call,
  while dependent paths remain sequential. Every item still crosses the same
  host filesystem boundary, preserving mount routing, containment, per-file
  truncation, and one aggregate output ceiling.

## 2026-08-22

* **A scheduled session's GitHub identity is not negotiable, so "try another
  token" is never the fix.** The agent egress proxy rewrites `Authorization`
  for `api.github.com`: an invalid token and no token both authenticate as the
  session's own GitHub App installation. Measured 2026-08-22. That closes
  EVE-926's first exit criterion — granting the Doppler PAT Dependabot-alert
  access cannot work, because the PAT is discarded in transit — and leaves
  widening the App installation as the only path. See
  `knowledge/security/security-testing.md`.

* **Session tab badges are counters, not counts.** The session detail tab bar
  renders on every page load, so Work, Events and Workspace are badged from
  denormalized columns maintained by statement-level triggers
  (`sessions.event_count`, `sessions.task_count`, `workspaces.file_count`),
  never from an aggregate over `events`. The file counter lives on `workspaces`
  because files were rekeyed to the workspace in migration 056 and a workspace
  can back more than one session. Zero is reported as absent so an empty tab
  renders unannotated. See `knowledge/operations/session-counts.md`.

## 2026-08-21

* **Dependency removal is measured, not estimated, and two traps produce wrong
  answers.** Sibling dependencies mask each other's cost — `ethers-signers`
  alone measured 11 crates, the ethers stack together measured 64 — and
  dev-dependency edges are not shipped, which is why OpenSSL appeared to be a
  runtime dependency when it only entered through a bench. See
  `knowledge/project/dependency-surface.md`.

* **Owning a small, fully specified contract can beat both libraries.** x402
  EIP-712 signing moved in-tree on `k256` after `alloy-signer-local` measured
  worse than the retired `ethers-rs` it would replace (103 exclusive crates
  against 64). The override of the "do not own crypto" default is licensed by a
  known-answer vector proving byte-equivalence, not by preference.

* **Prometheus durations are histograms, not summaries.** The in-tree recorder
  renders `_bucket`/`_sum`/`_count`. Summary quantiles cannot be aggregated
  across replicas, which contradicted the documented horizontal-scaling model.

* **Web fetch no longer renders JavaScript in-process.** `render=rakers` is
  gone; browserless and deno serve rendered pages. TM-TOOL-024 is mitigated by
  removal.

## 2026-08-17

* **Crate boundaries follow ownership rather than package count.** Public,
  kernel, deployment, and selectable integration boundaries remain focused
  crates; forwarding-only leaves should fold into their owner. Official model
  drivers are grouped physically under `crates/drivers/` while retaining
  independent package identities and versions over `everruns-provider`.

* **Session services are host-owned.** `SessionMutator` and the portable
  session/session-storage capabilities are collocated in `everruns-host`;
  platform re-exports the same types. The former leaf package added release
  overhead without an independent runtime boundary.

## 2026-08-15

* **Production simulation has a focused owner.** The deterministic LLM driver,
  scripted-turn configuration, registry helpers, and optional host-builder
  extension live in the publishable `everruns-llmsim` crate. Framework and
  worker production graphs depend on it directly; `everruns-test-support`
  retains testing/demo helpers and a documented 0.18 compatibility re-export
  for its 0.17 simulator paths.

* **Framework architecture is public and unambiguous.** The Framework guide
  now presents concrete `everruns::Engine` as the canonical application API,
  separates it from the low-level `everruns-engine::Execution` host contract,
  and maps immediate and durable execution onto their shared turn kernel. The
  persistence guide distinguishes volatile, local crash-durable, and
  distributed Platform recovery boundaries. The diagram contract now lives in
  the documentation knowledge domain and permits at most two restrained,
  labeled semantic accents when color clarifies an important boundary.

* Moved the remaining active design work out of the temporary `proposals/`
  area and into its owning knowledge domains: secret-leak guardrails under
  security, external evaluation publishing under evaluation, and the portable
  sandbox abstraction under harnesses. Implemented Platform proposals were
  removed rather than preserved as historical design documents.

* **Framework execution is concrete and backend-owning.** `everruns::Engine`
  owns Agent snapshots, its session catalog, and the backend bundle used by
  every bound Session. `InMemoryEngine` is only a compatibility alias and the
  private Session execution binding is not an application SPI. Live Engines
  configured for the same local profile share one backend cell, preventing
  independent JSONL indexes or SQLite handles from diverging inside a process.

* **The host no longer implies the control plane.** At this stage, the neutral
  session-services package owned `SessionMutator` plus the portable session
  and session-storage capabilities. Platform re-exported that boundary for
  product consumers, while host and the default Framework graph used it
  directly. Platform composition was an opt-in host feature, and the Resend
  client is an opt-in platform feature; dependency guards reject platform,
  Reqwest, Rustls, or Hyper in minimal host/Framework graphs.

* **Execution persistence has one state-overlay authority.** Both immediate
  and durable hosts apply the effects returned by `everruns-engine`; failures
  to record required lifecycle status/events now fail the transition. The
  worker persists `DurableExecution::checkpoint()` at reason, act, wait, and
  completion boundaries instead of reconstructing resume fields on its wire
  path. Local JSONL recovery is bounded before indexing (128 MiB and 1,000,000
  events by default).

* **Remaining control-plane records and policy left the kernel where no turn
  consumes them.** Stored `Budget` and `LedgerEntry` records live in platform;
  core retains only budget execution vocabulary. Schedule limit values remain
  neutral defaults in core, while environment-variable policy is resolved by
  the local and server adapters.

## 2026-08-14

* **The 0.18 kernel/API freeze established a boundary, not a size target.**
  EVE-906 removed compatibility ownership and credential-bearing resolved
  values, pinned the reviewed public surface, and kept neutral contracts that
  portable turn execution still consumes. The freeze guard must be updated
  deliberately when a missed product-only record moves to its real owner; it
  is not a reason to preserve an acknowledged layering mistake.

* **Engine-owned sessions, multi-head workspaces, and shared execution landed
  as one model.** Framework Engines own session identity and Environment head
  binding. `everruns-engine` owns the shared Input/Reason/Act algorithms and
  pure turn planner. Immediate and durable hosts select persistence and
  scheduling, but do not carry independent copies of turn semantics.

* **The portable distributed-engine experiment was added and reverted.** The
  short-lived `everruns-scale` crate combined a public registered-agent API
  with another execution composition. It was reverted because Everruns needs
  one shared abstract execution/turn kernel in `everruns-engine`, with
  in-process and durable hosts adapting that kernel, not a third Scale product
  layer or a second embedded Engine path. The subsequent unification work is
  the retained implementation of that intent.

## 2026-08-13

* **EVE-897 closed at two families: the `ToolContext` service bag mostly cannot
  be dismantled.** `session_sqldb` and `session_mutator` now resolve as typed
  extensions; the other 17 families stay. The reason is structural rather than
  effortful, and is the durable finding here.

  A capability reads `context.storage_store` today, a field on core's
  `ToolContext`. Moving `SessionStorageStore` to platform turns that into
  `context.extensions.get::<SessionStorageStoreExt>()`, and naming that wrapper
  requires depending on `everruns-platform`. But platform already depends on
  those crates: `environment-capabilities` pulls in filesystem, bashkit, lua,
  web-fetch and openrouter-workspace, and `portable-builtins` pulls in
  `everruns-builtins`. So `consumer -> platform -> consumer` is a dependency
  cycle, which Cargo rejects outright.

  Of the 17 remaining families, 16 have a consumer below platform. Four are
  reached from `everruns-builtins`, four from core itself (where the direction
  is the epic's foundation), and the rest through integration crates, five of
  which platform depends on, making those cycles too. Only the nine
  non-cycle integrations could take a new edge, and that means every
  integration crate pulling all of platform to name a wrapper type.

  The issue assumed these optional fields were hosted services leaking into the
  kernel. Most are neutral contracts that portable code legitimately needs
  during a turn, independently the same conclusion EVE-880 reached about
  `session_schedule`. `ToolContext`'s width is a symptom of many hosted
  services existing, not of them living in the wrong crate.

  The structural fix, not taken: a neutral contracts crate below builtins,
  integrations and platform. Worth revisiting only if the bag becomes a
  concrete maintenance problem rather than an aesthetic one.

  Practical test for the next person asking "should this leave core?", check
  the crates *below* platform, not just core's own consumers. Core-side
  cleanliness is not evidence a move is possible.

  `session_task_registry` is the one clean family left unmoved.

* **Kernel dependency hygiene (EVE-888).** Removed two vestigial features from
  `everruns-core`: `sqlx` (zero usage in the crate; it only forwarded to
  `everruns-provider/sqlx`, where the typed-ID Postgres impls live, the server
  now depends on provider directly) and `embedded-platform-docs` (gated nothing;
  `include_dir` was unused and the real embedding moved to platform with
  EVE-839). Core is down to 15 direct dependencies. A manifest-wide sweep
  matching each declared dependency against source identifiers found no others,
  so this vein is exhausted.

  `utoipa` stays, and needs no work: it is already `optional = true` behind an
  `openapi` feature absent from core's defaults. Core's default build resolves
  zero utoipa crates; the 183 `ToSchema` derives are all
  `#[cfg_attr(feature = "openapi", ...)]` and compile away unless a consumer
  opts in. EVE-888's "remove OpenAPI derives" bullet is satisfied as written.

## 2026-08-12

* **EVE-880 closed: three session families stay in the kernel by design.**
  `Workspace`, the managed sandbox and `session_sqldb` moved to
  `everruns-platform`. `session_task`, `session_schedule` and
  `session_resource` stay in `everruns-core`, and the reason is the same in
  each case: a portable, kernel-resident consumer needs the contract during a
  turn.

  - `session_task`, `wake_queue` decides mid-turn wakes from the task's wake
    policy, `task_observer` is the lifecycle SPI, and the record is serialized
    whole into the canonical `task.created` / `task.updated` /
    `task.message.*` payloads.
  - `session_schedule`, `crates/builtins/src/usage_limit_auto_continue.rs`
    reads `ctx.services.schedule_store` to schedule an auto-resume after a
    provider usage limit. `everruns-builtins` depends only on
    `everruns-capability` and `everruns-core`; platform depends on *it*, so
    moving the contract to platform would put it out of a portable built-in's
    reach. A typed extension does not help, the wrapper would live in
    platform, equally invisible.
  - `session_resource`, `resource_ownership.rs` and the skills capabilities
    in `crates/core/src/capabilities/`, which are portable and stay.

  Core already owns neutral store contracts of this kind (`SessionFileSystem`,
  `SessionStorageStore`); these belong with them. The generalisable rule, worth
  carrying into EVE-888: whether something is a platform record is answered by
  *who consumes it during a turn*, not by whether it is persisted. All three
  families that stay are persisted, and all three are essential for
  portable execution.

* **Background tool runs leave the kernel**: Moved `spawn_background`, the
  tool, its session-task mirroring, the scheduled-monitor path, the background
  event sink, admission-control permits and the reattach entry point, out of
  `everruns-core` into `everruns-platform` as `background_run` (EVE-888,
  ~1800 lines). Creating session tasks and schedules is hosted behaviour; the
  kernel keeps the neutral `BackgroundExecutableTool`/`BackgroundEventSink`
  contracts in `core::background` and runs whatever a host supplies. The
  `background_execution` capability, which already lived in platform, now owns
  the tool it advertises, and `subagents` shares the same admission permits so
  every detached path goes through one gate.

  This did **not** free the `session_task` record for EVE-880, contrary to the
  expectation recorded against EVE-897. Three consumers remain in core, and one
  is essential: `SessionTask` and `TaskMessage` are embedded in the
  canonical `task.created` / `task.updated` / `task.message.*` event payloads
  (`events.rs`), which EVE-888 explicitly retains as kernel surface while
  putting changes to canonical event semantics out of scope. `wake_queue.rs`
  and `task_observer.rs` also consume the record. Moving the family therefore
  needs a neutral task projection for events, or an accepted event-payload
  change, a decision, not a mechanical move. `session_schedule` is separately
  pinned by `SessionScheduleStore` in `core::traits`, which is the EVE-897
  pattern.

* **Session SQL store becomes a typed context extension**: Removed
  `ToolContext::sqldb_store` and moved the whole `session_sqldb` family,
  store trait, value types and error, from `everruns-core` to
  `everruns-platform` (EVE-897, first family). The field was the only thing
  pinning the family to the kernel: core named the trait, the trait's
  signatures named the value types, and no core execution path touched either.
  The capability now resolves `SessionSqlDbStoreExt` from the type-keyed
  extension bag core already carried, and the host installs it beside the
  other typed services. `SessionSqlDbStoreRef` and the
  `ToolContextService::SessionSqlDbStore` variant are gone. The capability
  never declared this service in `required_context_services`, so a missing
  store still surfaces as the same structured tool error.

  The remaining ~18 optional service fields (~1250 call sites) follow one
  family per change. This boundary frees `session_sqldb` only. (An earlier version
  of this entry expected `session_task`, `session_schedule` and
  `session_resource` to follow under EVE-888; they do not, see the EVE-880
  closeout below.)

* **Composition root extraction**: Moved `PlatformDefinition` out of
  `everruns-core` into `everruns-host` as `HostComposition` (EVE-887).
  Selecting which capabilities, drivers and host services a deployment runs
  with is composition, not kernel execution configuration, so the bundle now
  belongs to the layer that executes a turn; core keeps the registries and
  service contracts it carries. The fields stay owned by their layers
  (driver registry from `everruns-provider`, capability registry from the
  neutral capability contract, egress and utility LLM from their own
  contracts), no central enum and no vendor branching. Product presets keep
  inventory discovery confined: the server's OSS preset is
  `oss_host_composition`, the worker's is `default_host_composition`, and the
  Framework facade builds its private in-process host from the same focused
  type without importing either preset. A new core guard fails the build if a
  composition root reappears in the kernel under any name.

* **Session sandbox record extraction**: Moved the managed per-session sandbox
, config, persisted state, provider instance and exec/file payloads, the
  `SessionSandboxProvider` SPI with its inventory plugin, and the
  create/resume/pause/delete/init/checkpoint lifecycle helpers, out of
  `everruns-core` into `everruns-platform` (EVE-880), where the sandbox
  capability already lives after EVE-886. One provider-backed sandbox per
  session is control-plane state: a turn reaches it through the capability,
  never through the kernel. Integration providers (Daytona) register against
  platform. The agent-record isolation guard now covers the sandbox record
  types and the provider SPI, and the `Workspace` row moved earlier in the
  same issue.

  `session_sqldb` stayed in core in this change. Its value types are the
  signature vocabulary of `SessionSqlDbStore`, and that trait was pinned to
  core by `ToolContext::sqldb_store`; splitting records from trait would have
  made core name platform types. (That family moved under EVE-897, not
  EVE-887 as this entry first said, see the EVE-897 entry above.) The same
  reasoning held for the session task, schedule and resource records, which
  still have execution-time consumers inside core.

## 2026-08-11

* **Hosted capability extraction**: Moved hosted knowledge, Memory,
  delegation, background/scheduled task, user-hook, citation, model-scout,
  OpenRouter-workspace, and platform-management capability implementations out
  of `everruns-core` into `everruns-platform` (EVE-885). Core keeps neutral
  capability/tool/task/event/delegation contracts, generic collection hooks,
  and type-keyed service extensions. Product presets explicitly compose the
  hosted registry; the Framework preset no longer advertises capabilities whose
  persistence, tenancy, worker, or authorization services are absent.

* **Connection/auth/email infrastructure extraction**: Moved the hosted
  connector catalog (`Connector` trait, `ConnectorRegistry`,
  `ConnectorPlugin` inventory registration) and the system email contract
  with its concrete senders (`EmailSender`, templates, `SystemEmailConfig`,
  `ResendEmailSender`) out of `everruns-core` into `everruns-platform`, and
  the OAuth 2.1 protocol client (`OAuthClient`, `TokenSet`, PKCE, discovery,
  form-encoded token exchange) into `everruns-mcp`, its only consumer,
  as `everruns_mcp::oauth::protocol` (EVE-879, breaking for direct core
  consumers in 0.18). `PlatformDefinition` no longer carries a connector
  registry or email sender; server composition owns both
  (`ServerAppBuilder::connector_registry` / `::email_sender`, OSS presets in
  `crates/server/src/platform.rs`). The `CredentialProvider` boundary moved to
  `everruns-provider` (re-exported by core unchanged). Secret-bearing types
  (`TokenSet`, `PkcePair`, `ProviderCredentials`, `ResendEmailConfig`) now
  redact credentials in `Debug`, with tests. Core dropped its
  `serde_urlencoded` and `eventsource-stream` dependencies; REST/gRPC shapes
  unchanged (OpenAPI byte-identical); the agent-record isolation guard now
  also covers connector/OAuth/email types.

* **Eval/observer/feature-management record extraction**: Moved the persisted
  eval aggregates (definitions, runs, results, dataset exports, targets,
  scorers), the observer records (match rules, judge configuration,
  trace-score lifecycle), and the org/product feature-flag records with their
  management catalog out of `everruns-core` into `everruns-platform`
  (EVE-878, breaking for direct core consumers in 0.18). These are product
  management/reporting aggregates that never participate in a turn. Core
  keeps only `execution_features`, `InternalFeatureFlags` and the resolved
  `ExecutionFeatureDecisions` snapshot consulted at capability-registration
  time, while per-org effective feature decisions are resolved server-side
  and applied by filtering the capability list handed to the worker.
  REST/OpenAPI shapes and stored schema are unchanged; the agent-record
  isolation guard now also covers eval/observer/feature-management records.
  Updated evals, online-evals, citations, and feature-flags references.

* **Session aggregate extraction**: Moved the persisted `Session`
  database/API aggregate, product status/source/activity facets,
  participants, ownership references, previews, timestamps, catalog
  relationships, out of `everruns-core` into `everruns-platform` (EVE-882,
  breaking for direct core consumers in 0.18). Core keeps only the portable
  `ExecutionSession` (correlation values plus the session configuration
  overlay a turn consumes) and the neutral `SessionExecutionState`; the
  stored `SessionStatus` maps to/from it at the adapter boundary, and host
  status mutation acknowledges without returning a record. Server
  repositories and worker adapters project the stored record via
  `Session::execution_session()` at the loading boundary; embedded/local hosts
  lift the execution view back into a minimal record with
  `Session::from_execution_session()` only where they implement platform
  boundaries. REST/gRPC and stored schema are unchanged (OpenAPI byte-identical);
  the agent-record isolation guard now also covers Session records.

* **Harness record extraction**: Moved the stored `Harness` persistence
  record, lifecycle status, hierarchy identifiers, built-in flags, display
  metadata, timestamps, chain-merge helpers, and the built-in provisioning
  templates (`BuiltInHarnessDefinition`, roles) out of `everruns-core` into
  `everruns-platform` (EVE-881, breaking for direct core consumers in 0.18).
  Core keeps only the portable `HarnessDefinition` (effective environment
  configuration); the `HarnessStore` loading boundary resolves parent-chain
  inheritance and enforces archived/deleted validation before host execution,
  so hosts never request or receive a stored Harness. Built-in harness
  composition moved off `PlatformDefinition` onto server composition
  (`ServerAppBuilder::built_in_harnesses`). REST/gRPC and stored schema are
  unchanged (OpenAPI byte-identical); the agent-record isolation guard now
  also covers Harness records.

* **Provider SPI separation completed**: Official wire-protocol provider
  crates no longer depend on `everruns-core` on any edge kind, the last
  dev-dependencies were removed and their tests now build fixtures in-crate
  (EVE-874). A new architecture guard
  (`scripts/lib/check-provider-isolation.sh`, pre-push + CI) forbids direct
  core/host/platform/server dependencies from provider crates and keeps heavy
  core feature subtrees out of provider-only builds; a downstream provider
  fixture proves custom drivers compile against `everruns-provider` alone.
  Updated code-organization.

* **Agent record extraction**: Moved the stored `Agent` and `AgentVersion`
  persistence records, lifecycle status, versioning and publication metadata,
  fork lineage, public-name validation, and persistence helpers, out of
  `everruns-core` into `everruns-platform` (EVE-877, breaking for direct core
  consumers in 0.18). Core keeps only the portable `AgentDefinition` (authored
  execution configuration); the `AgentStore` loading boundary projects stored
  records into it and enforces archived/deleted validation before host
  execution, which consumes the resolved execution snapshot only. REST/gRPC
  and stored schema are unchanged, and a new architecture guard keeps kernel
  crates (core, engine, provider, capability) free of platform record imports.

## 2026-08-10

* **Observability extraction**: Moved telemetry initialization (OTLP exporter
  wiring, tracing-subscriber layers, `TelemetryConfig`/`TelemetryGuard`) and
  the `CompositeEventListener` fan-out out of `everruns-core` into
  `everruns-observability` (EVE-876). Core keeps only the neutral observability
  contracts, the `EventListener` trait, event types, and gen-AI span
  conventions, and carries no OpenTelemetry/exporter dependencies; a new
  architecture guard enforces the isolation and keeps Framework/provider
  builds free of the exporter subtree.

* **Test-support extraction**: Moved deterministic simulation and demo-only
  behavior out of `everruns-core` into the new `everruns-test-support` crate
  (EVE-875): the `llmsim` driver, the in-memory agentic loop, mock test
  doubles, and the fake/demo fixture capabilities. Core has no llmsim
  dependency or feature, product registries no longer register demo
  capabilities, and a new architecture guard enforces the isolation. Updated
  code-organization, capabilities, LLM-driver, sans-IO, and agent-handoff
  concepts accordingly.

* **Single low-level host boundary**: Deleted the `everruns-runtime`
  compatibility crate for 0.18 and retired the runtime compatibility and
  deprecation specification. `everruns-host` is now the only low-level host
  boundary: ordinary applications use `everruns`, advanced hosts use `everruns`
  plus `everruns-host` and focused siblings, and Framework, embedding,
  provider, capability, Lua, and code-organization knowledge name it directly.

## 2026-08-09

* **Live Framework sessions**: Made asynchronous message acceptance the primary
  session contract, with atomic active-turn steering, authoritative routing
  receipts, optional waiting, and request/response as convenience.

* **Framework knowledge ownership**: Defined the application-facing purpose,
  canonical Framework/Runtime/SDKs/Platform terminology, open provider
  boundary, library-experience success bars, and documentation/example contract;
  reframed the foundations runtime specification as low-level 0.17.x host
  compatibility.

* **Framework application boundary**: Established the Framework knowledge
  collection and classified workspace, MCP, plugins, context inspection,
  event-derived history/resume, and schedules as application concerns while
  retaining writable message stores, backend topology, mount primitives, and
  host orchestration as low-level `0.17.x` compatibility surfaces.

## 2026-08-08

* **Navigation information architecture**: Recorded the placement rule that groups the
  shell by what you do with a thing (Chats, Operational, Building, Registries, Quality),
  the worked hard cases, the surface contracts, and the three dismissed options.

* **Agent MCP credentials**: Added durable write-only Agent bindings for MCP
  tool-parameter credentials, model-schema removal, runtime-only injection,
  secure setup affordances, and tenant/non-disclosure threat controls.

* **Platform resource grounding**: Distinguished operation discovery from
  authoritative entity reads, added user-scoped connection preflight, and
  required Platform Chat to report installed, available, attached, and connected
  integration state independently before reusable-resource confirmation.

## 2026-08-07

* **Slate fidelity**: Retired the handwritten experimental page stamp; experimental
  navigation now uses the single Lucide flask marker defined by the design system.

* **Platform behavioral eval**: Replaced the legacy tool-name study with a
  live-server Mira eval for `platform` command sequencing, safety, loop budgets,
  and persisted hourly Agent/MCP/model/trigger state.

## 2026-08-06

* **Platform command surface**: Added the high-risk built-in `platform`
  capability with MCP-parity `discover`, read-only `query`, and mutating
  `execute` tools. Platform Chat now uses the shared command inventory, and the
  worker transport re-establishes the session owner's authorization server-side.

* **Main synchronization**: Migrated the newly landed Sans-IO turn-state and WebMCP
  specifications into the OKF bundle and incorporated their feature-flag and threat-model updates.
* **Migration**: Moved the canonical `specs/` corpus into an OKF v0.2 bundle under
  `knowledge/`, preserving the specifications' semantics while adding concept metadata
  and domain indexes.
* **Enforcement**: Added a local conformance and link checker plus the upstream
  `okf-lint` CI gate. Maintenance rules are recorded in the
  [Knowledge Maintenance Contract](knowledge-contract.md).
