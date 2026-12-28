---
title: Run all of Everruns as one process with everruns serve
description: everruns serve runs the API, the data plane, the console and a bundled PostgreSQL in one process on one port, with no Docker. One image does the same.
date: 2026-12-10
kind: feature
significance: notable
products: [platform]
surfaces: [cli, operations]
links:
  docs: [/getting-started/everruns-serve/, /reference/cli/]
release: "0.55.0"
---

Self-hosting no longer needs Docker or five services.
[`everruns serve`](/getting-started/everruns-serve/) starts the whole Platform
in one process on one port: the API, the data plane that runs your agents,
the file service, the console and its own PostgreSQL. It generates its
secrets, prints where the admin password is stored (never the password), and signs the
[CLI](/reference/cli/) in.

```bash
everruns serve
everruns agents list
```

All data goes in `~/.everruns`. Stop it with Ctrl+C, and run it again to pick
up where you left off. Use your own database with `DATABASE_URL`, and keep the
data plane's history in S3 with `AGENTD_STORE`. The same mode ships as one
image with one volume:

```bash
docker run -p 9300:9300 -v everruns:/data ghcr.io/everruns/everruns
```

Behind it, agent triggers, scheduled channels and sandbox lease cleanup now run
in the API server itself, so an install no longer needs workers for anything.
