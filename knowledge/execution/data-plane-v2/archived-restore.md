---
type: Specification
title: Archived snapshot readers
description: "Verified streaming recovery input, byte-preserving seed, and the boundary between bounded transport buffers and full-state memory."
tags:
  - execution
  - data-plane-v2
  - recovery
---

# Archived snapshot readers

## Contract

Archived recovery must reject an incomplete, corrupt or unsupported snapshot before
returning usable state or writing the target node. Integrity includes the sealed
metadata/body digest and length when sealed, valid JSON with no trailing value,
and transport EOF. Unsealed legacy objects retain their existing weaker integrity
contract; a valid but altered legacy body has no seal to check. An object stream error remains retryable through the existing store policy;
corrupt contents are final. Cancelling recovery drops the input and prevents the
pending result from becoming usable.

[`state_at`](../../../crates/agentd/src/storage/restore.rs) consumes the object
stream directly into `ShardState`; it does not first materialize a complete
snapshot byte buffer. Rebuild keeps its existing definition resolution and replay
semantics. A caller requesting the compatibility byte API still obtains bytes.

Seed has a different contract: preserve the exact raw body, including unknown
legacy fields, metadata and the membership vote. It validates and stages that
body in an unlinked temporary file before writing the existing sealed target
snapshot. Seed probes syntax and protocol without materializing full state; normal
startup remains the typed-state validation boundary. Its temporary disk peak can include both the staged body and target
snapshot temporary file; this is not a disk-space-free recovery path. A verified
snapshot write followed by a failed vote write retains the existing recovery
semantics, rather than promising a new multi-file transaction.

## Transport and compatibility

[`archive_codec`](../../../crates/agentd/src/storage/archive_codec.rs) recognizes
plain legacy/current snapshots and a versioned, checksummed single zstd frame.
The decoded-length limit, decoder window, metadata header and I/O buffers are
bounded. Extra frames, extra bytes, unknown envelopes and invalid lengths fail.
The snapshot seal remains authoritative inside the envelope.

The compressed writer is test-only. Natural archive creation, cadence,
retention, garbage collection, local Raft checkpoints and default configuration
remain unchanged. Reader support alone neither saves storage nor qualifies a
writer, sparse archives, mixed writers, remote backend coordination or new GC
roots. Those need their own durable recovery and transition gates.

## Memory and performance boundary

Bounded transport buffers do not bound the whole restore. The resulting state,
Serde's largest-token scratch space, definition resolution, backend chunks and
allocator behavior still consume memory. Rebuild also retains its existing full
output serialization buffer. Seed stages a full decoded body on disk.

The focused synthetic tests measure the real file-store `state_at` and seed
paths in separate processes, with a byte-buffer control. A single large JSON
value exercises token scratch rather than proving lower peak RSS. Tiny fixture
measurements are qualification evidence for that fixture only; they cannot
predict production memory, restore time or compression ratio.

## Independent tail witness

A store listing cannot reveal a missing final WAL range. `state_at_known_tip`
accepts a separately witnessed successful shipment and refuses to return a
state behind it. No witness is fabricated from an intent, object listing,
wall-clock silence or recovered state. Without an independent watermark, tail
loss remains indistinguishable from a quiet shard; a visible missing middle
range still fails ordinary replay.

## Qualification

The real state/seed tests cover legacy byte preservation, current seals,
unsupported protocol, frame checksums, truncation, trailing data, source failure
and cancellation while waiting for EOF. The populated archive test covers local
checkpoint creation, store-only replay between archives, reopen, rebuild and
seed. Tail tests distinguish missing final/middle ranges and legitimate quiet
time. These are local synthetic tests, not production or remote/NFS proofs.

See [streaming tests](../../../crates/agentd/src/storage/restore_points/streaming_tests.rs),
[archive/replay test](../../../crates/agentd/src/raft/sm/archive_transport_tests.rs)
and [tail tests](../../../crates/agentd/src/storage/restore/tail_tests.rs).
