# everruns-worker

> Control plane runtime adapters for Everruns.

`everruns-worker` holds the runtime pieces the control plane runs in its own
process: the `WorkerAdapters` trait the server implements, the activity driver
its cluster job pool uses for schedules, triggers and leased resource cleanup,
and the host adapters (MCP executor, platform tools, engine session helpers).

The v1 worker binary, its gRPC link and its turn loop are gone: agent turns run
on data plane v2 (`everruns-agentd`). What remains here moves into
`everruns-server` next.

Part of the [Everruns](https://everruns.com) ecosystem. It is an internal crate
and is not published.

## Documentation

- [Architecture](https://everruns.com/docs/explanation/architecture/)
