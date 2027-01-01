# Everruns platform edge

`everruns-edge` owns the Everruns Platform API routing boundary: credential
exchange, organization token validation, control-plane record routing, native
session gateway routing and legacy command envelopes. Generic `agentd` contains
none of that platform request handling.

The edge depends one-way on agentd's generic Gateway, OrgTokens and optional Fsd
client APIs. It never imports the platform server or its database. Existing route,
credential stripping, cache isolation, request limits, idempotency and live-fleet
security regressions remain the contract.

It is a library and a small binary. `everruns-edge` is what the data plane
image runs (`agentd edge` hands over to it); the server binary runs the same
library as `everruns-server agentd edge` and in all-in-one, and
`agentd-testnode edge` does the same in test fleets.

```sh
cargo build -p everruns-edge --bin everruns-edge
AGENTD_DATA_PLANE=dp-local target/debug/everruns-edge \
  --agentd http://127.0.0.1:7000 --listen 127.0.0.1:7100 \
  --control-plane http://127.0.0.1:9000 --api-prefix /api
```

Existing `AGENTD_EDGE_*`, `AGENTD_TOPOLOGY`, `AGENTD_DATA_PLANE`, `AGENTD_JWKS_URL`,
`AGENTD_STORE` and link settings retain their meanings. `--store` still serves the
sandbox file protocol in process; the image retains its fsdmount clients.
Standalone `agentd serve` continues to use its native installation API without
an Everruns control plane or platform edge.

Decision (2026-12-31): a binary of its own again, replacing the 2026-12-16
decision to run it only from the server. Back then the edge embedded agentd's
gateway and built it under other features, so a separate binary compiled agentd
a second time. Since the edge reaches agentd over HTTP (#6196) its dependency
graph is agentd's plus this crate, with the same features, so the release builds
it right after agentd for one more link. The data plane image then carries
`agentd` and `everruns-edge` and no longer the whole server binary. Charts and
Compose keep calling the `edge` role: `agentd edge` hands over to the sibling
`everruns-edge` (or, where only the server sits beside it, to
`everruns-server agentd edge`).
