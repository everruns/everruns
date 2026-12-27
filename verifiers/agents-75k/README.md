# agents-75k: does Everruns hold 75,000 agents, and survive what goes wrong?

The 75k gate as a verifier: efficiency per agent and general scalability at
75k (3 shards at 25,000 sessions each), plus what a gate run alone cannot
show: that agentd stays correct when nodes, executors, shards, zones and
the store fail, that it restores what it promises to restore, and that the
gate passes run after run. Target: agentd (data plane v2) only; the Everruns server is out of
scope.

```bash
verifiers/agents-75k/verify --preflight  # offline dispatch checks, nonzero if blocked
verifiers/agents-75k/verify --plan     # what to do next (seconds, runs nothing)
verifiers/agents-75k/verify --quick    # arithmetic and workload realism only
verifiers/agents-75k/verify            # plus fleet tests and protocol models (~30 min)
verifiers/agents-75k/verify --level local --points R4   # one fault proof
```

Python 3.11+ standard library only. The report lands in
`target/verifiers/agents-75k/<time>/report.md` (and `report.json`) and is
printed. `just verify agents-75k <args>` is the same.

## Before spending on a fleet

1. Run `--preflight`. It checks the **single-node** plan against a recorded
   allocatable budget and the configured fault targets. Refresh `layout.toml`
   against rendered SaaS fleet and driver manifests, the load shell script and
   the intended node pool before a run. Include room for system pods. The
   timed slice and full dispatches explicitly select the dense stream
   profile for load cells. Its 4,096 watchers per process leave 8,192
   slots for 5,000 streams per shard after one replica fails. The standard
   profile still fails this plan. Each dense watcher has one quarter of
   the queue slots. Before driving traffic the workflow checks each live
   replica's limit and descriptor budget. Tasks, sockets and frame sizes
   still affect memory.
   On an idle Linux host build the testkit release binaries, then run
   `uv run scripts/agentd/prove_stream_capacity.py` from the repo root.
   The probe holds 5,000 streams across follower loss, compares each
   turn through completion with durable history and checks cursor resume
   on selected delayed readers. Inspect RSS, CPU and descriptor counts.
   Repeat with the target image and workload before changing the layout.
2. Run `python3 -m unittest discover -s tests -t .` from this directory.
   Replay a saved run with `--import-run <dir> --commit <image revision>`
   without `--record`. Keep `started`, `pods.json`, the driver logs, fault
   log, samples, summary and finish marker. Pod lifetimes must show every
   driver running during the faults. Wait for the full stream count before
   fault injection. For each shard, capture simultaneous admission counts
   before loss, while a replica is missing and after catch-up. Keep the
   retry count within the goal's limit and check the latency tail.
3. Use L1 for protocol, snapshot, stream replay, moves and recovery. For
   the agentd testkit, run the message metadata and schedule quota recovery
   integration tests too. Test a real create, send and streamed reply through
   the edge during a restart. The server health endpoint can stay green
   while every session create fails. Use the separate v2 parity verifier
   for platform, MCP and Slack wiring.
4. On an isolated Linux fleet run `--level local --size 0.125 --points A4`
   for diagnostics. Scaled credit needs a comparable full run with measured
   resident WAL bytes and effective memory limits. The historical 9% figure
   measured the old log representation. Until a current reference exists,
   use goal density for memory, rejoin, peak and recovery proofs. The soak uses
   the dispatch's ramp and timed turns. A shortened soak cannot measure
   an hour of memory growth. Local rejoin and soak set separate executor
   and node memory limits and use the layout's dense stream profile. The
   soak scales both memory limits.
   When invoking the proof scripts directly on a shared host, set
   `AGENTD_EXECUTOR_MEMORY_LIMIT_MB` explicitly. Otherwise each executor
   can charge the entire fleet against its turn credits.
5. For a full attempt pin the image digest and validate the rendered plan
   again. Start all drivers before injecting faults. Confirm each replacement
   catches up while load continues. Measure sustained throughput and the
   peak separately. A passing preflight only rules out known impossible plans.

Functional stream and control-plane tests can expose failures. They leave
latency and the ten-minute outage unmeasured. Stream error counts include
unexpected EOF and malformed bodies. Check delivery against durable event IDs
and measure lag before making an end-to-end streaming claim.

## Reading this verifier

In this order; nothing outside this folder is needed except the engine.

| File | What |
|---|---|
| `README.md` | this page: the goal, how to climb, the rules |
| `goal.toml` | what 75k means: agents, pace, density, failures, limits (owner only, fingerprinted) |
| `points.toml` | the 53 points: target, weight, gate or validity, the files each watches |
| `levels.toml` | the four levels and their certainty |
| `layout.toml` | the fleet the goal is projected onto (a lever) |
| `verifier.py` | what this verifier adds to the engine: agents and shards as target names, the density and run-size rules, proven agents, gate run import and the paid dispatch, its report sections |
| `checks/` | one module per kind of evidence: `model`, `realism`, `fleettests`, `formal`, `local`, `reliability`, `cloud`; `__init__.py` lists them and the points not built yet |
| `workload/` | the coding profile (numbers only) and the llmsim scenarios generated from it |
| `results.jsonl`, `attempts.jsonl`, `checkpoints/` | the committed climbing record |
| `tests/`, `verify` | `python3 -m unittest discover -s tests -t .`, and the entry point |

The engine in `../lib/` (scoring, freshness, report, climb list, CLI) knows
nothing about agents; this folder is the whole of what 75k means. agents-1m
has its own copy of the agentd checks, because its goal is a different one.

## Climbing the score

1. `verify --plan`: the climb list, ranked by points gained per hour.
2. Take the top free item: "run X" runs a check at a higher level, "close
   the gap" fixes a measured shortfall in the code, "build the check" adds a
   check for a point nothing measures yet (`checks/__init__.py` NOT_BUILT).
3. Re-run only what you touched: `verify --level local --points R4`.
4. Keep the change only if the score rose and no gate fell:
   `verify --checkpoint before`, then `verify --against before`.
5. Write it down either way: `verify --attempt "idea" --points R4 --kept no --why "..."`.
6. Record a run worth keeping with `--record` and commit `results.jsonl`.

## Rules

- Never edit `goal.toml`: only the project owner changes it (CODEOWNERS).
- The full gate refuses to start without `--spend "reason"` and the owner's
  approval in `goal.toml [approval]`.
- Raw evidence never goes into git; the coding profile holds numbers only.

## Points

53 points, weights 157 scaled to 100. The A-G points are about efficiency
and general scalability at 75k (3 shards at 25,000 sessions). Cost per agent
(C1-C6) carries the most weight, 30 of 157, because cheaper agents are what
make 1M affordable; B6 asks that throughput grows in step from 1 to 3
shards (`scale.py`, efficiency at least 0.9). What only shows across many
cells is agents-1m's: growing past 75k, the control plane link at 1M rate,
fleet fit on real machines, a zone lost, fleet-wide upgrades and cells
working together. agents-1m reads the per-agent costs measured here as its
model's inputs. Plus:

| Group | Points | Proven by |
|---|---|---|
| R reliability | R1 leader killed mid model call, R2 lagging follower healed by snapshot, R3 follower rejoins under load, R4 random kill -9 with live moves, R5 executors killed repeatedly, R6 rebalancing mid-turn, R7 shard drained and retired, R8 topology changes under load, R9 an hour of load with a kill every 5 minutes | `scripts/agentd/prove_*.py`, `chaos.py`, `soak.py` on a local fleet (L2) |
| | R10 the gate passes 3 imported runs in a row | the results journal (L4) |
| U durability, recoverability | U1 protocol models (TLC), U2 protocol simulation, U3 snapshot memory bound | `scripts/check-tla-models.sh`, `crates/agentd/tests` (L1) |
| | U4 two zones lost, U5 point-in-time restore, U6 one-org restore | `crates/agentd-testkit/tests/recovery.rs` by test name (L1) |
| | U7 shard rebuild time, U8 leader back after losing a shard, U9 ship-first p99, U10 loss-window share | `scripts/agentd/drill.py` (L2) |
| | U11 object store outage, U12 disk full, U13 controlled restart at 98% memory | `prove_store_outage.py`, `prove_disk_full.py`, `prove_memory_restart.py` (L2) |

## Levels

| Level | What runs | Certainty |
|---|---|---|
| L0 model | arithmetic from measured per-agent costs | 0.15 |
| L1 simulation | fleet tests, protocol models and simulations, realism | 0.30 |
| L2 local | the agentd harnesses and fault proofs on one machine | 0.50 |
| L2 scaled | a shard soak below goal density whose Raft log reached about the gate's share of the limit (`levels.toml` `[L2.scaled]`) | 0.35 x its agreement with later gate runs |
| L4 full | the 75k gate on EKS (`saas dataplane-load`) | 1.00 |

There is no cloud slice: the full gate is cheap enough to be the only cloud
level. A run holding at least 95% of 75,000 sessions counts as full (the
gate holds about 72,500). It still needs `--spend` and the owner's approval
in `goal.toml [approval]`, and the owner's rule stands: run the gate only
when a change touches shard memory, log, snapshots, shipping, pressure,
Raft or turn admission under load.

## Importing gate runs

```bash
verify --import-new --record     # the oldest gate run not yet recorded; repeat until none is left
verify --import-run <saas dataplane-load run id or artifact dir> --record
```

`--import-new` keeps the order the runs happened in, which R10 needs: it
counts distinct full runs in a row. A high peak marks an attempt, but cannot
substitute for complete driver reports. An attempt breaks the streak if
turns do not reconcile, restarts are unexplained, any shard group lacks
a timed fault with observed node loss and catch-up, or stream requests failed.
It also requires concurrent drivers and the full timed mix on each driver.
After a 30-minute arrival ramp, each session offers ten turns at six-minute
intervals and five at two-minute intervals. The driver requires a successful
terminal outcome on each wait. A failed or cancelled turn advances the wait
counter too. On streamed sessions the driver follows durable sequences and
event IDs through the final completion. Any missing or duplicate sequence,
incomplete delivery or worst-driver p99 over the goal breaks the streak.
Use `--require-workload drivers.json` on import to check the rendered driver
job even on small pilots. For a fault run add `--fault-groups N` and
`--fault-executors K` for the number of shards and executors hit. A pilot can
confirm a rapid replacement from pre-kill and post-kill pod identities,
readiness and a subsequent applied-index sample. That shortcut never proves
concurrent delivery for fleet credit. Keep six-minute spacing on representative
pilots. Timed drivers with at least 1,000 streams must show streamed sessions
in every scenario they completed. Compressing the intervals increases offered load while simulated model
and tool durations stay fixed. Compare on-time offers with actual completions
in each phase and the final drain.

Use `--require-gate` with `--import-run` for a failing exit status when an
attempt cannot extend the streak. This checks one attempt, not the entire
qualification. It cannot validate transient deltas or detect clock skew
between machines. Check clock synchronization before measuring latency.
Older imports must be re-imported to earn credit. It takes finished runs newer than every recorded one, passes over
cancelled runs and runs below 90% of the goal's agents, and finds each
run's everruns commit from the revision label of the agentd image it
deployed (`--commit` overrides). The saas workflow prints the verifier's
verdict on each run in its summary; recording stays a commit here, made with
the change it measured. `results.jsonl` starts with the seven gate runs of
2026-11-16 to 2026-11-23.
