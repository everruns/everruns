---
type: Specification
title: Worker history cache
description: Retired with data plane v1. A gRPC worker kept each session's message history and read only the messages after the last sequence it held.
tags:
  - execution
  - performance
  - worker
---

# Worker history cache

> **Retired (2026-12-10).** The gRPC worker and this cache were removed with data plane v1
> ([Retiring data plane v1](data-plane-v2/v1-retirement.md)). Kept as the record of the design;
> agentd executors read history from the session's shard.

## Problem

Every reason step on a gRPC worker read the session's whole message history
through `LoadMessages`. The server read every message event, rebuilt each
message, encoded it, and counted the session's message events. A step's server
cost grew with the length of the session, though at most a few messages were
new.

## Decision

The worker's gRPC client (`crates/worker/src/grpc_adapters/history_cache.rs`)
keeps each session's history with the event sequence it was read up to. An
unfiltered read asks the server only for messages after that sequence
(`LoadMessagesRequest.after_sequence`) with `skip_total_count`, appends them,
and cuts the latest-N window and every filter from the cached list, exactly as
from a full read.

This is correct whoever wrote the new events, so the cache needs no lease
tracking:

- History on this path is append-only: it is derived from `input.message`,
  `output.message.completed` and `tool.completed` events, which are never
  edited.
- One session's events commit in sequence order: the batch insert reserves
  sequences by updating the session's `event_sequences` row, whose lock holds
  until commit, so a later sequence is never visible before an earlier one.

## Limits

- Bounded by wire size (64 MiB per worker), least recently used first out.
- A cold "latest N" read stays a windowed server read, and the cache keeps that
  window with the session's message count (the count the excluded-messages
  notice needs). Later windows no wider than what it holds, extended by the
  messages after it, are served from it; a wider window or a full read reads
  afresh. Before windows were kept, the reason step's read (a window on every
  model call) never warmed the cache, so the cache missed on the whole turn
  path (stress bench, 2026-11-03).
- A failed read drops the session's entry. Two racing reads never step an
  entry back to an older sequence.
- `WORKER_HISTORY_CACHE=off` disables it.
- It hits only on the worker that ran the session before, which [sticky
  sessions](sticky-sessions.md) make the usual case.

## Verification

- Unit: `history_cache.rs` tests (append, no step back, disabled, forget).
- End to end over gRPC: `crates/server/src/worker_link/grpc_service/tests/history_cache.rs`
  compares the cached read with a fresh client's read as a session grows,
  including the latest-N window.
