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

Default archive creation remains plain. The separate opt-in local writer in
[`archive_write`](../../../crates/agentd/src/storage/archive_write.rs) is selected
per Store instance; there is no environment or CLI activation. Only natural
file-backed copies use it. Local Raft checkpoints and rebuild's generated base
remain in their existing format. Ordinary archive cadence, retention and GC
remain unchanged. The separate [native-local custody profile](replay-reference-custody.md)
adds explicit namespace/ownership gates and opt-in archive spacing; that does not
activate a legacy store or change this writer's default.

## Opt-in local writer boundary

Compression streams a fixed-buffer encoder into a private file on the same local
store filesystem. The real Store reader validates its transport, sealed body,
JSON syntax and protocol before publication. The sidecar is durably created and
read back before the verified inode is atomically linked into the selectable
snapshot namespace. The opt-in names distinguish sealed byte content even when
native stamps repeat across writers or restarts; frozen retries retain their
identity. Existing bodies or sidecars may be accepted only if they match;
sidecar readback is bounded to its expected canonical bytes. Conflicting data is
never overwritten. Failure before publication cannot
authorize thinning old bases. The ordinary collector runs only after successful
publication, without adopting the separate GC prototype.

This first path uses Unix LocalFileSystem with explicit data/directory fsync.
Remote stores are refused, and it does not detect or qualify network-mounted
`file://` roots. Mixed old/new writers, recovery images, the actual target
filesystem, backup coverage and disk-capacity margins need qualification before
activation. Readers older than the envelope cannot read compressed archives;
turning the option off changes only future writes and is not a format rollback.

Writer readback streams the decoded native bytes through seal, syntax, protocol
and EOF validation. Its digest must match the exact frozen input consumed by the
encoder; another internally valid snapshot is not sufficient. It does not stage
a full decoded body in memory or on disk. An existing conflicting archive is
checked through the same bounded reader. Seed retains its separate full-body
temporary-file path described above. Compression and readback add CPU and I/O;
tiny synthetic evidence is not a production restore objective. No compression
ratio or storage savings for a real installation is claimed.

Normal cancellation or errors remove the private staging directory. Abrupt
process death may leave an unselected directory; no new automatic cleanup policy
or permanent reference pin is introduced. Recovery/transition qualification must
bound that capacity risk. No sparse cadence, remote chronology or WAL/pack GC change is bundled with this
ordinary writer alone; the native-local profile owns those separate contracts.

## Memory and performance boundary

Bounded transport buffers do not bound the whole restore. The resulting state,
Serde's largest-token scratch space, definition resolution, backend chunks and
allocator behavior still consume memory. Ordinary legacy rebuild retains its
existing output serialization behavior; the native-local rebuild streams encoding
to a leased file. Seed stages a full decoded body on disk.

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
