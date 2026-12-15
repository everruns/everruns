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

Yolop also no longer blocks anything behind a permission prompt. Approval is
soft only, in the terminal and in editors over ACP: the approval level
(`protective`, `normal` or `off`) tells the agent when to stop and ask in the
conversation, and each yes is recorded in the session log. What went away:

- Editors no longer receive `session/request_permission` for tool calls.
- Durable memory changes no longer open an approval prompt.
- The terminal's y/a/n approval prompt, session grants and their revoke action
  in `/permissions` are gone, and threads no longer relay approvals to their
  coordinator.

Existing settings files keep working: Yolop ignores the old keys, and saved
sessions resume without the removed gates. See
[Shell isolation](https://github.com/everruns/yolop/blob/main/docs/features/sandboxing/sandboxing.md)
and [Approvals](https://github.com/everruns/yolop/blob/main/docs/features/approvals.md).
