---
type: Design
title: Replay reference custody and archive cadence
description: "Native-local reference custody, durable generation handoff and opt-in archive spacing with continuous WAL."
tags:
  - execution
  - data-plane-v2
  - recovery
---

# Replay reference custody and archive cadence

## Boundary and defaults

Local Raft checkpoints and archived restore points have different jobs. Local
checkpoints bound restart and Raft log work; a retained full archive plus continuous
primary WAL provides point-in-time recovery. Spacing full archives must not let a
newer image hide a gap in that WAL. This uses full images and WAL, not JSON patch
chains. Immutable chunking remains a separate decision requiring measured duplication.

Ordinary file, memory and remote Store configurations keep their existing behavior.
Default archives remain plain and local/full checkpoint cadence remains coupled.
The explicit [native-local profile](../../../crates/agentd/src/storage/custody/profile.rs)
uses a versioned URI, a newly created private namespace or an existing known native
namespace, and a qualified compressed writer. The normal Store/Node entry points
select it only for that URI. Its optional spacing policy changes archive copies,
not local checkpoint generation, checkpoint format, Raft truncation policy or the
configured restore window. No production configuration is activated by this code.

This is a cooperative local-filesystem contract, not distributed storage fencing or
a permission boundary against unrestricted same-user/root code. All mutators must
use the qualified profile, the namespace must be outside every old writer and
collector's actual listing grammar, and all participants must share the same
native metadata and lock domain. Configuration and control bind the actual native
directory/catalogue identity; equal logical key prefixes do not establish ownership. Network filesystems and remote primary stores are
not qualified. Merely nesting new files under an old pack prefix is insufficient.

## Complete reference capture

The [streaming manifest](../../../crates/agentd/src/storage/replay_manifest.rs)
captures typed references during the original command or state encoding. Private
spools, fixed immutable pages and bounded cursors avoid a second complete closure
vector or full-state JSON buffer. Large valid closures continue beyond one page;
unknown types or incomplete closures fail before admission. An enumeration seal
is not an admission, publication or object-existence receipt.

The [managed boundary](../../../crates/agentd/src/storage/custody/backend.rs)
mediates ordinary writes, reads and collector mutation. Opaque WAL/archive/sidecar
publication, collectible deletes and root-bearing multipart uploads are refused.
Its managed view does not expose the ordinary compressed-writer backend. Linked
pending files are hidden from ordinary recovery reads until durable readback and
metadata selection complete. Exports do not gain collector-root authority.

Custody includes typed packs, legacy segment pairs, offloaded workspace lists and
blobs, multipart/Assembly prefixes, and transitive feed pages/indexes. Compatible
unknown JSON fields do not establish future-schema coverage. The
[indirect-feed contract](../../../crates/agentd/src/stream/event_custody/native.rs)
validates complete create-only closures, including the direct legacy form, before
recording an accepted feed prefix. A pin file alone is not a receipt for a final
pack, feed index, manifest or accepted prefix. Existing history/feed release
semantics remain authoritative.

The [feed archive adapter](../../../crates/agentd/src/storage/custody/feed_archive.rs)
publishes ordered bounded record arrays under the active stream's Gate. Every
event pointer must match its completed immutable custody manifest; existing
explicit feed pins retain its referenced history. Publication is create-only with
exact retry readback, not an opaque JSON write or new global retention pin. New
archives have a `native1` filename marker and a completed catalogue descriptor.
Captured readers hide later files absent from their sealed catalogue, verify the
bounded archive digest before returning data, and still read inherited legacy
JSON archives. Cold recovery carries the selected descriptors into its new physical
domain; its reader image must support the marked feed artifacts.
Held-feed flushing and a subsequent turn are part of native runtime acceptance.

## Admission and ownership

[Producer preparation](../../../crates/agentd/src/storage/custody/producer.rs)
registers exact source-bound frames and their complete dependencies before the
[real enqueue](../../../crates/agentd/src/storage/custody/dispatch.rs). The native
WAL validates those frames at its actual owned append boundary. Store identity,
epoch, shard/incarnation, frozen source bytes and assigned LogId must agree.
Wrong-scope, altered, unsupported or out-of-order frames cannot gain admission.

The global metadata Gate serializes publication and final deletion across native
processes. Live sends and owned I/O retain kernel leases through the actual Raft
reply or worker completion, including caller cancellation. Loss of an ephemeral
lease never decides an uncertain command outcome. A genuine ordered barrier and
verified primary prefix are required for per-intent fencing. The profile exposes
readback, exact shipped reconciliation and live-Node fencing separately; none
resends a domain command. A different primary cannot fence the Node. An intent completion
receipt concerns its encoded frames, not the domain response or execution of a tool.

Source completion transfers references to exact durable WAL objects. Partial
multipart shipment does not complete a command. A newer local snapshot or maximum
listed index is not a successful shipment receipt. Purge waits outside WAL I/O and
the metadata Gate so the missing shipment can progress. Known-tail recovery uses
an independent witness; quiet wall-clock time is valid, while a missing middle or
final range must fail when the witness requires it.

## Sparse archive selection

[Checkpoint custody](../../../crates/agentd/src/storage/custody/checkpoints.rs)
keeps local snapshot creation independent from archive spacing. Due time is based
on selected durable archives; a failed attempt, local checkpoint or unselected
body cannot advance it. Existing retained history must qualify before spacing is
enabled. Failed archives retry without changing the GC boundary.

Every registered native writer, including a coupled member during a spacing
transition, preserves continuous shipped WAL from the earliest retained base
through the candidate's exact LogId. This is checked before expensive encoding and
again under the final selection Gate. A physically linked/read-back pending body
cannot become a purge bridge or conceal an unshipped final range. New-generation
rebuild bases have a separate all-owner lineage proof; they are not inferred live
shipments.

Keep the newest three archives, the first copy per hour in the configured window,
the newest pre-window base, continuous required WAL and every transitive reference.
Spacing is opt-in and bounded relative to the restore window. Select an operational
period from a measured restore/replay objective; a tiny fixture does not justify a
six-hour production setting or a production savings claim.

## Recovery and generation handoff

The [public profile control](../../../crates/agentd/src/storage/custody/profile.rs)
provides explicit all-owner pause, resume, preparation, fresh-cache seed and atomic
handoff. It never adopts a live legacy namespace. Unmarked/corrupt metadata or a
stale known cache is not repaired by ordinary open. A truly new learner may join
an initialized group but cannot bootstrap another one, including after a rebuild
in a nonzero incarnation. Missing known cache history requires a qualified seed
or a new learner identity.

A pause proves a stable census of every native actor slot, outstanding owned I/O
and the recovery lock domain. A missing, replaced or copied slot is unknown,
not unlocked. Drop/crash leaves the durable pause intact. An abort is allowed only
before arming mutation. Recovery cannot admit live commands or append even a
ref-free log entry through a borrowed adapter.

The frozen source is the independently witnessed primary prefix. A durable plan
fixes cutoff, target incarnation, branch and membership before target publication.
Retry cannot choose a new identity. An already linked pending target is verified
through the real bounded reader, exact body binding, sidecar and all referents,
without the original encoder. Missing/corrupt selected data preserves the old base.

Renew only the provisional new state: preserve authority/fence and mutable-recovery
rules, share definitions, and exclude old-scope partial assemblies without
inventing failed command outcomes. The old scope and uncertain roots remain owned.
Encoding uses one state and a leased input file; compressed output/readback streams.
Free-space checks are conservative preflight bounds, not quota reservations.

Every requested fresh private cache is locked, identity-marked and verified before
snapshot and initial vote writes. Unknown WAL/current images are never overwritten.
Interrupted owned seed resumes idempotently. One transaction records the old scope's
close receipt and changes the active generation only after durable archive/readback
and every seed. No file writes follow that commit. Cancellation or a lost response
requires status readback, never blind redispatch. Handoff is not serving readiness:
start the new Nodes and verify their normal application/network behavior separately.

## Reclamation and interrupted work

[Native collection](../../../crates/agentd/src/storage/custody/catalog/selection.rs)
qualifies physical bases in their own generation and thins each generation
separately. Indexes from different incarnations never substitute for each other.
Old scopes remain restorable through their full closing window. Whole-scope expiry
requires a monotonic durable successor chain reaching a physically present qualified
active base. Unknown/unclosed roots do not age into deletion authority.

A durable replay floor and retirement intent precede unlink. Metadata outlives both
archive and sidecar cleanup; retry handles either physical crash cut. Source roots
outlive retained WAL and opaque prefixes. Exact native inode stamps are checked at
final deletion under the same Gate as reference publication. A candidate marked
earlier cannot override a newer root or replacement inode.

Only an exact completed handoff can abandon its own same-index provisional archive
attempts. A different live publisher's equal-index pending uncertainty survives,
including age. Closed-scope uncertain intents expire only after their retained
sources and bases are gone; this is not a fabricated individual command outcome.
A real unrelated orphan and eventually unreachable packs must actually be reclaimed.

Boundary-source parent pruning uses the admitted contiguous WAL-range bound and a
shared per-pass metadata budget; fully expired source deletion releases roots by
foreign-key cascade. It does not scan every historical parent for each floor.
Normal collection also reaps old unadmitted preparations in bounded work. Queued
or in-flight intents are never treated as failed by age. Leased staging/input
scratch cleanup preserves live, replaced and unknown files; normal error/drop and
abrupt interruption are different lifecycle cases. Compact active-generation append
identity witnesses can remain necessary for stale local WAL validation; they are
not blanket physical-data pins. Namespace migration, backup/rebind and further
witness compaction require their own proof rather than silent metadata deletion.

## Evidence and activation gates

The [real Node/API fixtures](../../../crates/agentd/src/storage/custody/node/tests.rs),
[ordinary URI/profile entry](../../../crates/agentd/src/storage/custody/profile/tests.rs),
[sparse checkpoint fixture](../../../crates/agentd/src/storage/custody/node/tests/sparse.rs)
and [outage/GC matrix](../../../crates/agentd/src/storage/custody/lifecycle_tests.rs)
exercise populated synthetic state, actual Raft/Store paths, archive outage, local
purge, removal of every original cache, store-only replay, recovery/restart, repeated
collection and actual reclamation. They cover large closures, direct/indirect feed,
legacy segments and multipart histories, publication/retirement cuts, wrong-scope
traffic, unknown/off-path sources, active I/O, stale cache and learner join.

This is not a historical-binary or deployment migration receipt, an actual power-cut
test, production memory/latency qualification, or independent recovery after losing
the primary store. A copied native primary is not automatically authorized to write.
Before activation prove legacy exclusion and any data transfer, compatible recovery
images, backup/restore and identity recovery, actual filesystem/mount, capacity and
representative restore objective. Keep the original/rollback source until that proof.
No production retention change, remote bucket, distributed lease or storage migration
is implied. Remote qualification must separately prove create-only conflicts,
last-modified chronology, acknowledged WAL latency/retry and isolated backup recovery.

### Stock legacy migration qualification

The explicit `everruns-server agentd migrate-stock` command connects the
qualified stopped-source transfer to the stock host. [Source inspection](../../../crates/agentd/src/storage/custody/legacy_source.rs)
holds the existing application process lease, verifies the single-voter topology,
and inspects a separate COW cache. A readable uncommitted tail is refused. A new
sealed base preserves the source incarnation, committed protocol, membership and
state; migration does not authorize a disaster-recovery epoch change.

The [cache journal](../../../crates/agentd/src/storage/custody/migration_journal.rs)
records both directory identities before either create-only rename. Resume must
reacquire source exclusion, rediscover that exact layout, verify the selected base
and an untouched seed, and preserve the original cache. The profile is published
while preparation is still pending. A completed activation is status/readback,
never permission to repeat initial preparation or reset a later native writer.
The paired host consumer must reject pending state and consume the exact completed
profile; its actual Compose and backup wiring are separate deployment gates.

An initial preparation that never registered a stream, actor or intent has a
separate explicit preservation path. It requires the stopped stock process,
native admission and backup exclusion, an untouched original cache, and an empty
unmapped seed. Durable inode-bound, create-only renames preserve the pending
namespace and empty seed beneath the unchanged backed-up legacy parent. Unknown
or started layouts are refused. A fresh migration then witnesses the current
legacy boundary and history; preservation never authorizes a stale base or a
native writer. Its non-shard preservation directory is excluded from fresh COW
staging, preventing recursive copies of failed candidates. The seed's verified
decoded-body scratch uses its measured cache volume, not the OS temporary mount.

A captured backup is an immutable donor, including its captured catalogue. Cold
writer preparation creates a separate working namespace and physical lock domain;
it preserves the old census and uncertainty, then uses normal generation handoff
and fresh cache seeding. It must never discard a capture or an old actor record to
make a copied catalogue look unlocked. A local two-repository Restic fixture with
PostgreSQL dump/restore does not qualify remote transport, an installed timer, or
recovery of the complete production application.

Legacy history is an explicit migration gate: staging COW-copies sealed archives,
sidecars and the witnessed generation's WAL, then reconstructs the bounded complete
applied reference closure, including durable workspace lists. Imported archives keep
their original strong header/body seals; imported WAL is not fabricated as native
admission intents. The finite closure remains protected until the qualified replay
floor passes its stopped-source boundary. Ordinary base thinning cannot release it
early; real orphans remain collectible and expired history eventually reclaims.
Older opaque WAL stays in the frozen backed-up parent and is accepted only when a
current-generation pre-window base already dominates every advertised point. Unknown
retained lineages fail migration. Historical reads preserve their original protocol;
writer recovery permits only the data-neutral 5-to-already-committed-6 conversion.
Other cross-protocol recovery remains refused. Freezing all old archives forever is not a capacity solution;
neither is deleting them because a new current base exists. A copied host profile
also needs an owned, resumable rebind to its new cache identities, rather than
trusting inode numbers restored from another filesystem.
