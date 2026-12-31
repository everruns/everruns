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
per Store instance. The stock all-in-one entry point can explicitly select the
codec through the shared [archive options](../../../crates/cli-contract/src/archive.rs);
an unset option remains plain. This does not select a native namespace or change
custody, cadence or retention. Only natural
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

The legacy [shipper](../../../crates/agentd/src/storage/ship.rs) can bridge an
empty bounded local WAL window only through a supported sealed archived boundary.
It verifies the complete stream before advancing its cursor and publishing the
suffix. Compatibility reads of unsealed legacy restore points do not grant that
new cursor authority. This does not prove coverage of older invisible tails.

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

### Inherited recovery reservations

The qualification-only stock legacy migration records the greatest canonical
legacy incarnation claim alongside the active incarnation. A failed legacy
rebuild may have claimed a later generation without publishing state. Migration
preserves the current state incarnation; subsequent native rebuilds allocate
strictly above both the active incarnation and this inherited reservation floor.
The bounded reservation-directory witness is rechecked while source exclusion is
held. Missing migration reservation metadata fails closed rather than assuming
that unobserved claims are free. Native-only stores retain their existing rule.

### Managed recovered-host qualification

The local stock recovery fixture reconstructs a catalogue from its immutable
capture in a separate physical domain, preserves the captured actor census and
unfinished intent rows, and seeds a fresh node-1 cache. The publisher holds the
stock process lease plus actual native actor and cache leases. It rechecks the
current handoff after acquiring the actor, verifies the complete sealed seed and
unstarted WAL, and binds the same single loopback topology. An immutable bounded
profile journal preserves previous and next selections before replacing the host
profile. Pending state is cleared only after durable selection readback. A retry
must name the same handoff; started WAL or conflicting metadata is refused.

The production/backup consumer checks the resulting version-2 profile against
that journal and the current catalogue epoch, physical fingerprint and generation.
This is tested through the real local helper and HTTP admission/archived-prefix
path. It remains qualification-only: no public migration command or production
profile is activated, and pre-cutover historical routing is a separate gate.
