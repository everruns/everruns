---
title: agentd secret sources use an explicit sealed type
description: Stored secret values are never interpreted as environment or resolver instructions; standalone installs must repush older external-source secrets.
date: 2026-12-04
kind: breaking
significance: notable
products: [platform]
release: "0.54.0"
surfaces: [api, cli]
links:
  docs: [/reference/agentd-api/]
---

agentd now seals a secret's source type along with its value. Stored values
remain opaque, even if their bytes resemble an older source record. The hosted
control plane rejects values starting with a NUL byte.

**Upgrade note:** standalone installs must push existing `env` and `resolve`
secrets again after upgrading their executors. A resolver is disabled by
default; enable it with `--allow-secret-resolver` on `serve` or
`AGENTD_ALLOW_SECRET_RESOLVER=true` on separate executors. Resolver secrets
can specify only `{"ref":"..."}`; the operator sets the destination with
`AGENTD_RESOLVER_URL`.

```json
{
  "resolve": {
    "ref": "providers/openai"
  }
}
```

See the [agentd API reference](/reference/agentd-api/).
