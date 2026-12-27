---
type: Playbook
title: Operating data plane v2 shards
description: "Inspecting a shard fleet, the per-shard SLO gauges, memory overload, and what to do about a lost leader, a stuck move and a drain."
tags:
  - execution
  - data-plane-v2
  - operations
---

# Operating data plane v2 shards

Part of [design.md](design.md) (step 10). The tools here ship in `crates/agentd`; the hosted load
fleet that exercises them is described in the SaaS repository (`knowledge/operations/dataplane-load.md`).

## Looking at a fleet

`agentd-testnode inspect` reads a fleet and changes nothing. It takes the topology file the nodes
use (`--topology`, or `AGENTD_TOPOLOGY`), adds the shards registered since, and asks every node.

| Command | Answers |
|---|---|
| `inspect shards` | Each shard's leader, how many nodes answer, applied and shipped log positions, snapshot age, sessions, running turns, queued inputs, unacknowledged feed records; per node how far it is behind, its memory, and `NO ANSWER` for a node that did not reply. `DRAINING` marks a draining shard. |
| `inspect session <id>` | Where the directory places the session, which shard and node answered, its placement and generation, turns done and whether one runs, who holds its claim and until when, how much of its history lives only in the object store, and its last events. |
| `inspect moves` | Every session that is frozen or prepared, next to what the directory says about it. |

`--json` prints the same as JSON. The answers come from `GET /shard/inspect` and
`GET /shard/sessions/{id}/inspect` on the nodes (`inspect.rs`).

`agentd k8s` and the main `everruns` CLI use the terminal UI module of
`everruns-cli-contract`. That module is optional so server-side consumers of
the command grammar do not pull in terminal dependencies. The binaries no
longer include one another's source by filesystem path.

## SLO gauges

Each node reports one-minute p99s as gauges next to its histograms, so a scraper that keeps
only gauges can chart the budgets (`prom::Window`):

| Gauge | Measures | Budget |
|---|---|---|
| `agentd_shard_slo_turn_p99_seconds` | Turns the shard finished, `turn.started` to the end of the turn, as each replica applied them | none; depends on the agent |
| `agentd_shard_slo_admit_p99_seconds` | Admitting a message through this node's gateway | 100 ms |
| `agentd_shard_slo_ship_lag_p99_seconds` | How long the oldest entry waited to reach the object store | 15 s |
| `agentd_shard_slo_ship_first_p99_seconds` | How long a write that must survive every lost disk waited for the object store before it was answered | 100 ms |

A minute with no samples reports 0. The worst minute in a longer period is the gauge's maximum.

## Memory overload

A node past its container's memory limit is killed, and catching up after the restart needs more
memory still, so a shard takes on less work before that (`pressure.rs`). Each node measures its
resident set against its limit (`--memory-limit-mb`, else the container's) and asks the shard's
other voters for theirs every second; the worst voter decides for the shard:
On cgroup v2, the limit is the tightest `memory.max` from the process's own
cgroup up to the root. The pressure loop and node usage API use that same
limit, including when the container is nested beneath another memory limit.

| Level | At | The shard |
|---|---|---|
| full | 85% (clears at 80%) | Gateways place no new sessions there; the rebalancer moves idle sessions to shards that are not full. |
| shedding | 92% (clears at 88%) | Refuses new sessions and new input: the gateway answers 429 with `Retry-After`. Turns already admitted keep running. |

Unloading events comes first and runs all the time (`memory_budget`); the levels are what happens
when unloading is not enough. The gauges are `agentd_shard_memory_pressure` (share of the limit),
`agentd_shard_overload_level` (0, 1, 2) and the `agentd_shard_shed_sessions_total` and `agentd_shard_shed_inputs_total`
counters; a level change is logged at WARN.
Each unload or snapshot shedding pass visits candidates in batches of 128
under the shard state lock. It avoids per-session lock churn while allowing
Raft apply and readers between batches.

The node also sweeps its local last-touched and change-index maps once a
minute. Entries for sessions no longer on this shard expire while recent
publications stay until a newer state view can account for them.

At 98% of its limit, or after 30 seconds at emergency pressure, a node
announces a restart for three seconds. It restarts only while every Raft voter
answers and no other voter is restarting, catching up, or first in the
announcement order. This condition still holds after a long wait; restarting
without it could take a second voter down and lose quorum. Learners do not
gate a voter's restart. A voting node in a two-voter membership, or a joint
transition that still depends on a singleton voter, also waits because that
restart would lose quorum. A steady one-node shard can still restart itself.

A shard that stays shedding has more sessions than its nodes hold: add a shard (new sessions go
there and the rebalancer evens out the rest) or give the nodes more memory. Lowering the memory
budget does not help: with too little room for events, every turn pages history from the object
store and throughput collapses (SaaS load run 43755911240).

Size the container at about 1.5 times the memory budget, not the budget plus a margin. The budget
counts events and the Raft log, but a snapshot copies the whole shard state and encodes it while
the log is at its longest, and the nodes of a shard snapshot at the same index: in the 75k feature
mix run that added about 3 GB to all three nodes of a shard at once, to 13.2 GB on a 9 GiB budget.
12Gi nodes with that budget were killed (SaaS load runs 44355318472 and 44383590806); 14Gi nodes
were not (44396952768).

## A shard that stops committing

A leader with entries it has not applied, and whose applied index has not moved for 5 s, sheds
like a shard short of memory: 429 with `Retry-After` for new sessions and new input, no new
placements, `agentd_shard_commit_stalled` 1 and `agentd_shard_overload_level` 2 on that node, a WARN when it
starts and stops. Without that, every request waits out its proposal deadline, clients retry, and
the waiting requests fill the nodes' memory (SaaS load run 43774871232: three shards stalled about
20 minutes each, and three nodes were killed).
The leader's proposal batcher bounds its pending queue to 1,024 commands;
senders wait for capacity while Raft is stalled, so new proposals cannot grow
that queue without limit.

The usual cause is Raft missing its deadlines on a host that is short of CPU: openraft gives an
append one heartbeat interval (300 ms) and a vote 1.5 s. Nodes serve Raft on their own listener
and threads (`--raft-port-offset`, deployed as port 7001 beside 7000; every member of a shard must
use the same offset), so client load does not delay it. A stall that lasts means the host is
oversubscribed: give the shards more CPU or move shards to another host.
Non-success Raft HTTP responses surface as network errors with their status;
they do not appear as JSON decode failures. Append and snapshot requests share
receiver admission before body extraction: two appends may run, or one snapshot
chunk exclusively. Excess bulk requests return retryable 503 without reading
their bodies; votes and protocol probes stay outside this admission. Accepted
body readers retain only a slot and weak node reference in the cancellable HTTP
future. After parsing, dispatched RPCs retain their slot and actual node through
completion even if their HTTP waiter disconnects. Stopping the serving owner
closes all new Raft RPCs and refuses parsed requests not yet dispatched. Standalone
runtime teardown still joins its workers and blocking writes before releasing
its directory lease. This bounds concurrently decoded bulk work, not total
connection memory, individual legacy entry size, or total process RSS. See
[`network_payload.rs`](../../../crates/agentd/src/cluster/network/payload.rs).

## A node that rejoins far behind

A follower 2 048 or more committed entries short of what its leader last sent steps aside until
it is back within 256. While it does, it doesn't call elections, its `/health` answers 503, and it
answers every session request with 421, so gateways, streams and its peers use another member.
At startup a node also answers this way until it checks its lag against a leader's committed
index or becomes the leader; a timer tick without leader evidence does not open stale reads.
It keeps voting and taking the leader's entries. `agentd_shard_catching_up` is 1 on that node, and a WARN
marks the start and the end.

Any follower that has not seen a session answers 421 for it, so the gateway asks the next
member. Only the leader's "not found" is final.

Before this, a node that rejoined after a kill (SaaS load run 43803384547):

- answered "not found" for sessions created while it was down, so 6,790 sessions lost their first
  message;
- kept calling elections it couldn't win (term 244 by the end), each one unseating the leader.

It never caught up, because Raft's own listener refused snapshot chunks over 2 MB; it now takes
any size. `scripts/agentd/prove_rejoin_under_load.py` kills a follower under load and checks it
rejoins with no errors and no elections.

A node that stays at 1 for long is short of CPU or network to catch up. A node that keeps
returning to it is being killed again before it finishes.

## Leader loss

What happens by itself: a shard of three keeps working with two. The survivors elect a leader
within a few seconds; executors and gateways find it on their next call. Turns on executors keep
running, because their claims live in the shard, not on the node. A turn that ran on the lost node
itself resumes from the journal once its claim expires.

1. `inspect shards`. A shard that shows a leader and `2 of 3 nodes answer` is healthy and needs a
   replacement node, not an emergency.
2. Replace the node. When it comes back with its data directory, it catches up from the leader.
   When the data directory is gone, remove the member (`DELETE /v1/shards/{shard}/nodes/{node}`)
   and add a fresh one (`POST /v1/shards/{shard}/nodes`); it catches up from a snapshot.
   The leader serializes member changes through learner catch-up and voter promotion.
   Retrying a completed add with the same node address or a completed remove is safe;
   an add with an existing voter's different address is rejected explicitly.
3. `leader NONE` with fewer than two nodes answering means the shard lost its quorum and stops
   taking writes. Bring back a node that still has its data first. When two data
   directories are lost, stop the node that is left and rebuild the shard with
   `agentd-testnode restore --survivor <its data directory>` into fresh directories
   ([Disaster recovery](design.md#disaster-recovery)): it adds that disk's log to the object
   store's, so writes that had not shipped yet come back. Only with every directory gone,
   rebuild from the object store alone; then at most the last shipping lag of writes is lost.
   Either way the rebuild starts a new incarnation; never start the survivor in the old one.

Watch `agentd_shard_slo_ship_lag_p99_seconds` before taking a node down on purpose: with one node
down, losing a second would leave the third's disk, but losing both would leave only the
shipped log. `agentd_shard_ship_first_total{path="store"}` rising says writes are waiting on the
object store because a voter is behind. `agentd_store_puts_total{kind}` counts object writes;
`kind="prompt"` is the model-call prompts, about one per call, and `kind="feed"` the feed's
archive, about one a minute per shard plus one per batch with event pointers.

## Joining old small objects

Prompt parts and feed batches written before 2026-12-22 are one small object each.
`agentd repack --store <url>` joins them; it runs beside a live shard, can stop anywhere and be run
again. Count the requests first, since an S3 store charges for them: `--dry-run` lists only, and a
run makes about two requests per small object it reports (`GET`, and `DELETE` with
`--delete-originals`) plus three per object written. Originals stay unless `--delete-originals` is
given: run without it, check a trace and a feed replay, then run with it. The control plane's own
prompt parts have the same command, `everruns-server dataplane repack-prompt-parts`.

## A stuck move

A move freezes the session in its shard, waits for the running turn to hand off at its next step,
copies the session to the target, repoints the directory and forwards. Every step is idempotent,
and a new leader runs the move again, so most stalls end on their own.

1. `inspect moves` lists the session with its placement and what the directory says.
2. `Frozen ... directory says <source>`: the source is waiting. `inspect session <id>` shows the
   claim. A claim that renews means a turn is still between steps; it hands off at the next one.
   A claim that no longer renews expires at the time shown, and the move then goes ahead. An
   executor that is alive but wedged can be restarted; its claim expires the same way.
3. `Frozen ... directory says <target>`: the ownership already moved; the source forwards once the
   target activates its copy. Check the target shard with `inspect shards`: a target without a
   leader holds the move until it has one again.
4. `Prepared` in the target with the directory still at the source: the source died after the
   copy. The prepared copy asks the directory after a short grace and either activates or drops
   itself.
5. A target that refuses the copy (full, draining, retired) makes the source abandon the move:
   the directory takes the session back at a higher generation and the source thaws it.

There is no manual abort. Fix what the move is waiting on: a claim, a leader, or a target.

## A drain

`POST /v1/shards/{shard}/drain` stops placing new sessions in the shard, and the rebalancer moves its
sessions out, running turns included, a share per round. `DELETE` on the same path stops the drain.

1. Start the drain and watch `inspect shards`: the shard shows `DRAINING` and its session count
   falls. `inspect moves` shows the moves in flight.
2. A session count that stops falling: look at `inspect moves` and follow "A stuck move".
3. At zero sessions the shard can retire (`DELETE /v1/shards/{shard}`). Its directory slots move to
   the other shards first.

After a directory slot is copied and reassigned, its old shard keeps a seal while
gateways learn the new owner. The old shard's leader compares its sealed slots
with a freshly read directory registry and reissues `DropSlot` after the grace
period. This finishes cleanup even when the directory leader dies before its
delayed cleanup task runs. If the registry cannot be read, cleanup waits.

An executor drains on SIGTERM: it stops pulling, hands every running epoch back at its next step,
and exits once none runs, or after 60 s when a turn cannot hand off (its shard does not answer);
that turn resumes elsewhere once its claim expires. Another executor resumes each turn from the journal. Deleting an
executor pod therefore costs the turns it ran one step each, not the turns.

For a standalone `agentd serve` install, SIGTERM and SIGINT start the same
executor drain and wait up to 30 s before stopping the public and internal
listeners. The internal listener's saved loopback address is released on
shutdown. If another process takes that port before restart, standalone
chooses a new loopback port and updates the saved address and topology, so it
can reuse the existing data directory. The
install's outer API authentication accepts its configured API keys, JWTs, or
mTLS client certificates even when a separate org JWKS is configured for
cluster traffic.
`agentd serve --dev` detects environment model provider keys by default and
logs provider names as it pushes them as install secrets; an explicit
`--env-secrets=false` or `AGENTD_ENV_SECRETS=false` disables this. Authenticated
installs continue to require `--env-secrets` to enable environment keys.
The public `/metrics` route forwards the node's Prometheus metrics from its
private listener under the same install authentication; `/health` stays open.
Installs accept task push configs. agentd stores them and puts each
transition they ask for on the stream (`TaskTransition`, signing secret sealed
with the namespace's data key); whoever reads the stream delivers the webhook,
as Everruns does. An install nobody reads the stream of delivers nothing.
(Until 2026-12-26 installs refused them with 501, which left task webhooks off
on every install, Everruns' own included.)
The public listener starts only after the local shard elects and the install's
group is enabled. TLS installations limit active connections to 512 and close
handshakes that take more than 10 s; `gateway --install` supports the same
certificate, key, and client CA options as `serve`.

`agentd run <agent> <prompt>` and `agentd chat <agent>` are thin clients of
the install's authenticated session create and `messages?wait=true` routes.
They take the same URL and API key as `agentd push`, repeated session labels,
and print only the agent's text. A failed or timed-out turn remains visible
as a command error; the client does not retry a message with a new id.

## Operator-declared turn MCP discovery

`agentd executor` and `agentd serve` accept `--turn-mcp NAME=URL` (or
`AGENTD_TURN_MCP`). `--credential-mcp NAME=URL` (or
`AGENTD_CREDENTIAL_MCP`) independently selects a typed external credential
service. Both flags accept only a capability name and HTTP(S) URL without URL
credentials, query or fragment. The named discovery service implements the neutral
[`turn_mcp_servers` contract](../../../crates/contracts/src/runtime/mcp_discovery.rs)
and verifies agentd's published session-token JWKS and issuer. For the control
plane implementation, use `turn_mcp` as the name and its versioned
`/injected/turn_mcp/mcp` endpoint. Roll the controller first, then configure the
executor or standalone install; process restart applies the change. No Raft
protocol version or stored session needs to change.

For example, an executor linked to a controller rooted at `https://cp.example/api`
uses `--turn-mcp turn_mcp=https://cp.example/api/v1/injected/turn_mcp/mcp`.
A custom trusted service can use its own name and public HTTP(S) endpoint;
for example, pair it with
`--credential-mcp vault=https://vault.example/credentials/mcp`. The credential
service implements the fixed `credential` tool and closed typed operations in
[the protocol](../../../crates/contracts/src/runtime/capabilities/injected.rs).
Its JWT capability name is the configured name, so each service verifies its
own authority. Its request arguments cannot override the service URL or identity.
The hook flag never trusts a private origin by itself; only the existing
operator-configured controller-origin policy allows private controller traffic.
An authenticated standalone install signs with its persistent data-plane key.
Raw in-node execution currently has no org-material signer; use an executor or
`serve` for this hook.

Discovery has a ten-second deadline and bounded context and reply sizes. A
refusal yields no discovered servers for that turn and is not retried on every
step. With an explicit hook, authentication, timeout or parsing failures do not
switch to the legacy controller adapter. Remove the hook setting and restart to
select legacy discovery deliberately. Returned credentials must be resolved
headers or per-use grants, and stay in the activation only.

## Mutable projection recovery

A shard or session PIT restore creates a new opaque branch. Its resource and
lease catalog is held behind a recovery fence until the CP verifies current
directory placement and commits the quorum proof. The bounded recovery loop
then publishes a complete baseline automatically. Historical org sessions
restored below protocol four remain frozen until every voter is upgraded and
protocol four is finalized; cancellation and local resource cleanup remain
available. [Mutable projections](mutable-projections.md) owns the contract.

CP proof validity uses the live PostgreSQL postmaster start/database name/OID
identity, compared only by equality. Physical PostgreSQL PIT restarts and a
logical restore into a newly created database change that identity and trigger
automatic re-attestation. The tag is read fresh before processing and checked
again by the core transaction, including after a reconnect.

For a logical restore **into the same existing database on the same running
postmaster**, pause CP feed workers and mutable reconcile requests, restore the
data, invalidate the restored proofs with the following SQL, then resume the
workers. This invalidation is part of that restore procedure; the unchanged
server/database identity cannot identify replacement application tables.

```sql
UPDATE dp_mutable_floors
SET proof_boot = NULL, reconcile_ticket = NULL, reconcile_until = NULL;
```

Keep the restored authority/floor/receipts: workers re-attest the actual current
fleet before accepting any matching or obsolete mutable branch. No resource
needs individual operator approval. Unknown authority or an unavailable fleet
remains retryable in durable custody.
