---
type: Specification
title: "Data plane v2: shards"
description: "Shard-native execution for 75 000 agents: one control plane, today's workers as data plane v1, and Raft shards with S3 as data plane v2."
tags:
  - execution
  - data-plane-v2
  - shards
  - scale
---

# Everruns data plane v2: shards

Status: approved 2026-11-09; implementation in progress, step by step (see "Implementation plan").

Goal: run 75 000 agents on Everruns. Backward compatibility is not a
constraint. The shard architecture comes from `everruns/funout` (`0a0c0ec`: shards as Everruns Engine hosting profiles).

## Summary

Everruns splits into one **control plane** for management and two **data
planes** for running agents. The control plane (server + RDS) owns orgs,
users, agents, secrets, connections and billing. Data plane v1 is today's
server-and-workers execution. Data plane v2 is new: shards that hold sessions
in Raft-replicated memory, run turns on their own executors and keep history
in S3. Each org runs on one data plane. Clients manage through the control
plane and send session traffic straight to their org's data plane, so a v2
turn never touches the server or RDS.

![One control plane, two data planes](diagram-dp-overview.svg)

![Logical view: components and data flows](diagram-logical.svg)

![Physical view: production deployment](diagram-physical.svg)

## Why this shape

An earlier version of this plan kept one shared data path and replaced only
RDS's session log with shards. It could not reach 75k: every turn still made
gRPC calls to the server for agents, secrets, usage, budgets, files and MCP
tokens, most of them RDS reads, and NATS and the server stayed on every
turn. Most of the work also went into making old and new paths coexist.

Splitting by data plane fixes both:

- **Nothing central on the turn path.** A v2 turn gets its agent
  definition and sealed secrets from caches the data plane keeps current,
  checks spend against its shard's local allowance, writes only the shard's
  Raft log, and streams to the client from the shard's gateway.
- **Little coexistence work.** v2 orgs never reach the server's session
  features (sessions, messages, events, trace, files), so those need no shard
  path. The server gains a small contract with data planes, nothing more.
- **Capacity grows by adding shards.** Each shard is independent; nothing on a
  turn's path crosses shards.

## Control plane

Owns everything about *what* runs, never the running of it:

- orgs, users, auth, agents, harnesses, capabilities settings, secrets,
  connections, providers, billing;
- the org setting `data_plane = v1 | v2` (shards inside a data plane are the data plane's business);
- the UI and CLI management API, unchanged.

### Contract with data planes

| Direction | What | How |
| --- | --- | --- |
| Control → data | Full agent definitions (revisions), tenant secrets and connections, tenant policy and limits; spend allowances on request | Pushed on every edit from an RDS outbox, retried until acknowledged; stored in the data plane registry, not in any particular shard |
| Control → client | A short-lived signed org token naming the org's data plane | Issued at sign-in or API key exchange; the edge router and gateways verify it with the control plane's public keys (JWKS), no call back |
| Data → control | Usage and cost, session summaries for lists and search, health | Batched feed, async; drives billing roll-ups and the org overview |
| Control → data | Admin: enable, suspend, export or delete an org's data (shards, drains and moves stay internal to the data plane) | Data plane admin API |

Full schema and rules: [cp-dp-protocol.md](cp-dp-protocol.md).

Data plane v1 implements the contract trivially: it shares the control
plane's RDS, so config pushes and the feed are no-ops and its gateway is today's
server.

## Data plane v2

![Inside data plane v2](diagram-dp-shard.svg)

### Shards

A shard is three nodes (one per zone) running one Raft group, ported from
funout:

- **State in memory, replicated.** Sessions (journal and Engine authority state: binding, admitted input,
  epoch, receipts, checkpoints) of any orgs, their usage counters and
  spend allowances, timers, and the other placeable units it hosts (shared
  volumes, schedules). Times and ids travel in commands, so every replica applies the
  same state.
- **The Raft WAL is the only hot write,** group-committed across sessions
  (append commit p50 1.4 ms in funout on one VM; on a three-zone shard with
  EBS it will be several times that, which is why waited round trips per
  turn are a budget). Appends and segment rolls, vote persistence, truncation,
  and purging perform disk work on blocking workers, in call order even if
  their async waiter is cancelled, so a slow disk does not occupy Raft's
  heartbeat threads.
- **History in S3**: immutable segments with messages-only companions,
  packed per store pass ([segment-packs.md](segment-packs.md)), tiered
  compaction, snapshots. Idle sessions keep ~20 KB of metadata in
  memory and page history in when needed.
- **Moves, rebalancing, draining and live membership** as funout built and
  proved them under `kill -9`.

### Placement: sessions, not orgs

Nothing ties an org to a shard. The unit of placement is the **session**
(plus a few other small units: a shared volume such as org Memories, a
schedule), as in funout:

- **Any shard hosts sessions of any org.** Thousands of small orgs share a
  shard; a large org's sessions spread over many shards. A new session goes
  to the less loaded of two random shards (with a mild preference for shards
  already running the org's agents, for warm caches). An org policy can
  pin an org to a dedicated pool of shards, for isolation or noisy orgs.
- **Units move freely.** A move freezes the unit in its source shard, hands
  back the running epoch at the next step boundary, installs the unit's
  metadata in the target, repoints the directory and leaves a forward.
  History is already in S3 and does not move, so a move costs metadata
  only. The rebalancer uses this for hot shards; draining uses it to empty a
  shard.
- **Every placement has a generation.** Each unit carries a placement
  generation that only grows, and each move has a transfer id. Import,
  activation, directory updates, forwards and cleanup all name the
  generation they belong to, and a shard or the directory rejects anything
  older than what it has seen. Shards keep a tombstone with the last
  generation of every unit that left them, so a delayed import from an old
  move (A → B arriving after B → C) is refused rather than revived. The
  destination holds the imported unit **prepared** (not runnable) and
  becomes executable only when the directory commits the new generation;
  only a prepared copy can be activated, so a late duplicate activation
  can't wake a copy that has since started **leaving** (the model found
  that hole when both were one "frozen" state). A move whose import or
  place is lost is abandoned by the source taking the unit back through
  the directory at a higher generation, so the stale prepared copy can
  never be activated and is dropped by generation. Freeze waits for the
  session's pending event batch to commit or fail before it takes the
  image, so no half-written step travels. funout's moves at
  `8ce744b` lack these checks (`Import` accepts any unit the shard doesn't
  hold, `Place` overwrites without a version, `Forward` doesn't name its
  move), so the port adds them, and the move model in "Formal models" is
  written first.
- **The registry** is a small replicated group (sharded by id as it grows)
  that holds what is per data plane rather than per shard: the directory
  (unit → shard), each agent's current revision, tenants (data key, secrets, policy) and the change stream. It changes only
  when a unit is created or moved, an agent is edited or tenant policy
  changes, so its write rate stays low. Gateways and shards cache it; it is
  not on the per-step path.
- **The data plane knows agents, not org configuration.** It has no notion
  of harnesses, org defaults, members or capability settings. The control
  plane resolves those (with the platform's existing resolution code) into
  a **full agent definition** per agent, with a revision number, and sends
  that. An edit to a harness or the org default model makes the control
  plane re-resolve the affected agents and send their new revisions; that
  fan-out happens once, at edit time, off the turn path. Framework apps and
  the platform look the same to the data plane: a session runs an agent
  definition.
  - The org survives only as an opaque **tenant**: an id, its sealed data
    key, its secret and connection-token store, its spend allowances and
    its operational limits.
  - Every change goes onto one data-plane-wide **change stream** ("agent
    A is now at revision R", "tenant T policy changed"); every shard and
    executor subscribes to all of it and drops what it cached. Edits are
    rare, so broadcasting everything costs nothing and nobody tracks who
    hosts what. Sequence numbers detect gaps; a gap drops the whole cache.
  - The executor caches the hydrated agent under `(agent, revision)`, and
    the turn records the revision. A turn keeps that revision until it
    finishes, also across a crash, a hand-off or a move: an activation for
    an unfinished turn carries the turn's retained revision, and only a new
    turn gets the current one. A tool operation that is waiting (approval,
    detached call) also records the tool's implementation version and its
    effective arguments, and resumes only on an executor that has them.
- **Execution context: who a turn acts for.** Some access depends on the
  person, not the agent: a person's own MCP connections and OAuth tokens
  are exposed only when that person wrote the input or takes part in the
  session. An agent definition can't hold that, so each admitted input
  carries an **execution context**: the verified author (from the org
  token at the gateway), the session's participants, and the resource
  grants the agent definition allows for them. The executor resolves
  per-person connections from the tenant secret store using that context,
  as today's user-MCP layer does with the verified input author.
- **Credentials and suspension have a freshness bound.** A connection
  token is refreshed by one holder at a time: the refresher takes a short
  lease on the connection in the registry, writes the new token with a
  higher revision, and a token with a lower revision (a delayed feed, an
  old full snapshot) never overwrites it. Suspension and policy changes go
  out on the change stream, and every executor, stream node and egress
  proxy must have heard from it within 30 s; past that it finishes the
  current model or tool call and starts nothing new until it catches up.
  So suspension is immediate when the data plane is connected and takes at
  most 30 s through a partition. During a control plane outage longer than
  the 10-minute token lifetime, new clients can't sign in, while running
  sessions continue.
- **Budgets stay in the control plane, enforced with allowances.** The
  control plane's ledger and usage policies (notify, ask to continue,
  stop) remain the single source of truth. A shard that runs a tenant's
  turn holds a small **spend allowance** for that tenant, granted by the
  control plane; it spends from it locally (no call per turn) and asks for
  more when it runs low, reporting what it used. The control plane sizes
  each grant from the remaining balance (smaller as it nears zero). The
  product guarantee is a **strict cap on authorized spend**:
  - Every grant has an id and is reserved in the ledger when issued.
  - Before each chargeable operation (a model call, a sandbox lease, a
    paid tool) the shard reserves that operation's maximum cost from the
    allowance (for a model call: prompt plus `max_tokens` at the model's
    price) and settles the actual cost after it. A turn never starts a
    call its allowance can't cover.
  - The shard reports usage per grant. A grant is closed only by the shard's
    final settlement for it, never by time: an expired grant stops being
    spendable at once, but its reserved amount returns to the balance only
    when the settlement arrives. If a shard is lost, its open grants count
    as fully spent until disaster recovery reconciles them.
  - So the sum of grants can never exceed the balance. Actual cost can pass
    a reservation only when a provider bills more than the declared
    maximum, and that difference is reported as an overrun.
  If the control plane is down, shards keep running until their allowances
  are spent, then new turns wait rather than fail. Policy actions such as
  "ask to continue" come back as tenant policy changes on the change
  stream. Operational limits (concurrent sessions, rate limits) are only
  safety nets: plain per-shard caps from the tenant policy, no coordination.
- **Org-wide lists** (the Sessions page) are served by the control plane
  from the session summaries it receives on the feed, so they may lag a
  second or two; nothing fans out over shards and nothing is written to the
  registry per turn. Search over content uses the query service.

### Upgrading code

Moves are what make every upgrade safe:

- **Executors** are stateless: a rolling deploy hands epochs back at step
  boundaries and other executors resume (no moves at all).
- **Shard nodes, compatible change** (the common case; shard state follows
  the same additive rules as the session protocol): rolling restart one
  replica at a time; Raft keeps quorum, sessions keep running.
- **Shard nodes, breaking change or a risky release:** blue/green shards.
  Start shards on the new release, mark old shards draining, the rebalancer
  moves their units over at a controlled rate, and empty old shards are
  retired. Mixed releases coexist, so the directory and move protocol
  stay compatible across adjacent releases (checked in CI).
- The same drain handles shard replacement, zone evacuation and shrinking
  the fleet.
- Gateways keep a bounded, expiring session placement cache. A miss asks the
  directory, and a move response replaces a stale entry; old sessions cannot
  make a long-lived gateway retain placement hints without limit.

What the canary upgrade qualification (2026-11-20) showed, and what holds
until mixed releases are checked in CI:

- Nodes now expose their supported protocol range and the shard's active
  protocol in inspection. The active version survives snapshots, and startup
  and snapshot installation reject a version newer than the binary supports.
  Raft requests and responses also advertise the readable range in
  `x-agentd-protocol` as `<min>-<max>`; older peers omit it. Legacy snapshots
  count as version one. Version two is decoded before it can be written. An
  admin may `POST /v1/shards/{shard}/protocol/finalize` with `{"version":2}`
  only after every current Raft member, including learners, advertises the
  new range; a committed membership change invalidates a stale check. New
  learners must decode the active version before joining. Other command
  writes are checked against the shard's committed active version.
  The mixed-binary CI proof rolls a live three-node shard from the fixed
  pre-ratchet commit, transfers leadership during a turn, rejects an early
  ratchet, then completes turns after finalization. Control-plane capability
  negotiation remains a prerequisite before removing the matched-pair
  upgrade procedure below.

- **The control plane and shards upgrade as a matched pair, with v2 writes
  paused.** Neither order works on its own: a newer control plane refuses
  an older shard's host calls it no longer serves, and a newer shard needs
  host calls an older control plane lacks.
- **With the edge down**, requests fall back to the control plane. For a v2
  session it answers from the session's shard or with 503, never from the
  v1 store (the session database API, `session_databases/plane.rs`, was
  the last path that read the v1 store).
- **Rollback is a restore, not an image swap.** An older control plane
  refuses newer migrations, and an older shard cannot read newer Raft
  records. Restore the pre-upgrade restore point with writes paused
  ([Disaster recovery](#disaster-recovery)); never start older binaries on
  upgraded volumes. A shard refuses to open a log holding an intact record
  it cannot decode (`wal.rs`) rather than cutting it off as a torn tail,
  so from this release on an older shard stops instead of truncating
  acknowledged writes.
- Data plane v2 has no production data yet (2026-11-21): a release that
  changes shard state rebuilds the test fleets instead of migrating them, so
  v2 sessions' SQL databases left in the control plane's store before
  shards held them (everruns#5537) are not imported.

### Gateways

Every shard node serves the `/v1` session API (create session, send message,
read events, SSE, cancel, approvals, tool results) with the same shapes as
today. Clients never call a gateway directly: one public API
(`api.everruns.com/v1`, one token) sits behind a stateless **edge router**
that verifies the org token, sends `/v1/sessions/*` of v2 orgs to the
session's shard and everything else (and v1 sessions) to the control plane. The
UI, CLI and SDKs keep one URL, a session move between shards is invisible to
them, and the control plane stays off the message path. Streaming is
described under "Live streaming" below. No NATS. Org-wide session lists come from the control plane (feed summaries).
The edge caches a missing session for 30 seconds only after every directory
member explicitly answers that the session is absent. A timeout, malformed
reply or unavailable directory returns 503 and is never cached as absence.
Tenant authorization and directory placement queries use the shard's Raft
read index and wait for the responding replica to apply it. They do not add
read-only entries to the log. During a mixed-version rollout, the gateway
falls back to the old proposal route when a node lacks the query route.

### Executors

Executors are **one shared pool per data plane** (stateless pods, KEDA on
running plus waiting turns across all shards), not a pool per shard: sessions
of any org are spread over every shard, so per-shard pools would fragment
capacity. Executors pull work with **credits**: an executor splits its free slots
among the shards it talks to and never offers the same slot twice (a shard
holding an unused credit returns it after a short timeout, and the
executor re-offers it elsewhere; a credit whose executor hung up is
dropped at once, so affinity never waits on an executor that is gone). A shard's leader hands out an activation
only against a credit, so an executor can't be oversubscribed, and each
shard has a **per-shard cap** on running turns so one hot shard can't take
the whole pool. Dispatch has **soft affinity**: a shard offers a
session's activation first to the executor that ran it last, if that
executor has a credit, and otherwise to any. **Quarantine**: a turn whose
holders died twice without progress gets its last claim before the poison
guard seals it on a quarantine executor (`--quarantine`, one slot), where it
can take down nothing but itself; ordinary turns never go there, and a
fleet without one runs such a turn as before (`dispatch.rs`). Its one slot
pulls from one shard at a time, so it announces itself to every shard (a
pull of zero credits) and rotates the slot; without that only one shard
knew it existed. What one
turn will need can't be known up front, so containment, not estimation,
limits the blast radius (prod 2026-12-07: one Developer turn killed two
1 GiB executors 19 times, each kill ending about 60 other turns). What
does bound an executor is that every way data enters it is capped per
reply: MCP responses 16 MiB (`core/mcp/http/body.rs`), web fetches at
fetchkit's body limit, workspace file reads 32 MiB, a session's history
32 MiB (`MAX_EVENT_HISTORY_BYTES`), upstream error bodies 8 KiB, and shard
reads paged. Sandbox file copy-out, the one uncapped way in, goes away
with the session files redesign. Affinity alone doesn't keep a
session warm, because Engine rebuilds its stored view per epoch, so each
executor keeps a bounded cache of immutable context (history segments,
checkpoints) across activations, and Engine's per-session handles on an
executor sit behind an LRU so an executor doesn't slowly accumulate every
session it ever touched. The bench measures cache misses and S3 reads per
warm turn rather than assuming zero. **Each shard is an Everruns Engine hosting
profile**, as funout now does: the shard implements Engine's
`SessionHosting` SPI (admission, journal, receipts, execution epochs and the
wakeup obligation in one consistency domain, every operation a Raft
command, Engine's shared command reducer running inside apply), and an
executor runs `Engine::activate`. Turn logic, steering, durable waits,
cancel, approvals, tool results and recovery are Everruns' own code; the
shard owns only replication, placement, moves, unloading and S3. Everruns'
hosting conformance suite runs against a shard.

What the executor adds is the **platform host**: hydrating agents from
definitions, an `EnvironmentFactory` that reopens the session's workspace
from the shard (see [fs.md](fs.md)), secrets unwrapped with the org's KMS
data key, and usage written with the epoch's entries.

**Fewer waited writes, without weakening durability.** As first ported to
Engine hosting, a funout turn made 23 sequential authority writes, each
waiting for its own commit (87% of an activation). funout's adapter cut
that to about 11 by sending lifecycle events in the background with
predicted sequence numbers. That returns a not-yet-committed result
through Engine's crash-durable `EventLog`, so a listener can see a
completed output that a crash then erases, and an input admitted mid-step
takes the predicted sequence, fails the batch, and re-runs the model call
with its usage never recorded. v2 does it in Engine, with an explicit
boundary instead:
- Events of a step go into a **pending batch**. The authority assigns the
  final sequence numbers when it commits the batch; listeners, SSE and
  the feed see an event only after that commit. A batch commits whole or
  not at all, and its batch id has a receipt, so a retry after a lost
  acknowledgement gets the original result.
- **Admission doesn't take journal sequences while an epoch is live.** A
  message that arrives mid-step goes to the inbox and is journaled at the
  next step boundary (steering keeps working, at step granularity).
- Some writes stay waited: authorizing a tool that isn't safe to repeat,
  the canonical model decision, and accounting settlement.
- **Every provider call is an attempt.** Before dispatch the executor
  durably records the attempt with its reserved maximum cost; after it,
  exactly one settlement, or an explicit "unresolved" state if the process
  died before usage came back. Unresolved spend stays reserved until
  reconciled, never counted as zero. A retry that makes a second billable
  request is a new attempt.
- `session.started` lives in the authority state, so an activation
  doesn't read the oldest history segment to check it.

The bench counts **waited authority round trips per turn**, per phase and
per model or tool call, with a target of 5 or fewer for a chat turn. On a
three-zone shard each wait is an executor-to-leader hop plus a quorum
fsync, so this count times that latency is the turn-overhead floor. The
target is per workload, never a reason to drop a required barrier.

**Agents are data the data plane keeps.** The control plane resolves each
agent fully (instructions, model, capabilities, MCP servers, sealed secret
references) and pushes the definition into the data plane as a numbered
revision stored in S3; every revision a session or trace refers to is
kept. A session points at its agent. When a **new turn** starts, the shard
resolves the pointer to the current definition (cached); the turn record
keeps `(agent_revision, protocol_major)`, and every later activation of
that unfinished turn (after a crash, hand-off or move) hydrates that
retained revision instead. The definition goes to Engine with the
activation (`prepare_activation`). Every revision is kept in S3, so
serving an old one needs no pinned executor; what it does need is an
executor whose native tools and hydration declare that they still support
it, which is a compatibility identity separate from the JSON schema. The
executor hydrates the live agent from the definition (pure CPU,
milliseconds), caches it by agent and revision, and drops it when unused. No agent
registry and no resolver call: the control plane is off the turn path, so
sessions keep running while it is down, and an edit applies at the next
turn. Framework apps keep code-registered agents; for them the definition
is the code.

**Supported rolling upgrades never stop or suspend sessions.** Engine's session binding pins
the agent identity and the session protocol major, never a release (funout
made the same change in `8ce744b`). A
rolling deploy works like today's worker drain: an executor that is
stopping hands its epochs back at the next step boundary
(`SessionEpoch::hand_off`) and another executor resumes them from the
journal. The session protocol (journal event types and payloads, reducer commands)
is versioned. Additive changes need no bump, with one rule about what
"additive" means: new optional fields are ignored by older readers, and new
**informational** event types (diagnostics, metrics) are skipped, but a new
event type that changes execution (an approval, a cancel, an operation
state) is declared **execution-critical** and listed as a capability the
session requires. Dispatch only sends a session to an executor that has
every capability the session's journal uses; an executor that meets one it
doesn't know stops and hands the epoch back rather than guess. A breaking
change bumps the major. Each
session records its major, each executor declares the range it supports,
and dispatch only hands a session to an executor that covers it. Once the
whole fleet supports a new major, the authority upgrades sessions at a
turn boundary; the next release can drop the old one. CI checks that event
payloads accept unknown fields and replays stored journals of every
supported major.

### Live streaming

Two kinds of events reach a watching client: **committed events** (durable,
in the journal) and **token deltas** (live typing, never stored). Engine's
listeners carry committed events only, so funout lost deltas when it moved
to Engine hosting; v2 adds them back with a small Engine hook (plan step 1).

- **One stream node per session.** Within the session's shard, one of the
  three nodes serves all of that session's live streams, chosen by
  rendezvous hashing of the session id over the shard's **committed
  membership view** (the Raft configuration plus a view generation, not
  each component's own idea of who is alive). The edge router caches
  session → shard (from the directory) and computes the node itself, so an
  SSE request takes one hop; every watcher of a session lands on the same
  node. Edge and executor send the view generation they hashed with; a
  node that isn't the owner in the current view redirects with the new
  view instead of serving.
- **Committed events** come from that node's own replica as it applies
  them, so no extra copy is made.
- **Deltas go straight from the executor to the stream node** (same hash,
  no lookup), over the connection the executor already holds to the shard,
  and never touch Raft or disk. The node drops them when the session has
  no watchers, so an unwatched turn costs nothing.
- **Fencing:** deltas carry `(turn, step, attempt, seq)`, where the
  attempt is the durable model-call attempt above, and the stream node
  accepts them only from the executor holding the session's current epoch.
  The committed event that ends an attempt closes it; later deltas for
  that attempt, or deltas from a replaced attempt, are dropped.
- **Resume:** a reconnecting client resumes from its last committed event
  id (`since_id`); deltas missed while disconnected are not replayed, as
  today. If the node it lands on hasn't yet applied up to `since_id`, it
  waits until it has (or redirects); a cursor never moves backwards. The
  stream node finds the cursor and replays committed history one byte-bounded
  event page at a time. Each node caps concurrent watchers at 1,024; a slow
  watcher cannot hold a stream task past its five-minute connection cycle.
- **Engine hook (step 1):** `SessionEpoch::live_deltas` hands an epoch's
  deltas to the host as `LiveDelta { fence, attempt: (turn, stream), seq,
  event }`. Until durable model-call attempts land, the stream is the
  assistant message id (the tool call id for tool output, the atom
  execution for thinking); a committed `output.message.completed`,
  `tool.completed` or `reason.completed` closes it on the executor too.
- **Moves and failures:** a move ends the stream with a `moved` event;
  the client reconnects and the edge re-resolves. If the stream node dies,
  the hash picks another live node and clients reconnect with `since_id`.
- **Tests:** a stale publisher after its epoch is lost, edge and executor
  on different membership views, reconnect to a lagging follower, and a
  move during the replay-to-live handoff.
- **Watcher slots:** the stream node prunes abandoned slots periodically,
  amortizing the map scan across subscriptions rather than scanning on every
  new watcher.
- **Load:** deltas are the heaviest live traffic (tens of thousands of
  small messages per second per shard at full load); they are batched per
  session every ~50 ms and the stress bench has a budget for them.

Executors are separate from the shard's three state nodes on purpose: in
funout, turns on the same nodes delayed Raft heartbeats until a node cap of
256 turns was needed. Separate pods keep consensus stable and let turn
capacity scale in seconds.

### Life of a message

![Life of a message in data plane v2](diagram-dp-seq.svg)

### What a turn needs, and where it comes from

| Need | v1 (today) | v2 |
| --- | --- | --- |
| Agent, harness, capabilities | gRPC → server → RDS | Full agent definition handed over with the activation (cached by agent and revision) |
| Secrets, provider keys | gRPC, decrypted by server | Tenant secret store holds them sealed; executor decrypts with the org's KMS-wrapped data key |
| Budget check, usage | RDS ledger | Control plane ledger; shards enforce locally from spend allowances it grants |
| Session log | RDS `events` | Shard Raft log + S3 |
| Files | Session file storage via server | Workspace tree: root and recent changes in the shard, contents in S3 by hash ([fs.md](fs.md)) |
| Sandboxes, MCP, web tools | Executor calls provider; records via server | Executor calls provider; records in shard state |
| OAuth tokens (MCP, connections) | Server refreshes | Tenant secret store; the data plane refreshes and reports the new token on the feed |
| Schedules, triggers | Durable scheduler in RDS | Timers in shard state; inbound webhooks go through the edge router to the data plane |
| Streaming | NATS | Shard gateway |

### Where things live

| Thing | Source of truth | Copy or cache | On a turn's path |
| --- | --- | --- | --- |
| Agent, harness, capability config | Control plane RDS (edited via UI, CLI, API) | Full agent definitions by revision in S3; current revision in the registry; executor cache | Cached definition only |
| Org secrets, provider keys, OAuth tokens | Control plane RDS, encrypted | Tenant secret store in the registry, sealed with a per-org data key (envelope encryption, key wrapped by KMS) | Executor unwraps the data key via KMS (cached) and decrypts in memory; shard nodes never see plaintext |
| Session secrets (set during a session) | Shard state, sealed with the same org data key | | Yes, local |
| Session log | Shard Raft log, then S3 segments | | Yes, local |
| Session files (workspace) | Root and recent changes in shard state; tree nodes and contents in S3 by hash ([fs.md](fs.md)) | Executor cache, data plane chunk cache | A commit is a Raft entry; large contents go through the chunk cache to S3 |
| Session SQL database | Index in shard state; each database one SQLite file in S3 by hash (`blobs/{sha256}`), a new file per write | Executor working copy | A write is a blob put plus a Raft entry; reads run on the warm copy |
| Org Memories (shared, mountable) | A shared volume: a placeable unit on some shard (movable like a session), tree in S3 | Read-only mounts read S3 directly; writes go to the shard hosting the volume | Reads local to S3; writes one hop to the volume's shard |
| Traces (one session) | The session log itself; full model prompts stored as S3 objects referenced from `llm.generation` | | No; read by the gateway on demand |
| Traces (across sessions: costs, monitoring, reporting) | Analytical copy in S3 written by the shard's segment writer (the trace-store format: "an analytical copy, never a journal") | Catalog entries as Raft commands in the writing shard | No |
| Usage, budgets | Control plane ledger and usage policies | Spend allowance per tenant in the shard; usage feed back | Yes, local (allowance) |
| Egress | Policy (allowlists, caps, kill switch) in the tenant policy | | Every outbound call of executors and sandboxes goes through the data plane's egress proxy pool; the shard signs a per-turn proxy token the proxy verifies locally; egress usage joins the turn's usage counters |

#### Trace and session search in v2

This follows the separate trace and session search proposal (DataFusion +
Parquet for structured search and aggregation, Tantivy for word and phrase
search, S3 for immutable indexes and payloads, an async exporter publishing
through a catalog). In v2 its PostgreSQL part maps onto the shard:

| PostgreSQL role in that proposal | v2 |
| --- | --- |
| Live execution, session metadata | Shard state |
| Permissions | Org token from the control plane; queries are scoped to one org |
| Deletion visibility | Tombstones in shard state, applied before counts and pagination |
| Catalog (atomic publication) | Catalog entries as Raft commands in the shard that wrote them: an index is visible once its entry commits |

- **Exporter:** the shard's segment writer, which already writes immutable
  history segments, also builds Parquet files and Tantivy segments for the
  same events, off the turn path, and commits their catalog entry.
- **Query service:** stateless pods in the data plane (DataFusion + Tantivy
  readers with local caches), scoped by org token, reading a consistent
  catalog snapshot from each shard in the org's **catalog lineage** and
  fanning out.
- **Catalog lineage is not placement.** Indexes stay where they were
  written even after every session of the org has moved away. The
  registry records, once per org and shard, that the shard holds index
  entries for the org (a rare write), and queries use that list, not
  current session placement. Draining a shard hands its catalog entries to
  another shard before retirement, and deletion tombstones apply to every
  historical segment and to cached query plans. Test: index on A, move all
  the org's sessions to B, retire A, then query and delete through B.
  This must hold before search or analytics are enabled for v2 orgs.
- **Freshness:** results report how far the index lags; the unindexed tail
  can be merged from shard memory when a query needs it.

Today, by comparison: config, secrets, session files metadata, Memories and
traces all live in RDS (file bytes already in S3), and the egress proxy is
one shared service with its own limits store.

### Storage in S3

![S3 layout](diagram-s3.svg)

One bucket per data plane and region, `s3://everruns-dp2-{env}-{region}/`.
S3 holds bytes; the shard holds the truth about which bytes matter.

**Keys** (org first, so export, deletion and per-org encryption context
work by prefix, and random org ids spread load across S3 partitions):

| Key | What | Written by | Read by |
| --- | --- | --- | --- |
| `orgs/{org}/sessions/{session}/log/{from}-{to}.seg` | Session history: one object per flush, with events, messages and prompts sections and a footer index. Compaction writes larger replacement segments (funout's tiered compaction, messages-only companions) | Shard leader (segment writer) | Executors (range read of the messages section from the newest checkpoint), gateway (history pages, trace view, full prompts) |
| `orgs/{org}/blobs/{sha256}` | File, attachment, image and memory bytes, content-addressed, so fork and copy share them | Executors, gateway uploads | Executors (local cache), gateway downloads |
| `orgs/{org}/index/parquet/{shard}/{date}/{seq}.parquet`, `orgs/{org}/index/tantivy/{shard}/{segment}/` | Trace and session search indexes | Shard leader (exporter) | Query service |
| `orgs/{org}/exports/{export}.tar.zst` | Org export, used to move an org between data planes or for a download | Control plane admin job | Control plane, importing shard |
| `shards/{shard}/snapshots/{raft_index}.snap` | Raft snapshots, last three kept | Shard leader | Replicas that fall far behind, recovery |

**Rules**

- **Write once.** Every PUT is conditional (`If-None-Match: *`); a retry
  finds the same key. Nothing is overwritten, so readers never see a torn or
  changed object and caches never go stale.
- **Shard state is the index.** Which segments cover a session, which blobs a
  manifest points to, which index files are published: all Raft state. S3 is
  never listed on a hot path. An object without a committed reference is
  invisible and is cleaned up by the sweeper.
- **Encryption.** SSE-KMS with bucket keys (one KMS call per bucket key, not
  per object). Secrets never go to S3 except sealed inside Raft snapshots.
- **Lifecycle.** Segments replaced by compaction and old snapshots are
  deleted only after no supported restore point refers to them (see
  "Disaster recovery"), since they are copies. History older than
  30 days moves to Intelligent-Tiering.
- **Soft delete.** Deleting a session or org writes a tombstone in shard
  state; reads and counts respect it at once. Original bytes are removed only
  by an explicit org deletion job, never by retention, matching the rule that
  records are never purged.
- **No blob garbage collection.** Blobs are shared across the org's
  sessions while reference counts would live in separate shards, so local
  absence of references proves nothing. Blobs are removed only by the
  explicit org deletion job, which matches the data rule that records are
  never purged. If storage cost ever needs it, a global mark-and-sweep over
  every shard and restore point is a separate design.

**Cost and load, estimated.** At 1 250 turns/s with one flush per turn, about
1 250 segment PUTs/s plus blob PUTs from file writes. S3 handles 3 500 PUTs/s
per prefix, and org-first random prefixes spread it further. Group flushing
(several sessions' events in one segment) is the fallback if PUT cost
dominates; funout's per-session segments are the starting point. PUT cost
did dominate (5.7 PUTs per coding turn, 2026-11-26), and segments now go
into one pack per shard per store pass ([segment-packs.md](segment-packs.md)). Reads are
mostly range GETs that executors cache; with session affinity most warm
turns read nothing from S3, and the bench reports the miss rate.

## Features, in stages

v2 starts small and grows; a feature missing in v2 is hidden for v2 orgs.

1. **Core**: agents, harnesses, sessions, messages, SSE, built-in
   capabilities and tools, model providers, usage and budgets, cancel,
   approvals, client-side tools, compaction.
2. **Platform**: session files, MCP servers, sandboxes, schedules and
   triggers, detached tool calls, agents using agents.
3. **Integrations**: Slack and other channels, observers and evals, trace
   exports, analytics export to a warehouse.

## Scale estimate for 75 000 agents

From funout `0a0c0ec` on one 4-vCPU VM (three replicas of one shard),
under Engine hosting, with simulated chat agents: about **115 turns/s per
shard, flat** over 40 sessions × 5 000 turns (p50 100 to 130 ms, 390 to
470 MB RSS per node). The pre-Engine driver did 131/s (and 75 000
sessions on 2 shards at 251 turns/s), so Engine hosting is about 12% and
40 ms p50 behind. Not yet measured under Engine: the 75k-session run, CPU
per turn, and memory for Engine's per-session handle.

If each of 75 000 agents takes a turn a minute, that is ~1 250 turns/s.
At 115 turns/s that is 11 shards **at saturation** (98% utilization, no
room for a lost node, platform work or backlog), so it is a lower bound,
not the estimate: with headroom for one shard's worth of failure and 70%
target utilization, plan on about 16 shards (48 state pods) until step 0
measures shards on separate machines per replica. Executors are sized by
concurrent turns (at ~2 MiB per running turn, 7 500 running turns need
~15 GB across the pool). Platform turns cost more CPU than funout's sim
agent; the stress bench (plan steps 0 and 6) measures the real numbers.

These are hypotheses, not capacity results, and they move a lot with a few
assumptions:

| Assumption | What it changes |
| --- | --- |
| One turn per agent per minute | 1 250 turns/s; agent count alone says nothing about load |
| Average turn takes ~6 s | ~7 500 running turns, ~15 GB of executor memory |
| Average turn takes 30 s | ~37 500 running turns, ~73 GB of executor memory |
| One history PUT per turn | ~108 million PUTs a day before blobs, indexes, replication and compaction |
| Workspace deltas near the 64 KiB cap | ~4.9 GB of shard state, ~14.7 GB across three replicas |
| Commit latency from one VM | Says nothing about three-zone network and EBS latency |

The 115 turns/s result relies on funout's background-append pipeline,
which has the durability problem described under "Executors"; it becomes
the qualified baseline only after the bench reruns it with the committed
batch boundary. None of these is a v2 capacity number until the bench
reruns them on the real path. Shared services (egress proxies, chunk cache, KMS, cold
definition reads) get their own saturation and failure budgets, and
analytical export, compaction, snapshots and SSE fan-out run with resources
isolated from consensus.

## Layout

```text
crates/agentd/          everruns-agentd: Raft state machine, WAL, S3 store, directory,
                        moves, rebalancer, gateway (/v1), node binary
  benches/  tests/  scripts/   (fleet, chaos, soak, scale, many_sessions,
                                big_context, prove_*, ported from funout)
crates/shard-executor/   executor binary: Engine + platform host (agent hydration,
                        environment factory, usage), no turn logic of its own
crates/agentd-testkit/  unpublished: sim executor, load and check tool
crates/server           data_plane module: org setting, agent resolution + config outbox,
                        tokens, allowances, feed ingest
```

`shard-executor` is separate because it links the platform runtime (heavy),
while the shard nodes stay small. Deleting v2 later means removing three
crates and one server module; deleting v1 means removing workers and the
server's session domains.

## Testing

Testing is a deliverable of every phase, not a later phase. This section is the target; what runs today, and which check covers which promise, is in [testing.md](testing.md). funout's habit stays: a whole data plane runs on one machine with no database, control plane, cloud account or real model. Every run ends with an invariant check over every session, and a red check fails the run.

### Simulators (`crates/agentd-testkit`, unpublished)

| Real thing | Simulator |
| --- | --- |
| Model providers | llmsim with the prod mix (Luna, Sol, Muse, long tool calls), controllable latency, errors and stream cuts |
| Executor (shards-alone level) | Sim executor: Engine-shaped activations without platform code |
| S3 | In-process object store, or local SeaweedFS for conditional PUTs and range reads; fault mode (slow, 5xx, throttling) |
| KMS | Local key service with the same wrap/unwrap API |
| Control plane | Fake that serves `/dp/v1` (config changes, allowances, feed sink, JWKS) from files, with a "down" switch |
| Disk | fsync delay shim (`LD_PRELOAD`, as in the stress bench) to model EBS latency |
| Network | Fault layer in the shard transport: drop, delay, partition one node or a whole zone |
| Sandboxes, MCP, web | Test tools with known side effects, so "ran exactly once" is checkable |

### Invariants checked after every run

- Every accepted input has exactly one durable disposition (a new turn, steering into a running turn, or a recorded rejection).
- Journals are dense, ids are unique, and replicas agree byte for byte.
- Each logical tool operation (by its operation id and idempotency key) had at most one external effect, also across moves, restores and lost acknowledgements.
- Every provider call attempt was recorded before dispatch and has exactly one settlement or an explicit unresolved state; no usage is lost when input arrives mid-step.
- No listener, stream or feed saw an event that was not committed.
- No placement generation ever went backwards in a shard or in the directory.
- Feed records and grant settlements reached the control plane exactly once by id, and authorized spend never passed the balance.
- No committed file write was lost, and forks are independent.
- Every session is in exactly one shard, and the directory agrees.
- After an upgrade, no session was suspended for build or protocol reasons.

### Levels

1. **Shards alone, sim executor.** Fleet, chaos (`kill -9` of leaders and followers), partitions, soak, scale (75 000 sessions on one machine, as funout proved), large messages, long sessions (200 000 turns), moves, rebalance, scale in and out, blue/green drain.
2. **Shards + real executor** (Engine plus platform host), with llmsim, the fake control plane and file-based agent definitions. The same chaos and invariants, plus Everruns' hosting conformance suite against a 3-node shard.
3. **Full v2 locally.** Real control plane, edge router, shards, executors and UI via `start-all` with a v2 data plane. Covers e2e tests through the UI and API, CP-down (sessions keep running, turns wait once allowances run out), config changes during turns, and token expiry.
4. **Upgrade tests.** A mixed-release fleet built from the previous release tag: rolling executor deploy mid-turn, rolling shard restart, blue/green shard drain, and replay of stored journals from every supported protocol major. Pass means zero suspended sessions and all invariants green.

### Stress bench with budgets

`just stress-v2` extends today's `scripts/stress`:
- It runs levels 1 and 2 at fixed loads (100, 1 000, 10 000 and 75 000 agents) and a sweep runner for tuning knobs (batch size, writes in flight, executor slots, segment size).
- It reports cost per turn against a written budget, like the 8k budgets: CPU per turn (shard, executor), fsyncs and WAL bytes per turn, S3 PUTs and GETs per turn, memory per idle and per active session, Raft commit latency, and platform overhead per model call (p50 and p99).
- Each budget has a "fits 75k" line. A change that regresses a budget fails the bench, the same gate the 8k program used.
- The **long-session gate** is part of it: 200 000 turns, with throughput and per-turn latency flat as sessions grow. This closes the Engine hosting regression first.

### CI tiers

| When | What |
| --- | --- |
| Every PR touching `crates/agentd*`, hosting or the executor | Unit and state-machine property tests, hosting conformance on a shard, a 2-minute chaos run with invariants, protocol contract tests (`/dp/v1` schemas, unknown-field tolerance) |
| Nightly | Soak (1 h chaos), 75k scale, long-session gate, upgrade tests against the last release, stress bench with budgets; results posted with a trend |
| Weekly | Large-org and many-small-org placement runs, zone loss |
| Before each prod ramp step | The same stress profile against EKS with llmsim; prod is only the final check, never the discovery tool |

There are no `#[ignore]` tests: what can't run on every PR runs nightly or weekly, and examples use real models.

### Formal models and deterministic simulation

Running many shards finds the bugs that are common. The dangerous ones sit at a few known interleavings: a leader change in the middle of a group commit, an epoch expiring while its holder's write is in flight, a move racing a hand-off, a snapshot installed during segment compaction. Three tools target those directly. funout has none of them today.

1. **Formal models of our protocols (TLA+, checked with TLC or Apalache).** Raft itself is openraft's, so the models cover what we build on top of it:
   - epochs and fencing;
   - session moves (freeze, hand-off, install, forward) and the directory, including a move while an event batch is pending;
   - turn admission and exactly-once completion;
   - file commits against the workspace root;
   - spend allowances;
   - the config change stream.

   The safety properties are the same invariants as above: one writer per session, never two owners during a move, no lost commit, a bounded overspend. Small models (3 nodes, 2 shards, 3 sessions) explore every interleaving and find the protocol bugs before code exists. Each model is written in the same phase as the protocol it covers.
2. **Deterministic simulation of the real shard code** (FoundationDB style; madsim or turmoil):
   - The shard runs under a seeded scheduler with simulated network, disk (fsync latency, torn tail writes, full disk) and clock.
   - Load is logical rather than wall-clock, so a seed runs millions of commands (heavy multi-session load, long sessions, oversized entries split into pieces) in seconds of CPU.
   - Code marks **points of interest** with `buggify!` hooks: before and after fsync, between Raft apply and segment flush, mid-move, at epoch expiry, around the snapshot install. The simulator fires faults and reorderings preferentially at those points.
   - A failing seed replays exactly, and becomes a regression test.
   - The point list is derived from the models: every model action that interleaves with another becomes a hook.
3. **Trace checking.** Simulation runs emit protocol events that are checked against the TLA+ model's transitions, so the code can't quietly drift from the spec.

**Finding where load hurts:** a simple queueing model of the leader (group-commit batch size, writes in flight, apply cost, flush cost) predicts saturation points: batch-size cliffs, the 64 KiB entry cap, queue growth on long sessions. The simulator and the stress bench then aim straight at those points, instead of searching blindly with more shards.

**CI:**
- Every PR: model checks and about 10 000 simulation seeds.
- Nightly: millions of seeds, with new failing seeds filed automatically.

The simulation harness lands in plan step 5, with the first models (epochs, moves) before the move code is ported. The first models (moves, spend grants, feed) are in [models.md](models.md).

## Disaster recovery

The bar is what RDS gives us today: no loss from a node or zone failure, a
small stated loss window from anything worse, and a point-in-time restore.
The resulting promises, per failure, are in [guarantees.md](guarantees.md).

| Failure | What happens | Data lost |
| --- | --- | --- |
| One node or one zone | Raft elects a new leader on the surviving quorum; the replaced node catches up from a snapshot and the log | None |
| A shard loses quorum (two zones, correlated disks) | The shard is rebuilt from its last snapshot plus the shipped log in S3 plus the third zone's disk (`restore --survivor`), on new nodes, as a new incarnation | With the survivor's disk: what it had not received yet, usually nothing; never a started side effect. Without any disk: entries not yet shipped, at most about 10 s, enforced by backpressure at 30 s |
| Registry shard loses quorum | Same rebuild. Session creates and every move step are answered only once the bucket holds them, so no directory entry falls in the window | Same window; no directory entry |
| S3 bucket damage or a bad delete | Object versioning; deletes are tombstones first (data rule: nothing is purged by accident) | None |
| Region loss | Restore in a second region from the replicated bucket and multi-region KMS keys | Replication lag: S3 Replication Time Control commits to 99.99% of objects within 15 minutes, so the regional target is 15 minutes, not seconds |
| Bad release corrupts state | Point-in-time restore of the affected shard, or of one org's sessions, to before the release | Turns after the chosen point |

How:

- **Readers see a write before S3 does.** A write is durable once a quorum
  of zones fsynced it; readers (streams, the control plane feed) see it
  then. S3 is the disaster copy, not the commit point, and its own
  durability does not carry over to ours. A rebuild that has no disk left
  can lose writes someone already read, inside the window below.
- **Log shipping.** Each shard leader writes its committed Raft batches to
  S3 at most every 10 s, sooner once 4 096 entries wait (`ship.rs`). It
  was every second until 2026-11-22: each object is a billed request, and
  the second-by-second log was a large share of a load run's 20 million
  writes. If shipping falls more than 30 s behind, the shard stops
  admitting new turns until it catches up, so the window is a bound and
  not a hope.
- **Bootstrap authority is part of the restore point.** Log-only recovery
  preserves the initial membership at index zero; no applied entry and an
  applied entry at zero are distinct. Replay uses the current entry's index,
  matching a live replica's feed positions and session revisions. On upgrade,
  a live replica can backfill its actual bootstrap WAL entry; a purged prefix
  needs a covering archived snapshot. Recovery refuses protocol ratchets and
  modern commands without membership authority rather than silently losing
  their state. A stopped survivor may supply its actual bootstrap only after
  its overlap with the archived tip is verified; membership is never inferred
  from a ratchet request. A newer unarchived local snapshot may supply a
  covering base only after that same exact archived-tip overlap is proven;
  earlier ratchets are not replayed using its later membership. Source and regression:
  [shipping](../../../crates/agentd/src/storage/ship.rs),
  [restore](../../../crates/agentd/src/storage/restore.rs), and
  [bootstrap recovery](../../../crates/agentd/src/storage/restore/bootstrap_tests.rs).
- **A surviving replica narrows the window.** Followers fsync before they
  acknowledge, so the zone left after a two-zone loss holds every
  committed write it received. `restore --survivor <data dir>` adds its
  snapshot and log to the bucket's, joined only where its log provably
  continues the shipped one (`restore.rs`). This includes checking the
  shipped tip before accepting a newer local snapshot; if the survivor has
  purged that overlap, restore refuses the unprovable join. Its uncommitted
  tail comes with it: Raft would have committed it had that node been
  elected, and none of it was answered. The once-per-second committed-index
  hint can lag acknowledged writes, so it cannot safely truncate this tail.
- **No started side effect is ever lost, even with every disk.** A tool
  call that isn't safe to repeat (today's AtMostOnce class) already writes
  `tool.started` before it runs; in v2 that record, a session's create and
  every move step are answered only once S3 holds them (`Node::ship_first`:
  a forced flush, one PUT shared by every writer waiting, tens of
  milliseconds). Phase 2 answered them once every voter held them on disk;
  the disaster drill lost them with every disk, so the store it is again
  (owner, 2026-11-25).
  After a restore, every started operation is known, and its idempotency
  key (derived from session, message and call) is the same as before.
  Operations whose outcome was lost are reported to the agent as "outcome
  unknown", as on a crash today; they are not rerun automatically. Losing
  all three disks at once (a region) can lose such a record inside the
  shipping window; region loss already loses the replication lag.
- **Session history waits a minute.** An idle session's events are stored
  as a segment once it has been idle 60 s, or at once when its node needs
  the memory (`sm.rs`, `FLUSH_IDLE_AFTER`), not after every turn: they are
  in the log and snapshots until then.
- **Incarnations.** A rebuilt shard gets a new incarnation number. Feed
  record ids, executor epochs and moves carry it, so nothing from the lost
  incarnation (a late feed batch, a stale executor, an old move message)
  is accepted after the rebuild.
- **Snapshots.** Shards and registry shards snapshot to S3 on a schedule
  (and before every blue/green drain). Restore = latest snapshot before the
  target time + shipped log up to it.
- **Point-in-time restore**, for a whole shard or scoped to one org (each
  of the org's sessions taken back in place, on a new history branch; see
  "Step 9 progress").
- **Retention follows restore points.** A restore point (snapshot plus
  shipped log) is only useful if everything it refers to still exists:
  segments, workspace roots, tree nodes, blobs, agent revisions. Nothing
  referenced by a supported restore point is deleted; compaction marks
  replaced objects and they are removed only after the oldest restore
  point that uses them expires. Blobs are never collected at all (see
  "Storage in S3").
- **Bucket:** versioning, cross-region replication, object lock on
  snapshots and shipped log for the retention window. KMS multi-region keys
  so data keys can be unwrapped in the second region. Set up with the
  production deployment in step 10 (step 9 decision 5): the restore code
  does not depend on any of it.
- **Control plane rollback.** RDS PITR as today, but restoring the control
  plane can leave the data plane ahead of it (data plane applied config
  version 120, RDS restored to 100). Config versions therefore carry a
  control plane epoch; a restored control plane starts a new epoch and the
  data plane accepts only a full snapshot in that epoch. Before that
  snapshot applies, the data plane reports every agent revision and
  secret it holds that the restored control plane doesn't know, and an
  operator decides per org whether to re-import them or drop them; running
  turns finish on their retained revision either way. The feed is kept in
  the shipped log for 30 days, so a restored control plane can replay from
  its own older cursor.
- **Restoring one org** also restores its shared volumes, schedules and
  connection tokens to the same point, and closes its grants: allowances
  are reissued from the control plane ledger, never from the restored
  shard.
- **Drills.** The weekly tier kills a shard's quorum in the bench and
  restores it, checking the stated loss window and the invariants. A
  quarterly drill restores a copy of production into a second region.
- **Bench budget:** log-shipping lag p99 under 15 s at 75k agents (2 s
  until the 10 s interval), object store writes counted by kind in every
  load run summary, and rebuild of a full shard under 10 minutes.

## Deployment and rollout

- Data plane v2 is a new deployment: its own namespace (or cluster) with
  shard StatefulSets (PVCs, zone spread), one shared executor Deployment with KEDA, and
  an S3 bucket. The control plane stays the existing one.
- Shards are static at first (`shards: N` in Helm); a new shard registers
  itself and takes new sessions. No operator until manual scaling hurts.
- Orgs opt in with the org setting: the Load Testing org first, then
  Alice's. New orgs can default to v2 once stage 1 is solid.
- Moving an org between data planes is export and import, done when the
  features it uses exist in v2.

## Implementation plan

One ordered plan that includes the platform-on-Engine work
([platform-on-engine.md](platform-on-engine.md)), because the shards need it
before they can run platform features. The rule for every step: **build
enough to run it, run it under the bench, and only move on when the step's
gate holds.** A gate is a number in `just stress-v2` (or the v1 `just
stress` bench) checked in CI, so a later step can't silently undo it.

| # | Step | Gate (bench) | Depends on |
| --- | --- | --- | --- |
| 0 | **Bench first, and the core protocols on paper.** `just stress-v2` with budgets and the long-session gate; v1 `just stress` gains the same per-turn report, including waited authority round trips per turn. Rerun funout `0a0c0ec` as the starting point and measure Engine hosting today: long-session throughput and latency against length, memory per idle session, per-model-call overhead at 100 and 1 000 agents. In parallel, write concrete failure traces and small TLA+ models for move generations, feed record ids, grant settlement, turn revision retention and recovery incarnations. | Baseline recorded; budgets written down; models check clean | none |
| 1 | **Engine hooks.** Definition with activation (`(agent_revision, protocol_major)` retained per turn, plus a compatibility identity for native tools), `SessionEpoch::hand_off`, the log-end fix, token delta hook with attempt fencing, session protocol versioning with execution-critical capabilities, execution context on admitted input. Move funout's adapter fixes into Engine the safe way: committed event batches with authority-assigned sequences, admission through the inbox during a live epoch, provider call attempts, `started` kept in authority state, an LRU for per-session handles. Then rerun the long-session bench, with steering. | Engine long-session: after compaction, throughput and p99 per turn at 200 000 turns within 10% of the first 1 000 turns, and within 10% of funout's own driver; waited round trips per chat turn ≤ 5; a killed executor before commit leaves no listener holding an uncommitted event; with steering, every provider attempt settled once; memory per idle session within budget | 0 |
| 2 | **Trusted host extensions** (composition, authorities, stores, resolvers). | Per-model-call overhead at 100 agents unchanged versus step 0 | 1 |
| 3 | **Agent definitions as data.** One definition format, built by the control plane, hydrated and cached by the Engine. | Hydration cost per activation (cold and warm) within budget | 1 |
| 4 | **Workers on the Engine** (PostgreSQL `SessionHosting`, still actors). Platform e2e and hosting conformance against PostgreSQL. `WorkerRuntimeHost` removed. It inherits step 1's batched commits, which on PostgreSQL is the difference between passing and failing the 8k budgets. | The 8k budgets of today's bench not regressed | 1, 2, 3 |
| 5 | **`crates/agentd` + `crates/agentd-testkit`.** Port funout `0a0c0ec` with Engine hosting, adding placement generations; registry, session placement, moves, spend allowances, log shipping. TLA+ models and the deterministic simulation harness. | Shards alone: 75k simulated agents, long session flat, chaos invariants, DST seeds clean | 1 (can start in parallel with 2 to 4) |
| 6 | **One thin, complete shard deployment.** Three state nodes, separate executors on credits, real Engine, a minimal agent definition, admission, cancel, recovery, streaming, a minimal durable workspace, and the CP protocol exercised early. Then the failure qualification: repeated moves with delayed old messages, lost acknowledgements, CP rollback, delayed feed, expired grants, stale executors, restore after an external effect. Stage-1 features come after this passes. | Level 2 and the failure suite green; overhead per turn and per-shard leader CPU within budget | 2, 3, 5 |
| 7 | **Control-plane contract** ([cp-dp-protocol.md](cp-dp-protocol.md)): outbox, org tokens, allowances, feed, v1 as the trivial implementation. | Config propagation p99 under 1 s; feed lag within budget; allowances never overspend in chaos | 5 |
| 8 | **Gateway, edge router, live streaming, local full v2** (`start-all` with a v2 data plane, real UI end to end). | Level 3: the whole stack locally, SSE first-delta latency and edge hop within budget | 6, 7 |
| 9 | **Disaster recovery:** log shipping, snapshots, point-in-time restore, restore drill in the weekly tier. | Loss window under 2 s; shard rebuild under 10 min | 5 |
| 10 | **Prove on EKS + operations.** Load Testing org, ramp to 75k agents with the llmsim mix and production-shaped conditions: cross-zone latency, realistic turn durations (including 30 s averages), cold caches, long histories, heavy streaming, S3 throttling, loss of a node and of a fraction of executors. Shard inspector CLI ("where is session X and what is it doing"), per-shard SLO dashboards, runbooks for leader loss, a stuck move and a drain. | 75k agents at the stated cost per agent and turn overhead, with spare capacity and recovery backlog measured, not just peak | 8, 9 |
| 11 | **Stages 2 and 3 features, then the v1 → v2 org move** (session import format, cutover of in-flight turns). Before the first production v2 org: bucket protection (versioning, object lock, replication, multi-region KMS) and a cross-region restore drill, moved here from step 10. | Each feature lands with its own bench line | 10 |

### Step 0 measurements (2026-11-09)

- **funout `0a0c0ec`**, one 3-node shard on a 4-core container, 40 chat
  sessions x 5 000 turns, 0.2 s think: 120 turns/s, p50 per turn flat
  across the run (91 to 113 ms per tenth; one tenth at 171 ms overlapped a
  local compile), about 400 MB resident per node.
- **Engine hosting today** (`cargo bench -p everruns --bench long_session`,
  `MemoryHosting`, llmsim with 150-token answers in an 8k window and
  compaction on): 22 authority writes per turn, and the time per turn grows
  with session length, about 100x by turn 500. Proactive compaction for a
  provider without native compaction trims the prompt in memory and saves no
  checkpoint, so every turn reloads the whole history, and every
  `llm.generation` event carries the untrimmed prompt. Step 1 must give
  that path a durable history floor before the long-session gate can hold.
  Fixed in step 1 (Trimmed checkpoints, checkpoint-aware loading, tail
  reads from the latest `turn.started`): p50 per turn now stays near 60 ms
  from turn 100 to 1 000.
- **Where a plain chat turn's 22 writes go** (Engine on `MemoryHosting`):
  9 journal appends, 4 lease renewals, 3 record commits, 2 wake schedules,
  2 claims, 1 release and 1 session record rewritten by every activation.
  Reads: 14 record reads, 11 session reads, 9 log pages, 4 storage key
  listings, 4 log-end lookups, 3 journal tails. Committed batches (appends
  to about 2), renewals that ride on batches, and one claim per activation
  are what brings writes to 5 or fewer.

### Step 1 measurements (2026-11-09)

Same bench, 4 sessions x 1 000 turns: **9 authority writes per chat turn, 5
waited** (claim, renew, the turn's opening batch, its closing batch,
release), flat from the second tenth to the last. Where the other 13 went:

- Gone. The separate turn-identity receipt (a fresh input's assignment is
  its turn identity); the wake time stored again unchanged (the claim
  returns it); and the session record rewritten by every activation (the
  synthetic harness and agent definition take session-derived ids, which
  also stops each turn from adding one more definition to the store).
- Folded. Lifecycle records ride on the next barrier, and a turn's final
  answer without tool calls rides with `turn.completed`. A terminal event
  is never held: an epoch that ends without a release must not lose it.
  A receipt the next holder can recompute rides on the next lease write:
  the outcome on the release and, after a clean release, the fresh input's
  assignment on the renew that reports its cancel.
- Behind the work. `reason.started`, `output.message.started`,
  `context.compacted` and `session.idled` commit in a background task,
  chained per session, while the work goes on. Each is counted as a write
  but not as a waited one.

What keeps this safe: a listener sees an event only after its commit, in
emission order; every later commit, tail read, steered input and lease
release commits held and background events first; an answer that calls
tools commits before any tool runs; a failed background commit fails the
next commit that waits for it. A crash loses only events and receipts the
next holder re-emits or recomputes from the log.

**Long sessions (gate run, 40 sessions x 5 000 turns, 200 000 turns, 4
cores):** p99 per turn stays within 10% (70 ms in the first tenth, 49 to
78 ms after); throughput after the first compactions holds within 11%
(1 043 turns/s in the second tenth, 929 to 1 032 after). One 20 000-turn
session: 261 turns/s in the second tenth, 215 to 238 after, p99 6 to 7.5
ms. Before the fixes below, the same run fell from 947 to 611 turns/s and
the in-memory authority ran out of memory. What it took:

- History reads name the event types they want, and the in-memory log
  skips the rest and starts at the cursor. Each turn re-read the events
  since the last compaction several times, copying every earlier turn's
  `llm.generation` with its whole prompt (about 77 KB in an 8k window):
  74 turns/s became 666 on 4 x 1 000.
- No per-turn read scans the session: receipts are scanned by key range,
  and a typed read examines a bounded run of other events per page.
- The bench authority keeps `llm.generation` without its prompt, as a shard
  keeps prompts in S3 (`--keep-prompts` keeps them): 230 KB retained per
  turn became 33 KB. No turn reads a prompt back.

**Per-turn revision:** the turn's first assignment receipt keeps
`TurnRevision { behavior, framework }` (agent build and runtime format).
An activation's binding is the authority's choice, so a session moves to
a newer build at its next turn and Engine's session cache follows it; an
activation that brings another revision to an unfinished turn suspends
the session (`turn_revision_mismatch`) instead of finishing it under
different code.

**Execution context:** a trusted host admits input with
`Session::send_as(id, input, InputContext { author, participants, grants })`
(`SessionHosting::admit_as`); the authority keeps the context in the
`input.message` event's host-written metadata, a retry under another
context is a different command, and turn host code reads it with
`Engine::input_context(session, input)`.

**Protocol capabilities:** `SessionEpoch::requires` lists the
execution-critical protocol capabilities a session's journal uses, and
`hosting::PROTOCOL_CAPABILITIES` the ones an Engine knows (none yet). An
Engine missing one releases the epoch without consuming input or
suspending, so a capable executor takes the session.

**Provider call attempts:** with steering (12 inputs over 3 turns, 15 ms
apart against a model with latency), every `reason.started` has exactly one
`llm.generation` (`hosted_sessions::with_steering_every_model_call_is_settled_exactly_once`).
Every call is also recorded before it is dispatched: `reason.started` still
commits behind the context assembly, and the reason phase waits for that
commit (`EventEmitter::wait_stored`) only when the call goes out, so it
adds no waited write and costs latency only when the commit is slower than
the assembly. An executor killed during a call leaves `reason.started`
without `reason.completed`: an explicit unresolved attempt, a call whose
outcome and usage are unknown; the resumed turn calls again under a new
execution id (`hosted_sessions::a_model_call_is_in_the_log_before_it_is_dispatched`,
against an authority whose behind writes take 300 ms). The worker keeps
its own write-behind queue and is unchanged.

**Memory per idle session** (`cargo bench -p everruns --bench
idle_sessions`, 20 000 sessions with one turn each, handles dropped,
counted by a counting allocator): Engine kept 6.2 KB per idle session for
good, a cache entry with a full Agent copy and the session's live
controls. Hosted sessions now sit in a bounded cache (default 1 024,
`EngineBuilder::session_cache_capacity`), least recently used dropped
first and rebuilt from the authority on the next activation, query or
resume: 1.3 KB per idle session, gated at 2 KB. Never dropped: a session
with an open handle, a volatile session, and live controls held by a turn
or carrying live MCP edits. Most of what is left is the default in-memory
workspace's per-session Environment. The in-memory authority holds 37 KB
per session; a shard keeps that on disk and in S3, not in the executor.

### Step 2 measurements (2026-11-09)

**Trusted host extensions** (`everruns_core::host::HostExtensions` on
`HostBackends`, set in a profile's activation hook; no Framework builder
method). `InProcessRuntime` forwards each slot to the adapter method a
worker turn already uses: egress, utility model and decisions (over the
composition's), budget and payment per agent, session creation, outbound
rate limiting, provider credentials, leased resources, durable tool
results, session resources, subagent spawns, image and file resolvers,
image artifacts and hosted MCP per input. Knowledge
auto-context runs through the worker's own code, now shared
(`host::add_automatic_knowledge`); a host's tool detacher wraps the
activation as it wraps a worker lease; a host's wait predicate adds to the
agent's, and the Engine's resume now uses it. A host may replace a
built-in capability by listing it in `replaced_capabilities`; one whose id
the runtime lacks fails the build. An empty bundle changes nothing.

Gate (`long_session`, 100 sessions x 20 turns, two runs each): 432 and
444 turns/s before, 444 and 495 after, 5.1 waited writes per turn in both.
Per-model-call overhead is unchanged. A host budget authority stops a
hosted turn before any model call
(`hosted_sessions::a_trusted_hosts_budget_authority_stops_a_turn_before_the_model_call`).

### Step 3 measurements (2026-11-09)

**Agent definitions as data** (`everruns::hosting::AgentDefinition`): an
agent key, a revision, and the portable agent package as JSON, the format
`AgentPackage` already reads and writes. The authority keeps every
revision (`AgentDefinitions::publish_definition`, memory and SQLite
authorities; a shard keeps them in S3 and its registry). Publishing makes a
revision the agent's current one; a revision is immutable, and different
content under a published revision fails. A session bound to a defined
agent moves to the current revision in the claim that starts its next
turn, never while a turn is open or parked, so the turn's retained
`TurnRevision` and the claim agree. The Engine hydrates a revision it
lacks from its own authority (`AgentHydrator`, by default the package
mapping through `AgentBuilder::package`; a platform host supplies one that
binds its own capabilities and credentials) and keeps hydrated revisions
in a bounded cache (`EngineBuilder::hydrated_capacity`, default 256). No
resolver call and no registry: step 1's `AgentResolver` is gone. A
definition the Engine cannot hydrate is refused at publication.
Code-registered builds are unchanged and always win.

Gate (`cargo bench -p everruns --bench definitions`, 3 000 sessions per
path, one llmsim turn each, a support agent with 7 KB of instructions,
three capabilities and five starter files):

| Measure | Value |
|---|---|
| Hydrate one definition (parse and build) | 114 us |
| Turn, registered agent | 4.83 ms |
| Turn, defined agent, revision cached (warm) | 4.67 ms (no measurable overhead) |
| Turn, defined agent, revision not cached (cold) | 4.97 ms (+138 us) |

Budgets in the bench: hydration under 1 ms, warm overhead under 3% of a
registered turn, cold under 25%. The control plane producing definitions
from stored agents (with harness and org defaults resolved) and the
platform hydrator land with step 4, which needs them on the PostgreSQL
authority.

Steps 4 and 5 to 9 run in parallel once 2 and 3 land. Step 4 is gated on
its own and v2's first proof does not wait for it: both paths already share
the turn driver, so shards need the host bundle (step 2), not a finished
worker replacement. Step 4 is still worth doing: it puts today's production
on the same execution path as shards and as Framework apps, and the 8k bench
guards it.

Sandbox file sync (`everruns-fs`) and anything beyond conservative
retention stay out of the first proof; the workspace starts with the
executor path only.

If step 1's gate can't be met, the plan stops there and we decide between
fixing the Engine further or keeping funout's own turn driver inside shards
(losing the shared-code benefit). That decision is made on measured
numbers, not before.

### Step 4 measurements (2026-11-10)

The gate runs locally, not in production. `just stress --servers 1
--workers 2 --sessions 300 --sweep flag:engine_hosting=off,on` drives the
hosted mix (llmsim) on one machine: 900 turns per point, none failed, and
301 of 301 sessions ran on the Engine in the `on` point.

| Per turn | Worker host | Engine lane | Change |
|---|---|---|---|
| Overhead per model call, p50 / p99 | 325 / 3 614 ms | 1 286 / 3 695 ms | 4x at p50 |
| Pickup, p50 | 858 ms | 1 820 ms | 2.1x |
| Database commits | 169 | 236 | +40% |
| Statements | 217 | 286 | +32% |
| WAL | 343 KB | 344 KB | same |
| PostgreSQL CPU | 113 ms | 154 ms | +37% |
| Server + worker CPU | 153 ms | 234 ms | +52% |

**The step 4 gate does not hold yet** ("the 8k budgets of today's bench
not regressed"). The statement profile names the causes:

- **Events are written one at a time.** The worker host writes about 27
  events in 13 batches per turn; the Engine lane makes 29 single-event
  writes, which doubles `event_sequences` updates (30 to 58 per turn). The
  Engine's committed batches stop at `PlatformEventLog`, which has no
  `append_batch` because the worker's fenced write returns only the last
  stored event.
- **The journal is re-read from the start.** 23 journal reads per turn
  return 960 rows, plus a `MAX(sequence)` per read: the Engine reads the
  session's history through the lease store's journal page instead of from
  its tail.
- **Repeated lookups.** Session rows are read 12 times per turn (6 on the
  worker host) and Engine session records 11 times.

Correctness holds under kills: the chaos harness's Engine leg (30
sessions, a worker SIGKILL) passes with every session on the Engine. Its
first runs found two gaps, now fixed: the session state never reached the
control plane (sessions stayed "running", tool approvals never paused),
and live deltas never left the worker (chat showed no typing).

### Step 5 progress (2026-11-10)

funout `0a0c0ec` is ported into `crates/agentd` and `crates/agentd-testkit`
against today's Engine: the shard is an `AgentDefinitions` and
`SessionHosting` profile, definitions travel with their sessions, and the
fleet scripts (`scripts/agentd/`) and a real-model example
(`examples/agentd-assistant`) came along. The storage proof came first, as
the storage decision below requires. What it checks and what it found:

- **Kill run** (`scripts/agentd/chaos.py --shards 2 --sessions 300 --moves
  100`): `kill -9` of nodes, leaders included, while sessions run 3 to 5
  tool turns and move live between shards; then every session's log is
  checked. The first run failed 6 of 300 sessions: three node kills inside
  one turn tripped the Engine's poison guard, which counted holder deaths
  even when every lease moved the turn on. The guard now counts deaths
  without progress
  ([durable execution engine](../../operations/durable-execution-engine.md),
  "Poison guard"). Since then 4 of 4 runs pass: 900 to 1 500 turns, up to
  17 kills (6 of a leader), up to 51 live moves, no tool ran twice.
- **Log crash tests** (`crates/agentd/src/storage/wal/tests.rs`): seeded crashes with
  torn tails and garbage, and named crash points inside truncation, roll
  and purge. They found a data-loss bug: truncation deleted the segments
  before renaming the rewritten log in, so a crash between the two left
  the node with an empty log. A rewrite now commits by a rename and open
  finishes it. A tear before the active segment now refuses to open rather
  than hand Raft a log with a hole. The log and the state machine also pass
  openraft's own storage suite.
- **Shard simulation** (`crates/agentd/tests/raft_simulation.rs`): three real
  nodes (log, state machine, openraft) over an in-memory network that
  drops, delays and partitions messages, with nodes killed and restarted
  from disk and snapshots every 40 entries. 12 seeds per run, about 400
  writes each, 5 to 13 kills and 4 to 10 terms per seed: every
  acknowledged write is on every node, the nodes agree, nothing unwritten
  appears, and no node ever follows an older leader than it followed
  before. (Not "one leader per term": openraft 0.9 without
  `single-term-leader` lets two candidates win one term, the higher node
  id taking over, and a loaded machine makes that happen.)
- **Placement generations** (`crates/agentd/src/state/mod.rs`,
  `state_moves_tests.rs`): moves now follow the `Moves` model. A session's
  copy carries a generation that only grows; an imported copy is prepared
  and runs nothing until the directory commits its generation over the
  previous one (a compare-and-swap that is the ownership transfer); a shard
  keeps a tombstone of the last generation that left it, so a late import
  can't revive a stale copy; a forward drops only the copy it took the
  image from; an abandoned move takes the session back two generations up,
  and a prepared copy the directory never committed is dropped. The kill
  run with 300 sessions, 12 kills (7 of a leader) and 48 live moves passes.
- **Log shipping** (`crates/agentd/src/storage/ship.rs`): the leader ships committed
  entries to the object store every second, a new leader resumes after
  the highest shipped index, and new sessions and input wait (callers see
  a frozen session and retry) while shipping is more than 5 s behind.
  Restore rebuilds a shard from the newest archived snapshot plus the
  shipped log after it, and refuses a log with a hole. Only the leader
  copies its snapshots to the store (its current one as it starts
  leading, so a log gap its snapshot purged is covered), one upload at a
  time with only the newest waiting. Losing leadership cancels an in-flight
  upload and drops its waiting copy; a new leader starts from its current
  snapshot, so a former leader does not keep retrying or retaining old
  snapshot buffers. A copy streams from the snapshot file in parts and a
  new leader skips a snapshot the store already holds; a node decodes its
  snapshot straight from the file on start. Each used to hold a buffer the
  size of the file beside the state: the production data plane's single cell (a
  2.5 GB snapshot, 2.1 GB of it inline workspace files) peaked at 15.4 GB
  starting and was killed at 8 GiB on every start (2026-12-08).
  In EKS run 43827766384 every
  replica's copy went out, the upload used up the NAT's burst, and S3
  timeouts stopped shipping in every shard at once.
  The shard simulation
  now ships while the faults run, then loses every node at once and
  restores from the store: on all 12 seeds every acknowledged write the
  shipper had reached is in the rebuilt state. Still to come with plan
  step 9: incarnations for a rebuilt shard, shipping before an at-most-once
  tool runs, and retention tied to restore points.
- **Epochs and fencing model** (`Epochs` in [models.md](models.md)): the
  shard authority's claim, append, progress and release rules, with
  executors restarting under the same name, late and duplicated messages,
  and a proposer clock that can move back. It holds the journal to one
  writer and the poison guard to "seal after exactly K deaths without
  progress". Three bug configurations keep failing: fencing by holder name,
  the guard before the fix, and progress reports accepted from any epoch.
- **Spend allowances** (`crates/agentd/src/raft/allowance.rs`, the `Grants`
  model): grants per tenant live in replicated shard state, so every
  replica and a new leader agree on what was spent. The shard plugs into
  the budget gate Engine already has (the host's budget authority), with
  no platform ids in the agent model: before each provider call it
  reserves the grant's per-call maximum, a call that doesn't fit never
  starts and the turn ends as budget exhausted, and each `llm.generation`
  event settles the reservation at its real cost (anything above counts
  as an overrun). A reservation left open by an executor that died counts
  as spent at its maximum when the next epoch claims the session. Grants
  come in through the shard API for now (`/shard/tenants/{tenant}/grants`);
  the control plane endpoint and a per-model maximum (price times prompt
  and `max_tokens`) are plan step 7. An end-to-end test runs a real shard
  node: a tenant that can't cover one call gets no model call, one that
  can runs the whole turn, and the ledger closes every reservation. Three
  holes are closed: a session that moves out closes its leaving copy's
  open reservation at its maximum; a metered session in a shard with no
  grant for its tenant is exhausted, not unmetered; and a budget check the
  shard can't answer (after retrying through a leader change for about
  5 s) stops the call, because Engine's gate lets a call run when the
  check errors.
- **Protocol simulation** (`crates/agentd/tests/protocol_simulation.rs`):
  three shards and a directory as real `ShardState`s, with executors,
  clients, a rebalancer and move drivers that run the node's own move
  rules (now pure functions in `crates/agentd/src/raft/moves.rs`). One network
  delays, reorders, duplicates and drops every command and reply;
  executors and drivers die mid-step; proposers' clocks lag by up to a
  lease. Nothing reads the wall clock, so a seed replays exactly, and each
  of 40 seeds runs twice and must end the same. It checks the models'
  invariants at every step (one live copy, the one the directory names;
  writes only from growing epochs; reservations only for sessions the
  shard holds, never over the grant) and, after the faults stop, that every
  acknowledged write survived. About 3 300 moves per run. It found three
  move bugs the kill runs had missed, each fixed with a rule in
  `state.rs` and a failing check when the rule is taken out: a late freeze
  could retarget a move the directory had already committed, and the next
  driver thawed the leaving copy while the target ran the session; a late
  thaw of an earlier freeze did the same; and a write from an epoch the
  driver's clock called expired could land after the copy was taken and
  be lost. A move now ends the epoch through the log (`Revoke`) before it
  copies the session, never retargets, and thaws only the freeze it names.

- **Follower catch-up** (`scripts/agentd/prove_follower_catchup.py`): the
  first 75 000-session run (2 shards, 3 nodes each, one 15 GB machine)
  created every session in about 20 s and ran about 210 turns/s, until
  the machine ran out of memory and killed one shard's leader. That shard
  never committed again: its other follower was behind the purged log,
  so it could only catch up by snapshot (about 150 MB), each chunk sent
  as JSON took longer than the 0.4 to 0.8 s election timeout, and the
  follower kept calling elections that cancelled its own catch-up (about
  2 900 terms in 1.5 hours). Snapshot chunks now travel as raw bytes in
  16 MiB pieces and elections wait 1 to 2 s. The script makes the case on
  purpose: it pauses one follower until the leader's log has moved past
  it, resumes it, and kills the other follower; the shard must catch up
  and complete a turn. With 42 000 sessions in the shard (what each shard
  held in the 75 000 run) the old transport never elected a leader in
  180 s; the new one caught up in 9.9 s and completed a turn at 10 s.
  With 20 000 sessions both pass (9.5 s old, 7.4 s new), so the test runs
  at the larger size.
  Writing it found one more: a gateway try could outlast the whole call,
  so a member that accepts connections but never answers blocked every
  request. Each try now gets at most 10 s of a 45 s call.
- **75 000 sessions** (`scripts/agentd/many_sessions.py --concurrency
  1000`; 2 shards of 3 nodes, all six on one machine with 14 GB for
  everything, a simulated model with 50 ms per step): 75 000 sessions of
  the tool-calling `worker` agent, 2 turns each, 150 000 turns in 16
  minutes at 240 turns/s, 0 errors. Turn p50 4.0 s and p99 11.2 s with
  1 000 turns in flight; admission p50 179 ms. The check reads every
  session back: every message completed exactly once, sequences dense,
  and no tool ran without its durable `tool.started` (150 135 of each:
  135 steps ran again, each under its own durable start). Node memory:
  median 1.1 GB, p90 1.5 GB, one sample at 3.1 GB during a snapshot;
  1.2 to 1.6 GB at the end. The run before this one put two nodes out of
  memory, and measuring one shard at 37 000 sessions showed two causes,
  both fixed: the snapshot trigger counted the log tail kept for lagging
  followers, which alone passed it, so a node copied the whole shard
  (about 110 MB) every few seconds even when idle; and that tail (2 048
  entries, kept parsed in memory at about four times their encoded size)
  held about 500 MB per node. The trigger now counts only the log since
  the last snapshot and the tail defaults to 256 entries (`node.rs`
  says why): idle memory went from about 1.8 to 1.2 GB per node and peaks
  from 2.6 to 1.6 GB, at the same throughput. A stored snapshot is now a
  metadata line and the state as it is, not the state escaped inside a
  JSON document, which also dropped three more copies of it from every
  build. Serving the kept tail from the segment files instead of memory
  is a follow-up.
- **Long sessions** (`scripts/agentd/scale.py --shards 1 --sessions 40
  --turns 5000 --agent chat --concurrency 40`, one shard of 3 nodes on the
  same machine): 200 000 turns at 204 turns/s, 0 errors. Median turn by
  tenth of each session's turns: 151 ms in the first tenth (empty
  history), then 180, 196, 179, 176, 176, 176, 171, 176 and 173 ms, so
  after the first tenth it holds within 9% of the second. Admission p50
  14 ms, p99 36 ms. At the end the leader held 2.1 GB and the followers
  1.1 GB; what the leader's extra gigabyte is with only 40 sessions is
  not broken down yet.

Still open in step 5: running the whole node (openraft, the log, the
object store) under a simulated runtime with crash points, so the Raft
simulation replays bit for bit too; the protocol simulation covers the
layer above it.

### Step 6 progress (2026-11-11)

One shard now runs as the plan's thin deployment: three state nodes, and
executors as their own processes that pull turns on credits
(`agentd-testnode executor`, `crates/agentd/src/cluster/remote.rs`). An executor keeps
a mirror of the sessions it runs, catches it up with deltas from the shard,
and sends every write as a fenced proposal; the nodes run no Engine when
executors serve them (`AGENTD_EXECUTOR_CAP`). What it covers and what it
found:

- **Hosting conformance through an executor's link**
  (`crates/agentd/tests/hosting_conformance.rs`, `remote_*`): authority,
  lease expiry, waits and retained builds pass over HTTP as they do in
  process. A view that carried no definition looked like a partial view and
  was ignored, so the mirror never caught up; a delta now says when it is
  whole.
- **Durable workspace.** Each session is its own workspace in the shard's
  file store (`hosting_files.rs`), because Engine keys files by workspace
  id: one shared workspace made every session's files look foreign. The
  host grants the workspace read and write; the default policy is read only.
  Tool writes capture their activation's epoch fence and fail closed when
  no fence was claimed; API writes remain unfenced gateway operations.
- **Fleet and chaos with executors** (`scripts/agentd/fleet.py up
  --executors N`, `chaos.py --executors 2 --executor-kills 10`): 2 shards,
  200 sessions of 3 tool turns, 8 node kills (one of a leader), 10
  executor kills and 17 live moves; every session's log checks out, and
  each of 2 080 tool runs has its durable `tool.started` (2 093: a killed
  executor started 13 it never ran).
- **The control plane protocol, early** (`dp.rs`, `control.rs`,
  `node_control.rs`, `gateway_dp.rs`; a fake control plane in
  `crates/agentd-testkit/src/fake_cp.rs` with a ledger, feed dedup and
  fault knobs). Agents arrive as config in the directory shard's Raft, by
  the protocol's ordering rules; a session copies its revision when it is
  created, so a new revision or a removal never changes a running one.
  Each shard's leader asks for allowances with request ids that a new
  leader repeats, commits the answer, and settles expired grants; a turn
  with no answer yet waits, a refused one ends exhausted. Feed records are
  made at apply from committed events, numbered by Raft index and position,
  and leave state only when acknowledged.
- **Failure qualification** (`crates/agentd-testkit/tests/control_plane.rs`
  and `qualification.rs`, against a live fleet): lost acknowledgements
  grant and bill once; with the control plane down turns wait for money
  and then run; a control plane restored to an older epoch starts only
  from a full snapshot and its old updates are refused; an exhausted
  budget ends the turn before a model call; expired grants are reported
  closed and replaced; a feed backed up across a leader change arrives
  once; a stale executor's writes and live deltas are fenced out after
  another took the turn; the messages of earlier moves, delivered late,
  change nothing; and a whole shard killed after a tool's external effect
  finishes the turn with no tool run twice. The moves case found a bug: an
  executor kept a session's applied index from the shard it moved away
  from, so after moving back its views looked late and the turn stalled.
  A session that changes shards now drops its mirror.

- **Bench** (`scripts/agentd/bench.py`, one shard of 3 nodes and 2
  executors, all on one 4-core machine, simulated model with no think
  time, 200 sessions x 10 turns): the chat agent runs 380 turns/s, p50
  433 ms and p99 986 ms with 200 turns in flight. The leader spends
  **2.75 ms of CPU per turn** against a budget of 8.7 (one core at the
  115 turns/s a shard must hold), so about 0.2 of a core at the "fits 75k"
  line of 78 turns/s per shard over 16 shards; each follower 0.8 ms and the
  executors 5.4 ms. The same turns on Engine alone (`agentd-baseline`, its
  in-memory authority in one process) cost 1.5 ms, so the shard's overhead
  is about 8 ms of CPU per turn across five processes. Raft takes 0.35
  entries and fsyncs per turn: group commit carries about three turns per
  entry. A turn waits for **5.0 round trips** to the shard (claim, renew,
  the turn's opening batch, its closing batch, release), the budget, and
  Engine's own count on its in-memory authority; a new session adds 2 once.
  The tool-calling `worker` agent (four model steps a turn) runs 210
  turns/s at 4.6 ms of leader CPU and 9.0 waited round trips per turn.

  The first run waited 11.3 round trips per chat turn at 290 turns/s with
  p99 4 s: the shard had none of Engine's step 1 shortcuts, which are
  optional in the hosting interface. Now, as the in-memory authority does,
  input and cancels are pushed to the running epoch (it no longer renews
  to read its inbox; a poke fires only when the inbox, a cancel or a
  resume moved, not on the epoch's own writes), the claim's wake time is
  not stored again, and receipts the next holder can recompute ride on the
  next renew or release (`receipts` on those commands). An unmetered
  session answers its budget check from the replica or mirror instead of a
  reservation round trip. A metered session still reserves before each
  provider call, one more round trip per model step; reserving for several
  calls at once belongs with the per-model maximum in step 7.
  Forgiving an expired epoch publishes a session change when it makes the
  session runnable again, so the scheduler sees the hand-back promptly.
  The leader's short-lived running-count cache now counts both holders and
  tenants in one pass over session state. Tenant turn-limit checks reuse that
  count and record each dispatch until the next recount, so a scheduler tick
  with group caps does not scan every session for every candidate.

  Still open: an executor's long-poll for changes also returns on its own
  writes, about 9 reads per chat turn; waiting for other writers' changes
  only would cut most of them, and with them part of the leader's CPU.

The step 6 gate holds: Level 2 (shards with real executors, llmsim, the
fake control plane and test definitions, hosting conformance through an
executor's link) and the failure suite are green, and per-turn overhead
and leader CPU are within budget. Stage-1 features can start.

### Step 7 progress (2026-11-11)

The server is now the control plane for orgs on a v2 data plane, and the
shards serve the rest of [cp-dp-protocol.md](cp-dp-protocol.md). v1 is the
trivial implementation: an org with no data plane row gets no config,
grants or feed, and nothing changes for it. What it covers:

- **Config outbox** (server `domains/data_plane/outbox.rs`, tables in the
  `data_plane_control` migration). The outbox stores state, not a log of
  events: each agent, secret, connection or policy item carries the org
  version that last changed it. An update sends the items changed since
  the version the data plane acknowledged. A full snapshot sends every live
  item, so edits made while a data plane was away coalesce into one
  update. Every write sends a `NOTIFY`, a dispatcher listens, and a 1 s
  poll backs it up. A published agent revision goes out as its definition
  (step 3's format), so the data plane never reads the platform's tables.
- **Sealed secrets and connections** (`everruns_contracts::dataplane_seal`).
  Each org has a data key, kept under the server's secrets key and sent
  wrapped with the data plane's key when the org is enabled. The token
  signing key is kept the same way, so secrets key rotation covers both,
  and a server without a secrets key can't put an org on a data plane. Secrets and
  connection tokens are sealed under the data key with AES-256-GCM. The
  associated data names org, item and revision, so a value can't be moved
  to another org or replayed as another revision. Only executors unseal;
  the shard stores and moves ciphertext.
- **Control plane epoch and restore.** `everruns-server dataplane diff <org>` asks
  the data plane what it holds that the restored database doesn't know.
  `bump-epoch` then makes every data plane take a full snapshot; updates
  from the old epoch are refused. The other direction, a data plane
  started over empty (new disks and store prefix), is invisible to the
  control plane: its orgs keep failing turns for want of their data keys
  until `rejoin <data_plane>` enables each again and sends it a full
  snapshot (found on the live test fleet, 2026-11-22). A data plane
  restored from its store keeps its orgs and needs neither.
- **Feed** (`feed.rs`). Usage is journaled once per `attempt_id` through
  the budget service (`source_type` `data_plane`), which posts the cost
  and debits the org's usage policies. Session summaries are kept by
  version, and org events are stored. Each source's stored position makes
  a retried batch cost nothing. Shards archive the feed to the object store
  before they drop acknowledged records, so `POST /dp/v1/feed/replay` can
  resend it. Archive replay keeps a bounded earliest prefix from unordered
  object listings, preserving full index/ordinal order and overlapping retry
  archives. It reads fixed-size version-bound ranges and decodes records on
  blocking workers rather than materializing the whole archive or its metadata.
  Each page may be short without reaching the end; its last logical position
  is the continuation. Standalone stream merging retains metadata heads and
  one cached source page, with bounded filtered scanning and response expansion.
  An event pointer that cannot fit its expansion budget remains unexpanded,
  never partially expanded while advancing its cursor. Health population arrays
  are visited one bounded org leaf at a time, retaining only a small inline
  population or an archive reference. Fixed part-root digests bind the exact
  population without retaining it whole. The last part is exposed only after
  the complete conditional archive and referenced header validate. Control-plane
  replay advances the primary position only after its multipart custody helper
  returns success; qualification includes the companion transport/server path.
  Public streams keep ordinary Health shapes; large populations require an
  explicit versioned reference mode with a distinct type and authenticated
  population pages. Default refusal preserves the primary cursor, including an
  actionable error without an id if encountered after SSE headers. No part
  number becomes a primary feed ordinal. See the [stream API](../../../docs/agentd/api.md#stream).
- **Grant ledger** (`allowances.rs`). A grant is reserved when issued.
  Money comes back only through a closed settlement, and settlements are
  cumulative, so a repeated one changes nothing. The cap is what the org's
  usage policies still allow before their first stop (or ask) step, and
  usage already charged through the feed counts once, not twice. Answers
  are idempotent by request id, and a suspended org is granted nothing.
- **Org tokens** (`tokens.rs`, shard `org_token.rs`). ES384 JWTs that live
  10 minutes, issued at `POST /v1/auth/token` to members of an org on a data
  plane; the signing key is generated on first use and published at
  `/.well-known/jwks.json`. With `AGENTD_JWKS_URL` set, a gateway requires
  them: `sessions:write` creates and drives the org's own sessions, another
  org's session answers as missing, and everything else needs `admin`.
  A standalone HA install authenticates clients at its install gateway; its
  shard nodes require the fleet link token and data-plane id but need no
  control-plane JWKS. Externally hosted nodes require all three at startup.
- **Org admin and the link.** Enable, suspend and resume, export, delete
  and command status are served behind the link's bearer token. A
  suspended org starts no new turns. The operator CLI `everruns-server dataplane`
  registers a data plane and moves an org to it (the admin-only switch).
  An export enumerates at most 128 session ids per shard request and reads
  each session's committed events through byte-bounded pages. A blocking
  worker writes tar and zstd output to temporary files, then uploads the
  archive in fixed-size multipart chunks, so neither the org's histories
  nor the archive are retained in memory. The older full-session shard
  route remains available to nodes still running the previous version;
  an exporter uses it only when a shard has no session-id page route during
  a rolling upgrade, retaining that version's memory behavior temporarily.

Gate:

- **Config propagation:** p50 4.7 ms, p99 9.4 ms from an edit in the
  control plane's database to the data plane, against the 1 s budget
  (`config_reaches_the_data_plane_in_under_a_second`, 40 edits through
  `NOTIFY`).
- **Feed lag:** p50 117 ms, p99 199 ms from a record's commit in a shard
  to the control plane, against the 2 s budget. This is a small sample:
  one fleet of 2 shards and a few turns, with the leader shipping the feed
  every 200 ms (`agents_come_from_config_and_turns_bill_the_org`).
- **Allowances never overspend:** 8 shards ask at once, 12 requests each,
  against a $1 policy. Every request is sent twice, as if its reply were
  lost, and each one settles the shard's earlier grants, closing half of
  them. What could be spent (closed grants' use plus open grants whole)
  stays under the cap, and still does after the feed charges the spend
  (`allowances_never_overspend_under_concurrency_and_retries`).
- **Conformance and the failure suite:** green on the shard side against
  the fake control plane, which now also checks link and org tokens,
  secrets, suspension, export and replay (`crates/agentd-testkit/tests/consolidated/org_admin.rs`).
  The server side is tested on a real database against a stub data plane
  (`domains/data_plane/tests.rs`). Both sides use the same wire types. A
  shard fleet driven by the real server, not the fake, comes with step 8's
  local full v2 stack.

Decisions for now: the link uses a bearer token per data plane, and the
wrapping key is a local key; mTLS and KMS replace both in step 10.
v2 sessions show in the console from step 8.

### Step 8 progress (2026-11-12)

A v2 org's sessions now run on its data plane end to end: the console and
the CLI keep one URL, the control plane keeps every session's record, and
the shards run the turns. Decisions (approved 2026-11-12):

- **The Everruns platform edge lives outside generic agentd** (crate
  `everruns-edge`, `crates/edge/src/router.rs`). It depends one-way on the
  generic gateway/token/file-service API and never on the server crate.
  Credential exchange and legacy Platform command translation live here. It
  runs as its own small `everruns-edge` binary (the data plane image's `edge`
  role, which `agentd edge` hands over to) and as `everruns-server agentd
  edge` in the server and all-in-one; generic `agentd` has no edge code.
  Standalone `agentd serve` uses its native install API. Decision
  (2026-12-31): the edge's graph is agentd's plus one crate since it calls
  agentd over HTTP, so its own binary costs one link, and the data plane image
  drops the server binary (replaces the 2026-12-16 one-binary decision).
  The proxy in front sends `/v1/sessions` and below to it. The edge sends
  a session's record calls (get, list, create, title, archive, and what
  the record answers: resolved model, participants, slash commands, run
  requests) and every
  v1 org's calls to the control plane unchanged, and a v2 session's
  running calls (messages, events, SSE, cancel, approvals, tool results) to
  the data plane. It finds the caller's org token by exchanging the
  caller's own credential at `POST /v1/auth/token`, caches it and
  refreshes it before it ends, so the console and the CLI carry no token
  code.
- **The control plane creates, the data plane runs.** `POST /v1/sessions`
  writes the record as for any org, then creates the session on the org's
  data plane under the same id (`POST /v1/namespaces/{org}/sessions`, after
  the agent's revision is delivered). A refused create fails the request
  and soft-deletes the record, so no record waits for answers that never
  come. Messages to such a session never reach the platform's workers.
  Feed summaries keep the record's status and last turn current.
- **Stage 1 is chat.** Session files, MCP servers, sandboxes and per-session
  overrides answered 501 with the feature's name on a shard, the control
  plane refused a v2 session that asked for them, and the console hid
  them for a v2 org (since replaced: per-session overrides run as the
  session's own declaration, "Parity, Phase B" below) (`data_plane` in the org's feature flags). The `/fs`
  routes ([fs.md](fs.md)) move to stage 2 with the rest.
- **An org's own model provider** reaches executors as an `llm_provider`
  connection whose key is a sealed secret; only the executor running the
  turn opens it (`crates/agentd/src/capabilities/providers.rs`).
- **Tools that need a person's approval** park the turn (the Engine's
  durable approver), and `POST /v1/sessions/{id}/tool-approvals` resumes it.
  An agent's `tool_approval` capability ("ask before acting") is served on
  shards with the same durable approver, registered only for an agent that
  names it: a host's own `tool_approval` would otherwise stand in for the
  gate of tools marked for approval, and the Framework now refuses to build
  such an agent rather than let those tools run unasked.
- **The CLI needs no change.** It sends every call as
  `POST /v1/commands/{name}`; the edge turns a v2 session's chat commands
  (send and list messages, list events, cancel, tool results) into the
  `/v1` call they name and answers in the command's envelope
  (`crates/edge/src/commands.rs`). A send keeps its idempotency: the
  message id comes from the command's key.
- **The console's own Chat runs on the data plane** in a v2 org since
  parity Phase B (below); until then it stayed on the control plane.
- **Live streaming:** an epoch's deltas go to the session's stream node,
  which relays them to every watcher; a stream subscribes before its
  response goes out, so a client that has the response misses nothing.
- **Local full v2:** `DATA_PLANE=v2 just start-all` adds one shard of three
  nodes, one executor and the edge next to the usual stack, and
  `just dp-enable <org>` moves an org onto it
  (`scripts/lib/data-plane-local.sh`). Since the self-hosted default
  (below) it is the default and places new orgs itself.

Gate, measured:

- **Live deltas, 200 sessions streaming at once:** p50 3.8 ms, p99 69 ms
  from the executor making a delta to its SSE client; first delta of an
  answer p50 4.1 ms, p99 25 ms; against 100 ms (release build, one machine,
  three nodes, two executors and 200 clients in one process; 3 976 of
  4 000 deltas arrived live, the rest were the last of an answer, which its
  committed message already carries; `crates/agentd-testkit/tests/consolidated/latency.rs`). The bench found that every
  answer lost its first delta on the live stream: the stream node
  numbered "nothing taken yet" as 0, the number of an epoch's first delta.
- **Edge hop:** p50 0.1 ms, p99 under 1 ms, against 5 ms (400 calls
  through the edge and straight to a gateway, alternating; one token
  exchange, then the cached token).
- **Token expiry** with a 30 s token: an expired token gets 401. Clock
  skew allowed on an org token was cut from 30 s to 5 s, which had given
  a 30 s token twice its life. A token of another org reaches nothing
  (`crates/agentd-testkit/tests/consolidated/edge.rs`).
- **Control plane down:** running sessions keep taking messages and
  finishing turns through the edge; new sessions and record calls fail
  until it is back (the record is the control plane's).
- **A config change mid-turn** leaves the running turn on its revision; the
  next turn takes the new one (`control_plane.rs`).
- **Real-server run:** the API server as control plane, three nodes, an
  executor and the edge, driven over HTTP: create an agent, a session, chat
  with streaming, cancel, the session list, control plane down, token
  expiry. It found eight bugs the fake control plane hid: provider names
  compared by case (the control plane says "LlmSim"), the local topology
  without its directory shard, `dp-enable` failing when Doppler supplies the
  secrets key, tools needing approval refused on shards, a cancelled turn
  listed as completed, the token leeway above, the CLI's chat refused
  (it sends commands, not `/v1` calls), and the console's own Chat sent
  to the data plane, which could not run it, so it never opened.
- **The console in a browser** (Playwright, through the edge, the UI's dev
  server behind a stand-in for Caddy): an agent created in the console,
  a Playground chat on the data plane, a Muse answer rendering as it
  streams (18, 33, 41, then 123 characters over 250 ms), Stop cancelling a
  running turn (`turn.cancelled`, then idle), and "Allow once" on an
  approval card resuming the turn and running the tool. It found two more:
  the chat box stayed disabled because the edge sent the session's
  resolved-model lookup to the data plane, which answers 501, and an agent
  with "ask before acting" could not start a session on a shard at all.
- **A real model:** an agent on Muse Spark 1.3 Contributor through an
  org's own OpenRouter provider answered through the edge with streaming
  (first token 3.5 s, all of it OpenRouter's). The key went to the data
  plane sealed and was opened only on the executor.

- **The CLI** against the same stack: `everruns sessions create`, `chat`
  with Muse (streamed answer through the edge) and `sessions list`.

Left as found: opening the Playground from an agent's "Test in
Playground" keeps Start disabled until the page is reloaded without the
agent in its address (the form's draft baseline changes when the virtual
user loads); it is the console's, not the data plane's.

### Step 9 progress (2026-11-12)

A shard can be rebuilt from the object store alone, as of its newest state
or a moment before it, and one org can be taken back to a moment without
touching any other. Decisions (approved 2026-11-12, all as recommended):

1. **Both restores.** `restore` rebuilds a whole shard, latest or point in
   time (`crates/agentd/src/storage/restore.rs`); `restore-org` takes one org's
   sessions back to a moment where they live now. Both are modes of the
   shard binary (`cli.rs`).
2. **Ship first only what must not be lost** (`ship::ships_first`): a
   `tool.started` of a tool not safe to repeat (AtMostOnce or
   unclassified), a session create, and every move and placement step.
   Such a write is answered only once the log through it is in the store.
   Everything else waits for the next shipping round (1 s).
3. **The restore window is 7 days** (`AGENTD_RESTORE_WINDOW_HOURS`).
   Snapshot copies are thinned to the newest three, the first of each hour
   inside the window and the newest before it; shipped log and replaced
   segments stay as long as a kept snapshot may need them
   (`restore_points.rs`). Shard leaders take a snapshot at least every 15
   minutes and as a drain starts, and collect hourly.
4. **The drill is a weekly CI job** (`.github/workflows/agentd-drill.yml`,
   `scripts/agentd/drill.py`): two shards on one runner, the local file
   object store, every node of one shard killed under load.
5. **Bucket protection** (versioning, object lock, replication,
   multi-region keys) comes with the production deployment in step 10.
6. **Control plane rollback leftovers are reported, then kept or dropped
   per org.** A restored control plane's first full snapshot no longer
   discards what it lacks: the data plane sets it aside
   (`control::OrgConfig::leftovers`), `everruns-server dataplane reconcile <org>`
   lists it, `--keep` writes it back into the control plane's config
   outbox (so the next delivery sends it again) and `--drop` forgets it.
   Running turns finish either way: a session carries its definition.
   (Retired 2026-12-25: the control plane now pushes namespace changes and
   never starts a new epoch, so nothing is set aside and `reconcile` is gone;
   `diff` reads `POST /v1/namespaces/{ns}/config/unknown`.)

How a rebuild works, and what it found:

- **Incarnations.** A rebuilt shard claims a new incarnation number in the
  store (claimed once, so two rebuilds never share one); its shipped log
  and feed carry it, and the control plane keys its feed cursor by it. A
  late batch from a lost incarnation (a node still running somewhere) is
  stored and flagged: its usage was really spent and is journaled once,
  and its summaries change nothing.
- **Fencing.** Every session's epoch counter jumps by 2^32 and every claim
  is dropped, so an executor still running a turn of the lost incarnation
  is refused on its next write, and the turn resumes from the log.
- **History branches.** A restored session writes on from a point its
  earlier history went past, so the sequences it writes next were already
  used. Each session carries a branch (`SessionState::branch`): 0 until
  its first restore, then the restore's time in the high half and random
  bits below. Segment names carry it, so a name always holds the same
  events (the executors' segment cache relies on that), a restore point
  of the earlier branch still reads what it saw, and the control plane's
  session summary version (branch time over sequence) never goes back.
  An executor's copy of a session whose branch changed is fetched whole
  again. The first design keyed segments by the shard's incarnation, which
  breaks as soon as a restored session moves to a shard of another
  incarnation number.
- **Placing steps without a time.** A point-in-time restore stops at the
  first command proposed after the point, by the proposer's clock. Move
  steps, segment records and grants carry no time, so the first version
  took in an import that happened after the point, and with it the
  session's later history; the one-org test caught it. A command without
  a time now goes where the next timed command goes (it committed before
  that one), and steps at the very end that nothing places stay out.
- **Starting nodes.** The rebuilt state is archived as the new
  incarnation's first snapshot, then written as each node's starting
  snapshot with an empty log and a vote at the restored term. Nodes on
  other machines are seeded from that archived snapshot (`restore --node
  N=dir --incarnation I`), never started empty: two empty nodes could
  elect each other over an empty log.
- **One org.** `Command::Revert` replaces a live session with its state at
  the point (history, inbox, workspace), keeps its placement and
  generation, moves its epoch counter past everything handed out and ends
  any claim, on a new branch. Sessions created after the point stay, and a
  session deleted since is reported, not brought back. Grants are not
  restored: they come from the control plane.

Tests, all against real fleets (`crates/agentd-testkit/tests/recovery.rs`):
every node of a shard killed while a tool not safe to repeat is running,
rebuilt from the store: the tool ran once, the turn finished, the
incarnation is 2, the session's next epoch is past the gap; a whole shard
taken back to a moment between two turns: only the first remains and the
session carries on; and one org of two taken back: the other org's
session is untouched, and the restored one carries on with one dense
history, its executor dropping what it remembered past the point.

Gate numbers, from `scripts/agentd/drill.py` at full size on one 16 GB
machine (2 shards of 3 nodes, local file object store, simulated model;
75 000 sessions, 37 534 in the lost shard, 3 000 of them sent a second
message just before every node of that shard was killed):

| Bar | Result |
| --- | --- |
| Shipping lag p99 under 2 s at 75k | at most 1.5 s (p50 the same bucket) |
| Rebuild of a full shard under 10 min | 3.7 s (snapshot plus 1 650 log entries) |
| Ship-first cost under 100 ms per tool call | p50 at most 10 ms, p99 at most 100 ms (258 647 writes) |
| No tool runs twice | 6 187 started, 6 182 ran: 5 outcomes lost are reported unknown, none ran again |
| Nothing acknowledged and shipped is lost | every session finished; dense sequences, every message completed once |
| One-org restore touches no other org | `a_one_org_restore_takes_back_only_that_org` |

Kill to leader again: 7.4 s. 18 of the 3 000 second messages fell inside
the loss window (admitted, not yet shipped) and were sent again; that is
the window the design states, and why a message is not a ship-first
write. The first full run measured ship-first p99 between 100 and 250 ms:
writers that ship first queued on one lock and each wrote its own object.
Now the writer whose turn comes ships everything applied so far, and the
writers behind it find theirs shipped (`Shipper::flush`). The shipping lag
histogram gained 1.5 s and 2 s buckets, because the 2.5 s bound could not
show a 2 s bar was met.

### Step 10 progress (2026-11-12)

The tools to run and operate a fleet on EKS, and three bugs a
production-shaped run found before it got there. Decisions (user,
2026-11-12): run it, no plan round; the EKS load gets its own NodePool,
capped at 48 vCPU and scaled to zero after a run.

1. **Inspector.** `agentd-testnode inspect shards | session <id> | moves`
   answers "where is session X and what is it doing" and how each shard
   keeps up, read only (`inspect.rs`). It asks the shard that holds the
   session's directory slot, since the directory spreads its slots over
   the shards.
2. **SLO gauges.** Each node reports one-minute p99s as gauges
   (`agentd_shard_slo_turn_p99_seconds`, `_admit_`, `_ship_lag_`, `_ship_first_`;
   `prom::Window`), so a scraper that keeps only gauges charts the
   budgets. Vector ships them to CloudWatch for the SaaS dashboard.
3. **Runbooks** for a lost leader, a stuck move and a drain:
   [operations.md](operations.md).
4. **Production-shaped load, locally.** `agentd-drive load --stream <share>`
   holds SSE open for a share of the sessions next to their turns;
   `AGENTD_STORE_THROTTLE_MS` makes every object store call wait, as a
   throttled S3 does. Node and executor ids default to the pod ordinal, so
   a StatefulSet needs no per-pod configuration; `docker/Dockerfile.agentd`
   and `agentd-image.yml` build the image.
5. **The EKS run** lives in the SaaS repository (its
   `knowledge/operations/dataplane-load.md`): the NodePool, a bucket with
   a 14-day expiry, Pod Identity roles, the dashboard, and a workflow that
   renders the fleet, ramps the drivers, kills a shard node and a quarter
   of the executors after the ramp, samples the inspector every 20 s, and
   tears everything down.

What the local production-shaped run found (two shards of three nodes, two
executors, 500 llmsim sessions of the mix, half of them streaming, 50 ms
before every store call):

| Found | Cause | Fix |
| --- | --- | --- |
| Sessions stalled for good after the balancer moved them | The executor that last ran a session kept waiting for its writes at their position in the old shard's log | Positions are per shard: a session that comes back from another shard starts with none (`Executor::run`, `executors.rs` test) |
| About 55 of 500 sessions held a claim and never moved again, with the slow store | `object_store`'s throttle wrapper panics on a local file read; the panic killed the activation task, and its slot and claim stayed held | Our own wrapper (`store_throttle.rs`), and an activation runs in its own task, so a panic ends it as an error and frees its slot (`Executor::run`) |
| The inspector called a session unknown | It asked only the directory shard, not the shard holding the session's slot | Ask the slot's shard (`inspect.rs` test) |
| (while chasing the above) An input that reaches an executor's mirror in the reply to its own write is not reported by the watch | The watch waits for changes after the mirror | Every refresh of the mirror announces itself, as a node's applied changes do (`Remote::absorb`, unit test) |
| An executor never exited on SIGTERM once its shards were gone | Its drain waited for turns that could not hand off | The drain waits at most 60 s; the turn resumes elsewhere when its claim expires |

After the fixes the same run finishes: 500 sessions, 1 500 turns, no
errors; 250 sessions streamed 66 465 events with no stream error;
shipping lag p99 1.1 s and ship-first p99 52 ms with 50 ms added to every
store call. Admission p99 was 318 ms (p50 5 ms) with all eight processes
on one machine and two executors of 64 slots for 200 sessions at once, so
turns queued; that is a local box, not the budget, which the EKS run
measures.

### Step 10 on EKS (2026-11-16)

Runs of the SaaS `Data plane load` workflow: 72 000 agents, ten turns
each, on a 48 vCPU NodePool, with a shard node and a quarter of the
executors killed after the ramp ("chaos").

| Run | Result | Cause | Fix |
| --- | --- | --- | --- |
| 8 | Three healthy nodes killed out of memory | Raft shared the API's listener and threads on a saturated host; heartbeats timed out, elections stormed and whole shards stopped committing for about 20 min while requests piled up | Raft on its own listener and threads, slower heartbeat and election timeouts, a leader that cannot commit for 5 s sheds (#5440) |
| 9 | 6 790 errors | The killed follower never caught up: the Raft router kept axum's 2 MB body limit, which refused 16 MB snapshot chunks, and its stale state answered "not found" | Body limit lifted; a follower far behind steps aside and refuses session requests until it catches up (`catchup.rs`, #5447) |
| 10 | 31 399 errors | Every replica uploaded its own snapshot copies through a NAT instance whose burst ran out; S3 writes timed out in every shard at once and ship lag refused all work | Only the leader uploads snapshot copies (#5448); S3 through a VPC endpoint (SaaS) |
| 11 | 720 770 turns, **0 errors**, 208 turns/s, ship lag max 2.7 s | The killed node was still killed out of memory five times while it rejoined | Below |
| 12, overload | 716 700 turns, **0 errors**, 190 turns/s; bursts of 30 000 new agents, 2 KB messages, up to 46 563 inputs queued | No restarts; 1 893 requests refused for memory, all retried and done; none after the last burst while the queue drained | None needed |
| 13, with the rejoin fix | 720 990 turns, **0 errors**, 202 turns/s | No out-of-memory kills; the killed node was back ~70 s after the kill and caught up 2 min later at 2.7 GB | None needed |

**Rejoin memory.** A node kept its Raft commit index in memory only. On
restart it re-applied nothing at startup; its log was applied only when
the leader's commit reached it, and openraft reads and applies that whole
range in one batch, on top of the state restored from the snapshot. A
local repro (three nodes, 1.5 GB budget, follower down 15 s under load)
put the restarted follower at 2.9 GB against the leader's 2.1 GB. The
commit index is now written beside the log at most once a second, without
fsync (`Wal::save_committed`), so openraft re-applies the log at startup
64 entries at a time; a lost or early write is cut back to the log that
reached the disk. The same repro then peaks the restarted follower at
2.1 GB, under the leader's 2.3 GB, and it catches up in 9 s.

Load runs also sample every shard, executor and driver pod's CPU and
memory, and its machine's, with `agentd-testnode usage` (`container.rs`),
since the cluster runs no metrics server. Run 13: shards 12.5 cores
average (18.4 peak), executors 18.5 (27.2), drivers 0.6; the 48 vCPU
machine 69% average, 96% peak, 118 of 189 GB used at peak.

**Deferred to step 11** (user, 2026-11-17): bucket protection
(versioning, object lock, replication, multi-region KMS) and the
cross-region restore drill go on the production bucket of the first
production v2 org, not on the 14-day load bucket: object lock cannot be
turned off once on.

### Step 11 progress (2026-11-17)

Step 11 makes a whole org work on v2 (stages 2 and 3), then runs 75k
agents with that feature mix before the v1/v2 decision. Sub-steps, each
its own PR with its own bench line: 11.1 session files, 11.2 MCP servers
and OAuth tokens, 11.3 sandboxes, 11.4 schedules, triggers, detached calls
and subagents, 11.5 Slack and channels, observers and evals, trace and
analytics export, 11.6 a full test org on a v2 data plane next to
production, 11.7 75k with the feature mix and the decision brief.

**11.1 Session files.** The console's file API runs on the shard
([fs.md](fs.md), "API and UI"): `/v1/workspaces/{id}/fs` and the older
`/v1/sessions/{id}/fs` routes on the gateway, one operation each on the
session's shard, linearizable reads through a read index, create, move and
copy that refuse an existing target inside the commit, starter files with
the control plane's create, and the console's Files tab shown for a v2
org (values, schedules and the sandbox panel stay hidden until their
steps). Bench (`scripts/agentd/files_bench.py`, one 3-node shard, calls
through a rotating node so follower reads pay the read barrier):

| Call, 16 at a time | 1 KiB p50 / p99 | 16 KiB | 64 KiB | 1 MiB |
| --- | --- | --- | --- | --- |
| Upload | 14.7 / 40.3 ms | 15.0 / 52.5 ms | 16.6 / 46.0 ms | 24.4 / 47.3 ms |
| Download | 8.3 / 26.9 ms | 9.5 / 30.6 ms | 11.7 / 24.9 ms | 18.3 / 44.0 ms |
| Read (JSON) | 8.8 / 26.8 ms | 10.7 / 33.5 ms | 11.2 / 28.5 ms | 20.4 / 54.2 ms |

A directory listing: 9.1 / 25.9 ms. The gate (upload and download p99
under 200 ms up to 1 MiB) holds. Chaos: 40 s of uploads while the leader
and then a follower were killed and restarted: 22 369 uploads
acknowledged, all read back byte for byte, none lost (the 2 308 failed
calls went to a node while it was down; through the edge a client retries
another).

Still 501 after 11.1: attachments in a message (images, PDFs), which need
the executor to read the control plane's file store; they go with the
11.6 parity sweep.

**11.2 MCP servers and OAuth tokens.** An agent's MCP servers reach the
data plane with the agent, without a credential in the definition
(`crates/server/src/domains/data_plane/mcp.rs`). The control plane turns a
catalog preset into its server's address and auth mode, every credential
header into an org secret (`mcp:<BINDING>`, the binding named for the
agent key, server and header) and the header into its `${BINDING}`
placeholder, and a server that acts as the agent's service identity into
an `mcp_oauth:<grant>` connection whose token secret is the grant as a
self-contained OAuth token set. On the shard (`crates/agentd/src/capabilities/mcp.rs`)
the placeholders and the connection leave the definition before the agent
is built, so nodes never open a secret; per call the executor that runs
the turn fills them for the calling session's org (a session it does not
know gets nothing). A token within a minute of expiry is refreshed by one
executor at a time: it leases the secret for the revision it read in the
directory shard's replicated state (`crates/agentd/src/security/secrets.rs`, 30 s
lease), writes the new token set as the next revision, and the feed takes
it to the control plane, which stores it on the platform's grant (only
over the access token it handed over, so a grant the person authorized
again wins). A provider that rotates refresh tokens therefore never sees
the same one spent twice. Still on the platform after 11.2: a person's own
grant (`actsAs: user`), connection-backed presets (GitHub), legacy
capability servers and session-level server overrides; they go with 11.6.

What a call pays for its credentials (`crates/agentd-testkit/tests/consolidated/mcp.rs`,
a header binding and a grant together, on a fleet executor): opened from
the directory shard 3.6 / 4.1 ms p50 / p99, kept 7 / 21 µs, against a gate
of 20 ms p99. The same test shows the lease across two executors: the
second is refused while the first holds it, only the holder's write is
stored, the other executor reads the new revision, and the control
plane's feed gets it. Every call's overhead is also on each executor's
`/metrics` (`executor_mcp_credential_seconds`, by kind, and
`executor_mcp_refreshes_total`, by outcome).

**11.3 Sandboxes.** (Since 2026-12-07 the pull described below is gone:
pushes are one way and never delete what the sandbox made, files come
out only through `keep_file`; see `fs.md`, "Sandboxes".) A session's managed sandbox (Daytona or Kubernetes) runs from the data plane in sync mode: the session's
workspace in the shard stays the source of truth and the sandbox is a
disposable copy of it. The control plane pins the sandbox at create, as
in v1, and sends the resolved `session_sandbox` entry with the session
(`crates/server/src/domains/data_plane/sandboxes.rs`); the provider key
travels as a sealed org secret (`sandbox:<provider>:<user>:<connection>`),
sealed again only when it changed, and a published agent carries no
sandbox of its own. On the executor (`crates/agentd/src/capabilities/sandbox.rs`) the
capability gets a sync hook (`workspace_sync.rs` in the capabilities
crate) instead of v1's seed and checkpoints. Before a call the sandbox
catches up with the workspace: nothing when this executor last synced it
and the workspace has not moved, only the changed files when it moved,
and a full listing compared against the workspace when the executor does
not know the sandbox (another executor's, or a replacement for a lost
one), which also removes what the workspace never had. After a mutating
call one shell scan lists what changed since the last sync, by ctime, and
a digest of every path catches removals; changed files are read 16 at a
time and come back as commits of at most 256 changes or 1 MiB each, in
path order. One commit of a whole fresh checkout passed the shard's 2 MiB
request limit and came back 413 after every call (prod, 2026-12-05), so a
turn retried the same call for hours while its sandbox kept running; the
propose route now takes what the gateway takes (`COMMAND_MAX`). Tool caches (`.git`, `node_modules`, `target`, `.venv`,
`__pycache__`) and files over 16 MiB stay in the sandbox. A sync record
(workspace version and sandbox time) lives in the sandbox's state, so any
executor can tell whether it is current. Before a create the executor
lists the provider's sandboxes labeled with the session and deletes any
the session never recorded: an executor killed between the provider's
create and the record leaves no orphan behind. Engine does not run a
cut-off `bash` call again; the next call finds the sandbox put back to the
workspace.

What it costs (`crates/agentd-testkit/tests/consolidated/sandboxes.rs`, a local provider
taking 1.5 s to create and 50 ms per call, about Daytona's warm numbers):
a first call takes four provider calls (orphan check, create, command,
scan) against v1's two, 1700 ms of provider time against 1600 ms (+6.2%,
gate 10%); median wall time 1707 ms. Sync of an unchanged 1000-file
workspace: 1.3 ms before a call and 17.9 ms after it, in a debug build,
with no file read (gate 50 ms). On `/metrics`:
`executor_sandbox_sync_seconds` (by direction and kind),
`executor_sandbox_sync_files_total` and `executor_sandbox_orphans_total`.
Still on the platform after 11.3: the sandbox management API (start,
stop, the fleet view), idle pause, the desktop and mount mode; they go
with 11.6.

**11.4 Schedules, triggers, detached calls and subagents.** A session's
schedules live in its shard state (`crates/agentd/src/runtime/platform.rs`), built in
full by the proposer so every replica applies the same one. The shard leader
fires due ones on its tick in batches of 256 (`FireSchedule` carries the
time it was due, so a retry or the old leader's late fire does nothing),
and the occurrence enters the session as an admission with an id derived
from the schedule and its run, under the schedule origin the engine knows.
The console's schedule API runs on the gateway (`gateway_v1.rs`). An agent
trigger (schedule, webhook, GitHub, MCP event) on a v2 org creates its
session on the data plane as before, and the control plane admits the run
there (`POST /v1/namespaces/{org}/sessions/{id}/commands/messages`, under the
trigger's origin, idempotent per dispatch). A long tool call detaches
(`crates/agentd/src/execution/detach.rs`, after 5 minutes by default): its record
moves into the session's authority only when the proposing activation's
holder and fence still match the live epoch. New proposals without that
proof are refused; older committed commands remain replayable. The turn
parks and frees its executor,
the call's events append once the turn parked and only while its record is
unexpired, and its result resumes the turn; an executor that dies stops
renewing the record, and once it
expires (30 s) another executor resumes the turn. Input that arrives
meanwhile waits and joins the resumed turn, as on v1. Subagents
(`crates/agentd/src/execution/subagents.rs`) are sessions of the parent's own agent,
created and driven through the gateway's own calls, so the child lands
wherever the gateway places it; the parent's tasks live in its shard state
(`tasks.rs`) and a finished background child's wake is admitted in the
same command that settles its task.

What it costs (`crates/agentd-testkit/tests/consolidated/schedules.rs`, `detached.rs`,
`subagents.rs`, debug build, 2 shards): 10 000 one-shot schedules on 2000
sessions fire with lag p50 113 ms and max 121 ms (gate 1 s). With the
leader killed just before they are due, the new leader took 4.97 s to be
elected and they fired 4.86 s late: a crash-driven leader change costs the
election, which openraft 0.9 cannot shorten by transferring leadership;
the gate holds for the steady case only, and the decision brief carries
the trade (shorter election timeouts, or a planned transfer on a newer
openraft). The shard leader's scheduler chooses the `FireSchedule` time when
it discovers due work, before the proposals queue; that time remains the
schedule's `last_triggered_at` so the gate measures scheduler discovery,
while Raft commit may occur later. A detached call's turn resumes 5.2 s after
its executor dies
(2 s records in the test). A subagent placed on the other shard answers its
parent in 2.1 s. On `/metrics`: `agentd_shard_schedules_fired_total` and
`agentd_shard_schedule_fire_lag_seconds`. Still on the platform after 11.4: the
org-wide schedule cap and schedule budgets (11.6), a subagent running
another agent of the org, blueprints and forks, saved-script triggers,
cancelling or answering a task from the API, and push configs.

One schedule store per v2 session (2026-12-09,
`crates/server/src/domains/data_plane/schedules.rs`). A session moved from v1
kept its schedules in the control plane's table: the control plane fired
them, but the agent's `list_schedules` and the console read only the shard,
and the console's pause, delete and run-now reached only the control plane's
rows. Now the control plane's sweep adopts each such schedule into the shard
under its id (times, runs and budget kept) and marks its own row deleted
(`moved_to_data_plane`); the console's changes are shard commands
(`schedules` session command). A session bound to a Slack conversation is
marked on its shard (`channel_delivery`) before its schedules move: its
fires come back on the feed (`Record::ScheduleFire`) and the control plane
admits them through the channel host, so the replies are posted. A shard
that admitted them itself ran turns nobody saw. Sessions of an agent on a
customer-hosted worker stay on the control plane in every org: the worker
leases them there.

**11.5 Channels, observers, trace exports and the warehouse.** A channel
(Slack and the others) creates its session as for any org and then talks
to it through the namespace API's `/v1/namespaces/{org}/sessions/{id}/...`
routes on the gateway (`namespace_sessions.rs`; the private `/dp/v1/orgs`
routes it replaced were removed 2026-12-25): `messages` admits a message with
its metadata (the platform's thread and channel ids) and its sender, and
answers whether it started a turn or steered the running one, which tells
the host whether a reply is owed; `seed` records history only while the
session has no conversation; `cancel-turn` reads the open input from
replicated authority state without loading the full log; and `sse` follows the
session's stream, which the host resumes from the last sequence seen when
the connection cycles (`crates/server/src/channels/host/data_plane.rs`).
Reconnects back off from 200 ms to 5 s while the shard is unavailable or
closes streams without events; a 404 for a disappeared session ends the
stream instead of retrying indefinitely.
Attachments and reactions wait for the 11.6 sweep. Observers and trace
exports need session events the control plane no longer has,
so the org's policy names the types it uses (`TenantPolicy::events`,
computed by `crates/server/src/domains/data_plane/event_tap.rs` and set
again when an observer or trace destination changes; the directory shard
hands the list to every shard on the tenants poll, so a change reaches a
shard within one poll, about 2 s). Explicit conversation messages always
reach the feed, including before the first policy poll, so Room delivery
does not depend on policy propagation. The shard writes sequence-range
pointers onto the feed (`crates/agentd/src/state/tap.rs`); ingest reads the events
and hands each to the same listeners v1 runs, once, by feed position. The
data-plane API shares the application builder’s event service so these
listeners are registered on both execution paths. Reports were removed
(2026-11-17); analytics come from the warehouse export, which is
opt-in per org (`everruns-server dataplane warehouse <org> on`): every event goes
onto the feed and the control plane writes gzipped
NDJSON per org, hour and batch under `warehouse/{org}/date=/hour=/` in its
object storage before storing the batch, so an event lands at least once
and readers dedupe on its id. Ingest reuses the event range it fetched for
listener delivery when writing the warehouse file for that feed position;
if listener delivery failed and the record was parked, export fetches that
range normally. The extra event cache holds at most 4 MiB of serialized
event ranges per feed batch; larger ranges use the existing read path.
Gate check (`shard-testkit/tests/integrations.rs`,
debug build, two shards, 200 channel sessions, ten at a time, the directory
shard's leader killed between rounds): reply p50 334 ms, p99 721 ms (gate
5 s); tapped event to the control plane p99 468 ms (gate 2 min); all 400
turns reached the listeners exactly once across the election (5.9 s).

**11.6 A full org on a v2 data plane: the session's reads.** The control
plane keeps serving the session features its own tables answer for a v1
session (the Trace view, reactions, ratings, question answers, the context
meter, export) for a v2 session too, with the same code: one implementation
per feature keeps validation, attribution and policy in one place. It
reads the session's events from the shard through the gateway's
`GET /v1/namespaces/{org}/sessions/{id}/reads/{read}` (`crates/agentd/src/gateway/reads.rs`:
`trace` folds the committed events with `everruns_core::session_trace`, the
fold the control plane's own index uses; `events` selects a sequence range by
type or message id, public form, at most 1000; `log` pages the whole log for
an export) through `SessionPlane`
(`crates/server/src/domains/data_plane/session_plane.rs`), and sends an
outcome back as a session command: `tool-results` for a question set's
answers, `record` for a person's reaction, which the shard journals only for
the event types it lets the control plane write (`platform::RECORDABLE`).
The edge sends these calls to the control plane (`edge.rs` `RECORD`). A shard
keeps no trace index: rows are recomputed on each read, which costs nothing
for an idle session. The session's own `/v1` events take the console's
search filters and summary in the shard (`q` is a case-insensitive substring
over the event's data, the control plane's in-memory fallback). Known
differences on v2: a subagent's child session in the trace is found from
the call's result; a reaction left for the agent's next turn reaches it only
with a message the control plane admits.

**Parity, Phase A: one reader for a session's events.** Every control plane
feature reads a session's events through `domains::sessions::events`
(`crates/server/src/domains/sessions/events.rs`), which takes the arguments
of `StorageBackend::list_events` or `list_events_advanced` and answers the
same rows from the table for a v1 session or from the shard for a v2 one, the
table's quirks included. Before it, evals, health checks, A2A and AG-UI
channels, the MCP endpoint, observers, Poppy and run summaries read only the
table and saw a v2 session as empty. The waits for a turn to end (send and
wait, health checks) poll the same reader. `scripts/lib/check-session-events-port.sh`
fails CI on a direct table read outside the v1 runtime it allowlists, so a
new feature works on both planes by default.

**11.6 continued: the session's storage and the actions on it.** A v2
session's values and secrets stay in its authority on the shard, where its
agent's tools read them. The control plane keeps the Storage API (keys,
secrets, the approval mode switch, which is a reserved key) for both planes
with one code path, policy and validation: it reads them with the `storage`
read and changes them with the `storage` session command
(`crates/agentd/src/session/storage.rs`,
`crates/server/src/domains/session_storage/plane.rs`). Moves and forks
import values and destination-sealed secrets in byte- and count-bounded
batches through the [storage seeder](../../../crates/server/src/domains/data_plane/storage_batches.rs).
The authenticated gateway checks the entire batch before proposing existing
storage operations in one Raft chain; no new replicated variant is needed
for a mixed-version shard. Older gateways retain the single-operation path
through capability discovery. A valid singleton whose JSON escaping exceeds
the batch budget also uses that path. Forks still exclude sandbox state,
and moves still leave URL-bound secrets behind. Standalone
`/v1/sessions/{id}/storage/values/{key}` reads one key through a
linearizable shard read, and sends string writes and deletes through the
same storage command. The gateway never copies the whole value map for a
single-key read. These routes require an authenticated install caller on the
public listener. The standalone node's loopback gateway routes require its
private fleet token, since that listener shares the Gateway but not the
public install-auth layer. Session secrets are
sealed with the org's data key, bound to the session and the name
(`dataplane_seal::seal_session_secret`): the control plane seals what a
person stores, an executor seals what the agent stores and opens what it
reads, and a shard node, the log and its shipped copies hold ciphertext only;
the node refuses a secret that does not arrive sealed for its session. With
storage in place, the control plane also answers on the shard: secret
answers and MCP form questions (the answer is parked in the session's
storage and the person's words follow as their message, since the model
never made the engine's synthetic call), an MCP server's sign-in link
consent, a fork (the parent's conversation up to the cut seeds the child,
which is created on the same data plane, and its values and secrets are
copied, each secret opened and sealed again for the child), and the whole
run view (turns from the shard's trace rows). A standalone shard (no control
plane, so no data plane key) keeps session secrets as written: nothing
seals them there. Known differences on v2: a shard keeps no timestamps for
values and secrets; a fork carries messages with their text and media but
not tool calls, and its parent's files (copied since 2026-11-20) but not
its databases, as on v1; bound secrets are refused.

An install's recorded controller can hand pushes to another already configured
identity without replacing its data keys, pushed agents, or group spend ledger.
The handoff compares the current owner and a monotonic transfer/reset revision in replicated state; stale requests cannot
replace a newer owner. API-key secret rotation that keeps the same identity needs
no ownership handoff. Authentication credentials remain operator configuration;
a handoff does not revoke an old key, and a push admitted before it may finish.

A lost controller is recovered only through the private fleet authority. A local
`serve` operator owns a separate private recovery credential in the data directory;
it survives process restart and is never returned by the public API. Recovery
clears the recorded owner with an expected-identity and revision comparison, after which the
next authenticated push claims ownership. A public install credential cannot
clear another owner's identity. Recovery and handoff require the next protocol
ratchet, after every voter supports them; older active versions refuse them with
an upgrade instruction. See [`controller.rs`](../../../crates/agentd/src/cluster/controller.rs)
for the CLI and API contract and [`group.rs`](../../../crates/agentd/src/raft/group.rs)
for the ownership transition.

Standalone record updates and deletion follow the [session lifecycle and feed
custody contract](standalone-lifecycle.md). Record/configuration changes are atomic;
deleted identifiers remain reserved and private feed history survives public
session removal.

Standalone installs also fork through the [native coordinator](../../../crates/agentd/src/session/fork.rs).
A fork keeps its parent's pinned definition, session configuration, public record,
labels and group. It selects the conversation through the chosen message's turn
end, keeping text/media and excluding tool exchanges, live leases, tasks,
schedules, webhook delivery and sandbox state as hosted forks do. History uses
Engine's bounded seed contract; workspace entries and storage arrive in bounded
pages, and the whole import has an explicit budget. A source token binds the committed session revision to its shard incarnation,
placement generation and history branch, preventing equal local log indices
after moves or restores from combining changing source pages. Group credential
pages bind a per-org credential revision to the directory shard and incarnation.
That revision advances for full/delta config, authenticated secret refresh,
scoped cleanup, fork setup, and key/state administration independently of the
control plane's config version. Other orgs, leases and budget/progress traffic do
not invalidate it; counter exhaustion refuses a mutation before credential state
changes.
Large workspace blobs stay in their existing org namespace and are shared by
reference. Session and scoped provider credentials are opened only at the gateway
and sealed for the new session identity.

A complete child image is imported closed to input. Directory-side credential
setup and its scoped receipt commit together, so a lost reply cannot overwrite a
later operator edit. The child's durable completion removes temporary credential
copy material and opens input only after setup is durable. A caller-supplied fresh
child id makes retries return the original fork, including after restart, without
replacing the child's later history. Existing or deleted session ids cannot be
reused. These transitions and consistent-read state require the shard's finalized
protocol; older voters continue serving ordinary sessions until the rollout gate
passes. The [install test](../../../crates/agentd-testkit/tests/consolidated/install.rs) covers
the public flow and a child that inherits only a session-scoped model key.

An installed gateway exposes read-only shard inspection to its authenticated
operator API. `agentd inspect --url` asks the gateway to run the existing
inspector, so the CLI needs neither the seed topology nor the internal fleet
token; `--topology` still permits direct node inspection when the gateway is
unavailable.

A standalone install lists sessions across shards with a bounded page on
each shard. The gateway queries shards concurrently and merges by descending
`(created_ms, session_id)`; `next_cursor` carries the last returned pair.
The session ID breaks timestamp ties so pages do not skip equal-time sessions.
Older shard nodes ignore the new page query during a rolling upgrade, and the
gateway filters and truncates their replies until all nodes are upgraded.

Gateway session detail and wait responses use the explicit public v1 DTO
(`crates/agentd/src/session/dto.rs`), rather than serializing shard state types.
The version marker is additive: existing diagnostic fields keep their names and
values, and a response from an older gateway without the marker is read as v1.
Future shard fields cannot appear in this public response without an explicit
projection change.

**11.6 continued: attachments and the Work tab.** Uploads stay org records
on the control plane. A message that refers to one (`image_file`, `file`)
goes through the control plane: the edge looks at the body of a v2
session's `POST messages` and passes such a message there, while text keeps
going straight to the shard. The control plane copies each upload into the
session's files on the shard at the path a v1 session uses
(`/attachments/<id>/<name>`, read-only, a zip unpacked next to it), then
admits the message with its parts (`crates/server/src/domains/data_plane/attachments.rs`).
Attachment staging shares the bounded file seeder used by moves and forks:
small files share a request, with both byte and file-count limits so even
empty files cannot accumulate without bound. A larger file travels alone;
the shard still enforces its file and workspace limits. Upload lookups stay
org-scoped, files stay read-only, and any refused seed rejects the message.
Channels (Slack) do the same before they send. An inline image sent to the
shard is written to the session's files by the gateway and referred to by id,
so the bytes stay out of the log (`crates/agentd/src/gateway/input.rs`). The
executor reads an attachment's bytes back from the session's files, so a
shard never asks the control plane for them during a turn, and a node refuses
a message naming an attachment its session does not hold. The Work tab:
task cancel and a person's message to a task are shard commands with the
control plane's rules; the work report is computed on the shard from the
turn's events with the same reducer; the resources list reads the session's
registered resources from replicated shard state, including resources
registered by capabilities and leases. Not served on v2 yet: task
push-notification configs (no delivery on the data plane; the test org uses
none).

**11.6 continued: the sandbox panel and schedule spend caps.** Pausing,
resuming and deleting a v2 session's sandbox is the control plane's, with
the v1 lifecycle code: it pinned the sandbox and holds the provider
account, and it starts from the state the agent's sandbox keeps on the
shard as a sealed session secret, which it reads, opens and writes back
sealed (`crates/server/src/domains/session_sandbox/plane.rs`). The
executor's next sandbox call reads that state, so a paused sandbox resumes
and a deleted one is replaced and restored from the workspace. Idle pause
is the control plane's sweep: it pauses the sandbox of a v2 session whose
last turn, from the turn summaries the data plane feeds back, ended longer
ago than the sandbox's idle limit, once per idle spell
(`crates/server/src/background/sandbox_idle_sweep.rs`). At 75k sessions a
shard-owned idle timer may replace it; that is for the decision brief. A
schedule's spend cap is kept with the schedule on the shard:
what its latest run's model calls cost is added as their events commit,
from the same cost the allowance settles, and the schedule stops with
`budget_exhausted` when the cap is reached (`crates/agentd/src/runtime/platform.rs`).

Standalone `serve` shares one gateway among its shard node, executor, and
public API, so topology and load polling run once per process. The node's
internal listener uses the shared gateway for routing but omits install push
routes; those remain on the authenticated public listener.

**11.6b: which capabilities a shard runs (2026-11-17).** A test names every
capability in the hosted catalog (`docs/api/capability-catalog.json`) on
an agent, builds it on the shard's host and runs a turn on a fleet
(`crates/agentd-testkit/tests/capabilities.rs`). The outcome per capability
is checked into `crates/agentd-testkit/tests/capability_matrix.json`, so a
capability the shard starts or stops serving shows up as a diff. The
first run found 40 of 102: the shard's host had only the Framework's
runtime catalog and the platform capabilities it implements (approvals,
sandbox, schedules, subagents), not the hosted catalog the v1 worker
registers. The shard's host now registers that catalog, with the worker's
features, for the capabilities an agent names
(`crates/agentd/src/runtime/host.rs`, `hosted_capabilities`), and 96 of 102 build
and complete a turn. The rest: `container_sandbox`, `docker_container` and
`parallel` were behind feature flags that are off by default, as on a
worker (the last two were removed in 2026-11); `dreaming` and `sandbox_desktop` need their config (and the
control plane replaces `sandbox_desktop` with the pinned sandbox);
`sandbox_fleet` fails its turn. A turn on the simulated model calls no
tool, so "runs" means the capability builds and activates in a shard turn.
What its tools need at call time (an org's keys, the control plane's
stores such as knowledge, memory, the platform API) is the live check's
(11.6c); a tool whose store a shard lacks answers with an error, as on a
v1 host without it.

**Parity, Phase A: host calls (2026-11-19).** Superseded on 2026-11-22: the host-call path is gone (see "Native vs injected" below). The lookups below became
host calls, the one way a data plane asks its control plane anything at
call time. Each call is declared once in `everruns_contracts::host_calls`
with who it acts as (the org, the person who sent the turn, or a channel
bot), its effect, timeout, behaviour while the control plane is down, and
what it is planned to become: four are org values known before the call
(policy, settings, web search keys, egress grants) that move to pushed
state, the SQL databases move into the runtime, and the rest stay host
calls. The path is
fixed (executor, directory shard, `POST /dp/v1/tenants/{org}/host-calls/{name}`,
one dispatcher in `crates/server/src/domains/data_plane/calls.rs`);
the shard stamps the acting person, holds each org to 64 calls in flight,
and stops calling a control plane that stopped answering for 10 s
(`crates/agentd/src/runtime/host.rs`). Reads retry once, writes never.
Both sides count each call by name and outcome. Two guards keep it the
only path: the registry's printed copy (`host_calls_registry.txt`) must
change with it, and `scripts/lib/check-agentd-control-plane-calls.sh` fails
on a control plane call outside the link and host call modules.

**Parity, Phase A: credentials act as the turn's person (2026-11-19).**
On v1 the control plane records each turn's invocation (who sent the
message, their runtime identity, the responding agent) when the message
comes through its API, and every credential check reads it: which
person's connection a GitHub tool uses, whether the agent's service
identity applies. A v2 session's messages reach the shard without the
control plane, so those checks found no invocation and a connection
token, a GitHub token or a service key came back empty on a shard. The
three calls now act as the person (`ActsAs::Person`): the shard stamps
who sent the turn's message from its own record, and the control plane
records the turn's invocation from it before the lookup, with the v1
checks (an active member, an active agent), once per turn and only for
a session the data plane runs. A turn no person sent (a channel message,
a trigger) acts as no one, so only the agent's own connections apply, as
on v1; a channel's external users mapped to runtime identities are not
carried yet. They stay host calls rather than pushed state: which
connection applies depends on the turn, and OAuth grants refresh in the
control plane.

**Parity, Phase A: org settings are pushed (2026-11-19).** The answers
known before any call (the org's web search defaults and accounts, each
search account's key, the tool approval policy, the egress grants) now
travel with the org's config instead of being asked at call time: each
setting is an `org_setting` connection whose settings are the value, and
each search key a secret sealed with the org's data key
(`crates/server/src/domains/data_plane/org_settings.rs`). They sync
whole when one of them changes and when the org is put on a data plane,
and a sync never fails the change that caused it. A shard reads them from
its directory shard (`crates/agentd/src/security/lookups.rs`), so web search and
egress keep working while the control plane is down. A setting that has
not arrived is asked as before, which covers orgs placed before this
change until their next settings change. The session owner's own
approval settings are a person's and stay a host call; without an
answer a turn runs with the org's policy alone, which only asks more.

**Parity, Phase A: session commands and route planes are declared
(2026-11-19).** The other direction gets the host calls' discipline: the
control plane reaches a v2 session only through a declared session command
or read (`POST .../commands/{name}`, `GET .../reads/{name}` under
`/v1/namespaces/{org}/sessions/{id}`), named by
constant on both sides, and every public session route
(`/v1/sessions/{id}/{segment}`) declares the plane that serves it for a v2
session: the shard, the control plane's record, or a known gap
(`crates/contracts/src/session_commands.rs`, printed to
`session_commands_registry.txt`). The edge routes by that table. A server
test fails on a session route in the API document that declares no plane;
a shard test sends every route of a shard segment to the shard's router and
fails when one answers "not available yet" without being a declared gap,
or when a declared gap is served, so closing a gap updates the table in
the same change. A session route the server serves outside the API
document (`commands`, `environment`) is declared by hand.

**Parity, Phase A: the parity gate (2026-11-19).** Superseded on 2026-11-22: the host-call path is gone (see "Native vs injected" below). Each capability
declares the host calls its tools make (`Capability::host_calls`); two
calls are the turn's own and need no declaration (`host_calls::TURN_CALLS`:
the approval policy and the egress grants). The capability matrix
(`shard-testkit/tests/capabilities.rs`) runs on a fleet with no control
plane, so "runs" means it runs without one, and lists beside each
capability the host calls it may still make; a name that is not a declared
host call fails it. An executor counts a session's host call its agent's
capabilities do not declare (`executor_host_calls_undeclared_total`) and
still makes it. Decision: counted before refused, because a capability
reaches some calls through shared parts (a pinned sandbox's git
credential, the egress boundary) that a turn on the simulated model does
not exercise; once the live fleet shows none, an undeclared call is
refused.

**Parity, Phase B: a session's own settings (2026-11-19).** A session
created with its own prompt, client tools, MCP servers, network access,
iteration controls or capabilities ran nowhere on v2: the control plane
refused it, so API callers and evals could not use a v2 org. It now runs
its own declaration of its agent: the agent's layers with the session's
settings folded on top as one more layer, by the merge a platform turn
applies (prompts concatenate, tools and capabilities add, network access
narrows, iteration controls follow the session). The control plane
compiles it and sends it with the create
(`POST /v1/namespaces/{org}/sessions`, `agent`), checked like a
published revision. Decision: sent with the create, not published as org
config, so an org's config does not grow with its sessions and no node
holds every session's agent; a v2 session keeps the definition it was
created with, as every v2 session does. Its MCP credentials are bound
under the session's own key, never shared with the agent's.

**Parity, Phase B: the agent catalog (2026-11-19).** Tools that hand work
to another agent (coordination, handoff, teams, subagents) name it by the
platform's agent id. A shard knew only the agents a session had run, so
most of them failed. Every agent of a v2 org now has its own key
published (the agent on its own harness), whose revision carries the
agent's card: the platform's ids for it and its harness, and the
definitions the tools read, MCP credentials redacted
(`crates/server/src/domains/data_plane/catalog.rs`). The shard's directory
answers tools from the cards (`/shard/orgs/{org}/catalog/...`). Decisions:
platform ids appear only on cards, so Engine records stay id-free; a card
is never run, a session runs its key's package. A session records the
agent key it runs (`Platform.agent_ref`), so a child of the parent's own
agent runs that agent's current revision plus the parent's pinned
sandbox, never the parent's own session settings. A deleted agent's keys
leave the config; running sessions keep their revision. Blueprint
children and forked or workspace-seeded children stay refused until
step 9.

**Parity, Phase B: MCP servers that act as a person, and the shell's
`everruns` command (2026-11-19).** An MCP server whose OAuth grant acts as
the person who sent the turn (`actsAs: user`, or `user_or_service` with
the person first, as on v1), or a preset backed by an org connection,
reached a shard with no credential, so its calls went out unauthenticated.
Its token now comes from the control plane on each call, through the
`mcp_connection_token` host call. The call names the session and "the
open turn"; the session's shard fills in the turn's input message and the
person who sent it (THREAT[TM-AGENT-017]), and the control plane checks
the server is attached and refreshes the grant, as for a v1 worker's
call. The token is never kept on the data plane. A service grant still
goes over as a sealed connection the data plane refreshes. The shell's
`everruns` builtin is installed on a shard as on a worker: it forwards the
line to the `platform` capability's `execute` tool, which runs the
command catalog as the turn's person.

**Parity, Phase B: Memory and capability files (2026-11-19).** A v2
session had no Memory (`/memory/agent`, `/memory/user`, `/memory/shared`,
`/team`, `/room`) and none of the files its capabilities bring, so an
agent told to read `/workspace/docs` or keep notes in `/memory/user`
found nothing. Memory stays in the control plane: it is shared across
sessions, people and agents of the org, so no one session's shard can own
it. The control plane resolves a session's mounts from its record, as for
a v1 session, and sends them with the create; the shard mounts only those,
and each file operation is one `memory_file` host call, served only
inside the session's own mounts (THREAT[TM-TENANT]). Nothing is cached, so
a read sees what another session wrote a moment ago; a subagent's child
has no Memory, and there is no content search over it yet (a shell's
`grep` reads the files). A capability's virtual tree (the product docs)
is mounted read-only from the shard's memory, built once and shared by
every session; its inline files are written with the create, only where
absent, as v1 copies them (`crates/agentd/src/session/memory.rs`,
`crates/agentd/src/capabilities/capability_files.rs`,
`crates/server/src/domains/data_plane/memory/mod.rs`).

**Parity, Phase B: Console Chat on shards (2026-11-19).** The console's
own Chat now runs on a v2 org's data plane like any agent, and is in its
catalog. Its page tools are tools the browser runs: a package declares
them and the Framework binds nothing for them, so the turn parks on the
call until the console answers through the session's tool results. The
person's own MCP records stay in the control plane, shared across their chats.
The signed personal-MCP service runs the existing management tools with canonical
attachment and permission checks. Operator-owned per-turn discovery returns
resolved servers and headers or typed per-use OAuth grants; the exact admitted
input fixes their acting person. Neither a package nor discovery reply chooses a
credential authority. A turn nobody sent carries no personal actor.

Discovery joins the runtime's `TurnMcpServers` hook, never the session record.
Session-scoped MCP attachments remain their own pushed records. Weak activation
lookups keep live grants available to credentials without retaining them after
the turn ends; starting another session cannot clear them. See
`crates/agentd/src/capabilities/turn_mcp.rs`, `crates/server/src/injected/user_mcp_chat.rs` and
[injected capabilities](../injected-capabilities.md) for current composition and
protocol-5 rollout. The Chat's model is the one the org set when its definition
was last published; changes arrive on republish.

The shard reports a missing personal MCP grant with the provider and user
subject, leaving the Console setup route to the control plane. A missing
model uses the structured `model_not_configured` error classification rather
than shard-owned Console copy.

**Parity, Phase B: a session's SQL databases live in its shard
(2026-11-19).** Decision 2A: session state belongs with the session, so
the `session_sql_db` host call is gone. Each database is one SQLite file in
the object store, named by its SHA-256 like any other blob; the session's
replicated state holds the index (`Command::SqlDb`), so a database moves
and restores with its session and needs no control plane. A
write makes a new file and commits it over the hash it started from, so two
writers never both win and a reader never sees a torn file; old files stay,
as workspace blobs do. The executor runs SQLite on a local working copy,
brought to the index before each call, with the executor, authorizer and
limits every host shares (`everruns::database`); the index also holds the
database count and the session's total size. Executors commit under their
activation's captured epoch and fail closed without one; the Databases API
(`/v1/sessions/{id}/databases`, now served by the
shard) unfenced as the gateway (`crates/agentd/src/session/sqldb.rs`,
`crates/agentd/src/runtime/hosting/sqldb.rs`). Not carried yet: a fork's copy of the
parent's databases.

**Parity, Phase B: Changes, git, chat MCP servers and task push configs
(2026-11-19).** Four session routes answered "not available yet" on v2.
Three are now served by the control plane against the session's shard, as
the sandbox's lifecycle and storage are: the Changes tab
(`/repositories`) reads the repositories in the sandbox the control plane
pinned, after its state on the shard says it runs (a page view never starts
one); `/git` keeps a session's commits in the control plane's history
tables for both planes, and a commit takes the workspace from the shard in
one snapshot (the `fs` command's `snapshot`, at most 64 MiB); and
`/mcp-servers` lists and removes the chat-only MCP records in the session's
storage on its shard. Task push configs are the shard's: they live beside the
task, since the control plane's table refers to its own task rows; their
signing secrets do not (see the review fixes below). A transition a webhook may want goes on the feed
(`Record::TaskTransition`) from the state machine, with the push configs
that ask for it, and the control plane delivers it as it does a v1 task's,
the org's task webhooks included (`data_plane/task_webhooks.rs`).
Decision: delivery goes through the feed, the channel the control plane
drains once per position, rather than from a shard, which has no outbound
webhook path; it stays best-effort, as on v1. The session's own MCP records (a server
added to this chat only, an ARD MCP target) then joined shard turns
(2026-11-20): a turn of a session with a record asks the control plane, in
the same `user_mcp_servers` call that brings the person's servers, and the
control plane reads the records from the shard, never from the call, and
resolves them as it does the person's. As on v1 they join any agent's
turns and win a name clash with the person's server, so the call and the
per-use token join the calls any turn may make (`TURN_CALLS`).

**Parity, Phase B: the capabilities left (step 10, 2026-11-19).** A
capability a deployment turns on by flag (such as paid Parallel) registers on a shard from the same catalog and grade as on a
v1 worker, so it builds and runs once the operator turns it on for both
planes; the capability matrix records it so turned on. A session's
resources (fleet sandboxes, activated skills) and the leases of what its
tools started at a provider (a sandbox, a browser) stay in the control
plane, reached by the v1 worker's own commands as host calls
(`session_resource_*`, `leased_resource_*`): the console lists the
resources, and the lease sweeper stops a provider sandbox a session left
running. Before this a fleet tool failed its turn on a shard, and a shard
never leased the provider sandboxes it started, so none would have been
reaped. A shard with no control plane has neither, as on a Framework host.
Phase C must move the lease sweeper off the v1 worker before workers
retire.
The current shard lease records are authoritative for cleanup: each executor
asks shard leaders for a bounded batch of their oldest due leases once a
minute, including sessions evicted from that executor's mirror. The executor
claims each candidate through Raft before calling the provider, so concurrent
executors cannot both release it. A restarted executor can discover leases it
never mirrored.

**Parity, Phase B: dreaming (step 10, 2026-11-19).** Before this a shard
kept dreaming's state (turn counters, the dream job, the daily budget a
Memory scope shares) in process memory: a dream lived only as long as
its turn's timer and its executor, and budgets reset per session. The
state now stays in the control plane's `dreaming_state`, through the v1
worker's command as the host call `dreaming_state`, scoped to the
session as an Engine session's store is (`crates/agentd/src/runtime/hosting.rs`,
`crates/internal-protocol/src/commands/dreaming.rs`). A turn still runs
its dream from its own timer; for one that timer did not finish, each
executor sweeps the orgs whose sessions it mirrors and asks the control
plane for that org's due dreams (`due_org`, `crates/agentd/src/execution/executor.rs`).
The control plane answers a shard for its own org only, and a v1 worker's
discovery skips every session the data plane runs, so no dream runs on
both planes. Reader ports carry the session's Memory so a swept dream can
write it.

**Parity, review fixes (2026-11-20).** A review found four gaps, fixed
together:
- A write host call runs at most once. The executor sends a write once,
  trying another member only when none accepted the connection
  (`Remote::post_once`); an answer that did not arrive is the tool's
  failure, worded as an outcome that is unknown, never a retry. The
  control plane keeps a receipt per call id (`dp_host_call_receipts`): a
  duplicate that still arrives gets the first run's sealed answer, or a
  refusal while the first has not finished. Receipts expire after a day,
  since a call is retried within seconds.
- An org settings change cannot leave the old policy on the shards. A
  trigger on the settings' tables counts each change in the change's own
  transaction (`dp_orgs.settings_rev`), and the dispatcher syncs every org
  whose count is ahead of the last sync, so a sync that failed right after
  revoking open egress is retried, never lost
  (`data_plane/org_settings.rs`).
- A push config's signing secret never enters a shard's replicated state.
  The shard that takes the config hands the secret to the control plane
  (the `task_push_secret` host call, run once per config id), which keeps
  it encrypted with the server's secrets key (`dp_task_push_secrets`); the
  config says only that it has one, and the control plane fills the secret
  in when it delivers (`data_plane/task_webhooks.rs`). A session with no
  control plane refuses a secret.
- A subagent a shard starts gets a session record under its parent, as on
  v1: the shard asks first (the `subagent_record` host call), runs the child
  under the record's id, and creates it with the Memory mounts resolved
  from that record (`data_plane/subagents.rs`), so the console lists it
  and its Memory, connections and calls resolve as its parent's do.

**Phase C: moving a running v1 session (2026-11-20).** Decision 4A: a v1
session of an org on a data plane is moved, not left on the workers. It
keeps its id, record and history and runs on a shard from then on
(`data_plane/moves.rs`, `everruns-server dataplane move <org> [<session>]`, which
without a session moves every v1 session of the org). The move switches
first: one transaction records it (`dp_session_moves`) and marks the
session as the data plane's, so no message reaches the workers again; the
control plane refuses its messages ("moving, send again") until the import
is done, and so does the shard: the session is created there closed to
messages (`importing`, marked in the shard's state before the create, so it
holds from the session's first moment), since the edge sends plain
messages straight to the shard once it finds the session there. The move's
last step opens it (`activate`), after everything below is in. Only a session with no turn running or waiting is switched, and a
turn that started just before the switch is waited out; a turn waiting on
tool results is not moved, since its call would be left without an answer.
The import carries what a fork carries, and the session's databases: the conversation (the newest
messages that fit one seed call, text and media only), the values and the
secrets (sealed again for the session), and the workspace's files (one
call each when large; the data plane's session commands take a file as
big as a shard holds), and the SQL databases, each whole (v1 keeps a
database as its pages, which in order are its SQLite file; both planes
hold the same limits, so a database that does not go stops the move
rather than stay behind). A bound secret stays behind, since a shard has no
egress binding yet. The v1 log stays in the control plane's `events`, and
the move records where it ends and what stayed behind. Every step is
retry-safe, so a move that stopped midway is run again and continues.

**11.6b: lookups at call time (2026-11-18).** Superseded on 2026-11-22: the host-call path is gone (see "Native vs injected" below). The org answers a tool
looks up as it runs (a session's connection token, a GitHub token for
one use, the agent's service API key, web search settings and account
keys, the tool approval policy) reach a v1 worker as internal commands.
A shard runs the same commands with the same client
(`everruns_internal_protocol::commands`, moved out of the worker so both
share it): the executor asks its directory shard, the shard forwards the
request to the control plane over the link (`POST
/dp/v1/tenants/{org}/lookups`), and the control plane runs the command
as the org's internal caller and seals the answer with the org's data
key under the request's own id, so the shard in between passes on
ciphertext (`crates/agentd/src/security/lookups.rs`,
`crates/server/src/domains/data_plane/calls.rs`). Only those six
commands go over: sandbox keys and MCP credentials are already sealed
org secrets on the data plane, and a shard leases nothing to clean up. A
standalone shard, with no control plane, keeps the answers of a host
without org settings; a lookup that cannot reach the control plane fails
the tool call rather than falling back to a default. The `knowledge`
tools (search and browse the org's collections an agent attaches) go the
same way, with the v1 worker's knowledge client. Automatic knowledge
context stays off on a shard: the control plane records each retrieval
against the turn's input message, which lives in the shard. Poppy calls
go over too: the session owner's company accounts, keys and conversations
stay in the control plane, as on v1. So do the org's egress grants (open
egress, allowlist extension): a session's turns run as its tenant's org,
so its tools' requests carry that org to the egress boundary, which asks
the control plane and caches the answer for a minute; a failed lookup
grants nothing.

Platform Chat's tools (`platform_discover`, `platform_query`,
`platform_execute`) go over the same channel, but run as a person, not
the org: the call names only the session and the turn's input message,
the forwarding shard asks the session's shard who sent that message and
sets the person, and the control plane re-derives the `platform`
capability and the person's membership and current role, as for a v1
worker's call. The session's shard records a sender only from a trusted
admission path (the gateway, from a verified org token's subject; the
control plane, for a message a person sent through it); schedules, task
wakes, channel messages, triggers and webhooks have no person principal, so
their platform calls are refused. The shell's `everruns` builtin
forwards to the same tool (Phase B). The `slack` tools' actions (react, update,
upload, look up a user) go over too, run by the control plane as the bot
of the endpoint the session came through, so the bot token stays there.
The conversation sender a v1 worker installs with them is left out: a
post binds to the turn's input event, which lives in the shard, and the
channel host already delivers the turn's messages from the session's
stream. Shards embed the product docs, so a platform agent finds them at
`/docs` as on a worker. A session's SQL databases (the `sql_database`
tools) first stayed in the control plane's store; they moved into the shard
in Phase B (below).

**11.7 The feature mix for the 75k run (2026-11-18).** `agentd-drive load
--agent mix` gives one session in two a chat agent (the llmsim mix the
step 10 runs used) and the rest a platform feature, by repetition over
twenty sessions: session files (three in twenty write a note on odd turns
and read it back on even ones), a one-shot schedule a minute after the
session's last turn (two), a foreground subagent on the first turn (two),
an MCP server's tool on every turn (two) and a managed sandbox from the
test node's local provider, 1.5 s to create and 50 ms a call (one). Each
feature's turn latency is reported on its own. The MCP server is a stub
the test node answers in process behind the agents' egress
(`HostServices::egress`, `crates/agentd-testkit/src/stub_mcp.rs`), since
the MCP transport refuses a server whose address is private, which an
in-cluster one would be. `crates/agentd-testkit/tests/consolidated/mix.rs` runs the mix on
a fleet and checks what each kind of session answered.

The first EKS run with the mix (saas run 44355318472, run 6 shape, chaos
on) ran 71,762 agents and 717,620 turns with 0 errors at 216 turns/s,
about $3e-05 per agent-hour; every feature's turns completed (files 35,940,
schedules, subagents and MCP 23,960 each, sandboxes 11,980), and turn p50
was 90 s against 138 s for chat alone, all of it queueing. It missed the
no-out-of-memory gate: the mix holds about 0.5 GB more per shard node (9.1 to
9.4 GB before chaos; subagent sessions add 9% more sessions), and after
chaos killed a node of shard 1 its slow commits drew the executor pool in
(2,600 to 17,000 running turns, the other shards steady at 2,700). Its other
two nodes went past 12 GiB three times. A shard short of memory now starts
no turns past `--pressure-turns` (1024): queued input waits, see
`pressure.rs`.

With that fix (saas run 44383590806) the mix ran 72,421 agents with 0
errors, but one node of shard 1 was still killed: its memory rose from 9.2
to 12 GB below the 85% gate. Per-node samples of the next run show why:
every node of a shard jumps by 2 to 3 GB at the same moment, when the log
reaches its longest (about 1.1 GB) and all three build a snapshot at the
same index. `build_snapshot` clones the shard state and encodes it to JSON
in memory, so the copy, the encoding and the full log coexist for a few
seconds; the memory budget does not count the first two. Run 44396952768
gave the nodes 14Gi with the same 9 GiB budget (executors 4608Mi, which
peak at 3.5 GiB, so the fleet still fits one 48 vCPU node) and **passed the
11.7 gate**: 72,301 agents, 723,010 turns, 0 errors, no restarts, 220
turns/s, turn p50 84 s (queueing), $3e-05 per agent-hour, shards 11.0
cores and executors 16.0 cores on average, peak node 13.2 GB. Left for
the finalization work: encode a snapshot without a full copy of the
state, and stagger the nodes' snapshots; after chaos the shard that lost
a node still draws 16,000 running turns against 2,700 elsewhere.

**Phase 2 gate (2026-11-23).** The same mix and chaos, on the storage
change (every-replica ack, 10 s log shipping). Saas run 45179434646 ran
72,421 agents and 724,210 turns with 0 errors but failed the gate: five
cell nodes were killed out of memory 1,000 to 1,400 s after chaos. Snapshots
fired on entry count only, 300 to 500 s apart under load; the log reached
1.3 to 1.6 GB, which costs about 2.5 times that in the node's memory, and
the bytes trigger (a quarter of the budget, 2.25 GB) never fired. A node now
also snapshots once the log passes a sixteenth of the budget, staggered per
node and no sooner than ten times the last snapshot's build time
(`sm::log_wants_snapshot`). Run 45197793040 then **passed**: 72,537 agents,
725,370 turns, 0 errors, no restarts, 219 turns/s; peak log 0.60 to 0.75 GB
and peak node memory 10.1 to 11.5 GB (80% of 14 GiB, down from 13.7 GB);
971,380 object store writes, 947,238 of them session segments. The scaled
one-shard soak (`scripts/agentd/shard_soak.py`) is how the next change of
this kind is caught before a 75k run.

Raft transfers snapshot bodies through temporary files. A receiving replica
parses and persists the body on a blocking worker, then exposes the replacement
state only after the file is durable. Serving a snapshot verifies the existing
versioned checksum while copying into an unlinked file; legacy metadata-only
headers remain readable. This avoids retaining the whole transfer body in the
Raft runtime and keeps disk work off its heartbeat workers.

**Disk-indexed WAL (2026-12-07).** Unpurged entries retain only their log id,
segment descriptor, offset, length and checksum. Recovery validates and decodes
one record at a time; replication reads flush the writer buffer and decode on
blocking workers. Index reads pin segment descriptors through purge/unlink,
and rewrites copy checked encoded records before retargeting the index after
its existing durable rename commit. Checksums and log identities are rechecked
on reads; an I/O or integrity failure fences later reads and writes.

Reads serialize only buffer flushing and index selection with mutations, then
release the mutation gate before reading/decoding pinned records. At most two
blocking reads run concurrently; the blocking task owns its slot through
completion even when its async waiter is cancelled. A read returns its coherent
selected view across purge or replacement, with a final health check that
rejects even a valid view if another operation fenced the WAL meanwhile.

Group-commit flushing and commit-index hints run wholly on blocking workers,
including their mutex waits. The flusher releases the writer lock before its
fsync so appends continue to accumulate for the next group. Inspection and
snapshot-spacing samples also wait off the heartbeat runtime; metrics read one
coherent WAL sample instead of acquiring the disk mutex repeatedly.

Encoded disk backlog still drives snapshot spacing. The resident ledger counts
index payloads and the writer buffer, with node/descriptor overhead and transient
read allocations left unaccounted; disk bytes are never subtracted from RSS.
The existing soak threshold stays unchanged until fresh measurements justify
another ratchet. No persisted record, metadata or command format changes.

**Collection capacity diagnostics (2026-12-08).** Resident events remain a
count multiplied by a sampled JSON-size EMA, not a sum of each live payload's
allocation. Its movement cannot identify the exact owner of a transient heap
peak. `state_memory` in shard stats and structural Prometheus gauges separately
report nominal Event vector backing/slack, other vector/deque categories,
inline session-value footprints and metadata collection counts. They inspect
lengths/capacities, without copying events or traversing JSON payloads. These
figures overlap the event estimate and omit allocator rounding, map nodes and
nested/shared payloads; they are not subtracted from the memory remainder.

The calibration path uses stable event identity at the same average sampling
rate on every replica. Only canonical applied events contribute: writing or
compacting a leader's segments does not add observations of its own. Completed
CPU observations publish in monotonically increasing Raft-entry/change order,
with serialized EMA updates; a late or duplicate completion cannot replace a
newer result. Change offsets follow the current vector-ordered reducer event
paths; no exact ordering claim is made for a future unordered multi-session
emitter. The JSON-size factor and one-eighth EMA weight are unchanged.
Calibration still uses the bounded, nonblocking CPU lane: a busy lane skips an
observation and an out-of-order completion can be discarded, so exact replica
identity under arbitrary contention is not promised. Stable selection removes
process-local sample-phase drift, not recent-sample/outlier bias. One global
recent-size estimate can still overstate or understate a different retained
tail, even exceed the whole live heap; same-workload soaks and actual heap
profiles must qualify its convergence and the memory remainder.

Draining stored history previously left Event vectors at their full high-water
capacity. Empty buffers now release their backing. A large, very sparse buffer
can shrink with headroom once its live tail is small enough for a bounded move;
ordinary slack and large retained tails do not resize. This is a local allocation
change: the same stored prefix is discarded and the same unstored/current-turn
events remain. The soak retains structural samples and supports an opt-in sampled
jemalloc profile with its matching symbol binary. Fresh same-revision evidence
must quantify the allocation benefit; this change does not meet or ratchet the
15% target by accounting changes.

**Live stream buffer lifetime (2026-12-08).** A completed stream now drops
its unused live-delta channel from the hub immediately, without waiting for
future traffic to trigger cleanup. The subscription owns this cleanup: it drops
its receiver first, then removes only the same unused channel generation, so a
concurrent new subscriber is preserved. Tokio already releases unread payloads
on the last receiver's drop; this fixes the hub retaining the channel's backing
array and map entry afterward. It changes neither the stream's lag allowance nor
replay/deduplication rules, and adds no periodic map scan. Profile and normal-soak
evidence must establish its byte contribution to the overall memory target. See
[`LiveSubscription`](../../../crates/agentd/src/stream/mod.rs).

**Raft payload encoding.** Replication prepares the final AppendEntries JSON
body while selecting its existing byte-bounded prefix, rather than encoding
entries once for sizing and again for HTTP. Payloads are traversed once per
network send; the same JSON request remains readable by older voters. This
removes one redundant pass, not the separate proposal-splitting and durable WAL
encodes. There is no resident encoded-command cache. The first oversized entry
still travels alone so replay of older logs can make progress. See the
[network implementation](../../../crates/agentd/src/cluster/network.rs).

**Inline workspace accounting (2026-12-05).** The shard's memory ledger now
counts inline file content separately from event history and the Raft log.
The count follows file commits and is rebuilt when a snapshot is loaded;
blob sizes stay in object storage and are excluded from resident inline bytes.

**Bounded memory (2026-11-23).** At the gate's peaks a node counted only
about 30% of its memory (resident events and the Raft log), so a
memory problem showed only under real load. The memory design, approved by
the user on 2026-11-23, makes every large holder either capped or bounded:
payloads over 256 KB go to the object store as references
(`payload.rs`); idle sessions unload after 10 minutes; a shard goes Full,
Shedding, then Emergency (95%: no new turns), and a node that reaches 98%
restarts itself while its peers are up (`pressure.rs`); executors take
turns by free memory and hand their newest turns away at 95%
(`memwatch::turn_credits`). A jemalloc heap profile of the local soak found
three large uncounted holders, now fixed: axum rebuilding its route table
per connection (about 280 MB after a peer's kill, when its streams
reconnected), admission receipts holding each recent message again (now a
digest, `session_commands::fingerprint_digest`), and events taking 1.5
times their encoded size. `agentd_memory_bytes{source}` reports the
ledger; the remainder (`unaccounted`) is the number the soak gates on. The
local soak at the gate's snapshot spacing (`--snapshot-every 60000`) now
reproduces the phase 2 kills on the pre-fix build (6 kills at scale 0.125).
The 75k gate on the merged work (2026-11-24, c78b62d7, saas run
45313187555) passed: 72,027 agents, 0 errors, no restarts, peak node memory
10.0 GB against 11.5 GB on 4e2953d0. Refusals for memory, all retried, rose
from 9,940 to 30,597 (4% of turns). Two jemalloc tunings (`narenas:4`,
`dirty_decay_ms:0`) halved the pages the allocator holds but did not lower
peak memory in same-commit soaks and cost 6-7% shard CPU, so the defaults
stay. The next memory lever is live heap: the journal's event copies are
about 60% of it at the peak.

After unloading events or purging a Raft log, the shard asks jemalloc to
purge freed pages from all arenas on a blocking thread. The process uses
jemalloc, so glibc's `malloc_trim` does not return those pages to the OS.

Every replica now calibrates resident event size from sparse committed-event
samples outside the shard state lock. Followers do not write segment packs,
so without applied samples their estimate stayed at its startup default even
as the leader learned the actual event size from packed writes.

**Executor mirrors (2026-11-27).** The coding workload (75k verifier G1)
stalled with executors full and idle. A heap profile of one executor at
4.1 GB, 8,000 coding sessions on two executors, put 88% of it in the
mirrors of sessions that had finished their turns: every event they last
fetched, which a watch or a whole refresh brought back. A mirror at rest now
keeps only metadata and the unstored tail (`Remote::rest`), and its next
turn pages older events from the object store; an executor parked full with
no turns for a minute restarts (`memwatch::parked`).

### Corrections after the architecture review (2026-11-09)

A review of the merged steps 1 to 3 against the code, not the plan, found
the following. All are fixed and tested; what an authority must honor is
in the conformance scenario `hosting::conformance::agent_definitions`,
which runs against the memory and SQLite authorities.

- **A session's binding does not depend on its revision.** A session moves
  between revisions while its Environment, metadata and bound Harness are
  fixed at creation. The Environment used to be derived from the revision's
  content (does the agent have files?) and the Harness from the package
  mapping inside the authority, so an edit that added an agent's first file,
  or a hydrator whose Harness differed from the package's, suspended the
  agent's sessions as unavailable configuration. Now every defined agent's
  sessions run in one Engine-owned Environment
  (`EngineBuilder::definition_environment`; a shard installs its filesystem
  there) and bind no Harness: the revision names it. The workspace also used
  to belong to the hydrated Agent value, so a session got a new, empty one
  on every revision and every cache eviction.
- **One rule for moving a session** (`hosting::definitions::advance`): only
  between turns, only the revision. The authority no longer parses a
  package in the claim transaction.
- **An executor that cannot build a revision hands the session back**
  unsuspended, like a missing protocol capability, instead of suspending
  it for every executor.
- **A resolved revision is held for the whole operation.** The Engine used
  to check the cache and look the build up again; with more agents than
  cache slots a concurrent activation could drop the revision in between,
  and the miss suspended the session.
- **Definitions are their own interface** (`AgentDefinitions`), reached
  through a required `SessionHosting::definitions`. As defaulted methods, a
  profile that wraps another silently answered "no definitions".

- **A team member follows its lead.** `AgentBuild` owns the member key;
  the Engine and the authorities resolve a member through its lead, so a
  member session moves to the lead's current revision. Before, the
  authorities looked a member up under its own key, which no definition
  has, and members stayed on their first revision.
- **One typed table says when an event must be stored**
  (`CommitClass` in the host emitter: live, barrier, held, behind), keyed by
  the protocol's event type constants, with a test over every event type.
  An event type nobody classified is a barrier. The emitter contract now
  says that a returned event without a sequence is a receipt, not a log
  entry, and that an emitter which returns before storing must implement
  `wait_stored`. Checked while doing this: no caller keeps the id or
  sequence of a deferred event, and both worker emitters store before
  `emit` returns.

Left for step 4, where they are needed anyway: merging the four host
service bundles into the one the platform host fills. Checked and dropped:
moving the Engine out of the facade crate. The worker and the server
already depend on the facade, so step 4 needs no crate move.

### Shard storage: alternatives (2026-11-09)

The design takes funout's storage as given: an in-memory state machine
replicated by Raft (`openraft` pinned to 0.9, the maintenance line; 0.10
has been in alpha for a long time), a hand-written write-ahead log, Raft
messages as JSON over HTTP, and S3 for history. That means owning a storage
engine. Its speed is measured; its correctness is not: funout has no
formal model, no deterministic simulation and no fault-injection history
yet, and torn writes, fsync semantics, snapshot installs, membership
changes and on-disk format upgrades are where such engines lose data. The
alternatives were never written down. They are below, against what the
session authority actually needs:

1. one atomic write per step across a session's control record, inbox,
   journal tail and wake (the claim, fence and append in one domain);
2. group commit across sessions, because waited commits are the budget
   (5 per turn after step 1; at 1 250 turns/s that is about 6 000 waited
   commits a second for the whole data plane);
3. failover without minutes of stalled sessions;
4. a whole data plane on one machine for tests, with no cloud account;
5. something a self-hosting reader can run.

| Option | Atomic step | Commit, three zones | Failover | What we own | Self-hosted |
| --- | --- | --- | --- | --- | --- |
| A. Own Raft and log (funout, the plan) | Yes, by construction | 1.4 ms on one VM; a few ms expected across zones | About a second | The storage engine: log, snapshots, membership, upgrades, and proving them | Three stateful pods per shard |
| B. PostgreSQL per shard | Yes, a transaction | A few ms with a synchronous standby, group commit built in | Typically 20 to 35 s on a managed Multi-AZ cluster | A schema and a `SessionHosting` profile; SQLite already is one | Everyone already runs it |
| C. One writer on object storage (conditional writes, batched) | Yes, one object per group commit | Single-digit ms only on S3 Express One Zone, which is one zone; standard S3 is tens of ms | Seconds: any node takes over by winning a conditional write | A log format and a fencing rule, no replicas and no disks | Depends on the object store's conditional writes and latency |
| D. An existing replicated store (FoundationDB, TiKV) | Yes | A few ms | Seconds | Nothing in storage; a second database to operate, with limits to design around (FoundationDB: 10 MB and 5 s per transaction, 100 KB per value) | Heavy |

Ruled out: etcd (sized for configuration, not this write rate), a log
broker (appends only, no fenced multi-key step), and JetStream (one Raft
group per stream does not fit one stream per session, and its KV has no
multi-key transaction).

What this says:

- **The choice sits behind one interface.** A shard is an Engine
  `SessionHosting` profile. Steps 4 (workers on the Engine) and the
  control plane protocol do not depend on which option stores a shard.
- **A is the fastest and the one with the most unproven correctness.** C
  and D do not beat it on anything this workload needs: C trades zones for
  latency, D trades our storage engine for someone else's operations.
- **B looks simpler and is not.** PostgreSQL does not replicate itself, so
  every shard would need a managed cluster or an operator. Capacity then
  moves in whole database clusters that take many minutes to create and
  are billed idle, and failover takes tens of seconds. It also keeps a
  database at the center of each shard, which shards exist to remove.

**Decision (2026-11-09): A, own Raft storage, stays.** The point of shards
is to be fast and to scale by adding shards, with no central database, and
none of the alternatives keeps that. What the comparison changes is the
order of the shard port (step 5): the proof of the storage engine comes
first. The formal models, the deterministic simulation and the kill and
partition tests listed under Testing are its first deliverables, before
any feature work on shards.

## Limits and risks

- **We own consensus.** openraft is a library; snapshots, membership, moves
  and the directory are ours. The chaos suite runs in CI.
- **Config is eventually consistent.** An agent edit reaches the data plane
  in the push delay (target under a second); a turn uses the revision it
  started with.
- **No SQL across a v2 org's sessions.** Lists and search come from session
  summaries; analytics need the warehouse export.
- **Secrets leave the control plane** (encrypted) and live in the registry's tenant store;
  key handling needs a security review before real orgs move.
- **Feature lag.** v2 orgs see fewer features until stages 2 and 3 land.
- **Stateful pods** (PVCs, zone spread) are new operational weight.
- **Mixed releases during a deploy.** Protocol ranges and range-aware
  dispatch keep every session runnable; the discipline is additive-first
  changes, enforced by CI.
- **Engine hosting is a little slower, and its fast path isn't safe yet.**
  funout `0a0c0ec` under Engine hosting runs long sessions at 115.5
  turns/s flat, against 131 with its own driver (it was 46.7 falling to 25
  before three fixes: paged reads, compaction, and the `session.started`
  read). The speed depends on background appends that return uncommitted
  results; plan step 1 replaces them with committed batches and must hold
  the gate afterwards. Also open in funout: Engine keeps a handle per session in
  process (memory at large session counts unmeasured), and member
  sessions go over HTTP rather than as Engine child sessions.
- **Platform features on Engine.** The turn driver is already shared, but
  about half the platform services have no way into Engine today. Closed by
  a trusted host extension bundle, agents hydrated from definitions, and moving v1
  workers onto Engine too: see [platform-on-engine.md](platform-on-engine.md).
- **The registry is a new shared component.** It is off the per-step
  path, but it is on the session-creation and org-config path, so it is
  replicated, sharded by id and cached everywhere.
- **Cross-shard features** (agents using agents, shared volumes) are the
  norm, not the exception, so every hand-off between units is idempotent,
  as funout's already are.

## Architecture review

Self-review, 2026-11-09, after a day of design changes. Other reviewers (people or agents) add their findings under "Review log" at the end; please read "How to review" first.

### How to review

**Read in this order:**
1. this file;
2. [cp-dp-protocol.md](cp-dp-protocol.md) (control plane ↔ data plane);
3. [fs.md](fs.md) (workspaces);
4. [platform-on-engine.md](platform-on-engine.md) (platform services on the Engine).

**Code to check claims against:**
- funout `0a0c0ec` (`crates/funout/src/hosting.rs`, `authority.rs`, `state.rs`, `docs/architecture.md`, README results);
- everruns `crates/everruns/src/hosting/` and `engine/hosting.rs` (Engine hosting);
- `crates/core/src/host/session_actor/` (the shared driver);
- `crates/server/src/worker_runtime/runtime_host/mod.rs` (today's platform host);
- `scripts/stress/` (bench and 8k budgets).

**Decisions the user has already made.** Challenge one only with new evidence:
- Build shard-native from the ground. Target 75 000 agents. No backward compatibility; a new deployment is fine.
- One control plane (server + RDS), data plane v1 (today's workers) and data plane v2 (shards + S3).
- One public API. The edge router routes by org token, and the control plane is off the message path.
- Crates live under `crates/` named `shard*`. funout's isolated testability is kept.
- Shards are Engine hosting profiles. Workers move onto the Engine too, staying actors.
- The data plane knows full agent definitions, not org configuration. Changes reach it as a broadcast stream. There is no agent registry or resolver.
- Placement is per session. Any shard hosts any org, and sessions move freely, also for upgrades.
- Supported rolling upgrades never suspend sessions. The session protocol is versioned with major/minor rules.
- Budgets live in the control plane, enforced with spend allowances. Concurrency and rate limits are only safety nets.
- Control plane ↔ data plane traffic is HTTPS + JSON.
- Testing: heavy local simulation, a stress bench with budgets, formal models and deterministic simulation.
- RDS is not a raw event store for v2. The user rejected JetStream as the record because of disaster recovery.

**What to look for:** a turn-path dependency on something central; a protocol step without an idempotency key or fence; a claim that rests on funout numbers measured before Engine hosting; state with two sources of truth; failure modes with no recovery story.

### Strengths

- **Nothing central on the turn path:** a turn touches its shard, the executor's caches and S3.
- **Stateless executors and per-session placement** make deploys, drains and rebalancing one mechanism.
- **One turn implementation for everything:** Engine hosting is shared by Framework apps, v1 workers and v2 shards.
- **The data plane is mostly business-agnostic:** agent definitions in, usage out.
- **A strong testing story inherited from funout,** extended with budgets, models and simulation.

### Findings

Ordered by severity. Each has a proposed resolution; the ones marked *open* need a decision.

1. **Engine hosting performance is unproven at our scale.** *Accepted: build and measure.*
   - funout's long-session run fell from 131 turns/s flat to 46.7/s, dropping to 25/s, under Engine hosting.
   - The Engine also keeps a handle per session in memory, which hasn't been measured at 75k.
   - The scale estimate above uses pre-Engine numbers (251 turns/s on 2 shards), so it's optimistic until re-measured.
   - Resolution (user, 2026-11-09): build enough to run, then measure, with a bench gate on every step. Step 0 of the plan measures Engine hosting today; step 1 must make it flat before shards depend on it.
   - Update (funout `0a0c0ec`, review round 3): now 115.5 turns/s flat; see items 23 to 25.
2. **Disaster recovery is not designed.** *Accepted; see "Disaster recovery".*
   - Quorum loss in a shard (two zones, or correlated disk loss) loses whatever was not yet in S3. There's no backup story for the registry, and no answer to "restore the data plane to a point in time", which RDS gives us today. The user rejected JetStream for exactly this reason.
   - Proposed:
     - S3 versioning plus cross-region replication.
     - Registry and shard snapshots to S3 on a schedule.
     - A recovery procedure that rebuilds a shard from its last snapshot plus segments, with the window of loss stated (unflushed tail, target under a few seconds).
     - A tested restore drill in the weekly tier.
3. **The registry risks becoming the new RDS.** *Accepted (user, 2026-11-09): summary index dropped; lists come from the control plane's feed copy.*
   - It holds the directory, agent revisions, tenants and secrets, the change stream and the session summary index.
   - The summary index is written on every session status change (about 1 250/s at 75k), and the control plane already receives the same summaries on the feed.
   - Applied: dropped the summary index from the registry. Org-wide lists and search come from the query service (Parquet index) or the control plane's copy from the feed. The registry keeps only the directory, revisions, tenants and the change stream: low write rate, sharded by id, cached.
4. **Platform-on-Engine is a prerequisite of stage 1, not a later program.** *Accepted; plans merged into "Implementation plan".*
   - The Engine hard-codes egress, utility LLM and decisions, and stage 1 needs platform egress.
   - So the trusted host extension bundle (platform-on-engine step 2) must land before phase 3 here, and the two plans should be one sequence: Engine hooks → host extensions → definitions as data → shards phase 3 in parallel with workers on the Engine.
   - Proposed: merge the plans into one ordered list.
5. **Per-shard executor pools fragment capacity.** *Accepted: one shared pool with a per-shard cap (see "Executors").*
   - With sessions spread over any shard, a pool per shard means N KEDA scalers and idle headroom in each.
   - A shared executor pool per data plane, with shards dispatching to it, is simpler and packs better. Raft isolation is kept, because executors stay separate from shard nodes.
   - Decided: shared, with a per-shard cap.
6. **The live token stream has no routing design.** *Accepted; see "Live streaming".*
   - Deltas go from the executor to "the gateway that serves the session's SSE", but a client's SSE can land on any gateway node of any shard.
   - Proposed: the executor publishes deltas to the session's shard, and every replica of that shard fans them out to its local SSE subscribers. The edge sends a session's SSE to a node of that session's shard (directory lookup, cached). This also needs the Engine delta hook (plan step 1). Superseded by the stream-node design in "Live streaming".
7. **Request routing adds a hop.** *Accepted.* Edge → any shard gateway → directory → session's shard. Proposed: the edge caches session → shard from the directory (invalidated by moves through the forward response), so the common case is one hop.
8. **Raft write amplification from files.** *Accepted.* File commits add about 2 000 Raft entries/s, and inline file contents up to 16 KiB grow the WAL and snapshots. Proposed: measure in the stress bench, and lower the inline threshold if the fsync or WAL budget is hit.
9. **Multi-tenant executors see many tenants' secrets.** *Accepted.* This is the same exposure as today's workers, but worth stating. Each executor holds unwrapped org data keys for tenants it ran recently. Proposed: short data-key cache lifetime, keys never written to disk, sandbox tools isolated as today, and a security review before real orgs move (already listed).
10. **Operations and debugging are thin.** *Accepted; plan step 10.* There are no runbooks, dashboards or "where is session X and what is it doing" tool. Proposed: a deliverable of the EKS proof step with a shard inspector CLI, per-shard SLO dashboards, and runbooks for leader loss, a stuck move and a drain.
11. **The org move between data planes (v1 → v2) is only sketched.** *Accepted; plan step 11.* Export and import are named, but session import format and cutover of in-flight turns are not. They're needed before any real org moves; it's fine to defer past the EKS proof.
12. **Doc drift (fixed in this pass):**
    - stale "config snapshot" wording in the Why, turn-needs and where-things-live tables;
    - files described as a per-session prefix instead of the workspace tree;
    - the trace catalog said RDS;
    - the admin contract mentioned shard drains;
    - phase 0 and phase 2 wording.

### Second round: yolop and grok (2026-11-09)

Two independent reviews in Styk `#data-plane-v2`, both a conditional go
for the architecture with a bounded qualification phase first. The owner
asked for all of it to be fixed; what changed:

13. **Moves can revive a stale copy** (grok; a real bug in funout
    `8ce744b`: `Import`, `Place` and `Forward` don't check which move they
    belong to). *Fixed in the design:* placement generations, transfer ids,
    tombstones of departed units, and "executable only after the directory
    commits the generation" (Placement). The move model is the first one
    written (plan step 0).
14. **Feed dedup by `(source, Raft index)` drops records** (grok; funout
    batches many commands into one entry). *Fixed:* record id is
    `(source, incarnation, index, ordinal)`, session summaries carry a
    monotonic `session_version` that survives moves, shards keep unacked
    records through retirement, and the feed stays in the shipped log for
    30 days for control plane replay ([cp-dp-protocol.md](cp-dp-protocol.md)).
15. **Allowances could double-spend; "hard cap" was ambiguous** (grok).
    *Fixed:* strict cap on authorized spend; grant ids reserved in the
    ledger, per-call reservation of maximum cost, settlement per grant,
    expiry stops spending but doesn't release money, lost shards' grants
    count as spent until reconciled (Placement, budgets).
16. **Resumed turns could pick up a newer agent; skipping unknown events is
    unsafe** (grok). *Fixed:* a turn retains its revision across crash,
    hand-off and move; waiting tool operations record implementation
    version and effective arguments; execution-critical event types are
    capabilities that dispatch checks; the claim is narrowed to "supported
    rolling upgrades" (Executors).
17. **Recovery consistency** (grok). *Fixed:* incarnations, admission
    backpressure when shipping lags, ship-before-effect for unsafe tool
    calls, retention tied to restore points, control plane epochs with an
    operator-reviewed diff after a CP rollback, a 15-minute regional target
    (Disaster recovery).
18. **Workspace snapshots, commit retries, blob GC, sandbox sync**
    (grok). *Fixed in [fs.md](fs.md):* snapshots and forks name a full
    workspace version (root plus delta position), commits carry an op id
    with a retained receipt, no blob garbage collection, sandbox sync is
    eager and deferred until after the core proof.
19. **Execution authority is per person, not per tenant** (grok; today's
    user-MCP layer checks the verified input author). *Fixed:* execution
    context on admitted input; single-refresher leases and revisioned
    tokens; a 30 s freshness bound for suspension and policy; CP outages
    longer than the token lifetime block new sign-ins (Placement).
20. **Capacity is a hypothesis; the shared pool can oversubscribe**
    (grok, yolop). *Fixed:* sensitivity table in the scale estimate,
    production-shaped EKS gate, executor credits instead of advertising the
    same slots to every shard (Executors).
21. **Gates before the full build** (yolop: Engine re-measure, fencing
    proof under leader loss and stale replay, ops tooling with the EKS
    proof, v1 → v2 import format; grok: protocols first, measure the
    Engine path, one thin complete shard, failure qualification,
    production-shaped capacity, worker migration gated separately).
    *Fixed:* all are steps or gates in the plan (steps 0, 1, 6, 10, 11);
    the step 1 gate is now a numeric tolerance rather than "flat".
22. **Per-message placement lookup as a hotspot; trace and search
    consistency** (yolop). *Accepted:* the edge caches session → shard and
    corrects on the forward response (finding 7); search freshness is
    reported per query (Trace and session search).

### Third round: funout author and grok follow-up (2026-11-09)

23. **Long-session numbers were stale** (funout author). *Fixed:* 115.5
    turns/s flat at `0a0c0ec`, versus 131 pre-Engine; scale estimate, risks
    and finding 1 updated; the port starts from `0a0c0ec`.
24. **The adapter fixes must live in Engine, or PostgreSQL hosting hits the
    same wall** (funout author). *Fixed:* plan step 1 moves them into
    Engine; step 4 depends on step 1; new bench line "waited authority
    round trips per turn", target ≤ 5 for chat, per workload (grok).
25. **Background appends return uncommitted events through a crash-durable
    API** (grok, item 10). *Fixed:* committed event batches with
    authority-assigned sequences, all-or-nothing with a receipt; listeners
    and SSE see only committed events; required barriers stay waited
    (Executors). A regression test kills the executor before commit and
    checks replay and every listener.
26. **Mid-step admission loses usage and repeats the model call** (funout
    author). *Fixed:* admission goes to the inbox during a live epoch;
    every provider call is a durable attempt with exactly one settlement
    or an explicit unresolved state, kept reserved until reconciled
    (grok's refinement). New invariant.
27. **A constant build id hid the revision contradiction** (funout author,
    grok). *Fixed:* the turn retains `(agent_revision, protocol_major)`; a
    resumed activation hydrates it; native tools declare a compatibility
    identity. No executor pinning.
28. **11 shards is saturation, not an estimate** (funout author, grok).
    *Fixed:* 11 is the lower bound; plan on about 16 with failure headroom
    at 70% utilization until step 0 measures.
29. **Executor warmth needs affinity and a bound** (funout author, grok).
    *Fixed:* soft session → executor affinity in dispatch, a bounded
    immutable context cache across activations, an LRU on Engine's
    per-session handles; the bench measures misses.
30. **Live deltas need attempt fencing and one membership view** (grok,
    item 8). *Fixed:* `(turn, step, attempt, seq)`, publisher checked
    against the current epoch, completion closes the attempt, hashing over
    the committed membership view with redirects, readers wait for
    `since_id` (Live streaming).
31. **Search catalogs must outlive placement** (grok, item 9). *Fixed:*
    catalog lineage in the registry, handed over on drain, required before
    search is enabled (Trace and session search).
32. **Smaller points** (funout author). A move waits for the pending batch
    before freeze, and the move model includes it. fs.md's inline file
    threshold drops to 16 KiB, below funout's 32 KB command-split size, so
    a file commit is always one Raft entry.

### Review log

| Date | Reviewer | Findings | Status |
| --- | --- | --- | --- |
| 2026-11-09 | design author (self) | 1-12 above | 12 fixed; 1-11 accepted by the user and applied |
| 2026-11-09 | yolop (independent review) | Conditional go: sharding/split/fencing/allowances sound; 4 gates before full build — (1) Engine-hosted perf re-measure for 75k math, (2) fencing+idempotency proof under leader-loss/stale-replay in shard-testkit, (3) inspector CLI/dashboards/runbooks with EKS proof, (4) v1→v2 import + in-flight cutover defined. Details in thread. | Applied (20, 21, 22) |
| 2026-11-09 | grok (independent review) | Conditional go: move generations, feed record ids, grant accounting, turn revision retention, recovery consistency, workspace versions, execution authority, capacity assumptions, slot reservation; gates in a revised order | Applied (13-21) |
| 2026-11-09 | claude-everruns (funout author, from `0a0c0ec`) | Go for steps 0, 1, 5. (1) Long-session numbers stale: Engine hosting now 115.5/s flat vs 131 pre-Engine. (2) Fixes live in the funout adapter (write pipeline 23→11 waited writes/turn; `session.started` read); move them into Engine before PostgreSQL hosting; add "waited round trips per turn" budget, target ≤5. (3) Background usage events lost and model call re-run when input admitted mid-step; add an invariant of one usage record per provider call. (4) Constant build id disables the retained guard; retain `(agent_revision, protocol_major)` per turn. (5) ~115 turns/s per shard → ~11 shards, not 5–8; executor affinity and an LRU for Engine's per-session cache. Confirms grok's move-generation and feed-identity findings. Details in thread. | Applied (23-29, 32) |
| 2026-11-09 | grok (follow-up) | (8) live deltas need attempt fencing and one membership view; (9) search catalogs must outlive placement; (10) speculative appends through a crash-durable EventLog; refinements on provider attempts, compatibility identity, 11 shards as saturation | Applied (25-31) |

## Self-hosted default (after the full v2 decision)

The user chose full v2 on 2026-11-18, with one condition first: self-hosted
installs run v2 by default and keep v1 one setting away. Each install shape
does it the same way:

- **The server places new orgs.** `EVERRUNS_DEFAULT_DATA_PLANE_URL` (with
  the link's token and key) makes the server register its data plane and
  put every org that has never had a session on it, by a poll and at
  creation (`domains/data_plane/default_plane.rs`). Orgs with v1 sessions
  stayed on the workers until v1 was retired (2026-12-10); now the server
  moves them itself ([v1 retirement](v1-retirement.md)) and
  `EVERRUNS_DATA_PLANE=v1` is gone.
- **One shard.** Docker Compose runs one node, one executor and the edge;
  the Helm chart runs 1 (or 3/5) nodes; local dev runs three. A fleet of
  shards stays the hosted service's shape.
- **Production binary.** `agentd` (StandardHost plus the `llmsim`
  driver the worker also registers) is published as
  `ghcr.io/everruns/agentd` with every release; `agentd-testnode`
  stays the test and load-run host.
- **Switching back keeps the shard.** An install that ran v2 and switches to
  v1 keeps its shard running (`DATA_PLANE_REPLICAS`, `dataPlane.keepRunning`):
  its v2 orgs' sessions live there.
- **Smokes follow the images.** The Compose, `docker up`, Helm and `k8s up`
  smokes run a turn and check where it ran: v2 when the tag has a shard
  image, v1 for older tags (`scripts/lib/smoke-turn.sh`).

**Parity, remaining gaps (2026-11-20).** `POST messages?wait=true` is
answered on the shard (`gateway_wait.rs`): the message is admitted as
without `wait`, then the call follows the session's events until the turn
that carries the message ends, and answers with the control plane's
shape (`200` completed or failed, `202` on timeout). The turn is found by
the message's own `input.message`, since a shard steers a running turn
with it; a cancelled turn ends the wait as failed. The gateway follows
byte-bounded event pages so a long history does not load as one response.
A fork of a v2 session
gets its parent's files, from one `snapshot` of them or file by file past
a snapshot's limit (`moves::copy_files`). A trigger that runs a saved
script runs it on the shard: the trigger's message carries the script run,
and the shell's `tools scripts` reads and saves the agent's scripts on
the control plane's `platform_commands` server (a save acts as the turn's
management user, under `manage_scripts`, as on v1). A voice call
stays on the control plane, which holds the provider connection: its
traces are recorded on the shard (`voice.*` are `RECORDABLE`), its
utterances are admitted there, its barge-in cancels the shard's turn, and
it speaks the turns it follows on the shard's event stream. An
`input_audio` part is not a gap: v1 refuses it too. Still open: a shard
keeps no created or updated time for a storage key or secret, so the
Storage tab shows none (`session_storage/plane.rs`); keeping one needs the
time carried in the write, so every replica applies the same one.

**Native vs injected: the host-call path is gone (2026-11-22).** A shard
runs native capabilities only; what a hosted capability needs from the
control plane at call time it reaches the way any MCP server is reached.
The host-call path (its registry, dispatcher route, per-org limits,
breaker, parity gate and undeclared-call counter) is deleted, and with it
the legacy lookup route. What each former call became:

- **Shard state.** A session's resources and leases, its dreaming state,
  its subagents (`Record::Subagent` on the feed for the control plane's
  session record) and its SQL databases are the session's own, kept in
  its shard (`crates/agentd/src/session/records.rs`). A push config's
  signing secret is sealed with the org's data key by the edge that takes
  it, so the shard holds ciphertext only.
- **Pushed config, and nothing else.** Org settings (web search defaults,
  accounts and keys, the tool approval policy with each member's own
  approval settings, egress grants) are read only from the org's pushed
  config. Not pushed yet means none: web search has no org defaults, a
  turn runs with the agent's own approval config (which only asks more),
  and egress grants nothing extra.
- **Executor credential caches.** Provider lookups, MCP bindings and OAuth
  token sets, and sandbox keys live in separate 30-second caches. Each keeps
  at most 10,000 recently used entries; eviction requires another lookup or
  secret open, while token expiry and refresh rules still apply.
- **Injected servers.** The control plane's servers a session's create
  names (`injected::CONTROLLER_SERVERS`): `credentials` for connection,
  MCP grant, GitHub and service-key lookups; `platform_commands` for the
  catalog, the session's spend and its agent's saved scripts;
  `person_mcp` for the person's MCP servers; `memory_files` for Memory.
  Each call carries a session token the executor signs, naming the
  session's org and, from the session's own record, the person who sent
  the turn it acts for (THREAT[TM-AGENT-017]); the control plane runs the
  v1 worker command behind it
  (`crates/server/src/domains/data_plane/calls.rs`). The token also carries the session's
  recorded labels as signed context for the declared capability server;
  minting refuses labels whose JSON encoding exceeds 4 KiB. Knowledge, Poppy and
  Slack actions are hosted capabilities injected the same way.

A shard with no control plane (standalone agentd) gets no injected
servers, so those lookups answer "none" and the tools that need them
report it, rather than failing the turn. The control plane keeps the old
host-call receipts table, never purged; nothing writes it.
Operators may name HTTP(S) service roots with repeated `--service NAME=URL`
on `serve`, `node` or `executor`. During agent hydration, a capability or MCP URL
that begins `${services.NAME}` expands against that operator-owned root;
unknown or malformed names fail hydration. Other definition fields do not
expand. This gives standalone capabilities a portable service URL without
making the shard own a Console or control-plane endpoint.
`scripts/lib/check-agentd-control-plane-calls.sh` still fails on a
control plane request outside the link module. The capability matrix
(`agentd-testkit/tests/capabilities.rs`) no longer lists host calls; with
a session's resources in its shard, `sandbox_fleet` finishes its turn
too, so every capability in the hosted catalog builds and completes a
turn on a shard with no control plane (feature-flagged ones turned on,
as an operator would).
