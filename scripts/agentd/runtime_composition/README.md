# Runtime composition qualification

Run `python3 -B scripts/agentd/runtime_composition/test_smoke.py` for the24 mocked
harness controls. Native qualification requires an already-built generic agentd and server
(the hosted runtime is `everruns-server agentd`):

```sh
python3 -B scripts/agentd/runtime_composition/smoke.py \
  --generic-bin /path/to/agentd --server-bin /path/to/everruns-server \
  --out /new/owned/evidence-directory
```

Nineteen cases cover standalone health and authenticated controller identity,
operator catalog projection, active-turn SIGTERM drain and durable reopen,
linked catalog success, local overrides, and bounded malformed/oversized/failed/
redirected/timed-out/missing-token refusals. Session creation requires201. Model
and controller responses come only from owned loopback test fixtures; no real
provider or credentials are needed. Native binaries, storage and restart are real.

Each child has an owned PID/starttime/session, bounded cleanup and retained
receipts. Ambient service credentials are excluded. A failed/filtered/missing
case, wrong artifact or incomplete cleanup fails qualification. The mock binary
is solely a test double and cannot be passed as native evidence.

Full Rust CI builds generic alone, checks its normal/features dependency graph
and preserves it before hosted feature unification. The required runtime job
consumes same-run binary inventories, runs all24 controls and19 native cases,
and checks generic, hosted (`everruns-server agentd`) and edge
(`everruns-server agentd edge`) CLI help without another build. Uploaded evidence
is an explicit list of synthetic reports/logs/cleanup receipts; data directories,
WALs and keys are excluded. This functional release-ci check is separate from
release-profile performance qualification and real-control-plane security tests.
