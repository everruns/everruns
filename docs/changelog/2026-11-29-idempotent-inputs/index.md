---
title: Retry Framework inputs with submission keys
description: Session-scoped idempotency keys let applications retry uncertain submissions without inserting another message or executing the same work twice.
date: 2026-11-29
kind: feature
significance: notable
products: [framework]
release: "0.54.0"
surfaces: [code]
links:
  docs: [/framework/sessions/]
---

Framework applications can submit an input with
`Session::send_idempotent(&key, input)`. Repeating an `IdempotencyKey` in the
same session returns the first insertion's message identity and outcome,
including when attempts arrive concurrently. The retry does not execute a
second turn.

```rust
let key = IdempotencyKey::new("submission-42")?;
let accepted = session.send_idempotent(&key, "Summarize the report.").await?;
```

Durable hosting retains the receipt across restarts. A key is scoped to its
session and stays out of conversation history. Use a new key for each new
submission; ordinary sends continue to insert distinct messages.

See [session submission and retry behavior](/framework/sessions/).
