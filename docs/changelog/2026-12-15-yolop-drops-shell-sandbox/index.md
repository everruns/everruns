---
title: Yolop drops its built-in shell sandbox
description: Yolop no longer ships the opt-in Seatbelt, Landlock and AppContainer shell sandbox; run it in a container or VM when you want isolation.
date: 2026-12-15
kind: breaking
significance: notable
products: [yolop]
surfaces: [cli]
links:
  prs: [everruns/yolop#983]
  docs: [https://github.com/everruns/yolop/blob/main/docs/features/sandboxing/sandboxing.md]
---

Yolop no longer contains the shell commands it runs. The opt-in sandbox
(Seatbelt on macOS, Landlock and seccomp on Linux, an AppContainer on Windows)
is removed, along with the `--sandbox` flag and the `sandbox` and
`approval_policy` settings. It was off by default, and a container or virtual
machine isolates an agent more completely.

Shell commands now always run with your account's permissions. To isolate
Yolop, run it in a dev container, Docker container or VM that mounts only the
repository, or as a dedicated user with scoped credentials:

```bash
docker run --rm -it -v "$PWD":/work -w /work my-dev-image yolop
```

Existing settings files keep working: Yolop ignores the old keys. Approvals
are unchanged, and durable memory changes still ask first. See
[Shell isolation](https://github.com/everruns/yolop/blob/main/docs/features/sandboxing/sandboxing.md).
