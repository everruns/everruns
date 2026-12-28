---
title: Run Everruns in one process
description: everruns serve runs the whole self-hosted Platform as one process on one port, with no Docker - the API, the data plane, the console and a bundled PostgreSQL.
sidebar:
  label: One process, no Docker
appliesTo: [platform]
---

`everruns serve` runs the whole self-hosted Platform as one process on one
port: the API, the data plane that runs your agents, the file service for
sandbox mounts, the console and a bundled PostgreSQL. You don't need Docker,
NATS or Valkey. It suits a laptop, a small server or a single container.

## Start it

```bash
everruns serve
```

```text
Downloading the Everruns 0.55.0 server (aarch64-apple-darwin)...
Everruns is running at http://127.0.0.1:9300
Sign in as admin@everruns.local with the admin password stored in ~/.everruns/secrets.env (AUTH_ADMIN_PASSWORD)
Data: ~/.everruns
CLI signed in as admin@everruns.local (profile 'serve'); try `everruns agents list`
```

The first run downloads this CLI version's server and console. Later runs
start in seconds. The console needs [Node.js](https://nodejs.org) on your
`PATH`; without it the API still serves, and the CLI and SDKs work against it.

Once it answers, the CLI signs itself in to it with a personal access token
(profile `serve`), so `everruns agents list` works right away. To sign in in the
browser, read `AUTH_ADMIN_PASSWORD` from the private `secrets.env` file; it is
not printed in startup logs. Stop it with Ctrl+C. Running `everruns serve` again picks up where it stopped.

## Where things are kept

Everything lives in one data directory, `~/.everruns` by default (`--data`
picks another):

| Path | What it holds |
|---|---|
| `secrets.env` | Generated secrets: the encryption key, the admin password, the data plane's link keys. Mode 0600. Back it up: without it, stored secrets can't be read. |
| `postgres/` | The bundled database. |
| `agentd/` | The data plane's sessions, history and restore points. |

Back up the whole directory while it is stopped.

## Options

| Flag or variable | Default | What it does |
|---|---|---|
| `--listen` | `127.0.0.1:9300` | The address to serve on. `0.0.0.0:9300` serves every interface. |
| `--public-url`, `PUBLIC_APP_URL` | the listen address | The address people and sandboxes reach it at, behind a proxy or tunnel. |
| `--data`, `EVERRUNS_DATA_DIR` | `~/.everruns` | The data directory. |
| `DATABASE_URL` | bundled PostgreSQL | Use your own PostgreSQL instead. |
| `AGENTD_STORE` | the data directory | Keep the data plane's history and restore points in S3 (`s3://bucket/prefix`). |
| `AUTH_MODE`, `AUTH_ADMIN_EMAIL` | `admin`, `admin@everruns.local` | [Sign-in](/sre/runbooks/authentication/). |

Every other server setting, such as provider keys (`DEFAULT_OPENAI_API_KEY`)
or OAuth sign-in, is read from the environment as in any other install.

## In a container

The same mode ships as one image, with one volume:

```bash
docker run -p 9300:9300 -v everruns:/data ghcr.io/everruns/everruns
```

The image also carries the [chat pages](/features/channels/#work-chat) that people open
outside the console, and [Applications](/sre/runbooks/applications/). They are off until you give them a
domain:

```bash
docker run -p 9300:9300 -v everruns:/data \
  -e PUBLIC_APP_URL=https://everruns.example.com \
  -e CHAT_DOMAIN=chat.example.com \
  -e CHAT_OIDC_ISSUER=https://id.example.com \
  -e CHAT_OIDC_CLIENT_ID=everruns-chat \
  -e CHAT_OIDC_CLIENT_SECRET=your-client-secret \
  ghcr.io/everruns/everruns
```

- Put a proxy with HTTPS in front, and send it both `everruns.example.com` and
  `*.chat.example.com` for the same port. It must keep the `Host` header, set
  `X-Forwarded-For` itself and allow streaming.
- Register `https://login.chat.example.com/auth/callback` as the redirect URI at
  your identity provider.
- With your own `DATABASE_URL`, also set `CHAT_DATABASE_URL` to a
  [login limited to the chat pages' table](/sre/runbooks/applications/#configure-the-host).
  With the bundled database this is done for you.

If a setting is missing, the server starts without the chat pages and its log
says which one.

## Limits

- **One process per data directory.** A second `everruns serve` on the same
  directory refuses to start. To run several replicas, use
  [Docker Compose](/getting-started/docker-compose/) or
  [Kubernetes](/getting-started/kubernetes/).
- **One machine.** A lost disk loses the bundled database. Use `DATABASE_URL`
  and `AGENTD_STORE` to keep state off the machine.
- **macOS and Linux.** On Windows, use [`everruns docker up`](/getting-started/run-locally/).
- The bundled PostgreSQL downloads its binaries on first start, and refuses to
  run as root.
