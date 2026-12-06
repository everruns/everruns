---
title: Yolop speaks Agent Client Protocol v2 for Zed's Delta
description: yolop --acp serves Agent Client Protocol v2 Preview beside v1, with durable prompt retries, stable replay identities and session lifecycle controls.
date: 2026-11-12
kind: feature
significance: notable
products: [yolop]
surfaces: [cli, agent]
links:
  prs: [everruns/yolop#941, everruns/yolop#942, everruns/yolop#969, everruns/yolop#970]
---

`yolop --acp` serves Agent Client Protocol v2 Preview to clients that ask for it and v1 to everyone else, so v2-only editors such as Zed's Delta can host Yolop.

```json
{
  "jsonrpc": "2.0",
  "id": 0,
  "method": "initialize",
  "params": {
    "protocolVersion": 2,
    "info": {
      "name": "my-editor",
      "version": "1.0"
    },
    "capabilities": {}
  }
}
```

Under v2, prompts are acknowledged after native admission commits. Sessions report `running`, `requires_action` and `idle`, with stop reasons, token usage and background tasks. Shell commands appear as cancellable terminals and edits as structured diffs with absolute paths. Sessions support listing, replay, closing, deletion, extra workspace folders and client system prompts.

Retries with an `idempotencyKey` return the original message ID across reopening; local commands retain receipts while connected. Busy prompts wait in order, and cancellation rejects held prompts. Replay preserves native message IDs and ends with `replay_complete`. Failed work reports an error stop reason, closing stops background work, and resuming replaces client environment configuration. Session listings leave idle sessions available for immediate resumption. The Preview wire format may still change.
