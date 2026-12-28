---
title: File service (fsd) and fsdmount
description: How agentd's file service lets sandboxes mount a session's files at /workspace with the fsdmount FUSE client, and how to run, secure and troubleshoot it.
sidebar:
  label: File service (fsd)
---

A session's files (its workspace) live in the session's `agentd` cell, with
large contents in the object store. Tools that run inside an executor read and
write them directly. A **sandbox** runs somewhere else: at its provider, such
as Daytona, outside your install. The **file service**, `fsd`, is how a
sandbox reaches the session's files. The sandbox mounts them at `/workspace`
with a small FUSE client, **`fsdmount`**, so the agent's shell, compilers and
editors work on the session's files rather than on a copy.

```text
sandbox at the provider                 your install
+---------------------------+          +-------------+     +----------------+
| shell, git, builds        |  HTTPS   |     fsd     |---->| cell           |
|   /home/daytona/workspace |--------->| (stateless) |     | names, versions|
|   (FUSE: fsdmount)        | /v1/fsd/ +-------------+     | quotas         |
+---------------------------+  token          |            +----------------+
                                              v
                                        object store (contents)
```

## What the agent sees

- `/workspace` is the session's files. A file the agent saves there is a
  session file as soon as it is closed or flushed: it shows in the console's
  Files view and the API, can be sent with `send_message`, and survives a
  sandbox being replaced. No `keep_file` call is needed.
- Files written by other tools or uploaded through the API appear in the
  sandbox within a second.
- Repository checkouts live on the sandbox's own disk under `/repos`, so
  builds and `git` run at local disk speed. Push to keep that work.
- Attachments, saved tool outputs, skills and runtime records are read-only
  through the mount.
- If the file service is briefly unreachable, file calls in `/workspace` fail
  with `EIO` instead of hanging, and work again once it is back.

## Which sandboxes mount

The choice is made once per sandbox, when the sandbox is created:

- The install must set `AGENTD_FSD_SANDBOX_URL` on every process that runs
  turns (see [Production & HA](/agentd/production/#sandbox-file-mounts)).
  The executors and file service also need the same nonempty fleet link token
  (`AGENTD_DP_TOKEN` in split deployments; standalone and all-in-one generate it).
  Without either setting, new sandboxes get a copy of the session's files before
  each command instead. An existing mount cannot switch back to copies.
- Only providers checked to support FUSE mount. Today that is Daytona.
- Only a **new** sandbox mounts, because a mount hides whatever the folder
  already held. A sandbox created before mounting was enabled keeps the copy
  behavior for its whole life.
- If the first mount fails (the provider's network cannot reach your install,
  or the image has no FUSE), that sandbox falls back to copies for life. The
  reason is recorded in the sandbox's state.
- A stopped sandbox loses its mount. When it resumes, the next command mounts
  again at the same folder. If that remount fails, the command fails and the
  next one tries again, rather than leaving the agent a folder that silently
  stopped being durable.

## How a mount is set up

Before a sandbox's first command, the executor runs a short setup script in
the sandbox:

1. It mints a token for this session and this sandbox and writes it to
   `/tmp/.everruns-fsd/token`, a file only the sandbox user can read.
2. If the client is not installed yet, it downloads it from
   `GET /v1/fsd/fsdmount/{arch}` (`x86_64` or `aarch64`) and installs it as
   `/usr/local/lib/everruns-fsd-v2/fsdmount`.
3. It creates the workspace folder, `workspace` under the provider's root
   (`/home/daytona/workspace` on Daytona). The mount refuses a folder that is
   not empty. Mounting at a folder of its own keeps the image's home-folder
   dotfiles visible.
4. It starts `fsdmount` with `sudo`, in the background, logging to
   `/tmp/fsdmount.log`, and waits up to 10 seconds for the mount to appear in
   `/proc/mounts`.

On every later command, the executor checks that the mount is still
connected. It reinstalls a missing mount and detaches a disconnected one
first. It replaces the token in place when less than two hours of its life
remain.

## The fsdmount client

`fsdmount` is a static Linux binary (musl) with no runtime dependencies. It
ships in both the `agentd` and all-in-one `everruns` images under
`/app/fsdmount` (`AGENTD_FSDMOUNT_DIR`). Each image includes the client for
its own CPU architecture. In split Compose and Helm installs, the dedicated
file service serves the client and handles mounts.

```bash
sudo FSDMOUNT_TOKEN_FILE=/tmp/.everruns-fsd/token \
  /usr/local/lib/everruns-fsd-v2/fsdmount \
  --server https://agentd.example.com \
  --uid "$(id -u)" --gid "$(id -g)" /home/daytona/workspace
```

| Option | Meaning |
| --- | --- |
| `--server URL` | The install's public origin; the client calls `URL/v1/fsd/...`. Required. |
| `--uid N`, `--gid N` | Owner reported for every file and folder, normally the sandbox user. Default `0`. |
| `MOUNTPOINT` | The folder to mount. Required. |
| `FSDMOUNT_TOKEN_FILE` | File holding the token, read again on every request, so the executor can renew it in place. |
| `FSDMOUNT_TOKEN` | A fixed token, for manual testing. |

The token never appears on the command line, where `ps` would show it. The
client runs as root with `allow_other` and reports the sandbox user as owner,
so the agent's shell can read and write without changing `/etc/fuse.conf`.
Before it mounts, it lists the session's files once. A wrong address or a
refused token is reported then, as a clear error, instead of producing a
folder that answers `EIO`.

How it behaves:

- **Whole files.** Reads load a file once per open. Writes change the open
  copy, which is stored whole on `flush`, `fsync` or `close`. That is when a
  write becomes durable, as on other network file systems.
- **Listings** are cached for one second and dropped after every change the
  mount makes, so the shell sees its own writes at once and other writers'
  changes within a second. Clean contents are cached up to 16 MiB for the
  life of one listing.
- **Limits.** One file holds at most 256 MiB. Open files share a 512 MiB
  budget. A session holds at most 1 GiB and 10,000 entries.
- **Folders cannot be renamed** (the service moves files only). A folder
  rename returns `EXDEV`, which makes `mv` copy and delete instead.
- **Errors** map to errno values:

| Service answer | errno |
| --- | --- |
| 404 | `ENOENT` |
| 401, 403 | `EACCES` |
| 409, 412 (conflicting version) | `EBUSY` |
| 413, or "at most" a limit | `EFBIG` |
| read-only path | `EROFS` |
| quota or full | `ENOSPC` |
| already exists | `EEXIST` |
| 400 | `EINVAL` |
| no answer (connection failed or timed out) | `EIO` |

The client gives up connecting after 5 seconds and on a request after 120
seconds.

## The file service

fsd keeps no state of its own. The cell stays the authority on names,
versions and quotas, and fsd checks every request against it.

- **Reads** ask the cell for one entry. Small contents come back inline; a
  blob is fetched from the object store directly, never through a cell node.
- **Writes** of more than 16 KiB go to the object store first, under the
  session's tenant prefix, and the commit to the cell carries only the
  content hash. `If-Match: <version>` makes a write a compare-and-set.
- **Renames** commit as one batch, so a refused rename leaves both paths as
  they were. Deletes are never recursive, so deleting a folder cannot bypass a
  rule on something inside it.
- **Memory.** One fsd holds at most 512 MiB of file contents at once, reads
  and writes together, however many sandboxes write.

The routes, all under `/v1/fsd/` and all except the client download requiring
`Authorization: Bearer <token>`:

| Route | Does |
| --- | --- |
| `GET /v1/fsd/tree` | Every entry (path, folder or file, size, version, read-only, updated), without contents |
| `GET /v1/fsd/file/{path}` | A file's bytes, with its version as `ETag` |
| `PUT /v1/fsd/file/{path}` | Write a whole file; optional `If-Match` or `?expected=` version |
| `DELETE /v1/fsd/file/{path}` | Delete a file or an empty folder |
| `POST /v1/fsd/mkdir/{path}` | Create a folder and its parents |
| `POST /v1/fsd/rename` | Move a file: `{"from", "to", "no_replace"}` |
| `GET /v1/fsd/fsdmount/{arch}` | The client binary; no token, it holds no secret |

## Security

- **Tokens** are signed with HMAC-SHA256 under a key derived from the data
  plane's link token (`AGENTD_DP_TOKEN` in split deployments), which executors
  (which mint) and fsd (which checks) share. A token names one session, its tenant, one physical
  sandbox and a random mount generation, and lasts at most 12 hours. A file
  service without a configured link token refuses mount access with `503`.
- **Revocation.** The session records which sandbox and generation may mount.
  The cell checks that on every request, so replacing or deleting the sandbox
  cuts off its old token at once, on every fsd replica, even if a provider
  reuses a sandbox id.
- **Write rules.** The mount is treated as an untrusted writer. Every write,
  both sides of a rename and every new path are checked against the standard
  workspace write rules, and the saved tool-output tree is reserved for the
  platform.
- **Exposure.** fsd must be reachable from the sandbox provider, so it is on
  your public address. Without a valid token it answers `401` to everything
  except the client download.

## Running fsd

`agentd serve` and install gateways (`agentd gateway --install`) serve
`/v1/fsd/` in process, which suits one-pod installs. A larger install can run
it on its own, so a burst of file traffic can use up fsd's memory without
taking session routing down with it:

```bash
agentd fsd --topology /etc/agentd/topology.json \
  --store s3://my-bucket/agentd --listen 0.0.0.0:7200
```

(`AGENTD_TOPOLOGY`, `AGENTD_STORE` and `AGENTD_FSD_LISTEN` work too.) Route
`/v1/fsd/*` on your public address to it, and give it the same
`AGENTD_DP_TOKEN` and object store credentials as the cells. The Everruns
Helm chart and Docker Compose file already run it this way, as the `fsd`
Deployment and service on port 7200. Give it about 768 MiB of memory.

## Troubleshooting

- **The sandbox got copies instead of a mount.** Check that
  `AGENTD_FSD_SANDBOX_URL` is set on the executors and that they share a nonempty
  link token (`AGENTD_DP_TOKEN` in split deployments) with fsd. Check that
  `curl https://<your address>/v1/fsd/tree` answers `401` from outside your
  network (`503` means the file service is not configured for mounts), and
  whether the sandbox was created before mounting was enabled.
  A sandbox that tried and fell back records the reason in its state.
- **Inside the sandbox**, `grep ' fsd ' /proc/mounts` shows whether
  `/workspace` is mounted, and `/tmp/fsdmount.log` holds the client's
  output.
- **`EIO` in `/workspace`.** fsd or the network between the provider and your
  install is down. The mount recovers without intervention once fsd answers.
