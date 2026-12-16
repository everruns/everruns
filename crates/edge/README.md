# Everruns platform edge

`everruns-edge` owns the Everruns Platform API routing boundary: credential
exchange, organization token validation, control-plane record routing, native
session gateway routing and legacy command envelopes. Generic `agentd` contains
none of that platform request handling.

The edge depends one-way on agentd's generic Gateway, OrgTokens and optional Fsd
client APIs. It never imports the platform server or its database. Existing route,
credential stripping, cache isolation, request limits, idempotency and live-fleet
security regressions remain the contract.

It is a library: the server binary runs it as the `edge` role of its data
plane commands, and `agentd-testnode edge` does the same in test fleets.

```sh
cargo build -p everruns-server --features all-in-one
AGENTD_DATA_PLANE=dp-local target/debug/everruns-server agentd edge \
  --topology cluster.json --listen 127.0.0.1:7100 \
  --control-plane http://127.0.0.1:9000 --api-prefix /api
```

Existing `AGENTD_EDGE_*`, `AGENTD_TOPOLOGY`, `AGENTD_DATA_PLANE`, `AGENTD_JWKS_URL`,
`AGENTD_STORE` and link settings retain their meanings. `--store` still serves the
sandbox file protocol in process; the image retains its fsdmount clients.
Standalone `agentd serve` continues to use its native installation API without
an Everruns control plane or platform edge.

Decision (2026-12-16): no binary of its own. As a separate binary it compiled
agentd and its dependencies again under other features in every image build,
and `agentd edge` had to exec a sibling file. The product image's entrypoint is
`everruns-server agentd`, so charts and Compose keep calling the `edge` role.
