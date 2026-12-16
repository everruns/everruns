# v2 parity verifier

Does every session and agent shape that runs on the v1 worker run on data
plane v2 (agentd) with the same observable result, and does production hold
no shape v2 would refuse? A score of 100 says yes. Design and reasoning:
`knowledge/operations/verifiers.md`, "v2 parity".

```bash
./verify            # the code level (L1): seconds
./verify --plan     # the climb list
./verify --import-check-orgs out.txt --record   # P1 from a production check-orgs run
```

## Points

| Id | Point | Level | Weight | Gate |
|---|---|---|---|---|
| W1 | Same wiring per capability: tools, services, extensions | L1 | 15 | yes |
| S1 | Every counted production shape compiles for v2 | L1 | 10 | |
| S2 | agentd takes each S1 shape and runs one simulated turn | L2 | 10 | |
| D1 | Differential scenarios match on both planes | L2 | 25 | |
| D2 | Inventory items (generated from code) with a D1 row | L1 | 10 | |
| D3 | The v2 workflow suite passes | L2 | 5 | |
| M1 | A move keeps Trace, Cost and files | L2 | 10 | |
| M2 | Large histories move within limits | L2 | 5 | |
| P1 | Production `check-orgs` refuses no session | L4 | 10 | yes |

## Wiring (W1)

Two manifests in `wiring/` record, per catalog capability (and `(none)`, a
session with none), the tools a turn gets and what a tool's context carries:

- `wiring/v1.json`: frozen at v1 retirement; it came from the v1 worker
  host's `wiring_manifest` test (the production worker host, never dialled);
- `wiring/agentd.json`: `cargo test -p everruns-agentd-testkit --test wiring`
  (a real shard turn whose simulated model calls a `wiring` probe tool).

The shard probe reads controller declarations from `wiring/controller.json`.
The server test `wiring_probe_uses_hosted_dependencies_and_context_services`
checks them against the hosted catalog. The two accepted personal MCP
extensions run in the controller. The signed router test covers store access
and starting sign-in. W1 alone cannot establish end-to-end OAuth completion.

The shard test fails when its wiring changes. Regenerate with
`UPDATE_WIRING=1` and commit the file with the change, so the diff shows in
review. `checks/wiring.py` compares the two. An intended difference passes
only when `accepted.toml` names it exactly with the owner's reason.

## P1

`everruns-server dataplane check-orgs <org>...` asks agentd, per v1 session, what a
create would run, without placing anything. Save its output (stdout and
stderr) and import it with `--import-check-orgs`. Run it before every move
batch.
