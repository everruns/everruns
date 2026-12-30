---
type: Specification
title: All-in-one mode
description: "Everruns as one process on one port (everruns serve, everruns-server all-in-one, ghcr.io/everruns/everruns): what runs in it, what it leaves out, and its limits."
tags:
  - execution
  - data-plane-v2
  - operations
  - self-hosting
---

# All-in-one mode

`everruns-server all-in-one` runs the whole self-hosted Platform in one process
on one port. `everruns serve` downloads that server for the CLI's release and
starts it natively, with no Docker. The `ghcr.io/everruns/everruns` image runs
the same mode in one container with one volume. It has two uses: the simplest
self-hosting there is, and a demo deployment small enough for one task.

Code: `crates/server/src/all_in_one/`, `crates/agentd/src/install/linked.rs`,
`crates/cli/src/commands/serve.rs`. Check: `scripts/smoke-all-in-one.sh`
(CI job `all-in-one-smoke`).

## What runs in the process

- **The API** (control plane), unchanged: the same `ServerAppBuilder` every
  deployment runs.
- **One data plane v2 node** (shard 0) and **an executor** that pulls its turns.
  New orgs are placed on it. The executor uses the product host and loads its
  capability catalog from the local control plane with the data-plane link token;
  startup fails if that catalog cannot be authenticated or validated.
- **The edge router and the file service**, as in Compose.
- **PostgreSQL**, bundled (`postgresql_embedded`, persistent in `<data>/postgres`),
  unless `DATABASE_URL` names one.
- **The console**, as a `node server.js` child process. It runs only when the
  Next.js standalone files and `node` are present; without them the API still
  serves.

- **Hosted chat pages and Applications** (`apps/chat-ui`), as a second Node.js
  child process, when `CHAT_DOMAIN` is set and the app's files are present. The
  image carries them; `everruns serve` does not download them.

The public port routes the way the Compose Caddyfile does: API paths and
`/v1/fsd` go to the edge, which sends a data plane session's calls to the node's
session API over loopback (with the caller's namespace token, as any agentd
client) and every other call to the API. All other paths go to the console.
A hostname below `CHAT_DOMAIN` is decided first: all its paths go to the chat
process, never to the console or the API.

## What it leaves out

- **v1 workers and the v1 turn loop.** The server's cluster job pool runs every
  background job, including agent triggers, scheduled channels and the lease
  sweep (`background/worker_jobs.rs`). The gRPC port for workers is bound to
  loopback only.
- **Bundled NATS and Valkey.** With `NATS_URL` unset, live event delivery stays
  in memory and PostgreSQL handles task notifications. Use this configuration
  with one server. An external Valkey can preserve rate limits and replay
  protection across restarts.
- **Separate processes for the data plane.** The node, executor and edge read
  the same hosted link settings their own deployments do (`AGENTD_*`). The mode
  writes those settings before the runtime starts, so there is no second way to
  link a data plane that would need its own tests.

## Decisions

- **Share one-node startup with standalone agentd.** `single_node.rs` owns the
  loopback listener, shard, pull executor, gateway seed and drain. Linked mode
  keeps the platform controller and authenticated catalog. Standalone mode
  keeps its own credentials and listener policy. Both reuse `internal.addr`
  and keep the seed in memory under the live registry. Split fleets still
  reload their topology file. The embedded `topology.json` is a recovery
  record. `agentd restore --single-node-data` reconstructs the same layout.
- **Check the executor independently of protocol upgrades.** On the private
  shard API, `GET /shard/runtime-capabilities` requires the leader.
  `executor_ready` reports an in-node executor or a fresh capable pull
  executor in this term. `injected_runtime` also requires active protocol 5
  or higher. Leave the normal protocol finalization delay in place.
- **Bundle the mount client.** The all-in-one image serves the matching Linux
  `fsdmount` binary for its own CPU architecture. In split Compose and Helm
  installations the dedicated file service owns the store connection for
  mounts. The edge has no default store credentials.

- Without a container memory limit, the shard sheds load by the machine's
  memory (three quarters of it), not by its session budget: the API server and
  executor live in the same process, so the budget cannot say when memory runs
  out. A container limit takes precedence.
- **The app's own services are not tenant traffic.** The API and the data plane
  share one process, so a deployment's outbound policy and tenant proxy also see
  the data plane's calls to the API's injected services (memory files, saved
  scripts, connected-account tokens). Those calls are exempt, but only for the
  configured controller origin and the injected-services path; every other MCP
  server URL stays under the policy.
- **Single instance.** A lock on `<data>/everruns.lock` refuses a second process
  on the same data directory. To scale out, use Compose or Helm. A background
  job claim is still exclusive in Postgres, so two processes on one external
  database would not double-run jobs, but the shard is not shared.
- **A wrapping deployment brings its own server and host.**
  `all_in_one::run_with` takes the API server future and the base
  `StandardHost` that deployment's own agentd binary uses, so a product built
  on the server (the hosted SaaS) runs the same composition in one process as
  in its separate deployments. `all_in_one::run` is the OSS composition.
- **The chat pages get their own access and nothing else.** They serve the
  public, so their process starts with an empty environment plus its own
  settings, and a database login limited to `hosted_chat_credentials`. The mode
  makes that login in the bundled PostgreSQL. With `DATABASE_URL` the operator
  makes it and sets `CHAT_DATABASE_URL`: the mode does not create roles in a
  database it does not own.
- **Chat settings never stop the server.** The chat pages need a wildcard
  domain, HTTPS in front and an identity provider, so they are off by default,
  and a partial configuration turns off only them, naming what is missing.
- **Generated secrets are kept in one file.** `<data>/secrets.env` (mode 0600)
  holds the encryption key, the data plane link's token and key, the JWT
  secret, and the admin and database passwords. They are made once. A variable
  already set in the environment always wins.
- **Sign-in defaults to one admin** (`AUTH_MODE=admin`, `admin@everruns.local`).
  The first start prints the location of the private password file, never the
  password. `everruns serve` signs the
  CLI in as `everruns docker up` does (profile `serve`).
- **The environment is written before the runtime exists.** Setting variables
  while other threads read them is unsound, so `main` builds the runtime itself.
- **The object store defaults to the data directory.** `AGENTD_STORE=s3://...`
  moves history and restore points off the machine; with `DATABASE_URL` as
  well, losing the disk loses nothing.
- **The CLI and its server come from one release.** `everruns serve` downloads
  `everruns-server-<triple>.tar.gz` and `everruns-ui.tar.gz` from the CLI's own
  release tag, checks their SHA-256 and keeps them per version. Linux builds
  come from Docker Publish; macOS builds come from the `server-macos` job in
  CLI Binaries.

## Limits

- One machine: with the bundled database, a lost disk loses the install.
- The bundled PostgreSQL refuses root and downloads its binaries on first start.
- Memory-pressure restarts of the node are off, because a restart would take the
  API down with it.
- An empty disk with an S3 store does not restore the shard on its own yet.
  Until it does, use `agentd restore` by hand.

The data plane half is behind the server's `all-in-one` cargo feature, which
links agentd. Every shipped `everruns-server` binary is built with it; the
server's own test builds leave it off, because agentd monomorphized into the
server's lib and lib-test ran CI runners out of memory.
