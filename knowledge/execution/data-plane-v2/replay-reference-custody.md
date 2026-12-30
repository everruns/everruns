---
type: Design
title: Replay reference custody before sparse archives
description: "Bounded typed pack manifests are a prerequisite; custody, mixed writers and reclamation remain separate activation gates."
tags:
  - execution
  - data-plane-v2
  - recovery
---

# Replay reference custody before sparse archives

## Status and safety boundary

This is a staged design, not an enabled collection or cadence policy. The
[manifest primitive](../../../crates/agentd/src/storage/replay_manifest.rs)
captures typed pack references while encoding a command, state or WAL range.
It has no ordinary writer call site, root registration, deletion or timer. Its
namespace is not a collector root. Default archives, checkpoint frequency,
retention and legacy collection remain unchanged.

The primitive uses an unlinked spool, fixed-size immutable pages and a bounded
cursor. A large valid closure does not become unknown at an existence-check
budget. Duplicate references may cross pages; its reference count is not a
distinct-pack metric. Publication is create-only with bounded sealed readback;
the returned manifest binds the exact source JSON. It proves enumeration, not
that the source was admitted or the referenced objects exist. Failed preparation
returns no manifest. Interrupted page publication may leave unselected pages;
no orphan cleanup is enabled.

The [retained-WAL preparation](../../../crates/agentd/src/storage/replay_manifest/retained.rs)
enumerates logical entry roots beyond a selected base. Its off-path source
adapter streams a verified base projection and legacy/current WAL, reconstructs
completed multipart commands, binds observed source bytes and requires an
independent minimum shipment witness. That witness is not an upper cutoff:
newer observed ranges remain covered. Explicit work budgets and unresolved
legacy assemblies refuse preparation without producing a partial closure.
No pages, pins or other metadata are written to the primary store.

This preparation covers typed packs, not every object family or possible future
admission. Compatible unknown JSON fields do not establish future-schema
coverage. A source observation is not a selected root or an online writer fence.
The additive collector hook can only retain extra objects; ordinary collection
still uses its existing roots. Its quiesced-writer fixture proves historical
replay, real orphan reclamation, repeat recovery and eventual collection once a
durable replacement subsumes the logical entry. It does not authorize activating
online replay collection or sparse archive cadence.

The current cursor is process-local. Durable mark progress, publication fsync
ordering and a root-registry transaction are not supplied by this API. File-store
reopen fixtures prove readable immutable pages, not power-loss durability or
remote/NFS behavior. Its operation bound covers manifest metadata, not the
caller's existing full-state allocation, source serialization or backend chunk
allocation.

## Native handoff qualification in progress

The private [native custody implementation](../../../crates/agentd/src/storage/custody/mod.rs)
now exercises source-bound preparation, the actual Raft append boundary, durable
local publication and a final collector fence. It is not selected by ordinary
`Store::open` or `Node::start`. Legacy/default archive and collection behavior
remain unchanged; this is not an activation or a completed mixed-writer contract.

The [real lifecycle fixtures](../../../crates/agentd/src/storage/custody/lifecycle_tests.rs)
cover an archived multipart prefix followed by a committed suffix, an unavailable
replacement archive, a newer local checkpoint and actual native WAL purge. They
then remove every original local checkpoint/WAL and repeat primary-only recovery.
A separate real compaction replaces an old pack, advances selection using actual
durable bases, physically reclaims the obsolete pack and repeats recovery with
the replacement. A newer local index alone cannot release a root.

The real enqueue/fence fixture also pauses native WAL assignment. An owned
send holds a process-shared liveness lease through its actual Raft reply, even
if the calling task disconnects. Fencing defers before changing the durable
phase while any sender is live. Losing that ephemeral lease does not resolve
Queued uncertainty: the ordered committed barrier and primary prefix are still
required. Lease cleanup never unlinks another active sender's lock inode;
abandoned Prepared metadata has bounded cleanup. The eventual Node adapter must
use the runtime which owns Raft, rather than a cancellable request runtime.

[Purge qualification](../../../crates/agentd/src/storage/custody/purge_tests.rs)
waits for continuous verified primary coverage rather than a maximum index.
Cancellation keeps the local log, an independent append can progress while purge
waits, and the missing middle range must arrive before purge completes. This
does not turn a store listing into an independent tail witness.

[Pin qualification](../../../crates/agentd/src/storage/custody/pins/tests.rs)
covers the mark-to-unlink race, interrupted publication and actual reclamation
after timed-pin expiration. Existing history/feed custody keeps its explicit
release contract. Feed pins may precede upload: pin publication is not a receipt
that the final pack, index, manifest or accepted feed prefix exists. Never infer
those receipts from the presence of a pin file.

The private [managed backend boundary](../../../crates/agentd/src/storage/custody/backend.rs)
rejects opaque snapshot/WAL/sidecar writes, raw collectible deletes and multipart
uploads into source namespaces. Its managed handle does not retain the separate
ordinary compressed-writer backend, which would otherwise bypass the trait
wrapper. Generated exports remain outside collector-root authority. Adapter
refusals are permanent operation errors, not repeated transport failures.

Its read boundary filters linked-but-uncommitted WAL, bases and snapshot
sidecars from ordinary get/head/list APIs. Only live catalogue entries are
recovery inputs. Listing work is bounded by metadata batches, hides the private
catalogue and always stays inside the Store prefix, including `list(None)`.
The exact interrupted-publication fixtures exercise these ordinary APIs before
and after verified selection; this is not yet ordinary Node activation.

The [namespace fixture](../../../crates/agentd/src/storage/custody/backend/transition_tests.rs)
shows an isolated new generation outside the original ordinary pack-listing
prefix. Old data is not an implicit fallback: admission first refuses a missing
new copy, then accepts durable copied data. Both collectors reclaim their own
actual garbage, and deletion of the old original leaves the new copy readable.
This uses small synthetic files and the actual Store/collector APIs; it does not
run a historical binary or implement an atomic migration/activation inventory.
The normal all-member capability fence and complete transition remain gates.

These local Unix synthetic fixtures do not establish all ordinary producer,
rebuild/seed, installed-snapshot or mixed old-writer coverage. Advisory locks
cannot fence old code that ignores them. Complete source selection, recovery of
its metadata, all-mutator exclusion, bounded metadata reclamation, normal Node
integration and the full transition matrix remain required before activation.
No native custody option, sparse timer, network-filesystem contract or remote
store behavior is enabled by these helpers.

The ordinary Shipper now uses the native custody adapter when its WAL was
explicitly constructed in that mode. Resume is a selected base plus continuous
live primary coverage, not the largest listed range. Applied WAL publication
transfers only fully shipped multipart parents; prefix shipment cannot complete
one. The native-store inode binding is checked before source publication.
The real Shipper fixture injects an unqualified later file, resets progress,
ships a completed multipart import, removes every local checkpoint/WAL and
repeats primary-only recovery with the admitted history. Default WALs still use
the unchanged legacy publication/selection contract. Ordinary Node construction
does not yet choose this private native mode.

The private guarded Batcher captures the full typed command before splitting it,
then uses ordinary bounded group commit and the owning-runtime dispatch adapter.
It partitions unusually large aggregate referent work before admission, preserving
responses/order without retrying a domain command. Root closures are stored once
per admitted parent: source ranges retain indexed parent custody instead of
copying every dependency for every fragment. Their foreign-key ownership prevents
premature metadata removal. The real grouped-write fixture covers parallel short
commands, a UTF-8 multipart import and repeat primary-only recovery.

Preparation has two owned encoding slots plus a byte quota retained for the
prepared stream's lifetime. A completed encoding keeps its slot while waiting
for byte capacity; cancellation cannot leave unbounded bodies outside the quota.
The bounded encoder caps allocation growth as well as output length. These are
admission accounting limits and small-fixture lifecycle proofs, not a production
RSS or throughput measurement. Ordinary Node startup still needs its complete
capability, generation, recovery and source-adapter activation contract.

The real compressed archive writer now keeps private staging permissions and
a kernel liveness lease from before body creation through publication. Native
custody collection scans only bounded metadata work units with a retained cursor;
it never reads a staging body to decide collection. Live, legacy, symlink and
otherwise unqualified directories are preserved without preventing a different
proved orphan from being reclaimed. A durable retirement record precedes leaf
unlink, so losing the final marker or the directory itself is resumable after
catalogue reopen. A replaced directory inode cannot inherit that deletion
authority. Counts distinguish removed link bytes from unique physical-block
reclaim. This does not enable cleanup for the ordinary legacy/default collector.

Live native catalogue handles now pin the actual root, metadata, lock, database
and lease-directory inode domains. A copied logical UUID/epoch cannot silently
rebind an existing handle. Explicit quiesced reopen remains a separate lower
level operation; it is not a backup consistency or activation proof. Native
object operations also refuse descendants on another filesystem.

The private actor primitive adds bounded immutable boot tokens and actual
process-shared exclusive slot ownership. Slots exclude a second live owner of
the same shard/node across incarnations. Observation does not create files or
wait for the catalogue writer lock; copied/self-reported tokens, missing owners,
stale boots and replaced/symlinked slots fail proof. An actual controlled child
process fixture verifies kernel-owner loss and successor acquisition while
Queued reference custody survives. This is liveness, not authentication or a
durable command outcome. Raft transport, active-incarnation, normal Node and
all-member/mixed-mode activation remain separate integration gates.

## What must be live

The deletion proof is the union of every retained snapshot, the WAL needed from
the oldest retained base, unfinished command assemblies, history/feed custody,
restore pins and proposals that can still become durable. Packs belong to their
object identity, not necessarily the shard currently referring to them. Imports,
forks, reverts and schedules can carry another shard's history.

Typed `PackId` capture covers nested typed images and stored-segment commands.
It deliberately does not scan strings in arbitrary JSON. Current opaque `Part`
and `Assembly` strings fail capture instead of yielding a false empty closure.
The [focused fixtures](../../../crates/agentd/src/storage/replay_manifest/tests.rs)
exercise that boundary, more than 256 refs, deleted history, nested imports,
file-store reopen, damaged pages, interrupted publication and retry.

That is not yet a complete all-object manifest. Legacy segment pairs require the
session and branch as well as the range; workspace lists can refer transitively
to blobs; payload and SQL database storage have their own object families.
[Files](../../../crates/agentd/src/session/files.rs) retain blobs without GC today.
Do not extend deletion to them as a side effect of a pack manifest. The existing
[pack collector](../../../crates/agentd/src/storage/packs.rs) and
[legacy segment collector](../../../crates/agentd/src/storage/restore_points.rs)
have different root contracts. Each collectible family needs an explicit closure
adapter and proof before it participates in the new epoch.

## Producer coverage and multipart transition

The typed manifest must be prepared before a reference-bearing proposal can
become a Raft entry, not merely when an already-committed range is shipped.
Publishing roots in `put_log` alone leaves an unsafe commit-to-shipment interval.
The default [batcher](../../../crates/agentd/src/raft/batch.rs) serializes the
whole typed command before cutting it into opaque pieces. Its private guarded
constructor now qualifies this capture and durable enqueue handoff, but ordinary
Node construction does not enable it.

The next wire increment must bind the full command manifest to its exact
serialization and every ordered fragment. Assemblies must retain that witness
in local and archived snapshots until completion or deterministic abandonment.
A fragment hash alone cannot prove the full command's closure. Missing,
conflicting or incomplete witnesses must not authorize deletion. The current
primitive refuses those cases; it does not introduce an unverified witness.

Every admission route must use this pre-proposal contract, including direct
Raft proposals, imports/forks/reverts, schedule restores and multipart commands.
Raw snapshot APIs, rebuild/seed, installed snapshots, history/feed escrow,
repack and restore pins also require explicit adapters. An API that receives
opaque JSON cannot silently assert the coverage of a typed producer.

Old writers ignore new metadata and local advisory locks. An optional field
alone therefore cannot enable safe mixed-version collection. Activation needs
a durable all-writer capability/fencing boundary, verified recovery images and
an inventory of off-path writers. Do not raise the advertised protocol maximum
or rely on automatic ratcheting to establish this boundary.

In particular, the off-path pack sweep does not read protocol state. Its
candidate classification now requires the exact canonical `Store::pack_key`
for the parsed identity before using its timestamp or considering deletion.
Nested namespaces and numeric aliases stay untouched without corrupting the
first-pack timestamp and blocking pre-pack legacy snapshots; ordinary
unreferenced packs still expire. Older collectors only recognized a
pack by suffix. This guard is not a generation fence, and a protocol floor
alone does not fence those older collectors. A new storage generation
must either enforce deletion authority below every writer/collector, or keep
its objects outside the actual legacy listing prefix and parser grammar. Merely
nesting new objects under `packs` does not isolate them. Any old objects still
referenced by the new epoch need explicit custody during transition; moving only
the new writes to a different prefix does not solve that problem. Preserve the
ordinary legacy collection path while qualifying this transition separately.

Existing legacy WAL must be replayed from a trusted retained base to establish
its closure, including partial assemblies. A listing or absence of a sidecar
is not that proof. If coverage cannot be reconstructed, keep the baseline
cadence/GC path; do not enable sparse archives and globally pin all packs while
waiting. Any transition rewrite or wait for legacy expiration is a separate
qualified migration, not a default behavior change in this primitive.

The legacy retirement family has its own ownership boundary: both collection
and `unretire` require the exact key emitted by `retire_segments`, including the
store prefix and canonical hour/session/segment spelling. Nested keys, numeric
aliases and unknown records remain untouched; they do not veto collection of
ordinary expired marks. This is a deletion-key guard, not retained-WAL coverage
or an atomic writer/deleter fence. The existing rewritten-object timestamp check
and its read/delete race remain unchanged.

## Durable handoff and bounded collection

Prepare immutable dependency pages and verify referents before registering a
durable proposal intent. Register the intent before allowing the proposal to
become durable. A shipped-range seal binds the exact range body and its complete
manifest; it is distinct from the independent successful-shipment watermark.
Prepared intent is not evidence of admission or shipment.

A lost acknowledgement leaves the intent unresolved. Negative WAL lookup is
insufficient to remove it: it may still protect an applied but unshipped proposal.
Resolving an orphan needs a fenced producer plus a durable admitted/aborted
decision, or a replacement base proven to subsume the complete relevant log
prefix. The decision and reference coverage must survive restart. Time alone
does not discharge custody. Roots should retain only their known objects, never
become indefinite global pack pins.

Marking must be resumable over a durable root-registry generation, not an
unbounded global census in every sweep. Pages bound each work unit. Completing
a partial mark is not permission to delete. Candidate deletion must include
new roots since the mark began and exclude concurrent reference publication.
On a local filesystem this needs a process-shared writer/collector barrier plus
durable generation validation; a Tokio mutex does not cover other processes.
The final small delete batch may run only after the mark catches up under that
barrier. A writer acquiring it later must refuse an already-collected referent
before admitting its proposal. Network filesystems and object stores need an
equivalent qualified fencing/CAS contract, not a cooperative lock assumption.

First make a replacement archive, complete sidecars and all referenced objects
durable and restore-verified. Then retire covered WAL according to the retained
base and restore window. Only after durable WAL/root retirement may dependency
pages, sidecars and unreachable data become candidates. Unknown roots stop that
epoch's activation/deletion; they are neither empty nor automatically expired.
Interrupted cleanup must resume without deleting a selected root. Actual
garbage reclamation, including abandoned intents/pages, is a required result.

## Release gates

The primitive's fixtures are not proof of a concurrent collector or store-only
state recovery. Before landing the handoff/collector, run the actual Store and
Raft paths with a populated synthetic state: archive, prolonged archive outage,
new cross-shard pack refs, collection, loss of every original local checkpoint
and WAL, restore/replay, restart, a second collection and repeat recovery. Cover
multipart prefixes on both sides of the base, mixed/legacy ranges, off-path
writers, large closures, failure at each publication/retirement boundary and
eventual reclamation after expiration. Retaining everything does not pass.
Known-tip recovery must use an independent watermark; quiet time is legitimate.

Only after those gates can a separate opt-in archive cadence skip copies while
local Raft checkpoints continue normally. Keep the newest three archives, the
pre-window base, continuous required WAL and all transitive refs across the
restore window. Pick spacing from measured replay/restore time. Old recovery
images must remain usable for every retained format, or activation must declare
the compatible recovery-image floor. Switching the option off changes future
writes; it does not roll back already-written envelopes or custody state.

See [archived readers and writer](archived-restore.md) for the qualified transport
boundary. No production savings or restore-time objective is claimed here.
