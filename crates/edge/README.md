# Everruns platform edge

`everruns-edge` owns the Everruns Platform API routing boundary: credential
exchange, organization token validation, control-plane record routing, native
session gateway routing and legacy command envelopes. Generic `agentd` contains
none of that platform request handling.

The edge depends one-way on agentd's generic Gateway, OrgTokens and optional Fsd
client APIs. It never imports the platform server or its database. Existing route,
credential stripping, cache isolation, request limits, idempotency and live-fleet
security regressions remain the contract.

```sh
cargo build -p everruns-edge --bin everruns-edge
AGENTD_DATA_PLANE=dp-local everruns-edge \
  --topology cluster.json --listen 127.0.0.1:7100 \
  --control-plane http://127.0.0.1:9000 --api-prefix /api
```

Existing `AGENTD_EDGE_*`, `AGENTD_TOPOLOGY`, `AGENTD_DATA_PLANE`, `AGENTD_JWKS_URL`,
`AGENTD_STORE` and link settings retain their meanings. `--store` still serves the
sandbox file protocol in process; the image retains its fsdmount clients.
Standalone `agentd serve` continues to use its native installation API without
an Everruns control plane or platform edge.

For a rollout, stage the qualified release's `everruns-edge` binary beside the
shard executable before upgrading that executable or changing the edge command.
Release images contain both. New chart/Compose commands invoke the edge directly;
use matching chart/image releases. Existing `agentd edge ...` and
`agentd-testnode edge ...` launch the fixed sibling `everruns-edge` process with
unchanged arguments, environment, Unix signals and exit status. If it is absent,
the command explains which binary to install. The shim is a migration entry
point, with no routing or credential fallback. Changing this process boundary
requires no Raft protocol finalization or org-placement migration.
