---
type: Specification
title: How data plane v2 is tested
description: "The layers that check agentd's guarantees today, which check covers which promise, the rules every test follows, and the gaps still open."
tags:
  - execution
  - data-plane-v2
  - testing
---

# How data plane v2 is tested

Every promise in [guarantees.md](guarantees.md) has a check that fails when
the promise breaks. This page says what runs today, what each layer can and
cannot catch, and what is still missing. The target design (deterministic
simulation, CI tiers, budgets) is in [design.md](design.md), "Testing"; this
page is the state of it.

Local process proofs can select a fresh private absolute state directory with
`AGENTD_STATE_DIR` (create it with `mktemp` under `umask 077`). The inherited
environment keeps imports and `fleet.py` cleanup/restart subprocesses on that
same root; without the variable, `.shard` remains the default. Proofs may reset
the selected directory, so it must belong exclusively to that run.

WAL-fault, object-store-outage and memory-restart process proofs finalize the
owned replicas to their common advertised maximum before seeding or load. An
explicit protocol selection supplies a legacy control. Reports retain actual
per-replica observations before the fault and after recovery; recovery verifies
the existing floor without ratcheting again, so a lost floor cannot be repaired
by the proof. Unsupported voters, unavailable observations and refused ratchets
fail qualification. See [fleet.py](../../../scripts/agentd/fleet.py).

The recovery workflow retains its file lane's already-built node and driver for
three days, with source/tree, lockfile, toolchain, build settings and binary hashes.
Follow-on process proofs can verify and reuse those exact binaries; the manifest
records the checked-out revision, including a PR merge revision when applicable.
It contains build provenance only, without fixture state or credentials. See
[agentd-drill.yml](../../../.github/workflows/agentd-drill.yml).

## Standalone TLS and process recovery

The existing install target includes real CLI subprocess qualifications for the
HTTPS listener with API keys and JWKS, and for mTLS with trusted, absent and
wrong-CA client certificates. They also reject untrusted server roots, narrow,
expired or forged JWTs and plaintext on the TLS port. The process recovery case
kills a child during an observed model call, reopens its persisted controller
and keys, and requires original event IDs, one retried admission and a completed
turn without public ownership takeover. See
[`transport_recovery.rs`](../../../crates/agentd-testkit/tests/install/transport_recovery.rs).

The scheduled SeaweedFS outage proof runs a standalone install alongside its
existing shard during the same outage. The companion requires the acknowledged
applied checkpoint to reach the store, kills the process, reconstructs its node
through the actual restore CLI, and checks controller, keys, original event IDs
and exactly-once input completion after reopening. It adds no second outage or
nightly job. This qualifies the S3-compatible test service; production S3 and
full-size behavior retain their separate qualification boundary. See
[`standalone_store_probe.py`](../../../scripts/agentd/standalone_store_probe.py).

## Standalone controller recovery

Controller tests cover authenticated handoff, refusal of a different authenticated
caller, missing authentication, stale and same-identity ABA comparisons, ledger preservation, snapshot
serialization, and private token file permissions. The install integration test
restarts the actual standalone server, verifies ownership and token stability,
then runs the CLI recovery path and checks that a delayed reset cannot revoke a
new claim. The public API has no reset route. A handoff before the protocol
ratchet is refused; the proof finalizes through the existing all-voter checks.
See [`group.rs`](../../../crates/agentd/src/raft/group.rs),
[`controller.rs`](../../../crates/agentd/src/cluster/controller.rs), and
[`install.rs`](../../../crates/agentd-testkit/tests/consolidated/install.rs).

## Standalone record and lifecycle

The native install suite covers atomic record/configuration patches, retained
retry identities, revision conflicts, immutable labels, deletion and restart.
State-level tests cover delayed create/import/revert/epoch writes, directory slot
handoff, resumable immutable-history capture, and late scoped credential pushes.
The transport test refuses completion while a member has not applied deletion.
Pack tests protect retained custody before an archived snapshot exists. See the
[lifecycle contract](standalone-lifecycle.md) and its linked test sources.

## Control plane immutable history custody

The existing qualification executable contains a process fixture that launches the
built server against a fresh disposable PostgreSQL database and a real two-shard
Fleet. The [runner](../../../scripts/agentd/prove_cp_history_custody.py) inventories
both exact ignored process cases in the shared executable and explicitly runs
each selected case; filtered runs, wrong case inventories and missing success
reports fail. Legacy history-only artifacts authorize only the history case. Main/nightly Rust CI consumes the already-linked qualification and
server binaries, so this boundary adds neither a server development dependency nor
another Cargo invocation. The exact process fixture exception is checked by the
repository's ignored-test guard and the job gates Build Check.

Before its baseline, this fixture observes the bounded per-org local applied tap
snapshot on every actual replica, including the second shard, and checks that
missing or incorrect fleet credentials are refused. Desired directory policy can
arrive before the tenants poll commits each shard's tap selection; reading that
policy alone cannot prove observer events will enter the feed. The diagnostic
neither changes propagation timing nor asks a leader to mutate or synchronize it.

The case holds the actual PostgreSQL post-processing lane row lock while proving
immutable admission and fast source Ack. Public CP message writes/reads reach the
real data plane; move, branch-changing restore with reused sequences, private DP
deletion and actual pack collection run before releasing the effect lane. An
unreferenced control pack must be collected while the original event remains
readable. The released lane must create the original turn's Observer match and
complete its original feed receipt exactly once. Negative checks cover org-token
refusal at the fleet-private reader, wrong custody/org references, legacy mutable
Ack retention and old-peer immutable replay refusal.

This proves matching/receipt delivery, not completion of a model-backed Observer
score. It uses simulated model execution, file object storage, in-process shard
nodes and a real server child; it does not establish production S3 behavior,
process-crash recovery or latency under production load. Private retained fixture
files are excluded from CI uploads; the sanitized report, checkpoints and process
logs describe the executed proof.

## WAL disk index

Replication selects its byte-limited prefix from encoded index lengths before
decoding. Tests retain complete apply/recovery reads, make progress on an older
oversized first record, and show that corruption in an unsent suffix is checked
only when that suffix is requested. This avoids repeatedly decoding entries the
network will discard during catch-up or disconnected-peer retries.

Two blocking read slots bound concurrent decoding independently of mutation
ordering. Deterministic stalled-descriptor tests require appends and votes to
finish while a read is paused; cancelled async waiters retain their slots until
blocking work finishes. In-flight reads keep one selected view across actual
purge/unlink and truncate/replacement, and a CRC failure in a concurrent reader
fences a healthy read that was already selected before that failure.

The WAL suite covers buffered-tail replication reads, descriptor lifetime after
segment unlink, corruption discovered after startup, and slow read work on a
one-thread Raft runtime. Group-commit buffer flushes and commit-index hint
updates, diagnostic sampling, and snapshot-spacing backlog reads also wait
behind an injected disk mutex while a one-thread runtime continues ticking;
the hint and subsequent append survive reopening. A failed group sync refuses
every callback in the batch and fences subsequent reads and writes. EIO and ENOSPC are injected after a valid write prefix
and a torn record: the failed batch receives no acknowledgement, speculative
reads and future writes are fenced, and restart preserves earlier acknowledged
entries. Existing seeded crash/rewrite tests, the OpenRaft storage suite and
previous-release fixtures remain the recovery checks. A memory improvement is
qualified by real RSS/heap soak evidence, using resident index/buffer accounting
rather than encoded disk backlog; the threshold is unchanged.

## Raft encoding cost

Network tests compare the prepared body with OpenRaft's existing JSON shape,
including heartbeats and escaped payloads, and exercise authenticated HTTP
partial-success replies. A counted payload reproduces the old sizing-plus-HTTP
two traversals and proves the prepared path traverses it once. Encoded-byte
boundaries and a first oversized entry preserve progress and budget semantics;
serialization failures are surfaced before dispatch. These are encode-count
proofs, not throughput claims. The existing shard soak also retains the driver's
measured throughput and turn/admission latency quantiles in its log summary so
performance changes can be assessed on the same real workload without relying
on artifact downloads. No latency or memory threshold is weakened.

## Committed event batches

[Committed shard event batches](event-batches.md) records atomic authority, receipt
replay and real Raft port checks, plus the protocol-3-to-4 mixed-version proof.
Map-rich typed requests with deliberately different serialization orders must
produce the same receipt and reconstructed replica state. Terminal identity comes
from payload data; absent or mismatched context cannot permit conflicting outcomes.
A canceled real Pipe waiter must not release its in-flight ordinal, and a canceled
queued caller must create no owned background work. The old active-format lane
uses awaited single appends; only the ratcheted lane emits the new batch command.
The mixed workload admits input during a slow provider call and checks generation
usage survives, the inbox drains and the epoch releases. Round-trip budgets need
separate measured workload evidence.

## Standalone forks

The public install test creates an authenticated fork from a selected message,
checks independent files and values, drives the child with the parent's copied
session-scoped model binding, retries the same id after new child turns and
restart, and denies unauthenticated/internal-listener access. It also rejects an
unknown cut before creating a child and refuses fork writes before protocol
finalization. The [coordinator unit contracts](../../../crates/agentd/src/session/fork/tests.rs)
use real Engine reducers and authenticated encryption: mixed tool request/result
history leaves no dangling calls, text/media survive a turn cut, unfinished cuts
stop at the message, ciphertext is rebound to the child/org, provider source types
remain fixed, and no leases or parent execution receipts are inherited. They cover
legacy-id collisions, exactly-once namespace setup after a lost reply, atomic
refusal before any credential is stored, and completion that clears temporary
copy material. Source-page contracts cover exclusive cursors, empty filtered
pages, size limits and storage mutations that do not advance the event head.
Equal local log indices across moves, history reversions and shard restores
cannot reuse a source token. Typed terminal turn identities include sealed
turns; a selected sealed turn excludes the following successful turn. A real
reducer sequence installs and finishes a fork, mutates its workspace, moves it
through preparation/activation/forwarding, and preserves activity after snapshot
restart and delayed initial-install replay. Credential paging tests refresh a
secret and delete a scoped record between pages without changing the control
plane config version; the next page must refuse each stale token. They retain
progress under unrelated org traffic, preserve legacy serialized state before
protocol four, and fence counter overflow. An initial fork import lacking its
immutable receipt rejects without creating or replacing any state.

## Allowance policy caps

Real-database allowance tests pause a direct monetary transaction under its org
lock, then race the next grant. A $1 policy with a $0.50 committed usage debit
and matching feed-cost posting leaves at most $0.50 for the next grant; a lost
reply returns the same receipt. Exhausted/paused policies remain zero caps,
disabled policies are excluded, and elapsed windows use the existing reset
without releasing outstanding grants in the new window. Placement changes while
an authenticated request waits are rechecked under its financial lock. These
tests use BudgetService and repository transactions without an async inbox.
Period regressions pass an expired snapshot after another checker reset and
debited its new window, and after operator status/limit/period/policy edits;
the stale reset must reload without changing those rows. A legacy null window
start is accepted once using its created time.
Concurrent policy edits also swap which of two policies refuses spending while
a reset waits. Neither committed state permits a grant; the decision must not
combine the allowing half of each state. Disabling a waiting policy excludes it
without a stale reset reactivating it.
Posting helpers must see their own uncommitted journal and costs. A forced
rollback leaves no journal, cost, policy debit or feed-cost change, and retrying
the same attempt succeeds. The existing many-shard grant concurrency test also
guards against a lock holder needing an extra pool connection.

## Durable control-plane feed

Custody checks cover original-plane credentials and the exact source tuple after
placement changes/soft deletion, retained completed sibling Usage effects during
a legacy prefix barrier, and deletion/rename SQL ownership constraints. A 17 MiB
tool event reaches listeners and warehouse intact. Page tests check manifest row
bounds, lengths, incremental multi-row rejection, cancelled streams and injected
ENOSPC. They preserve the jumbo response exception, not larger inline ingress.

The real-database feed tests distinguish persisted custody from completed work.
They hold a listener open while another org's feed is acknowledged and metered,
retain a failing subagent without blocking siblings, inject a cost-ledger failure
and verify rollback of journal/cost/counters/receipt, reclaim an expired lease,
and refuse a full inbox without advancing its source. They also cover per-page
listener/warehouse checkpoints, effect FIFO during a core retry, restored
incarnation deduplication and the v1-return custody fence. Historical event reads
negotiate the fleet-only route and treat discovery authentication failure as an
error. Successful link bodies are bounded before JSON parsing. Producer tests
bound encoded feed prefixes and prevent an ahead Ack from skipping unarchived
records. Core regressions cover v2 backoff followed by v3 and late v2, cross-source
logical receipt replay, per-session mutable FIFO, missing child projection, a
parent delayed beyond a day, and deleted-child replay. Lock-driven tests pause
the actual worker while a grant competes: a $1 policy with a
$0.50 delayed debit must grant at most another $0.50, including after exhausted
policy state. Another test moves placement while the allowance waits on its org
lock. An expired-claim concurrency test exercises the exclusive org fence
before the lane, avoiding a SHARE-to-UPDATE upgrade deadlock. Mutable mirror
tests run both orders of actual CP deletion and worker locking, reject delivery
after an existing tombstone, preserve historical mirror values, and distinguish
missing dependencies from known foreign ownership. SQL boundary proofs complement these Rust tests; they do not replace
compilation or real worker execution. These checks do not claim exactly-once
remote HTTP effects or causal cross-source mutable projection order.

## Archived feed replay

The archive tests reverse object listings and interleave sparse, overlapping
ranges to verify full index/ordinal paging, lost-response resends and explicit
conflicting-overlap refusal. A multi-megabyte legacy archive is read through
fixed ranges while retaining a byte-bounded prefix; an oversized individual
record or an archive whose rows disagree with its filename fails explicitly.
Standalone stream tests bound filtered work while advancing the cursor and
page large records sharing one Raft index without skipping their ordinals.
Large legacy Health checks stream a population above the ordinary record byte
limit through verified bounded parts, preserve one primary cursor, keep ordinary
Health output unchanged, and parse populations preceding their type/identity
fields. The public route requires explicit reference opt-in, rejects wrong
credentials, path scope and population digests, and emits an actionable id-free
SSE error when an oversized row arrives after headers. Fixed digest tests bind
part order, row counts and fields. End-to-end compatibility still requires the
companion durable multipart custody/server assembly and per-org deduplication
proof before completion. These checks do not measure full-history throughput;
metadata scanning remains linear in archive count per source page.

## Rules

- **A successful wait need not advance another replica's read.** Fleet
  requests rotate across shard members. After waiting for a turn, poll the
  event view for its terminal event with a deadline before asserting that
  event's contents; retain the outcome and side-effect assertions. Do not
  substitute a fixed sleep or treat a stale follower view as lost data.

- **A test double must not be kinder than the real thing.** Where a
  guarantee rests on what the object store does (a conditional create, a
  listing after a write, timestamps on a rewrite), the fake's behavior is
  checked against the real store by `agentd-testnode store-check`, which
  every load run runs against the production-class bucket. A storage bug
  that only the real store has is the failure this rule exists for.
- **Prove the window exists before testing what survives it.** A durability
  test first shows the state it claims to survive: `durability.rs` slows
  the store (`AGENTD_STORE_THROTTLE_MS`) and asserts the bucket does not
  yet have the write, then that the rebuild does. A test that passes
  because the store was fast proves nothing.
- **Every model has a bug configuration that must keep failing**
  ([models.md](models.md)). A bug configuration that starts passing means
  the model stopped checking what it claims.
- **Side effects are counted, not inferred.** Fleet tests run a tool that
  appends to a ledger file (`AGENTD_LEDGER`), so "ran exactly once" is a
  line count, compared with the `tool.started` events after the failure.
- **Fleet scripts resolve their own helper.** The proof, drill, soak, and
  benchmark scripts under `scripts/agentd/` import their sibling `fleet.py`
  from the script directory, independent of the caller's working directory.
- **Wait for the evidence being asserted.** A parent assignment can settle
  before the child's tool result is visible in its event stream. Cross-shard
  checks poll the child's completion evidence within a deadline; parent state
  alone does not fence that stream. See the
  [thread assignment regression](../../../crates/agentd-testkit/tests/consolidated/subagents.rs).
- **No `#[ignore]`.** What cannot run on every PR runs weekly or by hand
  with its own workflow.

## Layers

| Layer | Where | Runs | Catches | Cannot catch |
| --- | --- | --- | --- | --- |
| Storage proofs | `crates/agentd/src/storage/wal/tests.rs`, `sm_snapshot_tests.rs`, `store.rs`, `restore_points.rs`, `restore.rs` tests | Every PR | Lost acknowledged entries after a crash at named points and torn tails (200 seeds, each replays exactly); refusal to truncate a torn committed record; failed fsync and rewrite fencing speculative in-memory entries; nonblocking Raft runtime and ordered vote writes after cancellation; snapshot metadata or body corruption and truncation; content-addressed blob digest mismatch; retention and restore edge cases | Faults outside the write-ahead log; real store behavior |
| Workspace commit atomicity | `crates/agentd/src/session/files.rs` tests | Every agentd PR | A multi-change commit that fails after creates, repeated writes, moves, and marks restores the entries and byte ledger while keeping its replayable refusal | Full fleet write latency under load |
| Raft simulation | `crates/agentd/tests/raft_simulation.rs` | Every agentd PR | Acknowledged placement and fenced session-record writes surviving seeded message loss, delays, directed partitions, node shutdowns, and store-only restore; session creation, input, assignment and claim share the faulted shard | Deterministic task interleavings, sudden process crashes, WAL disk faults, and multi-shard moves |
| Stored format | `crates/agentd/src/state/format_tests.rs`, `wal_tests.rs`, `sm_snapshot_tests.rs`, `tests/fixtures/protocol-v1/` | Every agentd PR | Renamed shard commands or snapshot fields; failure to read a real pre-ratchet WAL segment or snapshot | Published previous-release binaries running together; engine-owned records keep their own format |
| Protocol ratchet | `crates/agentd-testkit/tests/consolidated/protocol_upgrade.rs` | Every agentd PR | A three-node shard failing to commit the next protocol or to finish turns across ratchet activation | Mixed binaries and control-plane/data-plane roll order |
| Mixed-binary protocol upgrade | `scripts/agentd/prove_mixed_protocol.py`, `agentd-mixed-protocol.yml` | Every PR touching agentd or its testkit | Real prior/current binaries leading in both directions during active turns; after catching up, the old voter is asked to campaign through its existing election endpoint and must actually regain leadership and complete another turn with current voters; refusal to ratchet before its replacement, then seven completed turns and the selected active version on every member | Published previous-release artifact (none yet for agentd), control-plane/data-plane roll order; every new ratchet requires an immutable previous-version source pin |
| Snapshot visibility | `crates/agentd/src/raft/sm.rs` tests | Every PR | Failed local snapshot persistence leaving the old live state visible; a batch or installed snapshot announcing an index ahead of, or behind its applied entry; streamed transfer round trip and refusal to serve a corrupt stored body | Disk faults outside the injected failure point |
| Sealed turn outcomes | `crates/agentd/src/gateway/wait.rs`, `api_session.rs`, `stream.rs`, `control.rs` tests | Every PR | A sealed turn left waiting sends, cancel, stream deltas or the control plane feed in a running or idle state | End-to-end timeout timing under load |
| Snapshot memory | `crates/agentd/tests/snapshot_memory.rs` | Every PR | A snapshot build that holds more than about one copy of the unstored events on top of the live state, the shape that ran every replica of a shard out of memory at once on the 75k run (2026-11-22) | Memory of the rest of the node; the 75k run before a release covers that |
| Memory and writes per session | `scripts/agentd/memory_bench.py` against `scripts/agentd/memory_bench_baseline.json` | Every change to storage, snapshots or what a session holds, on the author's machine | A shard node holding more per session, a snapshot build adding more over the node, or more object store writes per turn, by over 10% on a 2 000-session feature mix | Many shards, real network and disks: the 75k run before a release |
| Protocol models | `tests/models/data-plane-v2/` (TLA+, TLC) | Every change to a model | Interleavings of moves, epochs, grants, the feed, durability that no run is likely to hit | Drift between the model and the code |
| State machine model check | `crates/agentd/tests/protocol_model.rs` (Stateright), `scripts/agentd/check-protocol-model.sh` | Changes to the state machine, its move rules or the check (`Protocol models` workflow, optimized build); weekly | Every interleaving within small bounds of moves, epochs and spend on the real `ShardState`, with three bug patches that must keep failing ([models.md](models.md)) | Raft, scheduling, disks and the store; anything beyond the bounds |
| Fleet tests | `crates/agentd-testkit/tests/` | Every PR touching `crates/agentd*` (`ci.yml`) | Real shards, executors and edge in one process, each node in its own runtime so it can be killed; fake control plane; simulated model | Network partitions, slow or failing disks, process-level crashes with unsynced pages |

| Published install smoke | `scripts/lib/smoke-turn.sh`, `scripts/smoke-agentd-standalone.sh` | Compose, Helm, and release smoke workflows | A completed turn on published images with an org placed on v2; zero control-plane execution events or actor leases. The control plane's `sessions` table retains v2 session records and is not a v1 execution signal. Standalone uses the local LlmSim driver, avoiding private-network model URLs blocked by the provider SSRF guard. | PR-built binaries; production model and network behavior |
| Store check | `agentd-testnode store-check` (`store_check.rs`) | Every load run (SaaS `dataplane-load.yml`), and by hand on a new bucket | The real store disagreeing with what restore and collection assume | Store faults (5xx, throttling) |
| Raft process and disk faults | `scripts/agentd/prove_raft_process_faults.py`, file lane of `agentd-drill.yml` | Weekly and changes to the proof or WAL fault hook; existing release binaries, bounded process budget | Six real node processes: source-leader SIGKILL, EIO on a replicated follower append and ENOSPC on a leader append, production move, exact grant usage/reservations, stable request retries, stale fencing and retained acknowledged keys on all replicas | Deterministic async scheduling, production S3 and full-size recovery; injected faults require the test feature and explicit process opt-in |
| Recovery drill | `scripts/agentd/drill.py`, `agentd-drill.yml` | Weekly at 2,000 file-store sessions and 200 SeaweedFS S3 survivor sessions; on drill changes; by hand at full size | A whole shard lost with SIGKILL under load, rebuilt from the store or with one stopped survivor: every session finishes, no tool ran twice, rebuild time and shipping lag | Full-size survivor recovery and production S3 throttling |
| Follower rejoin proof | `scripts/agentd/prove_rejoin_under_load.py`, `agentd-drill.yml` | Weekly against SeaweedFS S3 and on proof or workflow changes | A killed follower rejoins during active turns, catches up, and does not provoke a new leader term; the saved report requires every started turn to complete | Directed partitions and a full-size rejoin run |
| Store outage proof | `scripts/agentd/prove_store_outage.py`, `agentd-drill.yml` | Weekly with a ten-minute SeaweedFS outage; 90-second PR check on proof changes | Accepted turns recover after the store returns; shipping catches up and a store-only rebuild retains every acknowledged message and completed turn | Production S3 behavior and fine-grained 503/429 faults during an upload |
| Load runs | SaaS `dataplane-load.yml` on EKS | By hand before a release that changes agentd, once the memory bench passes | The 75k fleet with the production feature mix, a node and executors killed mid-run; errors, OOM kills, SLO gauges, object store writes by kind | Anything rarer than a run surfaces |

The wiring manifest records agentd's local service and tool setup for each
capability. For `parallel_search` it omits names discovered from Parallel's
hosted MCP server: that external server can be unavailable or change its tool
list independently. The capability's own tests check its MCP URL and config.

The process fault proof uses a per-replica private marker consumed inside
`Wal::write_entries`, with the existing test fault feature and explicit process
opt-in. It requires matching tag, PID, log index and write-site evidence after a
partial record is flushed, then reopens that same WAL after SIGKILL. An unarmed
control must produce no receipt. This exercises errors through real Raft storage;
the component WAL test continues to own individual callback/index assertions.
The fixed seed selects a bounded fault schedule, not deterministic OS scheduling.

The mixed-binary workflow retains its historical pre-ratchet lane and adds the
previous-protocol/current-protocol lane. Its baseline selector rejects a moving
branch or a source that advertises the wrong old maximum. Protocol4 has the pinned
protocol3 baseline; a later protocol5 must first name a full protocol4 source SHA.
A missing pin fails before compilation instead of silently testing an older pair.

## When a change needs the 75k run

The 75k run costs about an hour and real money on EKS, so it is the check of
last resort, not a check per change (user decision, 2026-11-23). Before a
release, look at what the release changed in `crates/agentd*`:

- **Run it** when a change touches what a shard node holds in memory or how
  that grows over a long run: the log, snapshots (when they fire, what they
  build), shipping to the object store, the memory pressure loop and
  overload levels, Raft replication and catch-up after a restart, or turn
  admission and queuing under load. These failed only at full size before
  (2026-11-22 and 2026-11-23: every replica of a shard out of memory at one
  snapshot; minutes of log held under load, then a node restart).
- **Skip it** when a change stays inside one turn or one request (a new
  shard command, an API field, a capability, the edge's routing table, the
  CLI), when it is test or tooling only, or when the release's earlier 75k
  run already covered the same code path unchanged.
- **Either way, the cheaper checks come first**: the memory bench for what a
  session holds, the fleet tests and drill for failures, and the one-shard
  soak (`scripts/agentd/shard_soak.py`) for the long-run memory shape. A
  change that needs the 75k run runs the soak first, so the 75k run is a
  confirmation rather than the way a regression is found.

Record the decision and its reason in the PR.

The one-shard soak gates live heap not accounted for by the memory ledger at
45% of the node limit, tightened from 50% after two December 7 runs peaked at
40.1% and 39.0%. The design target remains 15%; the next reduction follows
measurements of the remaining uncounted holders.

## Which check covers which promise

| Guarantee | Checks |
| --- | --- |
| A committed write survives a crash | `wal_tests.rs` (seeded crash points); `executors.rs` `a_turn_survives_its_shards_leader_dying` |
| Ship-first writes survive two lost zones | `Durability` model; `durability.rs` (store provably behind); `recovery.rs` two-zone tests, including a survivor that lagged |
| Losses without any disk stay inside the window | Recovery drill (resends what the rebuild lost, counts it); `ship.rs` tests; ship-lag gauge in load runs |
| One writer per session | `Epochs` and `Moves` models; `protocol_model.rs`; `qualification.rs` `a_stale_executor_is_fenced_out`, `old_messages_of_earlier_moves_change_nothing` |
| A started call never runs twice | `qualification.rs` `a_shard_restart_after_an_external_effect_runs_it_once`; `recovery.rs`; drill (ledger count) |
| Turns outlive executors and leaders | `executors.rs` (killed executor, leader death, Raft on its own threads) |
| No uncommitted event seen; streams have no gap | `stream.rs` (stale publisher, restarted stream node, move between replay and live) |
| Feed exactly once | `Feed` model; `control_plane.rs` `a_delayed_feed_arrives_once_across_a_leader_change` |
| Spend within balance | `Grants` model; `protocol_model.rs`; `control_plane.rs` (lost acknowledgements, control plane down, expired grants); `allowance.rs` |
| Config order and revisions | `control_plane.rs` (rollback, mid-turn change) |
| Overload sheds instead of failing | `executors.rs` memory and stopped-commit tests; load runs (0 OOM kills gate) |
| A node reads what an earlier release wrote | `state_format_tests.rs` (exact JSON of every shard command and the registry part of a snapshot) |
| Restores | `recovery.rs` point-in-time and one-org; `restore.rs` and `restore_points.rs` tests; store check |
| Tenancy | `crates/edge/src/router.rs` `no_token_reaches_another_orgs_session` |

## Controlled restart with a stalled peer

The recovery lane runs two distinct existing restart paths with the same built
node and driver. The ordinary scenario drives both nodes through the direct 98%
threshold in sequence. The future successor's synthetic RSS target stays at 90% until
its first peer has actually exited 75 and satisfied the existing caught-up
observation, reserving headroom for the leadership transition rather than pinning
both processes at a synthetic cliff. It then ramps to the unchanged 98.3% target;
each actual controlled exit must log at least 980 permille. Node process handles
retain the real exit status; a restart announcement cannot substitute for exit 75.
The separate `--stall-s` scenario ramps only the lowest driven
candidate to Emergency pressure, retains catch-up headroom, and waits for that
node's actual pending announcement below 98%. That proves the existing 30-second
Emergency timer made the restart due; the proof never substitutes its own timer.
The ballast first reaches the product's actual 95% reading before any pending
announcement. It then releases synthetic ballast once toward 92.5%, retaining
both raw RSS and product readings above the existing 92% hysteresis floor. This
preserves the product's real hot timer while reserving catch-up headroom for the
paused candidate. The same owned PID must retain valid pressure feedback and
actually announce pending with both readings at most 93% before SIGSTOP. A dip
below 92%, direct 98% crossing, changed identity or pending without headroom fails;
the proof does not repair the timer or substitute its elapsed time. The product
samples whole MiB, so feedback uses both readings rather than fractional VmRSS
alone. Every increment reserves the strict below-98% bound. Raw RSS bytes and
actual pressure readings are retained in the timeline. Candidate selection follows the product's existing
92% Emergency hysteresis floor: an announced node whose reading dipped to949
permille remains due, rather than losing its brief announcement window to RSS
rounding or allocator reclamation.
The captured peak excludes an observed direct-threshold crossing. The eventual
controlled exit must also log its own reading below 98%, confirming the actual
Emergency timer rather than a stale pending flag between pressure samples.

Only after SIGSTOP does the other candidate ramp to the unchanged 98.3% pressure
point and stay there continuously for at least 65 seconds. Every owned PID must
remain alive and unchanged during that interval. Only after this complete
interval does the fixture lower the peer's synthetic ballast toward95% and wait
for both RSS readings to show recovery headroom with the real Emergency restart
still pending. It then resumes the candidate; catch-up must not collide with
artificial ballast pinned at98.3%. The peer is not ramped again during recovery.
Leader observations skip the
known stopped process, preserving the ordinary half-second ballast ramp and the
600-second scenario budget. Cleanup resumes only the same process identity.

Both scenarios retain 512 MiB, the full load, two actual controlled restarts,
leadership handoff, no overlap/OOM/crash, and external-work ledger checks.
Each sample reconciles all previously restarting replicas before classifying new
exits, using the unchanged leader/applied readiness predicate. A caught-up
higher-id replica must not remain artificially down just because a lower-id exit
was visited first. The sample retains the readiness observations used to clear it;
an unreachable or insufficiently applied replica still counts against overlap.
Recovery also requires a nonzero sampled pressure reading with catch-up and
restart flags clear. A node initially advertises itself as behind until the
pressure loop copies its actual catch-up state, closing the pre-bootstrap
false-ready window. A caller also refuses an unobserved zero-RSS peer for restart
or handoff, including older producers whose startup catch-up flag defaults false.
The proof retains that pressure observation alongside applied
indices and monotonic observation times.
Separate artifacts retain each result and logs. The stalled scenario also records
its Emergency due path, captured node reading, phase elapsed time, owned PID
identity and resume RSS. Production pressure thresholds are unchanged. Once an
enabled memory restart starts its actual Raft shutdown, the resulting normal stop
must not trigger the fatal-error fence instead of the controlled exit. Pending or
admitted intent without that shutdown does not suppress the fence; storage errors
and panics remain genuine fatal failures.
After shutdown, a reported genuine fatal blocks the restart notification, and a
ready fatal-fence notification takes priority over a ready controlled restart or
server completion in the node process.

## Gaps

Known, in the order we would close them:

1. **Deterministic simulation of the shard.** Only the write-ahead log runs
   under seeds. The shard, its Raft wiring and the executors run on the
   real scheduler, so a rare interleaving found once may not replay. The
   design calls for madsim or turmoil with fault hooks at the model's
   interleaving points.
2. **Network faults.** Fleet tests kill nodes but never partition or delay
   them; the drill and load runs kill pods only.
3. **Disk faults beyond the log.** Full disk, fsync errors and slow fsync
   on snapshots and segments are untested.
4. **Store faults.** The test node's `store-faults` build accepts ordered
   `AGENTD_STORE_FAULTS` rules for 503, 429 SlowDown, and a successful PUT
   whose response is lost. Unit tests cover retry and persistence after the
   lost reply. The existing durability fleet injects all three into log
   shipping; an additional owned-queue case injects them into actual pack and
   snapshot uploads before bucket-only rebuild, retaining original event IDs
   and one external tool execution. Streaming snapshot upload tests additionally
   cover multipart creation, part and completion errors, including completion
   whose successful reply is lost. These are deterministic interface faults on
   file/InMemory stores. Scheduled SeaweedFS exercises actual remote outage and
   restore; fine-grained production-S3 multipart behavior remains unmeasured.
5. **Model to code.** `protocol_model.rs` checks the `Moves`, `Epochs`
   and `Grants` invariants on the real state machine, but nothing checks
   that the code's transitions are the models' transitions (trace
   checking), and `Feed` and `Durability` have no code counterpart.
6. **The survivor path at scale.** `restore --survivor` is covered by fleet
   tests and the weekly 200-session SeaweedFS drill; a full-size survivor
   recovery run remains to be qualified.
7. **Mixed-release upgrade.** A checked-in pre-ratchet binary's WAL and
   snapshot now replay, and a three-node fleet runs turns across ratchet
   activation. The CP link test keeps baseline config flowing to a peer with
   no capability route and waits for advertised support before sending new
   secret-source kinds; injected MCP initialize refuses unsupported future
   protocol versions. CI still needs a published previous-release binary
   running alongside current voters through leader changes and CP/DP roll
   order.
8. **Cross-region restore.** Bucket replication and the second-region drill
   wait on the production bucket setup.

## Collection capacity and remainder diagnosis

`state_memory` snapshots and the structural gauges report nominal Event Vec
backing/slack and bounded metadata categories independently from the sampled
payload-size EMA. Soak samples retain those diagnostics and summarize peak event
buffer slack. They do not change the remainder formula or its target.

The Event buffer regressions preserve a busy session's current turn and an
executor mirror's unstored tail while releasing oversized drained capacity;
normal slack, large live tails, repeated trims and zero-sized buffers cover the
compaction limits. Stats keep additive/defaulted compatibility with older nodes.

For allocation attribution use the soak's opt-in `heap_profile` dispatch input;
it builds the existing testkit profiling feature with symbols and retains the
matching binary alongside sampled profiles. Each diagnostic run uses a fresh
private profile directory and records observed node/executor PIDs, matching
binary hash and nonempty new profile files in a manifest. A diagnostic with no
matching profile or a changed binary fails; normal soak gates are unchanged.
The diagnostic build also verifies retained debug symbols before starting the
workload: a matching stripped binary proves artifact identity, but cannot support
source-level allocation attribution. Shipped release stripping stays separate
from this diagnostic requirement.
Profiling has overhead, so compare
fresh same-revision profiled samples and a normal qualification run. Old soak
remainders and a capacity-only unit example do not qualify final heap/RSS benefit.

## Neutral per-turn MCP discovery

[`turn_mcp_tests.rs`](../../../crates/agentd/src/capabilities/turn_mcp/tests.rs) exercises the
real signed MCP client against an in-process discovery service: exact recorded
actor and input, bounded context, concurrent-call coalescing, once-per-turn
refresh, failure without legacy fallback, signer/local-process rejection and
activation/address/turn-scoped grants. A custom discovery and typed credential
service are exercised together through the actual signed MCP and auth adapters,
without a control plane. The external credential tests also cover explicit
refusals without controller fallback. The shared contract tests cap context and
reply work; the CLI test covers executor and standalone configuration.
[`injected/tests/mod.rs`](../../../crates/server/src/injected/tests/mod.rs) sends the
neutral request through the real authenticated CP router and checks that body
identity and role hints cannot replace the JWT, and that context reaches the
resolver directly instead of asking the legacy DP storage reader.

## Multipart Health and scoped monitoring

Nodes send Health parts to their own install, which assembles them
(`install/stream/health_custody.rs`); `install::capabilities` testkit cases
drive part admission, finalization against the durable archive and refusal
of mismatched digests. The control plane reads the finished Health record
from `/v1/stream` like any other record; its own multipart intake and
recovery worker were removed with the `/dp/v1` routes (2026-12-31).
Independent registered planes sharing a local shard
label retain distinct report/counter keys. Producer upload tests reconstruct the
unchanged original Health array across fixed part boundaries. Detail-query tests
keep plane selectors and registered rename aliases exact.

The monitoring [browser test](../../../apps/ui/e2e/monitoring-shards.spec.ts)
keeps opaque feed identities distinct when two planes share a displayed shard
label, including the missing-label fallback. Its mocked API and light/dark
screenshots qualify UI selection and rendering; the existing Playwright report
retains those attachments. They do not qualify backend or fleet behavior.

Run these with the repository's standard server/agentd test commands. Draft SQL
preparation/proofs and rustfmt parsing are not substitutes for running the Rust
regressions and integration checks after merging their companion patches.

## Jumbo CPU and index qualification

The draft jumbo companion adds current-thread heartbeat checks during actual
32MiB stored-event decode, blob resolution and sampled calibration; cancelled
outer waiters must keep running CPU permits until work completes. Missing blobs
must propagate errors with owned scratch input restored. A real object read is
paused while RevertPrepare/Revert commits; its eventual old-branch compaction
must retain the original tag and fail Stored admission. Current-branch draining,
deleted-id refusal and active1..3 replay are separate contracts.

The index fixture builds4096 real segment descriptors in32 pages and performs
independent seeks into every page, requiring at most6 object reads/seek with at
most128 references retained. Corrupt index bytes must fail SHA validation.
These source tests require compilation/execution on the coherent combined
candidate; rustfmt/application checks are not runtime or performance evidence.

## Diagnostic apply-lock percentile bounds

With `AGENTD_PROF` enabled, the existing latency log appends timed observation
count and a nearest-rank p99 upper bound from fixed power-of-two microsecond
buckets. One `prof::add` duration is one observation, even when its batch item
count differs; `apply_lock` reports one timed lock acquisition per observation.
That timer includes workspace hydration and write-lock acquisition/retry, and
ends before mutations; it does not measure lock-held duration. The `apply` timer
includes acquisition, mutation and deferred-drop waiting after unlock, while
target discovery and publication sit outside it. Assess these bounds alongside
completed work and client latency: less mutation work need not lower acquisition
wait. See [the state machine](../../../crates/agentd/src/raft/sm.rs).
Durations round up before bucketing, so the field is an upper bound rather than
an exact percentile. Empty, saturated or open-ended overflow results have no
finite bound. Named histograms are capped, excess names share one aggregate, and
windows drain on the first observed call after 20 seconds. Disabled profiling
retains the existing early return and captures no payload samples.

Collect these diagnostic bounds from the actual soak, snapshot, WAL and workspace
workloads before assessing apply-lock latency. The normal memory benchmark does
not measure this percentile. Source tests establish quantile/count/boundary and
bounded-storage semantics; they do not establish workload performance or a
before/after improvement. Source: [prof.rs](../../../crates/agentd/src/observability/prof.rs).

## Platform edge ownership and rollout

`everruns-edge` unit tests retain the original routing/command/uncertain-lookup
regressions. Live fleet edge/latency tests in `agentd-testkit` import the platform
crate directly, preserving org authority, credential stripping, command
idempotency, SSE and CP-down behavior. Generic agentd has no `edge` role; the
control-plane-call guard rejects the platform token-exchange path anywhere in
generic agentd sources.

The edge runs as its own `everruns-edge` binary in the data plane image (and
as `everruns-server agentd edge` in local full-stack startup, `agentd-testnode
edge` in test fleets) and reaches agentd over HTTP. Helm and Compose name it by
role: the data plane image starts plain `agentd`, whose `edge` hands over to
`everruns-edge` beside it, so every role is still named by the first argument
(`runtime_composition.py` checks it, and that the image carries no server
binary). The runtime composition CI
job checks its help from the same-run server artifact.

## Runtime5 conversation delivery qualification

The existing `qualification` target's
`history_custody::runtime_capabilities::real_cp_runtime5_injection_and_external_maintenance`
case (`scripts/agentd/prove_cp_history_custody.py --case runtime5`) runs the actual
CP process against its owned private PostgreSQL database and real Raft/executor
Fleet. Its Slack transport is explicitly an owned loopback CONNECT/TLS capture,
not Slack: fresh fixture CA, synthetic credentials, CP-child-only proxy/trust
environment, no outbound provider connection. Python, OpenSSL and psql are fixture
prerequisites. The owner acquires each child before readiness assertions, kills
and reaps on unwind, and the capture's worker threads are daemon threads.

Main/nightly Rust CI runs this exact case after history custody using the same
inventoried executable and same-run built server and task worker, with a separate
owned database and evidence directory. Runtime5 requires the production worker;
history custody does not. Both cases gate the existing job; no second build is added.
Repository Guards explicitly installs its policy YAML parser; producing the
shared executable inventory needs only Python standard-library modules.
The runtime case retains its eight-minute bound and the history case its
four-minute bound inside a twenty-minute setup-and-run job budget. Artifact
selection verifies both inventories, the current source revision and binary
digest before creating a database; zero executed tests never qualify.

The composed fixture selects its simulator through the managed-provider driver
registry, keeping arbitrary CP provider names and the real credential path.
A local model alias would bypass that boundary. Helper task details are read
from their owning shard and CP child authority is checked independently in its
canonical sessions row. Detached spawning has left the public model tool schema;
an explicitly composed operator-only fixture tool invokes the native delegate
with the original input-bound context and fixed arguments. Its real CP authority,
child preparation and budget-root assertions remain required. This proves the
lower runtime boundary, not a public detached-spawn model API. Replacing a fixture executor
also requires restoring its operator-owned encryption authority. See
[`runtime_host.rs`](../../../crates/agentd-testkit/src/runtime_host.rs) and
[`runtime_capabilities.rs`](../../../crates/agentd-testkit/tests/qualification/runtime_capabilities.rs).

Canonical authorization reads the original admitted input through a dedicated
private, link-authenticated, org-scoped read. Public event/message/SSE projections
cannot serve as authority: they intentionally remove the sealed metadata and
replay state. The private read retains the exact body needed to verify its
binding, filters out non-input events and keeps the existing row/byte bounds.
Ordinary CP and DP history remains projected. Route and projection regressions
cover wrong credentials/tenant, unchanged canonical bodies and public canaries.

The case creates/publishes a channel in its private fixture, sends two HMAC-
verified ingress messages into one requester session, then runs actual
`send_message` through the declared generic MCP sender and canonical CP action
handler. It asserts the earlier `reply_to` thread and provider receipt, automatic
wake top-level targeting, refusal of untrusted references, direct public DP
metadata/origin forgery under a real CP-issued org token, and copied-envelope
message/session reuse. Only external model/provider responses are simulated.
`runtime_conversation::tests` are narrower in-process signed-MCP component tests;
`domains::messages::trusted_provenance::tests` cover cryptographic binding and
retained-KEK rotation. Authoring or formatting these tests does not qualify their
Rust execution. Mixed4/5 qualification requires the immutable merged version4
baseline and an executed mixed-version proof; a source pin alone does not qualify.

The runtime case also creates a distinct channel with no prior conversation and
fires its persisted durable schedule. Its authenticated task worker must finish
the actual schedule task, retaining one terminal receipt and stable canonical
input, a committed conversation binding, CP provenance and one provider delivery.
This covers the first channel session's preparation and admission boundary: a
manual trigger endpoint is exempt from the durable wrapper and cannot prove it.
The existing bound-session shard-schedule/feed proof remains a separate phase.
The worker runs against the CP's owned database without dev mode, which would
substitute a different database and require legacy hosting. Its process and log
belong to the fixture owner and are cleaned up on unwind; evidence records the
server and worker hashes with the source revision. See the
[process fixture](../../../crates/agentd-testkit/tests/qualification/runtime_capabilities.rs)
and [channel proof](../../../crates/agentd-testkit/tests/qualification/runtime_slack.rs).

## Mixed-version build artifact provenance

The pre-rename protocol3 baseline does not qualify actor-valued schedule owners
across the separate [actor rename](../../runtime-resources/virtual-users.md).
That rename changed the serialized principal kind while still advertising
protocol3 and requires the upstream control-plane/data-plane cutover; version
numbers alone cannot distinguish those writers. The current4/5 proof uses the
actual merged actor-aware version4 baseline. Preserve legacy read aliases and
opaque historical provenance rather than rewriting authenticated input bytes.

The old executable is staged outside the shared target and hashed before the
current build. The runner then cleans only explicit workspace package IDs from
metadata of the pinned, unchanged old checkout. Third-party dependency artifacts
remain cached. The staged hash is verified again after cleanup. This prevents a
current crate from compiling against same-version artifacts from the old source;
ambiguous metadata, source mismatch or failed cleanup stops the proof.

## Generic and hosted executable composition

Both entry points retain the established allocator and page reclamation policy;
extracting catalog composition preserves that operational configuration.

The required full-Rust runtime composition CI job consumes same-run generic,
hosted and edge binaries. Generic is built alone under the existing functional
release-ci profile, its normal/features dependency tree excludes product crates
and catalogs, and the binary is copied and hashed before product features unify.
Hosted and edge artifacts are produced even when only the Rust filter changes.
Revision, workflow-run and digest inventories bind the binaries at execution.

The [harness](../../../scripts/agentd/runtime_composition/README.md) runs24 mocked
controls and19 native cases, including actual active-turn drain/reopen and bounded
catalog refusal, plus all three CLI help commands. It uses only synthetic owned
loopback model/controller responses, no production credentials. Explicit report,
log and cleanup artifacts exclude WAL/data/key directories. The20-minute runtime
job reuses the producer's binaries without another build and gates Build Check.
Existing realCP/runtime5/mixed-version and release-performance gates remain
separate; authoring these CI steps is not a native execution result.
