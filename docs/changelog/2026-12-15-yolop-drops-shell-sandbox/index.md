---
title: Yolop drops its shell sandbox and hard approval prompts
description: Yolop no longer contains shell commands or blocks tools behind permission prompts; approval happens in the conversation, in the terminal and in editors.
date: 2026-12-15
kind: breaking
significance: notable
products: [yolop]
surfaces: [cli]
links:
  prs: [everruns/yolop#983, everruns/yolop#984]
  docs: [https://github.com/everruns/yolop/blob/main/docs/features/sandboxing/sandboxing.md, https://github.com/everruns/yolop/blob/main/docs/features/approvals.md]
---

Yolop no longer contains shell commands or blocks anything behind a
permission prompt.

The opt-in sandbox (Seatbelt, Landlock and seccomp, AppContainer) is removed,
with the `--sandbox` flag and the `sandbox` and `approval_policy` settings.
Commands run with your account's permissions; for isolation, run Yolop in a
dev container, Docker container or VM:

```bash
docker run --rm -it -v "$PWD":/work -w /work my-dev-image yolop
```

Approval is now soft only, in the terminal and in editors over ACP: the
approval level tells the agent when to stop and ask in the conversation, and
each yes is recorded. Editors no longer receive `session/request_permission`,
memory changes no longer prompt, and session grants are gone.

Old settings keys are ignored and saved sessions resume. See
[Shell isolation](https://github.com/everruns/yolop/blob/main/docs/features/sandboxing/sandboxing.md)
and [Approvals](https://github.com/everruns/yolop/blob/main/docs/features/approvals.md).
