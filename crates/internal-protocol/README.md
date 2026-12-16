# everruns-internal-protocol

> gRPC protocol for Everruns worker ↔ control-plane communication.

`everruns-internal-protocol` defines the gRPC service and message types that
Everruns workers use to talk to the control-plane server. It owns the generated
protobuf client and server stubs and the conversions between protobuf and
domain types (for example UUID mapping). It is an internal building block of the
Everruns workspace and is not a stable public API.

Part of the [Everruns](https://everruns.com) ecosystem, the durable agentic
harness engine for building unstoppable agents.

## Quick Example

```rust
use everruns_internal_protocol::{proto_uuid_to_uuid, uuid_to_proto_uuid};

// Domain UUIDs convert to and from their protobuf wire representation.
let id = uuid::Uuid::now_v7();
let wire = uuid_to_proto_uuid(id);
assert_eq!(proto_uuid_to_uuid(&wire).unwrap(), id);
```

The `CustomWorkerServiceClient` / `CustomWorkerServiceServer` tonic stubs build
on these conversions for custom-worker ↔ control-plane calls.

## What It Provides

- The `CustomWorkerService` gRPC client and server stubs
- Protobuf message types for custom-worker and internal command/Slack wire calls
- Conversions between protobuf and Everruns domain types

## Documentation

- [Architecture](https://everruns.com/docs/explanation/architecture/)
- [Everruns documentation](https://everruns.com/docs)

## License

Licensed under the [MIT License](https://github.com/everruns/everruns/blob/main/LICENSE).
