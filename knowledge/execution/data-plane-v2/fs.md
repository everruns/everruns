---
type: Specification
title: Data plane v2 file system
description: "Workspaces as versioned trees: roots and deltas in the shard, immutable nodes and contents in S3, one commit per Raft entry."
tags:
  - execution
  - data-plane-v2
  - files
---

# Everruns data plane v2: file system

Status: approved 2026-11-09, not implemented yet. Part of [design.md](design.md) (data plane v2, shards).

![File system](diagram-fs.svg)

## Summary

The file system is the agent's main working surface, so in v2 it is built into the shard and is not a separate service.

- A **workspace is a versioned tree**, the way git works:
  - The shard holds each workspace's current root and its recent changes.
  - The tree nodes and the file contents are immutable objects in S3, named by their content hash.
- **One commit is one Raft entry.** Writes are strongly consistent and durable on a quorum, like the session log. Small files go inside the entry itself. Large files go to S3 first, and the entry only references them.
- **Fork, copy, per-turn snapshots and undo cost nothing:** each is just a new version pointer.
- **One shared read cache per data plane**, the same idea Archil uses. Because content never changes, the cache never has to be invalidated.
- **Three ways in:**
  - Agent file tools and bashkit run inside the executor, with no mount and no FUSE.
  - Sandboxes run a small file agent that fetches files lazily and commits at the end of each tool call.
  - The API and UI go through the gateway.
- **Archil (or any S3-backed POSIX service) is optional**, used for large external data volumes that an org mounts into a sandbox. It is not where workspaces live.

## What agents need from a file system

| Need | Why |
| --- | --- |
| Fast small-file reads and edits | Most tool calls touch a few text files: read, edit, grep |
| Strong consistency inside a session | The model reads back what it just wrote; the UI shows the same files |
| Durability equal to the session log | A turn whose events committed must not lose its file writes |
| Cheap fork and snapshot | Forking sessions, retries, eval runs, undo of a turn, sandbox restore |
| A real POSIX tree in sandboxes | git, package managers, compilers, tests |
| Shared org data | Memories, knowledge, datasets mounted into many sessions |
| Scale to 75 000 agents | Each with its own workspace, mostly small and idle, each written by one turn at a time |

The typical workload is many small private workspaces with one writer each. That is a different problem from the one Archil solves, which is one large shared bucket with many readers and writers. It is why the core design is shard-native, and why Archil fits as an add-on for shared data.

## Model

- **Workspace:** a tree of directories and files, plus a monotonically increasing version. Every session has one. Org Memories and other shared volumes are workspaces too, each a placeable unit on some shard (movable like a session).
- **Tree node:** one directory listing, holding names, kinds, sizes, modes and content references. Each node is encoded once and stored at `orgs/{org}/fs/nodes/{hash}`.
- **File contents:**
  - Up to 4 KiB: inline in the tree node.
  - Up to 4 MiB: one object at `orgs/{org}/blobs/{sha256}`.
  - Larger: split into 4 MiB chunks with a chunk list. Content-defined chunking is a later option, if deduplicating edits to large files turns out to matter.
- **Root:** the hash of the top tree node, written by compaction.
- **Delta:** changes committed since the last root was written. They live in shard state as a small per-workspace overlay of path → new entry or tombstone, in commit order.
- **Version:** a workspace version is the pair *(root, delta position)*: the last compacted root plus the commits after it up to that point. A snapshot names a version, never a bare root, so committed changes that aren't compacted yet are never left out. Compaction writes a root for every version something still refers to (a turn snapshot, a fork, a restore point), after which that reference becomes a plain root.

## Writes

1. A tool writes a file, or a set of files at the end of a sandbox tool call.
2. Bytes go where their size dictates:
   - 16 KiB and under: inline in the commit (below funout's 32 KB command-split size, so a commit is always one Raft entry).
   - Larger: written by content hash through the chunk cache, which writes through to S3 before acknowledging. This is idempotent; if the object is already there, nothing is uploaded.
3. The client sends **one commit** to the session's shard. A commit holds an operation id chosen by the client, the expected base version, the operations (put, delete, move or mkdir, with path and content reference) and their sizes. The shard keeps the result of each commit by operation id for a day, so a retry after a lost acknowledgement gets the original result back instead of a conflict or a second change.
4. The shard checks three things: the caller holds the session's claim (or is the gateway acting for a user upload), the base version matches for any path that changed in between, and quota is respected. It then appends the commit as a Raft entry. The write is durable once a quorum has it, just like an event.
5. Compaction runs off the turn path. When a delta grows past a threshold, or the workspace goes idle, the shard writes new tree nodes to S3, records the new root as a Raft entry, and drops the delta.

Concurrent writers are rare: sub-agents sharing a workspace, a user uploading during a turn. Writes to different paths both apply. A write based on an older version of the same path is rejected with a conflict, and the tool re-reads the file. That is the same "file changed since you read it" behavior the edit tool already has.

## Reads

Resolving a path means looking up the delta first, then the tree. Tree nodes and contents are immutable, so each layer can cache freely:

- **Executor local cache** (memory, then local NVMe). A warm turn reads from here.
- **Data plane chunk cache:** a StatefulSet of NVMe pods with keys spread by consistent hashing. Executors, sandboxes' file agents, the gateway and the query service all read through it, and S3 is the backing store.
- **S3:** the source of truth for bytes.

Only the root pointer and the delta need consistency, and both live in the shard. That is why the cache tier can be a plain key-value cache, with none of the coherency protocol a shared POSIX cache needs.

## Ways in

### Executor tools (most turns)

`SessionFileSystem` gets a shard implementation that combines the shard client, the delta, the tree and the chunk cache. The file system tools, bashkit's file system adapter and `MountFs` stay as they are; only the backend changes. Grep walks cached content in the executor. For big workspaces, a trigram index built during compaction (and stored in S3) cuts the number of files read; that is stage 2.

### Sandboxes (Daytona and Kubernetes)

**Superseded 2026-12-07 for sync mode** (owner decision, "session files and disposable machines"): nothing is copied back from a sandbox after a call. The session's files are pushed one way before a call; the sandbox's disk is disposable and is the truth for what the agent makes in it; the agent saves a file with `keep_file` (one file, up to 32 MiB, under a process-wide byte budget). A lost sandbox is replaced with the session's files and the agent's next command is told the rest is gone. Why: the per-call scan and bulk read ran both live executors out of memory on 2026-12-07, and a restore from the synced subset misled agents. Mount mode (below) is the planned way to make `/workspace` itself durable where FUSE works. Code: `crates/agentd/src/capabilities/sandbox.rs`, `crates/capabilities/src/capabilities/environment_keep_tool.rs`.

**Mount mode as built (2026-12-08).** `/workspace` is the session's files, served by a file service and mounted with FUSE:

- **fsd** ([service](../../../crates/agentd/src/session/fsd.rs)) is stateless. Only a listing fetches the tree. A file read asks the shard for one entry, so inline bytes or a blob reference, encoding, size and version describe the same revision. The signed tenant selects the object store prefix. The shard checks it before a blob upload and checks authority again before committing.
- **Mount access** lasts up to 12 hours and names a session, tenant, physical sandbox and random mount generation. Before the first listing, the executor stores an opaque identifier for the sandbox and generation on the session's sandbox secret envelope. Shards check it after a read barrier on each request without opening the provider secret. Replacing or deleting the record revokes the old token across service replicas, even when a provider reuses an id. The mount reads the token file on every request so the executor can renew it in place.
- **Write confinement** applies to new and existing paths, including both sides of a rename. The service checks the standard workspace write policy and reserves the tool-output tree for the host. It permits only nonrecursive deletes so deleting a parent cannot bypass a descendant's policy. File replacement commits as one batch, leaving both original paths intact on refusal. The console's move still refuses existing targets.
- **fsdmount** ([client](../../../crates/fsdmount/src/lib.rs)) is a static musl binary served by fsd. It stores whole files on flush, fsync or close. Open handles have a combined 512 MiB budget and enforce the shard's per-file limit before growth. Flush shares immutable bytes with the HTTP request. A bounded clean-content cache expires with the one-second listing and drops on local changes.
- **Which sandboxes mount** (`crates/agentd/src/capabilities/sandbox_mount.rs`):
  - Only when the deployment sets `AGENTD_FSD_SANDBOX_URL` and shares a nonempty fleet link token between fsd and executors (split deployments set `AGENTD_DP_TOKEN`; standalone uses its generated credential), and only fresh sandboxes of providers checked to mount (Daytona). With no shared link token, the file service refuses mount access; new sandboxes use pushes, and an existing mount fails rather than switches modes.
  - The choice is recorded in the sandbox state (`everruns_mount`). A resume in place clears `mounted` and starts a fresh generation. Each warm call checks the local FUSE connection. A missing mount is reinstalled and a disconnected mount is detached first. A remote service error alone never forces a detach.
  - The files mount at a folder of their own, `workspace` under the provider's root (`/home/daytona/workspace`), which then becomes the sandbox's workspace root; repositories go beside it (`/home/daytona/repos`). The provider's root is the home folder on Daytona and holds the image's dotfiles, so mounting there would hide them, and the mount refuses a folder that is not empty (the first prod probe, 2026-12-08, fell back to pushes for exactly that). The record keeps the folder, so a resume, which names the provider's root again, mounts at the same place.
  - If the first mount fails, that sandbox is pushed to for its whole life, and its state records why (the sandbox's own output, which Daytona returns as one stream). If a later remount fails, the call fails, instead of the agent silently getting a folder that is no longer durable.
- **Repositories** move to `/repos` on the sandbox's own disk when `/workspace` is mounted. The model sees `/repos` and the platform translates it the same way it translates `/workspace`. The repository tools, pull request checkout and code navigation use `SandboxWorkspace::code_root`. Directory listings and glob patterns preserve the requested alias. Grep defaults to the local repositories to avoid scanning every remote file and accepts an explicit directory under either root.
- **Deployment**: fsd runs as its own deployment, apart from the edge: the Helm chart's `fsd` Deployment and Docker Compose's `fsd` service run `agentd fsd` (port 7200), so a burst of file traffic can use up fsd's memory without taking session routing down with it. `agentd serve` and the agentd chart's HA gateways still serve it in process (one-pod installs), and the hosted live fleet runs its own. The proxy and the ingress route `/v1/fsd/*` to it from the install's public address, and executors get that address as `AGENTD_FSD_SANDBOX_URL` (chart `publicUrl`, Compose `PUBLIC_APP_URL`, `agentd k8s up --public-url`). It must be public: sandboxes run at the provider. An install without a public address keeps one-way pushes. Next step: its own small binary, so the file service image need not carry agentd.
- **Checked live on Daytona** (Debian 13, 2026-12-08): the mount installed from fsd and came up in under a second. A shell, git and a 50 MB write (0.4 s) worked. The mount came back after a stop and start, and a token refresh, a refused token and an fsd outage all behaved as described above.

**Workspace lists out of memory (2026-12-08).** A shard used to keep every session's whole file list in memory. Now, once a session has been idle a while, the leader writes its list to `orgs/{org}/fs/lists/{session}/...`, records it with `FilesStored`, and every replica drops the entries. The object also holds the kept commit replies (the ones a retried commit gets back); an unloaded workspace keeps only its latest reply, which a reader's copy mark names, and the reference records that reply, so a commit that changes nothing still makes the list stale and gets it stored again. A read, a write or a move loads the list back first, and Raft apply preloads the lists of the sessions a command touches. `FilesStored` needs shard protocol 3, so nothing is unloaded until protocol 3 is finalized. The leader finalizes the next protocol version on its own once every member has advertised it for 30 minutes (`AGENTD_PROTOCOL_FINALIZE_AFTER` seconds, `off` to leave it to an operator): the wait outlasts a rollout, and finalizing is what closes the way back to an older build. Limits per session: 1 GiB in total, 256 MiB per file, and 10,000 entries. Blobs are kept per org at `orgs/{org}/blobs/{sha256}`; older store-wide `blobs/` objects are still read and never copied or deleted.

The original design, kept for the mount mode:

A small binary, `everruns-fs`, runs inside the sandbox and owns `/workspace`. It works in one of two modes:

- **Mount mode** (FUSE, where the provider allows it):
  - Reads fetch lazily from the chunk cache.
  - Writes land in a local write-back layer.
  - At the end of each tool call, the executor asks `everruns-fs` to commit, and the changes go up as one commit.
- **Sync mode** (no FUSE):
  - At sandbox start, it materializes the tree eagerly. A plain file system can't fetch contents on first read without an interception layer, so there is no lazy loading here; a per-agent size cap (with files over it listed in a manifest and fetched by an explicit command) keeps start time bounded.
  - At the end of each tool call, it scans for changes since the base version and commits them. A file that changes during the scan (a background process still writing) is left for the next commit; renames show up as delete plus put; a crash during commit is safe because the commit is one entry with an operation id.

Concurrent uploads through the API during a sandbox tool call follow the normal rule: different paths both apply, the same path conflicts and the later writer re-reads.

Either way, after every tool call the sandbox and the workspace hold the same files, with the shard as the source of truth. That replaces today's split where the sandbox becomes the source of truth after seeding, and it removes the separate tar checkpoints: a lost sandbox restores from the current root. Paths marked local-only (`node_modules/`, `target/`, `.venv/`, configurable per agent) stay on the sandbox disk and are never committed. That keeps commits small and build output out of S3.

### API and UI

The gateway serves the same `/v1/workspaces/{id}/fs/*` routes (and the older `/v1/sessions/{id}/fs/*` aliases), so the console's Files tab, uploads, downloads and the HTML preview work unchanged for a v2 org. A session's workspace has the session's id, as on the control plane; the edge sends `/v1/workspaces/{id}/fs` to the data plane when the session is there, and the workspace record (get, rename, archive) stays with the control plane.

Each call is one operation on the session's shard (`crates/agentd/src/api/files.rs`, routes in `gateway_fs.rs`):

- Reads are linearizable: the node that answers first takes the leader's read index and waits until its replica applied it, so an upload followed by a listing through another node sees the upload.
- Writes are unfenced, like every gateway write: a person's upload is not an executor's write.
- Create, move and copy refuse an existing target inside the commit, so of two writers racing for one path exactly one wins. Move and copy carry the content by reference; a blob is not copied.
- A failed multi-change commit restores its prior entries and byte accounting. Apply keeps old copies only of paths the commit touched, so a one-file write no longer copies the whole workspace while the shard state lock is held.
- Binary content is stored base64, as the control plane stores it, and an entry's size is the decoded size.
- A session's own starter files (`initial_files` on `POST /v1/sessions`) go to the data plane with the create and are written only where absent, in one commit.

Until the chunk cache tier exists, uploads go to the object store directly and downloads are read whole (files are capped at 32 MiB per call); `Range` is answered from that read.

## Fork, snapshots, undo

- **Fork:** the new workspace starts at the parent's current version: its root plus a copy of the parent's delta (at most 64 KiB of metadata). One Raft entry; no file contents are copied.
- **Turn snapshots:** the version at the end of each turn is recorded on the turn's completion event. "Show files as of turn 12" and "undo this turn" are version lookups.
- **Sandbox restore:** start from the current version.
- **Seed modes** (`fork`, `workspace`, `fresh`) map to: parent version, chosen version, empty root.

## Memories and shared volumes

Org Memories are a shared volume: a workspace placed on some shard like a session. A session mounts it read-only at `/memory/shared` in one of two ways: **pinned** (the root at session start, which is reproducible) or **following** (re-reads the latest root at the start of each turn). Writes to a writable mount are commits sent to the volume's shard, one network hop. They are not copied into the session's workspace, which replaces today's copy-at-creation.

## Where Archil fits

Archil puts a shared, replicated NVMe cache in front of an S3 bucket and exposes it as POSIX through a FUSE client. Writes are durable in its cache and synced to the bucket in the background ([architecture](https://docs.archil.com/details/architecture)). E2B and Mastra already integrate it.

| | Workspaces (shard-native) | Archil |
| --- | --- | --- |
| Shape | Many small private trees, one writer each | Large shared bucket, many clients |
| Consistency | Raft commit, tied to the session log and claims | Read-after-write through its cache; bucket sync is eventual |
| Fork, snapshot, undo | O(1) root pointers | Not covered in its docs |
| Quotas, tenant isolation, soft delete | Shard state, per org | Per disk; ours to layer on top |
| Dependency on the turn path | None outside our data plane | An external service on every file operation |
| Best at | Agent workspaces | Datasets, repos and artifacts shared across many sessions, which bring their own bucket |

The proposal: an **"External volume" capability**. An org connects an Archil disk (or a plain S3 bucket, read-only), and sessions see it at `/workspace/roots/<name>`. In sandboxes it is mounted with Archil's own client. In executors it is read through Archil's S3 API. It is an opt-in connection like other integrations, with credentials stored as org secrets. If we later want POSIX semantics for very large shared data inside the data plane, the chunk cache tier is the piece that would grow toward what Archil does. That is a decision for after the 75k proof, not before.

## Scale estimate

These are estimates to be checked in the stress bench (plan steps 5 and 6) and the EKS proof (step 10).

- **Metadata:** shards hold roots and deltas, not trees. With 75 000 workspaces, each carrying a root plus a delta capped at about 64 KiB, shard memory is at most around 5 GB across 11 to 16 shards, and much less in practice. Trees live in S3 and the cache.
- **Commits:** with about 1 250 turns/s and on average 1 or 2 commits per turn (tool calls batch into one commit), that is roughly 2 000 extra Raft entries/s across the data plane. That is under 200 per shard, under funout's measured per-shard budget, and group commit batches them.
- **S3 writes:** only files over 16 KiB plus compaction nodes, so a few hundred PUTs per second.
- **Reads:** a warm executor serves almost everything locally. The chunk cache absorbs cold starts and sandbox lazy reads.

## Implementation, in the steps of design.md's plan

1. **Step 5 (shard crate):** workspace tree types, commit command, delta, compaction, fork. The simulated executor writes files in chaos tests. Checks: no lost committed write, forks independent, quota never exceeded.
2. **Step 6 (shard executor):** `SessionFileSystem` over the shard, executor cache, grep.
3. **Stage 2 (gateway):** `/fs` routes, uploads, downloads, starter files. Moved from step 8, which kept stage 1 to chat (design.md, "Step 8 progress"). Done in step 11.1 (design.md, "Step 11 progress").
4. **Stage 2 features**, after the core proof, not part of it: `everruns-fs` for sandboxes (sync mode first, then mount mode), local-only paths, the chunk cache tier, Memories as shared volumes.
5. **Stage 3:** External volume capability (Archil, S3), trigram index.

## Deleting bytes

Blob objects are shared across an org's workspaces, forks and snapshots, but each shard only sees its own references, so no shard can prove a blob unused. v2 therefore never garbage-collects blobs: they are removed only by the explicit org deletion job (which matches the data rule that records are never purged). Tree nodes and compacted-away objects are kept as long as any restore point refers to them. A global mark-and-sweep is a separate design if storage cost ever calls for it.

## Open questions

- The 16 KiB inline threshold keeps every file commit in one Raft entry (funout splits commands over 32 KB); the bench may lower it if the WAL or fsync budget is hit.
- Whether a sandbox commit should run after every tool call or only after mutating ones. Sync mode can detect "nothing changed" cheaply.
- Exposing the turn snapshot browser in the UI is a product question, not a storage one.
